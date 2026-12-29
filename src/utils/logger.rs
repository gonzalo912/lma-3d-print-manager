use chrono::Utc;
use std::sync::OnceLock;

/// El orden de las variantes importa: `Ord` las compara así para filtrar por nivel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum LogLevel {
    Info,
    #[allow(dead_code)]
    Warn,
    Error,
}

impl LogLevel {
    fn as_str(&self) -> &'static str {
        match self {
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }
}

static LOGGER_INSTANCE: OnceLock<Logger> = OnceLock::new();

pub(crate) struct Logger {
    level: LogLevel,
}

impl Logger {
    pub(crate) fn init(level: LogLevel) {
        let logger = Logger { level };
        let _ = LOGGER_INSTANCE.set(logger);
    }

    pub(crate) fn log(level: LogLevel, message: &str) {
        if let Some(logger) = LOGGER_INSTANCE.get() {
            if level < logger.level {
                return;
            }

            let timestamp = Utc::now().format("%Y-%m-%d %H:%M:%S UTC");

            let formatted = format!("[{}] [{}] {}\n", timestamp, level.as_str(), message);

            if level >= LogLevel::Error {
                eprint!("{}", formatted);
            } else {
                print!("{}", formatted);
            }
        } else {
            // En caso de que no se llame init()
            println!("[{}] {}", level.as_str(), message);
        }
    }
}

pub(crate) fn log_info(message: &str) {
    Logger::log(LogLevel::Info, message);
}

pub(crate) fn log_error(message: &str) {
    Logger::log(LogLevel::Error, message);
}
