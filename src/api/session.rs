use crate::db::Database;
use crate::models::user::{Role, User};
use crate::server::http::Request;
use crate::service::auth_service;
use crate::utils::error::ApplicationError;

const SESSION_COOKIE: &str = "lma_session";

/// El header que le pide al navegador guardar el token. Desde ahí lo manda solo en cada
/// pedido a este servidor (también en los enlaces de descarga). Cada atributo:
/// - HttpOnly: el JavaScript de la página no puede leerla, así no se puede robar con un script.
/// - Secure: el navegador solo la envía por HTTPS (se activa con `COOKIE_SECURE` o con una
///   `PUBLIC_URL` https; ver `AuthConfig`).
/// - SameSite=Strict: no viaja en pedidos que salen de otro sitio (evita CSRF).
/// - Path=/: vale para todo el sitio.
/// - Max-Age: el navegador la descarta cuando vence la sesión.
pub(crate) fn session_cookie_header(token: &str, hours: i64, secure: bool) -> String {
    format!(
        "Set-Cookie: {}={}; HttpOnly{}; SameSite=Strict; Path=/; Max-Age={}",
        SESSION_COOKIE,
        token,
        secure_attribute(secure),
        hours * 3600
    )
}

pub(crate) fn clear_session_cookie_header(secure: bool) -> String {
    format!(
        "Set-Cookie: {}=; HttpOnly{}; SameSite=Strict; Path=/; Max-Age=0",
        SESSION_COOKIE,
        secure_attribute(secure)
    )
}

fn secure_attribute(secure: bool) -> &'static str {
    if secure { "; Secure" } else { "" }
}

pub(crate) fn session_token(request: &Request) -> Option<&str> {
    request.cookie(SESSION_COOKIE)
}

pub(crate) fn authenticate(
    request: &Request,
    database: &Database,
) -> Result<User, ApplicationError> {
    auth_service::authenticate(database, session_token(request))
}

pub(crate) fn authorize(
    request: &Request,
    database: &Database,
    allowed: &[Role],
) -> Result<User, ApplicationError> {
    auth_service::authorize(database, session_token(request), allowed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request_with_token(token: &str) -> Request {
        let raw = format!("GET / HTTP/1.1\r\nCookie: lma_session={}\r\n\r\n", token);
        Request::parse(raw.as_bytes()).unwrap()
    }

    #[test]
    fn test_session_cookie_headers() {
        assert_eq!(
            session_cookie_header("abc", 8, false),
            "Set-Cookie: lma_session=abc; HttpOnly; SameSite=Strict; Path=/; Max-Age=28800"
        );
        assert!(clear_session_cookie_header(false).starts_with("Set-Cookie: lma_session=;"));
        assert!(clear_session_cookie_header(false).ends_with("Max-Age=0"));
    }

    #[test]
    fn test_session_cookie_is_secure_when_configured() {
        assert_eq!(
            session_cookie_header("abc", 8, true),
            "Set-Cookie: lma_session=abc; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=28800"
        );
        let clear = clear_session_cookie_header(true);
        assert!(clear.contains("; Secure;"));
        assert!(clear.ends_with("Max-Age=0"));
    }

    #[test]
    fn test_session_token_comes_from_cookie() {
        assert_eq!(session_token(&request_with_token("abc")), Some("abc"));
        let with_header =
            Request::parse(b"GET / HTTP/1.1\r\nAuthorization: Bearer abc\r\n\r\n").unwrap();
        assert_eq!(session_token(&with_header), None);
    }
}
