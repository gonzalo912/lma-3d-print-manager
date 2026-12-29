//! Lo que muestra la agenda del laboratorio: los intentos de impresión. Las impresoras
//! son las del scheduler (models/lma/printer.rs).

use crate::models::print_request::{piece_code, ticket_code};
use crate::models::scheduler::Priority;
use crate::models::scheduler::agenda_time::parse_agenda_date_time;
use crate::models::status::{PieceStatus, PrintRequestStatus};

/// Un intento de imprimir una pieza, con lo necesario para dibujarlo en la agenda.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AgendaEntry {
    pub(crate) id: i64,
    pub(crate) print_request_id: i64,
    pub(crate) piece_number: i64,
    /// Cuándo se creó la solicitud, para armar el código del subticket.
    pub(crate) request_created_at: String,
    pub(crate) file_number: i64,
    pub(crate) file_name: String,
    pub(crate) requester: String,
    pub(crate) email: String,
    pub(crate) printer_id: i64,
    /// "AAAA-MM-DDTHH:MM"
    pub(crate) start: String,
    pub(crate) end: String,
    /// false mientras es una sugerencia de la agenda.
    pub(crate) confirmed: bool,
    /// None mientras el intento está activo; si no, 'finalizada', 'fallida' o 'cancelada'.
    pub(crate) result: Option<String>,
    /// El estado actual de la pieza (puede haber cambiado en un intento posterior).
    pub(crate) piece_status: PieceStatus,
    /// Con qué G-code se imprimiría: 'operador', 'auto' (el que generó el slicer) o
    /// 'ninguno' (el automático todavía se está generando o falló). Sin G-code no se confirma.
    pub(crate) gcode_source: String,
}

impl AgendaEntry {
    /// El subticket de la pieza, "LMA-2026-11-00042-03".
    pub(crate) fn code(&self) -> String {
        piece_code(
            &ticket_code(self.print_request_id, &self.request_created_at),
            self.piece_number,
        )
    }

    /// 'fiuba' | 'uba' | 'external'
    pub(crate) fn priority(&self) -> &'static str {
        Priority::from_email(&self.email).as_str()
    }

    /// Cuánto dura el turno, en minutos (puede terminar otro día).
    pub(crate) fn duration_minutes(&self) -> i64 {
        match (
            parse_agenda_date_time(&self.start),
            parse_agenda_date_time(&self.end),
        ) {
            (Some(start), Some(end)) => (end - start).num_minutes(),
            _ => 0,
        }
    }
}

/// Un mail para el solicitante que quedó registrado al cambiar el estado de su solicitud.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Notification {
    pub(crate) email: String,
    pub(crate) subject: String,
}

/// Un mail para el solicitante, listo para guardar en `notifications`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NewNotification {
    pub(crate) print_request_id: i64,
    pub(crate) kind: &'static str,
    pub(crate) sender_email: Option<String>,
    pub(crate) email: String,
    pub(crate) subject: String,
    pub(crate) body: String,
}

/// Lo que hace falta saber de un intento de impresión para decidir si se puede cambiar.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EntryState {
    pub(crate) print_request_id: i64,
    pub(crate) piece_number: i64,
    pub(crate) confirmed: bool,
    pub(crate) active: bool,
    pub(crate) piece_status: PieceStatus,
    /// Hay un G-code para imprimir: el del operador o el automático ya generado.
    pub(crate) has_gcode: bool,
    pub(crate) printer_id: i64,
    pub(crate) start_at: String,
    pub(crate) end_at: String,
}

impl EntryState {
    pub(crate) fn is_printing(&self) -> bool {
        self.piece_status == PieceStatus::EnEjecucion
    }
}

/// Una pieza que espera turno, con lo que el scheduler necesita para ordenarla.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WaitingPiece {
    pub(crate) print_request_id: i64,
    pub(crate) piece_number: i64,
    pub(crate) email: String,
    pub(crate) estimated_minutes: Option<f64>,
}

/// Los datos de una solicitud que deciden su estado y a quién se le avisa.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RequestSummary {
    pub(crate) status: PrintRequestStatus,
    pub(crate) name: String,
    pub(crate) email: String,
    pub(crate) created_at: String,
    pub(crate) approved_by_user_id: Option<i64>,
    pub(crate) rejection_reason: Option<String>,
}

/// Cuántas piezas de una solicitud cuentan (sin las canceladas), cuántas empezaron y
/// cuántas terminaron.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PieceCounts {
    pub(crate) pieces: i64,
    pub(crate) started: i64,
    pub(crate) finished: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RequestPiece {
    pub(crate) piece_number: i64,
    pub(crate) file_name: String,
    pub(crate) status: PieceStatus,
    pub(crate) cancellation_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EmailSenderMode {
    Global,
    Operator,
}

impl EmailSenderMode {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            EmailSenderMode::Global => "global",
            EmailSenderMode::Operator => "operator",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "global" => Some(EmailSenderMode::Global),
            "operator" => Some(EmailSenderMode::Operator),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PendingNotification {
    pub(crate) id: i64,
    pub(crate) print_request_id: i64,
    pub(crate) kind: String,
    pub(crate) sender_email: Option<String>,
    pub(crate) email: String,
    pub(crate) subject: String,
    pub(crate) body: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NotificationRecord {
    pub(crate) id: i64,
    pub(crate) print_request_id: i64,
    pub(crate) ticket: String,
    pub(crate) requester: String,
    pub(crate) kind: String,
    pub(crate) sender_email: Option<String>,
    pub(crate) email: String,
    pub(crate) subject: String,
    pub(crate) body: String,
    pub(crate) created_at: String,
    pub(crate) sent_at: Option<String>,
}
