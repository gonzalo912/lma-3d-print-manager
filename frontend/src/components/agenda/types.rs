use crate::calendar::{CalendarDate, format_time};
use crate::format;

#[derive(Debug, Clone, PartialEq)]
pub struct Printer {
    pub id: i64,
    pub name: String,
    pub status: String,
    pub max_capacity: String,
}

impl Printer {
    pub fn is_active(&self) -> bool {
        let s = self.status.to_lowercase();
        s == "busy" || s == "available"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryState {
    /// Lo propuso la agenda; el operador todavía no lo confirmó.
    Suggested,
    Confirmed,
    Printing,
    Finished,
    Failed,
    Cancelled,
}

impl EntryState {
    pub fn label(self) -> &'static str {
        match self {
            EntryState::Suggested => "Sugerida",
            EntryState::Confirmed => "Confirmada",
            EntryState::Printing => "Imprimiendo",
            EntryState::Finished => "Impresa",
            EntryState::Failed => "Falló",
            EntryState::Cancelled => "Cancelada",
        }
    }

    pub fn card_classes(self) -> &'static str {
        match self {
            EntryState::Suggested => {
                "entry-suggested border-dashed border-2 border-fiuba-blue text-slate-800"
            }
            EntryState::Confirmed => "bg-sky-100 border-sky-400 text-sky-900",
            EntryState::Printing => "bg-fiuba-blue border-fiuba-blue-dark text-white",
            EntryState::Finished => "bg-emerald-100 border-emerald-500 text-emerald-900",
            EntryState::Failed => "bg-rose-50 border-rose-500 text-rose-800",
            EntryState::Cancelled => "bg-slate-50 border-slate-300 text-slate-400",
        }
    }
}

/// Un turno de la agenda: un intento de imprimir una pieza.
#[derive(Debug, Clone, PartialEq)]
pub struct AgendaEntry {
    pub id: i64,
    /// El subticket de la pieza, "LMA-2026-11-00042-03".
    pub code: String,
    pub file_name: String,
    pub requester: String,
    pub email: String,
    /// "fiuba" | "uba" | "external"
    pub priority: String,
    pub printer_id: i64,
    pub date: CalendarDate,
    /// Minutos desde la medianoche.
    pub start_minutes: u32,
    pub duration_minutes: u32,
    pub confirmed: bool,
    pub result: Option<String>,
    pub piece_status: String,
    /// "operador", "auto" (el que generó el slicer) o "ninguno" (todavía no hay).
    pub gcode_source: String,
}

impl AgendaEntry {
    pub fn state(&self) -> EntryState {
        match self.result.as_deref() {
            Some("finalizada") => EntryState::Finished,
            Some("fallida") => EntryState::Failed,
            Some(_) => EntryState::Cancelled,
            None if self.piece_status == "en_ejecucion" => EntryState::Printing,
            None if self.confirmed => EntryState::Confirmed,
            None => EntryState::Suggested,
        }
    }

    /// Hora de inicio en horas decimales (9.5 = 09:30), para ubicarlo en la grilla.
    pub fn start_hour(&self) -> f64 {
        f64::from(self.start_minutes) / 60.0
    }

    pub fn duration_hours(&self) -> f64 {
        f64::from(self.duration_minutes) / 60.0
    }

    pub fn start_time_str(&self) -> String {
        format_time(self.start_minutes)
    }

    pub fn end_time_str(&self) -> String {
        format_time(self.start_minutes + self.duration_minutes)
    }

    pub fn duration_str(&self) -> String {
        format::duration(self.duration_minutes as f64)
    }

    /// Se puede confirmar con cualquier G-code: el del operador o el automático.
    pub fn has_gcode(&self) -> bool {
        matches!(self.gcode_source.as_str(), "operador" | "auto")
    }

    pub fn gcode_label(&self) -> &'static str {
        match self.gcode_source.as_str() {
            "operador" => "G-code del operador",
            "auto" => "G-code automático",
            _ => "Generando G-code…",
        }
    }

    pub fn priority_label(&self) -> &'static str {
        match self.priority.as_str() {
            "fiuba" => "FIUBA",
            "uba" => "UBA",
            _ => "Externo",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ViewMode {
    Day,
    Week,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ToastKind {
    Success,
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToastNotification {
    pub id: u64,
    pub message: String,
    pub kind: ToastKind,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(confirmed: bool, result: Option<&str>, piece_status: &str) -> AgendaEntry {
        AgendaEntry {
            id: 1,
            code: "LMA-2026-11-00042-01".to_string(),
            file_name: "ala.stl".to_string(),
            requester: "Ana".to_string(),
            email: "ana@fi.uba.ar".to_string(),
            priority: "fiuba".to_string(),
            printer_id: 1,
            date: CalendarDate::new(2026, 11, 9).unwrap(),
            start_minutes: 13 * 60 + 30,
            duration_minutes: 150,
            confirmed,
            result: result.map(str::to_string),
            piece_status: piece_status.to_string(),
            gcode_source: "auto".to_string(),
        }
    }

    #[test]
    fn test_entry_state() {
        assert_eq!(
            entry(false, None, "pendiente").state(),
            EntryState::Suggested
        );
        assert_eq!(
            entry(true, None, "programada").state(),
            EntryState::Confirmed
        );
        assert_eq!(
            entry(true, None, "en_ejecucion").state(),
            EntryState::Printing
        );
        // Un intento fallido sigue mostrándose como fallido aunque la pieza ya tenga otro.
        assert_eq!(
            entry(true, Some("fallida"), "pendiente").state(),
            EntryState::Failed
        );
        assert_eq!(
            entry(true, Some("finalizada"), "finalizada").state(),
            EntryState::Finished
        );
    }

    #[test]
    fn test_entry_times() {
        let entry = entry(false, None, "pendiente");
        assert_eq!(entry.start_time_str(), "13:30");
        assert_eq!(entry.end_time_str(), "16:00");
        assert_eq!(entry.duration_str(), "2 h 30 min");
        assert_eq!(entry.start_hour(), 13.5);
    }

    #[test]
    fn test_confirming_needs_any_gcode() {
        let mut entry = entry(false, None, "pendiente");
        assert!(entry.has_gcode());
        entry.gcode_source = "operador".to_string();
        assert!(entry.has_gcode());
        entry.gcode_source = "ninguno".to_string();
        assert!(!entry.has_gcode());
        // Un backend viejo no manda el dato: no se ofrece confirmar.
        entry.gcode_source = String::new();
        assert!(!entry.has_gcode());
    }
}
