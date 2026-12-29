//! Worker de envío de correos por SMTP (cliente síncrono de lettre en un hilo std).
//! Las notificaciones se guardan primero en la tabla notifications y
//! este worker las despacha fuera de las transacciones y sin bloquear el servidor HTTP.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use lettre::message::{Mailbox, header::ContentType};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Message, SmtpTransport, Transport};

use crate::config::{DEFAULT_PUBLIC_URL, EmailConfig, LAB_EMAIL_FROM, SmtpTlsMode};
use crate::db::Database;
use crate::models::agenda::{EmailSenderMode, NotificationRecord, PendingNotification};
use crate::utils::error::ApplicationError;
use crate::utils::workers::{WorkerSet, catch_panic};
use crate::utils::{log_error, log_info};

const RETRY_INTERVAL: Duration = Duration::from_secs(60);
const SMTP_TIMEOUT: Duration = Duration::from_secs(15);
const MOCK_ACCEPT_POLL: Duration = Duration::from_millis(50);

#[derive(Clone)]
pub(crate) struct EmailNotifier {
    sender: Option<Sender<()>>,
    global_from: String,
    public_url: String,
}

impl Default for EmailNotifier {
    fn default() -> Self {
        Self::noop()
    }
}

impl EmailNotifier {
    pub(crate) fn noop() -> Self {
        Self {
            sender: None,
            global_from: LAB_EMAIL_FROM.to_string(),
            public_url: DEFAULT_PUBLIC_URL.to_string(),
        }
    }

    fn without_worker(config: EmailConfig) -> Self {
        Self {
            sender: None,
            global_from: config.from_address,
            public_url: config.public_url,
        }
    }

    pub(crate) fn global_from(&self) -> &str {
        &self.global_from
    }

    pub(crate) fn public_url(&self) -> &str {
        &self.public_url
    }

    pub(crate) fn wake(&self) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(());
        }
    }
}

/// Inicia el hilo encargado de enviar los correos pendientes. Si `SMTP_HOST` no está
/// configurado, devuelve un notificador inactivo y los correos solo quedan en la base.
/// Si `SMTP_HOST=mock`, levanta un servidor SMTP de juguete en `127.0.0.1` que registra
/// cada correo recibido en la consola.
pub(crate) fn start_worker(
    mut config: EmailConfig,
    database: Arc<Database>,
    workers: &mut WorkerSet,
) -> EmailNotifier {
    if config.smtp_host.is_none() {
        log_info(&format!(
            "Email worker disabled (SMTP_HOST not set; sender configured as {})",
            config.from_address
        ));
        return EmailNotifier::without_worker(config);
    }

    if config.is_mock() {
        match start_mock_smtp_server(workers) {
            Ok(mock_port) => {
                log_info(&format!(
                    "Mock SMTP server listening on 127.0.0.1:{} (from {})",
                    mock_port, config.from_address
                ));
                config.smtp_host = Some("127.0.0.1".to_string());
                config.smtp_port = mock_port;
                config.smtp_user = None;
                config.smtp_password = None;
                config.smtp_tls = SmtpTlsMode::None;
            }
            Err(err) => {
                log_error(&format!("Could not start mock SMTP server: {}", err));
                return EmailNotifier::without_worker(config);
            }
        }
    }

    let (transport, from_mailbox) = match build_smtp_client(&config) {
        Ok(client) => client,
        Err(err) => {
            log_error(&format!("Could not configure SMTP client: {}", err));
            return EmailNotifier::without_worker(config);
        }
    };

    log_info(&format!(
        "Email worker started (from {}, port {})",
        from_mailbox, config.smtp_port
    ));

    let (sender, receiver) = mpsc::channel::<()>();

    let spawned = workers.spawn("email-outbox", move || {
        process_pending(&database, |notification| {
            send_with_transport(&transport, &from_mailbox, notification)
        });

        loop {
            match receiver.recv_timeout(RETRY_INTERVAL) {
                Ok(()) => {
                    while receiver.try_recv().is_ok() {}
                    process_pending(&database, |notification| {
                        send_with_transport(&transport, &from_mailbox, notification)
                    });
                }
                Err(RecvTimeoutError::Timeout) => {
                    process_pending(&database, |notification| {
                        send_with_transport(&transport, &from_mailbox, notification)
                    });
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    if let Err(err) = spawned {
        log_error(&format!("Could not start the email worker: {}", err));
        return EmailNotifier::without_worker(config);
    }

    EmailNotifier {
        sender: Some(sender),
        global_from: config.from_address,
        public_url: config.public_url,
    }
}

/// Intenta enviar todas las notificaciones pendientes (`sent_at IS NULL`) usando `send_fn`.
/// Las que se envían se marcan con `sent_at`; las que fallan quedan pendientes para reintentar.
pub(crate) fn process_pending<F>(database: &Database, mut send_fn: F)
where
    F: FnMut(&PendingNotification) -> Result<(), String>,
{
    let pending = match database.pending_notifications() {
        Ok(list) => list,
        Err(err) => {
            log_error(&format!("Could not read pending notifications: {}", err));
            return;
        }
    };

    for notification in pending {
        // Un pánico en un envío no debe impedir los siguientes: el correo queda pendiente
        // y se reintenta en la próxima pasada, como cualquier otro fallo.
        let outcome = catch_panic(|| send_fn(&notification))
            .unwrap_or_else(|message| Err(format!("pánico durante el envío: {message}")));
        match outcome {
            Ok(()) => {
                if let Err(err) = database.mark_notification_sent(notification.id) {
                    log_error(&format!(
                        "Email sent to {}, but could not mark notification {} as sent: {}",
                        notification.email, notification.id, err
                    ));
                } else {
                    log_info(&format!(
                        "Email sent to {}: {}",
                        notification.email, notification.subject
                    ));
                }
            }
            Err(err) => {
                log_error(&format!(
                    "Could not send notification {} to {}: {}",
                    notification.id, notification.email, err
                ));
            }
        }
    }
}

fn build_smtp_client(config: &EmailConfig) -> Result<(SmtpTransport, Mailbox), String> {
    let host = config
        .smtp_host
        .as_deref()
        .ok_or_else(|| "falta SMTP_HOST".to_string())?;
    let from_mailbox: Mailbox = config
        .from_address
        .parse()
        .map_err(|err| format!("SMTP_FROM inválido ('{}'): {}", config.from_address, err))?;

    let mut builder = match config.smtp_tls {
        SmtpTlsMode::StartTls => SmtpTransport::starttls_relay(host)
            .map_err(|err| format!("error preparando STARTTLS para '{}': {}", host, err))?,
        SmtpTlsMode::Tls => SmtpTransport::relay(host)
            .map_err(|err| format!("error preparando TLS para '{}': {}", host, err))?,
        SmtpTlsMode::None => SmtpTransport::builder_dangerous(host),
    };

    builder = builder.port(config.smtp_port).timeout(Some(SMTP_TIMEOUT));

    if let (Some(user), Some(password)) = (&config.smtp_user, &config.smtp_password) {
        builder = builder.credentials(Credentials::new(user.clone(), password.clone()));
    }

    Ok((builder.build(), from_mailbox))
}

fn build_message(
    default_from: &Mailbox,
    notification: &PendingNotification,
) -> Result<Message, String> {
    let to_mailbox: Mailbox = notification.email.parse().map_err(|err| {
        format!(
            "email destinatario inválido '{}': {}",
            notification.email, err
        )
    })?;

    // El remitente técnico (From) siempre es el correo institucional configurado en el
    // servidor para respetar políticas SPF/DKIM; en modo operador, las respuestas van al
    // operador mediante Reply-To.
    let mut builder = Message::builder().from(default_from.clone()).to(to_mailbox);
    if let Some(operator_email) = notification.sender_email.as_deref() {
        let reply_mailbox: Mailbox = operator_email
            .parse()
            .map_err(|err| format!("email remitente inválido '{}': {}", operator_email, err))?;
        builder = builder.reply_to(reply_mailbox);
    }

    builder
        .subject(&notification.subject)
        .header(ContentType::TEXT_PLAIN)
        .body(notification.body.clone())
        .map_err(|err| format!("no se pudo armar el correo: {}", err))
}

fn send_with_transport(
    transport: &SmtpTransport,
    from: &Mailbox,
    notification: &PendingNotification,
) -> Result<(), String> {
    let message = build_message(from, notification)?;
    transport
        .send(&message)
        .map(|_| ())
        .map_err(|err| format!("error SMTP: {}", err))
}

/// Inicia un receptor SMTP de juguete sobre TCP local (127.0.0.1:0) que acepta correos
/// enviados por lettre y los muestra en la consola.
fn start_mock_smtp_server(workers: &mut WorkerSet) -> Result<u16, String> {
    let listener =
        TcpListener::bind("127.0.0.1:0").map_err(|err| format!("bind TCP falló: {}", err))?;
    listener
        .set_nonblocking(true)
        .map_err(|err| format!("set_nonblocking falló: {}", err))?;
    let port = listener
        .local_addr()
        .map_err(|err| format!("local_addr falló: {}", err))?
        .port();

    let stop = workers.stop_flag();
    workers
        .spawn("smtp-mock", move || {
            while !stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = serve_smtp_connection(stream, |mail_from, rcpt_to, data| {
                            log_mock_email(mail_from, rcpt_to, data);
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(MOCK_ACCEPT_POLL);
                    }
                    Err(_) => break,
                }
            }
        })
        .map_err(|err| format!("no se pudo iniciar el servidor SMTP mock: {}", err))?;

    Ok(port)
}

fn serve_smtp_connection<F>(stream: TcpStream, mut on_message: F) -> String
where
    F: FnMut(&str, &[String], &str),
{
    let Ok(mut writer) = stream.try_clone() else {
        return String::new();
    };
    let mut reader = BufReader::new(stream);
    if writer.write_all(b"220 localhost ESMTP Mock\r\n").is_err() {
        return String::new();
    }

    let mut transcript = String::new();
    let mut in_data = false;
    let mut mail_from = String::new();
    let mut rcpt_to = Vec::new();
    let mut data = String::new();
    let mut line = String::new();

    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        transcript.push_str(&line);
        if in_data {
            if line == ".\r\n" || line == ".\n" {
                in_data = false;
                on_message(&mail_from, &rcpt_to, &data);
                data.clear();
                if writer.write_all(b"250 OK\r\n").is_err() {
                    break;
                }
            } else {
                let unstuffed = line.strip_prefix("..").unwrap_or(&line);
                data.push_str(unstuffed);
            }
        } else {
            let upper = line.to_ascii_uppercase();
            if upper.starts_with("EHLO") || upper.starts_with("HELO") {
                if writer.write_all(b"250 localhost\r\n").is_err() {
                    break;
                }
            } else if upper.starts_with("MAIL FROM:") {
                mail_from = extract_smtp_address(&line[10..]);
                rcpt_to.clear();
                if writer.write_all(b"250 OK\r\n").is_err() {
                    break;
                }
            } else if upper.starts_with("RCPT TO:") {
                rcpt_to.push(extract_smtp_address(&line[8..]));
                if writer.write_all(b"250 OK\r\n").is_err() {
                    break;
                }
            } else if upper.starts_with("RSET") {
                mail_from.clear();
                rcpt_to.clear();
                data.clear();
                if writer.write_all(b"250 OK\r\n").is_err() {
                    break;
                }
            } else if upper.starts_with("DATA") {
                in_data = true;
                data.clear();
                if writer
                    .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                    .is_err()
                {
                    break;
                }
            } else if upper.starts_with("QUIT") {
                let _ = writer.write_all(b"221 Bye\r\n");
                break;
            } else if writer.write_all(b"250 OK\r\n").is_err() {
                break;
            }
        }
        line.clear();
    }

    transcript
}

fn extract_smtp_address(raw: &str) -> String {
    let trimmed = raw.trim();
    if let (Some(start), Some(end)) = (trimmed.find('<'), trimmed.find('>'))
        && start < end
    {
        return trimmed[start + 1..end].to_string();
    }
    trimmed.to_string()
}

fn log_mock_email(mail_from: &str, rcpt_to: &[String], raw_data: &str) {
    let (headers, body) = split_headers_and_body(raw_data);
    let subject = find_header(&headers, "subject").unwrap_or_default();
    let reply_to = find_header(&headers, "reply-to");
    let encoding = find_header(&headers, "content-transfer-encoding")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let decoded_body = decode_body(&body, &encoding);

    let mut summary = format!(
        "[MOCK SMTP] Correo recibido\n  From: {}\n  To: {}",
        mail_from,
        rcpt_to.join(", ")
    );
    if let Some(reply) = reply_to {
        summary.push_str(&format!("\n  Reply-To: {}", reply));
    }
    if !subject.is_empty() {
        summary.push_str(&format!("\n  Subject: {}", subject));
    }
    summary.push_str(&format!(
        "\n  ---\n  {}",
        decoded_body.trim_end().replace('\n', "\n  ")
    ));
    log_info(&summary);
}

fn split_headers_and_body(raw: &str) -> (Vec<String>, String) {
    let normalized = raw.replace("\r\n", "\n");
    let (raw_headers, body) = normalized
        .split_once("\n\n")
        .unwrap_or((normalized.as_str(), ""));
    let mut headers: Vec<String> = Vec::new();
    for line in raw_headers.lines() {
        if (line.starts_with(' ') || line.starts_with('\t')) && !headers.is_empty() {
            if let Some(last) = headers.last_mut() {
                last.push(' ');
                last.push_str(line.trim());
            }
        } else {
            headers.push(line.to_string());
        }
    }
    (headers, body.to_string())
}

fn find_header(headers: &[String], name: &str) -> Option<String> {
    headers.iter().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim()
            .eq_ignore_ascii_case(name)
            .then(|| value.trim().to_string())
    })
}

fn decode_body(body: &str, transfer_encoding: &str) -> String {
    match transfer_encoding.trim() {
        "quoted-printable" => decode_quoted_printable(body),
        "base64" => decode_base64_utf8(body).unwrap_or_else(|| body.to_string()),
        _ => body.to_string(),
    }
}

fn decode_quoted_printable(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'=' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                i += 2;
                continue;
            }
            if i + 2 < bytes.len()
                && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
            {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_base64_utf8(input: &str) -> Option<String> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {
        if b.is_ascii_whitespace() || b == b'=' {
            continue;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    String::from_utf8(out).ok()
}

pub(crate) fn list_notifications(
    database: &Database,
) -> Result<Vec<NotificationRecord>, ApplicationError> {
    database.list_notifications()
}

pub(crate) fn sender_mode(database: &Database) -> Result<EmailSenderMode, ApplicationError> {
    database.email_sender_mode()
}

pub(crate) fn set_sender_mode(
    database: &Database,
    mode: EmailSenderMode,
) -> Result<(), ApplicationError> {
    database.set_email_sender_mode(mode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::{test_database, unknown_parameters};
    use crate::models::print_file::FileKey;
    use crate::models::print_request::{NewPrintFile, NewPrintRequest};
    use crate::service::agenda_operations;
    use crate::slicer::gcode_info::read_gcode;

    fn sample_notification(email: &str) -> PendingNotification {
        PendingNotification {
            id: 1,
            print_request_id: 42,
            kind: "recibida".to_string(),
            sender_email: None,
            email: email.to_string(),
            subject: "Recibimos tu solicitud LMA-2026-11-00042".to_string(),
            body: "Hola Ana: recibimos tu solicitud.".to_string(),
        }
    }

    #[test]
    fn test_build_message_with_default_sender() {
        let from: Mailbox = "examplemail@gmail.com".parse().unwrap();
        let notification = sample_notification("ana@fi.uba.ar");

        let message = build_message(&from, &notification).unwrap();
        let raw = String::from_utf8(message.formatted()).unwrap();
        assert!(raw.contains("From: examplemail@gmail.com"));
        assert!(!raw.contains("Reply-To:"));
        assert!(raw.contains("To: ana@fi.uba.ar"));
        assert!(raw.contains("Subject: Recibimos tu solicitud LMA-2026-11-00042"));
        assert!(raw.contains("Hola Ana: recibimos tu solicitud."));
    }

    #[test]
    fn test_build_message_with_operator_sender() {
        let from: Mailbox = "lab.ma@fi.uba.ar".parse().unwrap();
        let mut notification = sample_notification("ana@fi.uba.ar");
        notification.kind = "inicio".to_string();
        notification.sender_email = Some("pepe@fi.uba.ar".to_string());

        let message = build_message(&from, &notification).unwrap();
        let raw = String::from_utf8(message.formatted()).unwrap();
        assert!(raw.contains("From: lab.ma@fi.uba.ar"));
        assert!(raw.contains("Reply-To: pepe@fi.uba.ar"));
        assert!(raw.contains("To: ana@fi.uba.ar"));
    }

    #[test]
    fn test_build_message_rejects_invalid_recipient() {
        let from: Mailbox = "examplemail@gmail.com".parse().unwrap();
        let notification = sample_notification("correo-invalido");
        assert!(build_message(&from, &notification).is_err());
    }

    #[test]
    fn test_process_pending_marks_sent_and_retries_failures() {
        let database = test_database();
        let (request, _, _) = database
            .create_print_request_with_files(
                &NewPrintRequest {
                    name: "Ana".to_string(),
                    email: "ana@fi.uba.ar".to_string(),
                    description: "Engranaje".to_string(),
                    parameters: unknown_parameters(),
                },
                &[NewPrintFile {
                    file_name: "pieza.stl".to_string(),
                    bytes: b"solid a".to_vec(),
                    copies: 1,
                }],
            )
            .unwrap();

        let pending = database.pending_notifications().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].print_request_id, request.id);
        assert_eq!(pending[0].kind, "recibida");

        // Si falla el SMTP, sigue pendiente para el próximo intento.
        process_pending(&database, |_| Err("timeout SMTP".to_string()));
        assert_eq!(database.pending_notifications().unwrap().len(), 1);

        // Cuando se envía bien, se marca sent_at y deja de aparecer como pendiente.
        let mut sent_kinds = Vec::new();
        process_pending(&database, |item| {
            sent_kinds.push(item.kind.clone());
            Ok(())
        });
        assert_eq!(sent_kinds, vec!["recibida"]);
        assert!(database.pending_notifications().unwrap().is_empty());

        // Avanzamos hasta inicio y finalización para comprobar las tres instancias.
        agenda_operations::approve(&database, request.id, None).unwrap();
        agenda_operations::save_sliced_gcode(
            &database,
            FileKey {
                print_request_id: request.id,
                file_number: 1,
            },
            &read_gcode(";TIME:600\nG28\n"),
        )
        .unwrap();
        let mut scheduler_now = chrono::Utc::now();
        scheduler_now += chrono::Duration::days(1);
        agenda_operations::plan_suggestions(
            &database,
            scheduler_now,
            &crate::models::scheduler::LabHours::standard(),
        )
        .unwrap();
        let entry_id = database
            .list_agenda("2000-01-01T00:00", "2100-01-01T00:00")
            .unwrap()[0]
            .id;
        agenda_operations::confirm_entry(&database, entry_id).unwrap();
        agenda_operations::start_entry(&database, entry_id, chrono::Utc::now()).unwrap();
        agenda_operations::finish_entry(&database, entry_id, true, None, chrono::Utc::now())
            .unwrap();

        let mut remaining_kinds = Vec::new();
        process_pending(&database, |item| {
            remaining_kinds.push(item.kind.clone());
            Ok(())
        });
        assert_eq!(remaining_kinds, vec!["aprobada", "inicio", "listo"]);
        assert!(database.pending_notifications().unwrap().is_empty());
        assert_eq!(
            database.notification_kinds(request.id).unwrap(),
            vec!["recibida", "aprobada", "inicio", "listo"]
        );
    }

    #[test]
    fn test_process_pending_keeps_sending_after_a_panicking_send() {
        let database = test_database();
        for (name, email) in [("Ana", "ana@fi.uba.ar"), ("Beto", "beto@fi.uba.ar")] {
            database
                .create_print_request_with_files(
                    &NewPrintRequest {
                        name: name.to_string(),
                        email: email.to_string(),
                        description: "Engranaje".to_string(),
                        parameters: unknown_parameters(),
                    },
                    &[NewPrintFile {
                        file_name: "pieza.stl".to_string(),
                        bytes: b"solid a".to_vec(),
                        copies: 1,
                    }],
                )
                .unwrap();
        }

        let mut attempted = Vec::new();
        process_pending(&database, |item| {
            attempted.push(item.email.clone());
            if item.email == "ana@fi.uba.ar" {
                panic!("SMTP roto");
            }
            Ok(())
        });

        assert_eq!(attempted, vec!["ana@fi.uba.ar", "beto@fi.uba.ar"]);
        let remaining = database.pending_notifications().unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].email, "ana@fi.uba.ar");
    }

    #[test]
    fn test_start_worker_without_smtp_host_is_noop() {
        let database = Arc::new(test_database());
        let config = EmailConfig {
            smtp_host: None,
            smtp_port: 587,
            smtp_user: None,
            smtp_password: None,
            from_address: LAB_EMAIL_FROM.to_string(),
            smtp_tls: SmtpTlsMode::StartTls,
            public_url: DEFAULT_PUBLIC_URL.to_string(),
        };
        let mut workers = WorkerSet::new();
        let notifier = start_worker(config, database, &mut workers);
        notifier.wake();
    }

    #[test]
    fn test_worker_sends_pending_email_over_smtp() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let smtp_server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            serve_smtp_connection(stream, |_, _, _| {})
        });

        let database = Arc::new(test_database());
        let config = EmailConfig {
            smtp_host: Some("127.0.0.1".to_string()),
            smtp_port: port,
            smtp_user: None,
            smtp_password: None,
            from_address: LAB_EMAIL_FROM.to_string(),
            smtp_tls: SmtpTlsMode::None,
            public_url: DEFAULT_PUBLIC_URL.to_string(),
        };
        let mut workers = WorkerSet::new();
        let notifier = start_worker(config, Arc::clone(&database), &mut workers);

        database
            .create_print_request_with_files(
                &NewPrintRequest {
                    name: "Ana".to_string(),
                    email: "ana@fi.uba.ar".to_string(),
                    description: "Engranaje".to_string(),
                    parameters: unknown_parameters(),
                },
                &[NewPrintFile {
                    file_name: "pieza.stl".to_string(),
                    bytes: b"solid a".to_vec(),
                    copies: 1,
                }],
            )
            .unwrap();
        notifier.wake();

        let transcript = smtp_server.join().unwrap();
        assert!(
            transcript.contains("MAIL FROM:<lab.ma@fi.uba.ar>"),
            "{transcript}"
        );
        assert!(
            transcript.contains("RCPT TO:<ana@fi.uba.ar>"),
            "{transcript}"
        );
        assert!(
            transcript.contains("Recibimos tu solicitud LMA-"),
            "{transcript}"
        );

        // Damos un instante mínimo para que mark_notification_sent termine tras el QUIT.
        for _ in 0..20 {
            if database.pending_notifications().unwrap().is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(database.pending_notifications().unwrap().is_empty());
    }

    #[test]
    fn test_start_worker_with_mock_smtp_marks_sent() {
        let database = Arc::new(test_database());
        let config = EmailConfig {
            smtp_host: Some("mock".to_string()),
            smtp_port: 587,
            smtp_user: None,
            smtp_password: None,
            from_address: "lab.ma@fi.uba.ar".to_string(),
            smtp_tls: SmtpTlsMode::StartTls,
            public_url: DEFAULT_PUBLIC_URL.to_string(),
        };
        let mut workers = WorkerSet::new();
        let notifier = start_worker(config, Arc::clone(&database), &mut workers);

        database
            .create_print_request_with_files(
                &NewPrintRequest {
                    name: "Martín".to_string(),
                    email: "martin@fi.uba.ar".to_string(),
                    description: "Impresión con acentos".to_string(),
                    parameters: unknown_parameters(),
                },
                &[NewPrintFile {
                    file_name: "pieza.stl".to_string(),
                    bytes: b"solid a".to_vec(),
                    copies: 1,
                }],
            )
            .unwrap();
        notifier.wake();

        for _ in 0..50 {
            if database.pending_notifications().unwrap().is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(database.pending_notifications().unwrap().is_empty());
    }

    #[test]
    fn test_decode_body_formats() {
        assert_eq!(
            decode_body("Hola=20Mart=C3=ADn=\n!", "quoted-printable"),
            "Hola Martín!"
        );
        assert_eq!(decode_body("SG9sYSBNYXJ0w61u", "base64"), "Hola Martín");
        assert_eq!(decode_body("Texto plano", "7bit"), "Texto plano");
    }
}
