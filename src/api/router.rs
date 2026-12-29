use std::path::Path;
use std::sync::mpsc::Sender;

use super::agenda::{handle_agenda_request, is_agenda_path};
use super::notifications;
use super::print_requests::{self, PRINT_REQUEST_PREFIX};
use super::session::authorize;
use super::stats::{self, STATS_PATH};
use super::transfers::{self, TRANSFERS_PREFIX};
use super::users::{self, OPERATORS_PREFIX};
use crate::config::AuthConfig;
use crate::db::Database;
use crate::models::print_file::FileKey;
use crate::models::user::Role;
use crate::protocol::TransferRegistry;
use crate::server::handle_health_check_request;
use crate::server::http::{Request, apply_cors, cors_preflight_response, json_error, with_header};
use crate::server::static_files::serve_static;
use crate::service::auth_service::{STAFF, SUPERADMIN};
use crate::service::email_service::EmailNotifier;
use crate::service::health_service;
use crate::utils::error::ApplicationError;
use crate::utils::logger::log_error;

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_request(
    raw_request: &[u8],
    database: &Database,
    slicer_queue: &Sender<FileKey>,
    email_notifier: &EmailNotifier,
    auth_config: &AuthConfig,
    static_dir: &Path,
    transfers: &TransferRegistry,
    cors_allowed_origin: Option<&str>,
) -> Vec<u8> {
    let request = match Request::parse(raw_request) {
        Ok(request) => request,
        Err(err) => return error_response(&err).into_bytes(),
    };
    handle_http_request(
        &request,
        database,
        slicer_queue,
        email_notifier,
        auth_config,
        static_dir,
        transfers,
        cors_allowed_origin,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_http_request(
    request: &Request,
    database: &Database,
    slicer_queue: &Sender<FileKey>,
    email_notifier: &EmailNotifier,
    auth_config: &AuthConfig,
    static_dir: &Path,
    transfers: &TransferRegistry,
    cors_allowed_origin: Option<&str>,
) -> Vec<u8> {
    if request.method == "OPTIONS" && request.path.starts_with("/api/") {
        return cors_preflight_response(request, cors_allowed_origin);
    }

    let result = match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/v1/health") => {
            let line = format!("{} {} HTTP/1.1", request.method, request.path);
            return handle_health_check_request(&line, || {
                health_service::database_is_healthy(database)
            })
            .into_bytes();
        }
        ("POST", "/api/v1/print-requests") => {
            print_requests::create_print_requests(request, database).map(String::into_bytes)
        }
        ("POST", "/api/v1/print-requests/status") => {
            print_requests::get_request_progress(request, database).map(String::into_bytes)
        }
        ("GET", "/api/v1/print-requests") => authorize(request, database, STAFF)
            .and_then(|_| print_requests::list_print_requests(database))
            .map(String::into_bytes),
        ("POST", path) if path.starts_with(PRINT_REQUEST_PREFIX) && path.ends_with("/gcode") => {
            authorize(request, database, STAFF)
                .and_then(|_| print_requests::upload_gcode(request, database))
                .map(String::into_bytes)
        }
        ("POST", path) if path.starts_with(PRINT_REQUEST_PREFIX) && path.ends_with("/approve") => {
            authorize(request, database, STAFF)
                .and_then(|user| {
                    print_requests::approve_print_request(
                        request,
                        database,
                        user.id,
                        email_notifier,
                    )
                })
                .map(String::into_bytes)
        }
        ("POST", path) if path.starts_with(PRINT_REQUEST_PREFIX) && path.ends_with("/reject") => {
            authorize(request, database, STAFF)
                .and_then(|user| {
                    print_requests::reject_print_request(request, database, user.id, email_notifier)
                })
                .map(String::into_bytes)
        }
        ("POST", path) if path.starts_with(PRINT_REQUEST_PREFIX) && path.ends_with("/cancel") => {
            authorize(request, database, STAFF)
                .and_then(|_| {
                    print_requests::cancel_print_request(request, database, email_notifier)
                })
                .map(String::into_bytes)
        }
        ("POST", path)
            if path.starts_with(PRINT_REQUEST_PREFIX) && path.ends_with("/submitted") =>
        {
            print_requests::confirm_print_request_received(request, database, email_notifier)
                .map(String::into_bytes)
        }
        ("PATCH", path)
            if path.starts_with(PRINT_REQUEST_PREFIX) && path.ends_with("/parameters") =>
        {
            authorize(request, database, STAFF)
                .and_then(|_| {
                    print_requests::update_print_parameters(request, database, slicer_queue)
                })
                .map(String::into_bytes)
        }
        ("GET", STATS_PATH) => authorize(request, database, STAFF)
            .and_then(|_| stats::get_stats(request, database))
            .map(String::into_bytes),
        ("POST", "/api/v1/auth/login") => {
            users::handle_login(request, database, auth_config).map(String::into_bytes)
        }
        ("POST", "/api/v1/auth/logout") => {
            users::handle_logout(request, database, auth_config).map(String::into_bytes)
        }
        ("GET", "/api/v1/auth/me") => {
            users::current_user(request, database).map(String::into_bytes)
        }
        ("PATCH", "/api/v1/auth/password") => {
            users::update_own_password(request, database).map(String::into_bytes)
        }
        ("GET", "/api/v1/operators") => {
            users::list_operators(request, database).map(String::into_bytes)
        }
        ("POST", "/api/v1/operators") => {
            users::create_operator(request, database).map(String::into_bytes)
        }
        ("PATCH", path) if path.starts_with(OPERATORS_PREFIX) && path.ends_with("/active") => {
            users::set_operator_active(request, database).map(String::into_bytes)
        }
        ("PATCH", path) if path.starts_with(OPERATORS_PREFIX) => {
            users::update_operator(request, database).map(String::into_bytes)
        }
        ("GET", "/api/v1/email-settings") => {
            users::get_email_settings(request, database, email_notifier).map(String::into_bytes)
        }
        ("PATCH", "/api/v1/email-settings") => {
            users::update_email_settings(request, database, email_notifier).map(String::into_bytes)
        }
        ("GET", "/api/v1/notifications") => {
            notifications::list_notifications(request, database, email_notifier)
                .map(String::into_bytes)
        }

        // Las atiende agenda.rs; acá solo se controla quién puede usarlas.
        ("POST", path) if path.starts_with(TRANSFERS_PREFIX) && path.ends_with("/upload") => {
            transfers::start_upload(request, database, transfers)
        }
        ("POST", path) if path.starts_with(TRANSFERS_PREFIX) && path.ends_with("/upload/chunk") => {
            transfers::upload_chunk(request, database, slicer_queue, transfers)
        }
        ("POST", path) if path.starts_with(TRANSFERS_PREFIX) && path.ends_with("/download") => {
            authorize(request, database, STAFF)
                .and_then(|_| transfers::start_download(request, database, transfers))
        }
        ("GET", path) if path.starts_with(TRANSFERS_PREFIX) && path.ends_with("/next") => {
            authorize(request, database, STAFF)
                .and_then(|_| transfers::download_next(request, database, transfers))
        }
        (method, path) if is_agenda_path(path) => {
            authorize(request, database, agenda_roles(method, path))
                .and_then(|_| handle_agenda_request(request, database, email_notifier))
                .map(String::into_bytes)
        }
        ("GET", path) if !path.starts_with("/api/") => {
            return serve_static(static_dir, path);
        }
        _ => Err(ApplicationError::NotFound(request.path.clone())),
    };

    let response = result.unwrap_or_else(|err| error_response(&err).into_bytes());
    apply_cors(response, request, cors_allowed_origin)
}

fn error_response(error: &ApplicationError) -> String {
    match error {
        ApplicationError::BadRequest(reason) => json_error(400, reason),
        ApplicationError::NotFound(resource) => json_error(404, &format!("no existe {}", resource)),
        ApplicationError::Conflict(reason) => json_error(409, reason),
        ApplicationError::Unauthorized(reason) => json_error(401, reason),
        ApplicationError::Forbidden(reason) => json_error(403, reason),
        ApplicationError::TooManyRequests(retry_after_seconds) => with_header(
            json_error(
                429,
                &format!(
                    "demasiados intentos fallidos, intentá de nuevo en {} segundos",
                    retry_after_seconds
                ),
            ),
            &format!("Retry-After: {}", retry_after_seconds),
        ),
        ApplicationError::InternalServerError(details) => {
            log_error(details);
            json_error(500, "error interno del servidor")
        }
    }
}

fn agenda_roles(method: &str, path: &str) -> &'static [Role] {
    let is_printer = path == "/api/v1/printers" || path.starts_with("/api/v1/printers/");
    let changes_printer_list = matches!(method, "POST" | "DELETE") && !path.ends_with("/status");
    if is_printer && changes_printer_list {
        SUPERADMIN
    } else {
        STAFF
    }
}

#[cfg(test)]
pub(super) mod test_support {
    use super::handle_request;
    use crate::config::AuthConfig;
    use crate::db::Database;
    use crate::db::test_support::create_test_user;
    use crate::models::user::Role;
    use crate::protocol::TransferRegistry;
    use crate::service::email_service::EmailNotifier;
    use std::path::Path;
    use std::sync::mpsc::channel;

    pub(crate) fn auth_config() -> AuthConfig {
        AuthConfig {
            admin_username: "LMAFIUBA".to_string(),
            admin_email: "lab.ma@fi.uba.ar".to_string(),
            admin_password: Some("ClaveAdminSegura12!".to_string()),
            session_hours: 8,
            cookie_secure: false,
        }
    }

    pub(crate) fn send(
        database: &Database,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: &str,
    ) -> Vec<u8> {
        send_bytes(database, method, path, token, None, body.as_bytes())
    }

    pub(crate) fn send_bytes(
        database: &Database,
        method: &str,
        path: &str,
        token: Option<&str>,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Vec<u8> {
        let (slicer_queue, _receiver) = channel();
        let transfers = TransferRegistry::new();
        send_bytes_with_state(
            database,
            method,
            path,
            token,
            content_type,
            body,
            &slicer_queue,
            &transfers,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn send_bytes_with_state(
        database: &Database,
        method: &str,
        path: &str,
        token: Option<&str>,
        content_type: Option<&str>,
        body: &[u8],
        slicer_queue: &std::sync::mpsc::Sender<crate::models::print_file::FileKey>,
        transfers: &TransferRegistry,
    ) -> Vec<u8> {
        let cookie = token
            .map(|token| format!("Cookie: lma_session={}\r\n", token))
            .unwrap_or_default();
        let content_type = content_type
            .map(|content_type| format!("Content-Type: {}\r\n", content_type))
            .unwrap_or_default();
        let mut raw = format!(
            "{} {} HTTP/1.1\r\nHost: test\r\n{}{}Content-Length: {}\r\n\r\n",
            method,
            path,
            cookie,
            content_type,
            body.len(),
        )
        .into_bytes();
        raw.extend_from_slice(body);
        handle_request(
            &raw,
            database,
            slicer_queue,
            &EmailNotifier::noop(),
            &auth_config(),
            Path::new("/no/existe"),
            transfers,
            None,
        )
    }

    pub(crate) fn session_for(database: &Database, role: Role, username: &str) -> String {
        let user = create_test_user(database, role, username);
        let token = format!("token-{}", username);
        database.create_session(&token, user.id, 8).unwrap();
        token
    }

    pub(crate) fn status(response: &[u8]) -> u16 {
        String::from_utf8_lossy(&response[9..12]).parse().unwrap()
    }

    pub(crate) fn body_text(response: &[u8]) -> String {
        let text = String::from_utf8_lossy(response);
        text.split_once("\r\n\r\n")
            .map(|(_, body)| body.to_string())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{body_text, send, session_for, status};
    use super::*;
    use crate::db::test_support::test_database;

    fn get(database: &Database, path: &str, token: &str) -> Vec<u8> {
        send(database, "GET", path, Some(token), "")
    }

    #[test]
    fn test_staff_routes_require_session() {
        let database = test_database();
        let path = "/api/v1/print-requests";

        assert_eq!(status(&send(&database, "GET", path, None, "")), 401);
        assert_eq!(
            status(&send(&database, "GET", path, Some("inventado"), "")),
            401
        );

        let token = session_for(&database, Role::Operador, "jperez");
        assert_eq!(status(&get(&database, path, &token)), 200);
        assert_eq!(status(&get(&database, "/api/v1/agenda", &token)), 200);
        for action in ["reject", "cancel"] {
            assert_eq!(
                status(&send(
                    &database,
                    "POST",
                    &format!("/api/v1/print-requests/1/{action}"),
                    None,
                    "reason=x"
                )),
                401
            );
        }
    }

    #[test]
    fn test_non_api_paths_go_to_the_web_page() {
        let database = test_database();
        let page = send(&database, "GET", "/", None, "");
        assert_eq!(status(&page), 404);
        assert!(body_text(&page).contains("trunk build"));

        let api = send(&database, "GET", "/api/v1/nada", None, "");
        assert_eq!(status(&api), 404);
        assert!(body_text(&api).contains("no existe /api/v1/nada"));
    }

    #[test]
    fn test_only_superadmin_creates_printers() {
        let database = test_database();
        let operator = session_for(&database, Role::Operador, "jperez");
        let superadmin = session_for(&database, Role::Superadmin, "lmafiuba");

        let body = "name=Prusa";
        assert_eq!(
            status(&send(
                &database,
                "POST",
                "/api/v1/printers",
                Some(&operator),
                body
            )),
            403
        );
        assert_eq!(
            status(&send(
                &database,
                "POST",
                "/api/v1/printers",
                Some(&superadmin),
                body
            )),
            201
        );
    }

    #[test]
    fn test_agenda_roles() {
        assert_eq!(agenda_roles("POST", "/api/v1/printers"), SUPERADMIN);
        assert_eq!(agenda_roles("DELETE", "/api/v1/printers/3"), SUPERADMIN);
        assert_eq!(agenda_roles("GET", "/api/v1/printers"), STAFF);
        assert_eq!(agenda_roles("PATCH", "/api/v1/printers/3/status"), STAFF);
        assert_eq!(agenda_roles("GET", "/api/v1/agenda"), STAFF);
        assert_eq!(agenda_roles("POST", "/api/v1/agenda/3/confirm"), STAFF);
        assert_eq!(agenda_roles("PATCH", "/api/v1/agenda/3"), STAFF);
    }

    #[test]
    fn test_agenda_requires_session() {
        let database = test_database();
        let operator = session_for(&database, Role::Operador, "jperez");

        assert_eq!(
            status(&send(&database, "GET", "/api/v1/printers", None, "")),
            401
        );
        assert_eq!(status(&get(&database, "/api/v1/printers", &operator)), 200);
        assert_eq!(status(&get(&database, "/api/v1/agenda", &operator)), 200);
        assert_eq!(
            status(&send(
                &database,
                "DELETE",
                "/api/v1/printers/1",
                Some(&operator),
                ""
            )),
            403
        );
    }
}
