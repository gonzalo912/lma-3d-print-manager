use std::collections::HashMap;

use crate::utils::error::ApplicationError;
use crate::utils::json::json_escape;

/// Información del cliente extraída de cabeceras de proxy reverso (Traefik) o del socket remoto.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct ClientInfo {
    /// Dirección IP del cliente. Se extrae de `X-Forwarded-For` (primera IP de la lista) o,
    /// como fallback, de `remote_addr()` del socket.
    pub(crate) ip: Option<String>,
    /// Indica si la conexión original llegó por HTTPS según `X-Forwarded-Proto`.
    pub(crate) is_secure: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Request {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) query: String,
    pub(crate) headers: HashMap<String, String>,
    pub(crate) body: Vec<u8>,
    /// Información del cliente y protocolo original, extraída de cabeceras de proxy reverso.
    pub(crate) client_info: ClientInfo,
}

impl Request {
    pub(crate) fn from_parts(
        method: &str,
        target: &str,
        headers: HashMap<String, String>,
        body: Vec<u8>,
        client_info: ClientInfo,
    ) -> Result<Self, ApplicationError> {
        if method.is_empty() || !target.starts_with('/') {
            return Err(ApplicationError::BadRequest(
                "malformed request line".to_string(),
            ));
        }

        let (path, query) = target.split_once('?').unwrap_or((target, ""));

        Ok(Self {
            method: method.to_string(),
            path: path.to_string(),
            query: query.to_string(),
            headers,
            body,
            client_info,
        })
    }

    #[cfg(test)]
    pub(crate) fn parse(raw_request: &[u8]) -> Result<Self, ApplicationError> {
        let header_end = raw_request
            .windows(4)
            .position(|window| window == b"\r\n\r\n");
        let (head, body): (&[u8], &[u8]) = match header_end {
            Some(position) => (&raw_request[..position], &raw_request[position + 4..]),
            None => (raw_request, &[]),
        };

        let head = String::from_utf8_lossy(head);
        let mut lines = head.lines();
        let request_line = lines.next().unwrap_or("");
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let target = parts.next().unwrap_or("");

        let headers = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_string()))
            .collect();

        Self::from_parts(
            method,
            target,
            headers,
            body.to_vec(),
            ClientInfo::default(),
        )
    }

    pub(crate) fn cookie(&self, name: &str) -> Option<&str> {
        self.headers
            .get("cookie")?
            .split(';')
            .filter_map(|pair| pair.trim().split_once('='))
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.trim())
            .filter(|value| !value.is_empty())
    }
}

pub(crate) fn with_header(response: String, header: &str) -> String {
    match response.split_once("\r\n") {
        Some((status_line, rest)) => format!("{}\r\n{}\r\n{}", status_line, header, rest),
        None => response,
    }
}

pub(crate) fn response(status: u16, content_type: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status,
        reason_phrase(status),
        content_type,
        body.len(),
        body
    )
}

pub(crate) fn json_response(status: u16, json_body: &str) -> String {
    response(status, "application/json; charset=utf-8", json_body)
}

pub(crate) fn json_error(status: u16, message: &str) -> String {
    json_response(
        status,
        &format!("{{\"error\":\"{}\"}}", json_escape(message)),
    )
}

pub(crate) fn binary_response(body: &[u8]) -> Vec<u8> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let mut response = head.into_bytes();
    response.extend_from_slice(body);
    response
}

/// Todas las respuestas del servidor incluyen `Connection: close`. Esto es intencional:
/// `tiny_http` gestiona el keep-alive a nivel de socket, pero el cierre explícito simplifica
/// el manejo de conexiones detrás de un proxy reverso (Traefik) que ya reutiliza conexiones
/// hacia el backend. No hay riesgo de tuberías HTTP (HTTP pipelining) porque cada respuesta
/// se envía completa antes de leer la siguiente petición.
///
/// Cabeceras de proxy reverso (Traefik):
/// - `X-Forwarded-For`: IP del cliente original. Se toma la primera IP de la lista separada
///   por comas. Se expone como `Request.client_info.ip`.
/// - `X-Forwarded-Proto`: `https` o `http`, según el protocolo original del cliente. Se expone
///   como `Request.client_info.is_secure`.
///
/// Estas cabeceras se leen en `server::handle_tiny_request` y se validan solo cuando provienen
/// de un proxy de confianza (Traefik), nunca se reenvían al cliente.
///
pub(crate) fn apply_cors(
    raw_response: Vec<u8>,
    request: &Request,
    allowed_origin: Option<&str>,
) -> Vec<u8> {
    let Some(allowed) = allowed_origin else {
        return raw_response;
    };
    let Some(origin) = request.headers.get("origin") else {
        return raw_response;
    };
    if origin.trim_end_matches('/') != allowed.trim_end_matches('/') {
        return raw_response;
    }
    let Some(first_crlf) = raw_response.windows(2).position(|w| w == b"\r\n") else {
        return raw_response;
    };
    let extra = format!(
        "\r\nAccess-Control-Allow-Origin: {}\r\nAccess-Control-Allow-Credentials: true\r\nVary: Origin",
        allowed.trim_end_matches('/')
    );
    let mut out = Vec::with_capacity(raw_response.len() + extra.len());
    out.extend_from_slice(&raw_response[..first_crlf]);
    out.extend_from_slice(extra.as_bytes());
    out.extend_from_slice(&raw_response[first_crlf..]);
    out
}

pub(crate) fn cors_preflight_response(request: &Request, allowed_origin: Option<&str>) -> Vec<u8> {
    let base = b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Methods: GET, POST, PATCH, DELETE, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec();
    apply_cors(base, request, allowed_origin)
}

pub(crate) fn static_response(content_type: &str, cache_control: &str, body: &[u8]) -> Vec<u8> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: {}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        content_type,
        body.len(),
        cache_control
    );
    let mut response = head.into_bytes();
    response.extend_from_slice(body);
    response
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        _ => "Unknown",
    }
}

pub(crate) fn parse_form(body: &str) -> HashMap<String, String> {
    body.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (url_decode(key), url_decode(value))
        })
        .collect()
}

pub(crate) fn url_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        decoded.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        decoded.push(b'%');
                        index += 1;
                    }
                }
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }

    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_request() {
        let raw = b"POST /api/v1/print-requests?x=1 HTTP/1.1\r\nHost: localhost\r\n\r\nname=Ana";
        let request = Request::parse(raw).unwrap();
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/api/v1/print-requests");
        assert_eq!(request.query, "x=1");
        assert_eq!(request.body, b"name=Ana");
    }

    #[test]
    fn test_parse_headers_case_insensitive() {
        let raw = b"GET / HTTP/1.1\r\nHost: localhost:8080\r\nAUTHORIZATION: Bearer abc\r\n\r\n";
        let request = Request::parse(raw).unwrap();
        assert_eq!(request.headers["host"], "localhost:8080");
        assert_eq!(request.headers["authorization"], "Bearer abc");
    }

    #[test]
    fn test_cookie() {
        let request =
            Request::parse(b"GET / HTTP/1.1\r\nCookie: tema=oscuro; lma_session=abc123\r\n\r\n")
                .unwrap();
        assert_eq!(request.cookie("lma_session"), Some("abc123"));
        assert_eq!(request.cookie("tema"), Some("oscuro"));
        assert_eq!(request.cookie("otra"), None);

        let without_header = Request::parse(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!(without_header.cookie("lma_session"), None);

        let empty = Request::parse(b"GET / HTTP/1.1\r\nCookie: lma_session=\r\n\r\n").unwrap();
        assert_eq!(empty.cookie("lma_session"), None);

        let similar =
            Request::parse(b"GET / HTTP/1.1\r\nCookie: x_lma_session=abc\r\n\r\n").unwrap();
        assert_eq!(similar.cookie("lma_session"), None);
    }

    #[test]
    fn test_with_header() {
        let response = with_header(json_response(200, "{}"), "Set-Cookie: a=1");
        assert!(response.starts_with("HTTP/1.1 200 OK\r\nSet-Cookie: a=1\r\nContent-Type: "));
        assert!(response.ends_with("\r\n\r\n{}"));
    }

    #[test]
    fn test_reason_phrase_auth_errors() {
        assert!(response(401, "text/plain", "").starts_with("HTTP/1.1 401 Unauthorized\r\n"));
        assert!(response(403, "text/plain", "").starts_with("HTTP/1.1 403 Forbidden\r\n"));
    }

    #[test]
    fn test_parse_malformed_request() {
        assert!(Request::parse(b"basura").is_err());
    }

    #[test]
    fn test_parse_form() {
        let form = parse_form("name=Ana+P%C3%A9rez&email=ana%40fi.uba.ar&empty=");
        assert_eq!(form["name"], "Ana Pérez");
        assert_eq!(form["email"], "ana@fi.uba.ar");
        assert_eq!(form["empty"], "");
    }

    #[test]
    fn test_url_decode_invalid_percent() {
        assert_eq!(url_decode("100%"), "100%");
        assert_eq!(url_decode("%zz"), "%zz");
    }

    #[test]
    fn test_response_has_content_length_and_no_wildcard_cors() {
        let response = response(200, "text/plain", "hola");
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(response.contains("Content-Length: 4\r\n"));
        assert!(!response.contains("Access-Control-Allow-Origin"));
        assert!(response.ends_with("\r\n\r\nhola"));
    }

    #[test]
    fn test_apply_cors_only_allows_configured_origin() {
        let allowed = Some("https://lma.fi.uba.ar");
        let matching =
            Request::parse(b"GET /api/v1/health HTTP/1.1\r\nOrigin: https://lma.fi.uba.ar\r\n\r\n")
                .unwrap();
        let other =
            Request::parse(b"GET /api/v1/health HTTP/1.1\r\nOrigin: https://evil.example\r\n\r\n")
                .unwrap();

        let resp_ok = apply_cors(json_response(200, "{}").into_bytes(), &matching, allowed);
        let text_ok = String::from_utf8(resp_ok).unwrap();
        assert!(text_ok.contains("Access-Control-Allow-Origin: https://lma.fi.uba.ar\r\n"));
        assert!(text_ok.contains("Vary: Origin\r\n"));

        let resp_denied = apply_cors(json_response(200, "{}").into_bytes(), &other, allowed);
        let text_denied = String::from_utf8(resp_denied).unwrap();
        assert!(!text_denied.contains("Access-Control-Allow-Origin"));

        let resp_none = apply_cors(json_response(200, "{}").into_bytes(), &matching, None);
        assert!(
            !String::from_utf8(resp_none)
                .unwrap()
                .contains("Access-Control-Allow-Origin")
        );
    }
}
