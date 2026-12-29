pub(crate) fn handle_health_check_request(
    raw_request: &str,
    database_is_healthy: impl Fn() -> bool,
) -> String {
    let first_line = raw_request.lines().next().unwrap_or("");

    if first_line.starts_with("GET /api/v1/health") {
        let healthy = database_is_healthy();
        let (status_line, database_status) = if healthy {
            ("200 OK", "OK")
        } else {
            ("503 Service Unavailable", "UNAVAILABLE")
        };
        let response_body = format!(
            "Additive Manufacturing Laboratory (LMA) System - Operational\nDatabase: {}\n",
            database_status
        );
        format!(
            "HTTP/1.1 {}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{}",
            status_line,
            response_body.len(),
            response_body
        )
    } else {
        let response_body = "Resource Not Found";
        format!(
            "HTTP/1.1 404 NOT FOUND\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{}",
            response_body.len(),
            response_body
        )
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn test_health_check_ok() {
        let req = "GET /api/v1/health HTTP/1.1\r\nHost: localhost\r\n\r\n";
        let res = handle_health_check_request(req, || true);

        assert!(res.starts_with("HTTP/1.1 200 OK"));
        assert!(res.contains("Additive Manufacturing Laboratory (LMA) System - Operational"));
        assert!(res.contains("Database: OK"));
    }

    #[test]
    fn test_health_check_database_down() {
        let req = "GET /api/v1/health HTTP/1.1\r\nHost: localhost\r\n\r\n";
        let res = handle_health_check_request(req, || false);

        assert!(res.starts_with("HTTP/1.1 503 Service Unavailable"));
        assert!(res.contains("Database: UNAVAILABLE"));
    }

    #[test]
    fn test_health_check_not_found() {
        let req = "GET /api/v1/invalid HTTP/1.1\r\nHost: localhost\r\n\r\n";
        let res = handle_health_check_request(req, || true);

        assert!(res.starts_with("HTTP/1.1 404 NOT FOUND"));
        assert!(res.contains("Resource Not Found"));
    }
}
