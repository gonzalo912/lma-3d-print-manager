mod api;
mod config;
mod constants;
mod db;
mod models;
mod protocol;
mod server;
mod service;
mod slicer;
mod utils;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use config::{AuthConfig, EmailConfig, ServerConfiguration, SlicerConfig};
use db::Database;
use server::Server;
use service::{agenda_service, auth_service, email_service, slicing_service};
use utils::workers::WorkerSet;
use utils::{ApplicationError, LogLevel, Logger, log_error, log_info};

/// Cada cuánto se revisa si hay turnos confirmados que ya tienen que empezar.
const AUTO_START_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

/// Plazo para conectar y para cada lectura o escritura del healthcheck.
const HEALTHCHECK_TIMEOUT: Duration = Duration::from_secs(3);

/// Sondea `GET /api/v1/health` en `127.0.0.1:port`. Lo usa el `HEALTHCHECK` de Docker, que
/// no puede depender de `curl` porque la imagen no lo trae.
fn probe_health(port: u16) -> Result<(), ApplicationError> {
    let mut stream = TcpStream::connect(format!("127.0.0.1:{}", port))?;
    stream.set_read_timeout(Some(HEALTHCHECK_TIMEOUT))?;
    stream.set_write_timeout(Some(HEALTHCHECK_TIMEOUT))?;
    write!(
        stream,
        "GET /api/v1/health HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\r\n",
        port
    )?;

    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    if response.starts_with("HTTP/1.1 200") || response.starts_with("HTTP/1.0 200") {
        return Ok(());
    }
    let status_line = response.lines().next().unwrap_or("sin respuesta");
    Err(ApplicationError::InternalServerError(format!(
        "healthcheck falló: {}",
        status_line
    )))
}

fn run_healthcheck() -> Result<(), ApplicationError> {
    let port = std::env::var("PORT")
        .ok()
        .and_then(|value| value.trim().parse::<u16>().ok())
        .unwrap_or(8080);
    probe_health(port)
}

fn main() -> Result<(), ApplicationError> {
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return run_healthcheck();
    }

    Logger::init(LogLevel::Info);

    log_info("Initializing LMA Server Application..");

    let dotenv = config::load_dotenv();
    if !dotenv.is_empty() {
        log_info("Loaded configuration from .env");
    }

    let configuration = ServerConfiguration::load_from_dotenv(&dotenv)?;
    config::set_max_upload_bytes(configuration.max_upload_bytes);
    log_info(&format!(
        "Tamaño máximo de cada archivo subido: {} bytes",
        configuration.max_upload_bytes
    ));
    let auth_config = AuthConfig::load_from_dotenv(&dotenv);
    let server_address = configuration.get_address();
    let static_dir = configuration.static_dir.clone();
    log_info(&format!(
        "Serving the web page from {}",
        static_dir.display()
    ));

    let database = Database::connect(&configuration.database_url, &configuration.files_dir)
        .map_err(|err| {
            log_error(&format!("Could not connect to the database: {}", err));
            err
        })?;
    let database = Arc::new(database);
    log_info("Connected to the database and migrations applied");
    log_info(&format!(
        "Storing the files in {}",
        configuration.files_dir.display()
    ));

    auth_service::ensure_superadmin(&database, &auth_config).map_err(|err| {
        log_error(&format!("Could not create the initial superadmin: {}", err));
        err
    })?;

    let mut workers = WorkerSet::new();
    let slicer_config = SlicerConfig::load_from_dotenv(&dotenv);
    let slicer_queue =
        slicing_service::start_worker(slicer_config, Arc::clone(&database), &mut workers)?;
    let email_config = EmailConfig::load_from_dotenv(&dotenv);
    let email_notifier =
        email_service::start_worker(email_config, Arc::clone(&database), &mut workers);

    match database.pending_stl_keys() {
        Ok(files) => {
            log_info(&format!("{} file(s) pending to slice", files.len()));
            for file in files {
                let _ = slicer_queue.send(file);
            }
        }
        Err(err) => log_error(&format!("Could not read the pending files: {}", err)),
    }

    // La agenda vive en la base: al arrancar se completan las sugerencias que falten.
    if let Err(err) = agenda_service::refresh_suggestions(&database) {
        log_error(&format!(
            "Could not refresh the agenda suggestions: {}",
            err
        ));
    }
    let transfers = Arc::new(protocol::TransferRegistry::new());
    // Hilo de mantenimiento separado del scheduler: el scheduler solo decide turnos,
    // mientras este hilo dispara los turnos vencidos y limpia transferencias huérfanas.
    // Espera con recv_timeout sobre un canal de parada: al soltar `maintenance_stop` en el
    // apagado, el hilo sale sin esperar el intervalo completo.
    let (maintenance_stop, maintenance_signal) = mpsc::channel::<()>();
    {
        let database = Arc::clone(&database);
        let transfers = Arc::clone(&transfers);
        let email_notifier = email_notifier.clone();
        workers.spawn("mantenimiento", move || {
            loop {
                match maintenance_signal.recv_timeout(AUTO_START_INTERVAL) {
                    Err(RecvTimeoutError::Timeout) => {}
                    Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
                }
                if let Err(err) = agenda_service::start_due(&database, &email_notifier) {
                    log_error(&format!("Could not start the due agenda entries: {}", err));
                }
                transfers.reap_dead(std::time::Duration::from_secs(300));
            }
        })?;
    }

    let server = Server::bind(&server_address).map_err(|err| {
        log_error(&format!("Could not bind to {}: {}", server_address, err));
        ApplicationError::from(err)
    })?;

    let listening_address = server.local_addr()?;
    log_info(&format!("Server listening on http://{}", listening_address));

    let shutdown = server.shutdown_handle();
    ctrlc::set_handler(move || {
        shutdown.trigger();
        log_info("Señal de cierre recibida: se dejan de aceptar conexiones");
    })
    .map_err(|err| {
        ApplicationError::InternalServerError(format!(
            "no se pudo instalar el manejo de SIGTERM/SIGINT: {}",
            err
        ))
    })?;

    let database = Arc::clone(&database);
    let transfers = Arc::clone(&transfers);
    let cors_allowed_origin = configuration.cors_allowed_origin.clone();
    // `listen` retorna cuando todas las peticiones en curso terminaron. Al salir, la closure
    // se libera y con ella los `Sender` del slicer y del Outbox.
    server.listen(move |request| {
        api::handle_http_request(
            request,
            &database,
            &slicer_queue,
            &email_notifier,
            &auth_config,
            &static_dir,
            &transfers,
            cors_allowed_origin.as_deref(),
        )
    });

    // Apagado: primero se corta el mantenimiento, después se señaliza a los workers que
    // terminen el ítem en curso y, por último, se espera a cada hilo antes de salir.
    drop(maintenance_stop);
    workers.request_stop();
    workers.join_all();

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Un servidor de un solo pedido que responde `status_line` y cierra.
    fn fake_health_server(status_line: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut chunk = [0u8; 256];
            while !request.ends_with(b"\r\n\r\n") {
                let read = stream.read(&mut chunk).unwrap();
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
            }
            let response = format!(
                "{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                status_line
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        port
    }

    #[test]
    fn test_probe_health_accepts_200() {
        let port = fake_health_server("HTTP/1.1 200 OK");
        assert!(probe_health(port).is_ok());
    }

    #[test]
    fn test_probe_health_rejects_503_when_database_is_down() {
        let port = fake_health_server("HTTP/1.1 503 Service Unavailable");
        let err = probe_health(port).unwrap_err();
        assert!(err.to_string().contains("503"), "{}", err);
    }

    #[test]
    fn test_probe_health_fails_when_nothing_listens() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert!(probe_health(port).is_err());
    }
}
