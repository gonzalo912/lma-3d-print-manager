use crate::utils::error::ApplicationError;
use std::fmt;

/// Estado de una solicitud de impresión.
///
/// Valores válidos en SQLite (columna `print_requests.status`):
/// `pendiente`, `aprobada`, `en_ejecucion`, `finalizada`, `rechazada`,
/// `cancelada`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrintRequestStatus {
    Pendiente,
    Aprobada,
    EnEjecucion,
    Finalizada,
    Rechazada,
    Cancelada,
}

impl PrintRequestStatus {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            PrintRequestStatus::Pendiente => "pendiente",
            PrintRequestStatus::Aprobada => "aprobada",
            PrintRequestStatus::EnEjecucion => "en_ejecucion",
            PrintRequestStatus::Finalizada => "finalizada",
            PrintRequestStatus::Rechazada => "rechazada",
            PrintRequestStatus::Cancelada => "cancelada",
        }
    }

    pub(crate) fn parse(s: &str) -> Result<Self, ApplicationError> {
        match s.trim() {
            "pendiente" => Ok(PrintRequestStatus::Pendiente),
            "aprobada" => Ok(PrintRequestStatus::Aprobada),
            "en_ejecucion" => Ok(PrintRequestStatus::EnEjecucion),
            "finalizada" => Ok(PrintRequestStatus::Finalizada),
            "rechazada" => Ok(PrintRequestStatus::Rechazada),
            "cancelada" => Ok(PrintRequestStatus::Cancelada),
            _ => Err(ApplicationError::InternalServerError(format!(
                "estado de solicitud desconocido: {s}"
            ))),
        }
    }
}

impl fmt::Display for PrintRequestStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Estado de una pieza de impresión.
///
/// Valores válidos en SQLite (columna `pieces.status`):
/// `pendiente`, `programada`, `en_ejecucion`, `finalizada`, `cancelada`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PieceStatus {
    Pendiente,
    Programada,
    EnEjecucion,
    Finalizada,
    Cancelada,
}

impl PieceStatus {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            PieceStatus::Pendiente => "pendiente",
            PieceStatus::Programada => "programada",
            PieceStatus::EnEjecucion => "en_ejecucion",
            PieceStatus::Finalizada => "finalizada",
            PieceStatus::Cancelada => "cancelada",
        }
    }

    pub(crate) fn parse(s: &str) -> Result<Self, ApplicationError> {
        match s.trim() {
            "pendiente" => Ok(PieceStatus::Pendiente),
            "programada" => Ok(PieceStatus::Programada),
            "en_ejecucion" => Ok(PieceStatus::EnEjecucion),
            "finalizada" => Ok(PieceStatus::Finalizada),
            "cancelada" => Ok(PieceStatus::Cancelada),
            _ => Err(ApplicationError::InternalServerError(format!(
                "estado de pieza desconocido: {s}"
            ))),
        }
    }
}

impl fmt::Display for PieceStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Estado del laminado (slicing) de un archivo.
///
/// Valores válidos en SQLite (columna `print_files.slicing_status`):
/// `pending`, `done`, `error`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlicingStatus {
    Pending,
    Done,
    Error,
}

impl SlicingStatus {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            SlicingStatus::Pending => "pending",
            SlicingStatus::Done => "done",
            SlicingStatus::Error => "error",
        }
    }

    pub(crate) fn parse(s: &str) -> Result<Self, ApplicationError> {
        match s.trim() {
            "pending" => Ok(SlicingStatus::Pending),
            "done" => Ok(SlicingStatus::Done),
            "error" => Ok(SlicingStatus::Error),
            _ => Err(ApplicationError::InternalServerError(format!(
                "estado de slicing desconocido: {s}"
            ))),
        }
    }
}

impl fmt::Display for SlicingStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Origen del G-code de un archivo.
///
/// Valores válidos en SQLite (columna `print_files.gcode_origin`):
/// `auto`, `operador`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GcodeOrigin {
    Auto,
    Operador,
}

impl GcodeOrigin {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            GcodeOrigin::Auto => "auto",
            GcodeOrigin::Operador => "operador",
        }
    }

    pub(crate) fn parse(s: &str) -> Result<Self, ApplicationError> {
        match s.trim() {
            "auto" => Ok(GcodeOrigin::Auto),
            "operador" => Ok(GcodeOrigin::Operador),
            _ => Err(ApplicationError::InternalServerError(format!(
                "origen de G-code desconocido: {s}"
            ))),
        }
    }
}

impl fmt::Display for GcodeOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}
