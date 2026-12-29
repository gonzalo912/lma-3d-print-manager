//! Un intento de impresión terminado (finalizado o fallido), tal como sale de la agenda
//! (`agenda_entries`). Es la base de las estadísticas.
//!
//! Todas las fechas son la hora de reloj del laboratorio (sin zona horaria), igual que en
//! la agenda.

use chrono::{DateTime, Utc};

use crate::utils::error::ApplicationError;

const MAX_NOTES: usize = 500;

pub(crate) fn validate_notes(notes: Option<&str>) -> Result<(), ApplicationError> {
    if notes.is_some_and(|notes| notes.chars().count() > MAX_NOTES) {
        return Err(ApplicationError::BadRequest(format!(
            "las notas no pueden superar los {MAX_NOTES} caracteres"
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PrintRun {
    pub(crate) entry_id: i64,
    pub(crate) print_request_id: i64,
    pub(crate) piece_number: i64,
    pub(crate) printer_id: i64,
    /// Cuándo empezó de verdad. En los intentos anteriores a registrar la hora real, es el
    /// comienzo del turno planeado.
    pub(crate) started_at: DateTime<Utc>,
    pub(crate) finished_at: DateTime<Utc>,
    /// El turno que planeó la agenda.
    pub(crate) scheduled_start: DateTime<Utc>,
    pub(crate) scheduled_end: DateTime<Utc>,
    pub(crate) succeeded: bool,
    pub(crate) notes: Option<String>,
    /// Es un intento posterior a uno fallido de la misma pieza.
    pub(crate) is_reprint: bool,
    /// Filamento que dice el G-code, en mm. En una impresión fallida es lo que habría gastado
    /// completa: lo realmente gastado no se sabe.
    pub(crate) filament_mm: Option<f64>,
    pub(crate) material: Option<String>,
    pub(crate) requester_email: String,
    /// Cuándo se creó la solicitud, pasada a la hora del laboratorio.
    pub(crate) request_created_at: DateTime<Utc>,
}

impl PrintRun {
    pub(crate) fn duration_minutes(&self) -> i64 {
        (self.finished_at - self.started_at).num_minutes()
    }

    pub(crate) fn scheduled_minutes(&self) -> i64 {
        (self.scheduled_end - self.scheduled_start).num_minutes()
    }

    /// Cuánto pasó desde que se creó la solicitud hasta que empezó este intento.
    pub(crate) fn wait_minutes(&self) -> i64 {
        (self.started_at - self.request_created_at).num_minutes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_have_a_maximum_length() {
        assert!(validate_notes(None).is_ok());
        assert!(validate_notes(Some(&"a".repeat(MAX_NOTES))).is_ok());
        assert!(matches!(
            validate_notes(Some(&"a".repeat(MAX_NOTES + 1))),
            Err(ApplicationError::BadRequest(_))
        ));
    }
}
