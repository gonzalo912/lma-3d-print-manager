//! Adaptador del servidor HTTP/1.1 basado en tiny_http.
//!
//! Mantiene un pool fijo de workers síncronos y cierre ordenado ante SIGTERM/SIGINT
//! delegando en la biblioteca estándar todo el framing HTTP/1.1, keep-alive,
//! chunked encoding entrante y lectura de encabezados detrás
//! del proxy reverso.

use std::collections::{HashMap, hash_map::Entry};
use std::io::{self, Cursor, Read};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::http::{ClientInfo, Request, json_error};
use crate::config::max_upload_bytes;
use crate::utils::logger::{log_error, log_info};
use crate::utils::workers::{catch_panic, supervise};

const BODY_OVERHEAD: usize = 1024 * 1024;
const WORKER_COUNT: usize = 4;
/// Intervalo máximo de espera en recv_timeout para revisar la señal de cierre
const SHUTDOWN_POLL: Duration = Duration::from_millis(50);
const HEADER_END: &[u8] = b"\r\n\r\n";

/// Cuerpo máximo aceptado por el servidor: límite de subida configurado más holgura.
fn max_body_size() -> usize {
    usize::try_from(max_upload_bytes())
        .unwrap_or(usize::MAX)
        .saturating_add(BODY_OVERHEAD)
}

/// Control para solicitar cierre ordenado del servidor desde otro hilo
#[derive(Clone)]
pub(crate) struct ShutdownHandle {
    flag: Arc<AtomicBool>,
    server: Arc<tiny_http::Server>,
}

impl ShutdownHandle {
    /// Marca el cierre e intenta despertar inmediatamente a los workers en espera
    pub(crate) fn trigger(&self) {
        self.flag.store(true, Ordering::SeqCst);
        for _ in 0..WORKER_COUNT {
            self.server.unblock();
        }
    }
}

pub(crate) struct Server {
    inner: Arc<tiny_http::Server>,
    shutdown: Arc<AtomicBool>,
}

impl Server {
    /// Abre el socket HTTP en `address` usando `tiny_http::Server`.
    pub(crate) fn bind(address: &str) -> io::Result<Self> {
        let server =
            tiny_http::Server::http(address).map_err(|err| io::Error::other(err.to_string()))?;
        Ok(Self {
            inner: Arc::new(server),
            shutdown: Arc::new(AtomicBool::new(false)),
        })
    }

    pub(crate) fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner
            .server_addr()
            .to_ip()
            .ok_or_else(|| io::Error::other("el servidor no tiene una dirección IP asociada"))
    }

    /// Devuelve un manejador para detener el servidor ordenadamente ante SIGTERM/SIGINT
    pub(crate) fn shutdown_handle(&self) -> ShutdownHandle {
        ShutdownHandle {
            flag: Arc::clone(&self.shutdown),
            server: Arc::clone(&self.inner),
        }
    }

    /// Inicia WORKER_COUNT hilos trabajadores que despachan cada petición a handler
    /// y espera a que finalicen las peticiones en curso tras solicitarse el cierre
    pub(crate) fn listen<F>(&self, handler: F)
    where
        F: Fn(&Request) -> Vec<u8> + Send + Sync + 'static,
    {
        let handler = Arc::new(handler);
        let mut workers = Vec::with_capacity(WORKER_COUNT);

        for _ in 0..WORKER_COUNT {
            let server = Arc::clone(&self.inner);
            let shutdown = Arc::clone(&self.shutdown);
            let handler = Arc::clone(&handler);

            let spawned = supervise("http-worker", Arc::clone(&self.shutdown), move || {
                while !shutdown.load(Ordering::SeqCst) {
                    match server.recv_timeout(SHUTDOWN_POLL) {
                        Ok(Some(req)) => handle_tiny_request(req, &*handler),
                        Ok(None) => continue,
                        Err(_) if shutdown.load(Ordering::SeqCst) => break,
                        Err(err) => {
                            log_error(&format!("Error recibiendo petición HTTP: {err}"));
                            break;
                        }
                    }
                }
            });
            match spawned {
                Ok(worker) => workers.push(worker),
                Err(err) => log_error(&format!("No se pudo iniciar un hilo HTTP: {err}")),
            }
        }

        for worker in workers {
            if worker.join().is_err() {
                log_error("Un hilo trabajador HTTP finalizó inesperadamente");
            }
        }
        log_info("Servidor detenido: todas las conexiones terminaron");
    }
}

fn handle_tiny_request<F>(mut tiny_req: tiny_http::Request, handler: &F)
where
    F: Fn(&Request) -> Vec<u8>,
{
    let max_body = max_body_size();
    if tiny_req
        .body_length()
        .is_some_and(|declared| declared > max_body)
    {
        let _ = tiny_req.respond(to_tiny_response(
            &json_error(400, "request body too large").into_bytes(),
        ));
        return;
    }

    let body = match read_bounded_body(tiny_req.as_reader(), max_body) {
        Ok(bytes) => bytes,
        Err(message) => {
            let _ = tiny_req.respond(to_tiny_response(&json_error(400, message).into_bytes()));
            return;
        }
    };

    let headers = collect_headers(tiny_req.headers());

    // Información del cliente extraída de cabeceras de proxy reverso (Traefik).
    // `X-Forwarded-For` puede contener una lista de IPs separadas por comas; se toma la primera.
    // `X-Forwarded-Proto` indica si la conexión original fue HTTPS.
    // Como fallback, se usa `remote_addr()` del socket.
    let client_ip_from_proxy = headers
        .get("x-forwarded-for")
        .and_then(|v| v.split(',').next().map(|s| s.trim().to_string()));
    let is_secure_from_proxy = headers
        .get("x-forwarded-proto")
        .map(|v| v == "https")
        .unwrap_or(false);
    let remote_addr = tiny_req.remote_addr().map(|addr| addr.ip().to_string());

    let client_info = ClientInfo {
        ip: client_ip_from_proxy.or(remote_addr),
        is_secure: is_secure_from_proxy,
    };

    let method = tiny_req.method().as_str().to_string();
    let url = tiny_req.url().to_string();

    let raw_response = match Request::from_parts(&method, &url, headers, body, client_info) {
        Ok(request) => match catch_panic(|| handler(&request)) {
            Ok(bytes) => bytes,
            Err(message) => {
                log_error(&format!("Pánico al atender {method} {url}: {message}"));
                json_error(500, "error interno del servidor").into_bytes()
            }
        },
        Err(err) => json_error(400, &err.to_string()).into_bytes(),
    };

    if let Err(err) = tiny_req.respond(to_tiny_response(&raw_response)) {
        log_error(&format!("Failed to send HTTP response: {err}"));
    }
}

fn read_bounded_body(reader: &mut dyn Read, max_body: usize) -> Result<Vec<u8>, &'static str> {
    let mut body = Vec::new();
    let limit = (max_body as u64).saturating_add(1);
    reader
        .take(limit)
        .read_to_end(&mut body)
        .map_err(|_| "failed to read request body")?;
    if body.len() > max_body {
        return Err("request body too large");
    }
    Ok(body)
}

fn collect_headers(raw_headers: &[tiny_http::Header]) -> HashMap<String, String> {
    let mut headers: HashMap<String, String> = HashMap::with_capacity(raw_headers.len());
    for header in raw_headers {
        let name = header.field.as_str().as_str().to_ascii_lowercase();
        let value = header.value.as_str().to_string();
        match headers.entry(name) {
            Entry::Vacant(entry) => {
                entry.insert(value);
            }
            Entry::Occupied(mut entry) => {
                let separator = if entry.key() == "cookie" { "; " } else { ", " };
                entry.get_mut().push_str(separator);
                entry.get_mut().push_str(&value);
            }
        }
    }
    headers
}

/// Convierte la respuesta HTTP generada por los handlers internos en un tiny_http::Response
/// con Content-Length explícito, sin fragmentar respuestas por encima de 32 KB
fn to_tiny_response(raw_response: &[u8]) -> tiny_http::Response<Cursor<Vec<u8>>> {
    let Some(header_end) = raw_response
        .windows(HEADER_END.len())
        .position(|window| window == HEADER_END)
    else {
        return tiny_http::Response::from_data(raw_response.to_vec())
            .with_status_code(200)
            .with_chunked_threshold(usize::MAX);
    };

    let head = String::from_utf8_lossy(&raw_response[..header_end]);
    let body = raw_response[header_end + HEADER_END.len()..].to_vec();

    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|status_line| status_line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(200);

    let mut response = tiny_http::Response::from_data(body)
        .with_status_code(status)
        .with_chunked_threshold(usize::MAX);

    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name.eq_ignore_ascii_case("content-length") || name.eq_ignore_ascii_case("connection") {
            continue;
        }
        if let Ok(header) = tiny_http::Header::from_bytes(name.as_bytes(), value.trim().as_bytes())
        {
            response.add_header(header);
        }
    }

    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::http::response;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::sync::mpsc;
    use std::thread;

    #[test]
    fn test_body_limit_follows_the_upload_limit_plus_overhead() {
        let limit = usize::try_from(max_upload_bytes()).unwrap();
        assert_eq!(max_body_size(), limit + BODY_OVERHEAD);
    }

    #[test]
    fn test_listen_returns_after_shutdown_is_requested() {
        let server = Server::bind("127.0.0.1:0").unwrap();
        let shutdown = server.shutdown_handle();
        let (done_tx, done_rx) = mpsc::channel();
        thread::spawn(move || {
            server.listen(|_| response(204, "text/plain", "").into_bytes());
            done_tx.send(()).unwrap();
        });

        thread::sleep(Duration::from_millis(100));
        assert!(
            done_rx.try_recv().is_err(),
            "listen no debe salir sin pedido de cierre"
        );
        shutdown.trigger();
        assert!(done_rx.recv_timeout(Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn test_request_in_flight_gets_its_response_during_shutdown() {
        let server = Server::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let shutdown = server.shutdown_handle();
        thread::spawn(move || {
            server.listen(move |_| {
                shutdown.trigger();
                response(200, "text/plain", "ok").into_bytes()
            });
        });

        let mut client = TcpStream::connect(address).unwrap();
        client
            .write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "respuesta: {resp:?}");
        assert!(resp.ends_with("ok"));
    }

    #[test]
    fn test_keep_alive_multiple_requests_then_close() {
        let server = Server::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let shutdown = server.shutdown_handle();

        thread::spawn(move || {
            server.listen(|request| response(200, "text/plain", &request.path).into_bytes());
        });

        let mut stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        for (path, expected) in [("/1", "/1"), ("/2", "/2")] {
            stream
                .write_all(
                    format!("GET {path} HTTP/1.1\r\nHost: t\r\nConnection: keep-alive\r\n\r\n")
                        .as_bytes(),
                )
                .unwrap();
            let mut buf = [0u8; 256];
            let n = stream.read(&mut buf).unwrap();
            assert!(String::from_utf8_lossy(&buf[..n]).ends_with(expected));
        }

        stream
            .write_all(b"GET /3 HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut rest = String::new();
        stream.read_to_string(&mut rest).unwrap();
        assert!(rest.ends_with("/3"));
        shutdown.trigger();
    }

    #[test]
    fn test_response_larger_than_socket_buffer_is_delivered_with_content_length() {
        let server = Server::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let shutdown = server.shutdown_handle();

        thread::spawn(move || {
            server.listen(|_| {
                let body = "x".repeat(4 * 1024 * 1024);
                response(200, "text/plain", &body).into_bytes()
            });
        });

        let mut stream = TcpStream::connect(address).unwrap();
        stream
            .write_all(b"GET /big HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n")
            .unwrap();

        let mut total = 0usize;
        let mut chunk = [0u8; 64 * 1024];
        while let Ok(n) = stream.read(&mut chunk) {
            if n == 0 {
                break;
            }
            total += n;
            thread::sleep(Duration::from_millis(1));
        }
        assert!(total >= 4 * 1024 * 1024, "solo llegaron {total} bytes");
        shutdown.trigger();
    }

    #[test]
    fn test_chunked_request_body_is_accepted_from_reverse_proxy() {
        let server = Server::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let shutdown = server.shutdown_handle();

        thread::spawn(move || {
            server.listen(|request| {
                let text = String::from_utf8_lossy(&request.body);
                response(200, "text/plain", &text).into_bytes()
            });
        });

        let mut stream = TcpStream::connect(address).unwrap();
        stream
            .write_all(
                b"POST /echo HTTP/1.1\r\nHost: t\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nhola!\r\n0\r\n\r\n",
            )
            .unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "respuesta: {resp:?}");
        assert!(resp.ends_with("hola!"), "respuesta: {resp:?}");
        shutdown.trigger();
    }

    #[test]
    fn test_rejects_request_body_larger_than_limit() {
        let server = Server::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let shutdown = server.shutdown_handle();

        thread::spawn(move || {
            server.listen(|_| response(200, "text/plain", "ok").into_bytes());
        });

        let mut stream = TcpStream::connect(address).unwrap();
        stream
            .write_all(
                format!(
                    "POST /huge HTTP/1.1\r\nHost: t\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    max_body_size() + 1
                )
                .as_bytes(),
            )
            .unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).unwrap();
        assert!(
            resp.starts_with("HTTP/1.1 400 Bad Request"),
            "respuesta: {resp:?}"
        );
        assert!(resp.contains("request body too large"));
        shutdown.trigger();
    }

    fn request_once(address: SocketAddr, path: &str) -> String {
        let mut client = TcpStream::connect(address).unwrap();
        client
            .write_all(
                format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes(),
            )
            .unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        resp
    }

    #[test]
    fn test_handler_panics_return_500_and_workers_keep_serving() {
        let server = Server::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let shutdown = server.shutdown_handle();
        thread::spawn(move || {
            server.listen(|request| {
                if request.path == "/boom" {
                    panic!("fallo simulado en el handler");
                }
                response(200, "text/plain", "ok").into_bytes()
            });
        });

        for _ in 0..(WORKER_COUNT + 2) {
            let resp = request_once(address, "/boom");
            assert!(resp.starts_with("HTTP/1.1 500"), "respuesta: {resp:?}");
        }
        let resp = request_once(address, "/ok");
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "respuesta: {resp:?}");
        assert!(resp.ends_with("ok"));
        shutdown.trigger();
    }

    #[test]
    fn test_collect_headers_lowercases_and_merges_cookies() {
        let raw = vec![
            tiny_http::Header::from_bytes("Host", "lma.fi.uba.ar").unwrap(),
            tiny_http::Header::from_bytes("Cookie", "a=1").unwrap(),
            tiny_http::Header::from_bytes("cookie", "lma_session=xyz").unwrap(),
            tiny_http::Header::from_bytes("X-Forwarded-Proto", "https").unwrap(),
        ];
        let parsed = collect_headers(&raw);
        assert_eq!(
            parsed.get("host").map(String::as_str),
            Some("lma.fi.uba.ar")
        );
        assert_eq!(
            parsed.get("cookie").map(String::as_str),
            Some("a=1; lma_session=xyz")
        );
        assert_eq!(
            parsed.get("x-forwarded-proto").map(String::as_str),
            Some("https")
        );
    }

    #[test]
    fn test_to_tiny_response_preserves_status_and_custom_headers() {
        let raw = b"HTTP/1.1 201 Created\r\nSet-Cookie: lma_session=tok; HttpOnly\r\nContent-Type: application/json\r\nContent-Length: 9\r\nConnection: close\r\n\r\n{\"id\":42}";
        let tiny = to_tiny_response(raw);
        assert_eq!(tiny.status_code(), tiny_http::StatusCode(201));
        assert!(tiny.headers().iter().any(
            |h| h.field.equiv("Set-Cookie") && h.value.as_str() == "lma_session=tok; HttpOnly"
        ));
        assert!(
            !tiny
                .headers()
                .iter()
                .any(|h| h.field.equiv("Content-Length") || h.field.equiv("Connection"))
        );
        assert_eq!(tiny.data_length(), Some(9));
    }
}
