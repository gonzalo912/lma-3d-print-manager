use std::fmt;

#[derive(Debug)]
pub(crate) enum ApplicationError {
    NotFound(String),
    InternalServerError(String),
    BadRequest(String),
    Conflict(String),
    Unauthorized(String),
    Forbidden(String),
    /// Demasiados intentos fallidos; el número es cuántos segundos faltan para volver a intentar.
    TooManyRequests(u64),
}

impl fmt::Display for ApplicationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApplicationError::NotFound(resource_name) => {
                write!(formatter, "Resource not found: {}", resource_name)
            }
            ApplicationError::InternalServerError(details) => {
                write!(formatter, "Internal server error: {}", details)
            }
            ApplicationError::BadRequest(reason) => {
                write!(formatter, "Bad request: {}", reason)
            }
            ApplicationError::Conflict(reason) => {
                write!(formatter, "Conflict: {}", reason)
            }
            ApplicationError::Unauthorized(reason) => {
                write!(formatter, "Unauthorized: {}", reason)
            }
            ApplicationError::Forbidden(reason) => {
                write!(formatter, "Forbidden: {}", reason)
            }
            ApplicationError::TooManyRequests(retry_after_seconds) => {
                write!(
                    formatter,
                    "Too many requests: retry after {}s",
                    retry_after_seconds
                )
            }
        }
    }
}

impl std::error::Error for ApplicationError {}

impl From<std::io::Error> for ApplicationError {
    fn from(native_error: std::io::Error) -> Self {
        ApplicationError::InternalServerError(native_error.to_string())
    }
}

impl From<sqlx::Error> for ApplicationError {
    fn from(database_error: sqlx::Error) -> Self {
        ApplicationError::InternalServerError(format!("Database error: {}", database_error))
    }
}

impl From<sqlx::migrate::MigrateError> for ApplicationError {
    fn from(migration_error: sqlx::migrate::MigrateError) -> Self {
        ApplicationError::InternalServerError(format!("Migration error: {}", migration_error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_not_found_display() {
        let error = ApplicationError::NotFound("Printer 3D".to_string());
        assert_eq!(format!("{}", error), "Resource not found: Printer 3D");
    }

    #[test]
    fn test_internal_error_display() {
        let error: ApplicationError =
            ApplicationError::InternalServerError("Database timeout".to_string());
        assert_eq!(
            format!("{}", error),
            "Internal server error: Database timeout"
        );
    }

    #[test]
    fn test_forbidden_display() {
        let error = ApplicationError::Forbidden("solo el superadmin".to_string());
        assert_eq!(format!("{}", error), "Forbidden: solo el superadmin");
    }

    #[test]
    fn test_io_error_conversion() {
        let io_error =
            std::io::Error::new(std::io::ErrorKind::NotFound, String::from("File missing"));

        let app_error = ApplicationError::from(io_error);

        assert_eq!(app_error.to_string(), "Internal server error: File missing");
    }
}
