use chrono::{DateTime, Utc};

use crate::models::scheduler::calendar::{self, LabHours};
use crate::models::scheduler::queue::JobRequest;
use crate::models::scheduler::time_range::TimeRange;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum PrinterStatus {
    Available,
    Busy,
    Maintenance,
    Offline,
}

impl PrinterStatus {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            PrinterStatus::Available => "available",
            PrinterStatus::Busy => "busy",
            PrinterStatus::Maintenance => "maintenance",
            PrinterStatus::Offline => "offline",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text.trim().to_lowercase().as_str() {
            "available" => Some(PrinterStatus::Available),
            "busy" => Some(PrinterStatus::Busy),
            "maintenance" => Some(PrinterStatus::Maintenance),
            "offline" => Some(PrinterStatus::Offline),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Printer {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) status: PrinterStatus,
    pub(crate) occupied_slots: Vec<TimeRange>,
    pub(crate) max_capacity_mm3: Option<u64>,
    pub(crate) supported_materials: Vec<String>,
}

impl Printer {
    pub(crate) fn new(id: i64) -> Self {
        Self {
            id,
            name: format!("Impresora {id}"),
            status: PrinterStatus::Available,
            occupied_slots: Vec::new(),
            max_capacity_mm3: None,
            supported_materials: vec!["PLA".to_string(), "PETG".to_string()],
        }
    }

    pub(crate) fn with_details(id: i64, name: String, max_capacity_mm3: Option<u64>) -> Self {
        let mut printer = Self::new(id);
        printer.name = name;
        printer.max_capacity_mm3 = max_capacity_mm3;
        printer
    }

    pub(crate) fn supports(&self, job: &JobRequest) -> bool {
        let capacity_supported = match (job.required_capacity_mm3, self.max_capacity_mm3) {
            (Some(required), Some(maximum)) => required <= maximum,
            (Some(_), None) => false,
            (None, _) => true,
        };
        let material_supported = job.required_material.as_ref().is_none_or(|material| {
            self.supported_materials
                .iter()
                .any(|supported| supported.eq_ignore_ascii_case(material))
        });

        capacity_supported && material_supported
    }

    // Acepta trabajos (no está en mantenimiento ni apagada) y el turno no se superpone con
    // los ocupados. Puede estar ocupada imprimiendo: los turnos se agendan uno detrás de otro.
    pub(crate) fn is_available_at(&self, proposed_slot: &TimeRange) -> bool {
        if !self.accepts_jobs() {
            return false;
        }

        !self
            .occupied_slots
            .iter()
            .any(|slot| slot.overlaps(proposed_slot))
    }

    // El horario es el del laboratorio, el mismo para todas las impresoras.
    pub(crate) fn find_next_slot(
        &self,
        current_time: DateTime<Utc>,
        duration_minutes: u32,
        hours: &LabHours,
    ) -> Option<TimeRange> {
        calendar::find_available_slot(current_time, duration_minutes, hours, &self.occupied_slots)
    }

    pub(crate) fn assign_slot(&mut self, slot: TimeRange) {
        self.occupied_slots.push(slot);
        self.status = PrinterStatus::Busy;
    }

    pub(crate) fn accepts_jobs(&self) -> bool {
        !matches!(
            self.status,
            PrinterStatus::Maintenance | PrinterStatus::Offline
        )
    }

    // Indica si el turno no se superpone con los ya ocupados. `ignored` permite excluir
    // el turno actual de un trabajo que se está moviendo dentro de la misma impresora.
    pub(crate) fn is_free_during(&self, slot: &TimeRange, ignored: Option<&TimeRange>) -> bool {
        !self
            .occupied_slots
            .iter()
            .filter(|occupied| Some(*occupied) != ignored)
            .any(|occupied| occupied.overlaps(slot))
    }

    pub(crate) fn release_slot(&mut self, slot: &TimeRange) {
        if let Some(position) = self
            .occupied_slots
            .iter()
            .position(|occupied| occupied == slot)
        {
            self.occupied_slots.remove(position);
        }
        if self.occupied_slots.is_empty() && self.status == PrinterStatus::Busy {
            self.status = PrinterStatus::Available;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::lma::ticket::Ticket;
    use crate::models::scheduler::queue::{JobStatus, Priority};
    use chrono::{Duration, TimeZone};

    fn sample_job(capacity: Option<u64>, material: Option<&str>) -> JobRequest {
        JobRequest {
            ticket: Ticket::new(1),
            piece_number: 1,
            priority: Priority::Fiuba,
            duration_minutes: 60,
            required_capacity_mm3: capacity,
            required_material: material.map(str::to_string),
            status: JobStatus::Pending,
        }
    }

    #[test]
    fn printer_supports_matching_material_and_capacity() {
        let printer = Printer::with_details(1, "Prusa".to_string(), Some(1_000));
        assert!(printer.supports(&sample_job(Some(500), Some("pla"))));
        assert!(!printer.supports(&sample_job(Some(1_500), Some("pla"))));
        assert!(!printer.supports(&sample_job(Some(500), Some("abs"))));
    }

    #[test]
    fn printer_status_round_trips_through_text() {
        for status in [
            PrinterStatus::Available,
            PrinterStatus::Busy,
            PrinterStatus::Maintenance,
            PrinterStatus::Offline,
        ] {
            assert_eq!(PrinterStatus::parse(status.as_str()), Some(status));
        }
        assert_eq!(PrinterStatus::parse("Busy"), Some(PrinterStatus::Busy));
        assert_eq!(PrinterStatus::parse("rota"), None);
    }

    #[test]
    fn printer_releases_slot_and_becomes_available() {
        let mut printer = Printer::new(1);
        let start = Utc.with_ymd_and_hms(2026, 10, 26, 9, 0, 0).unwrap();
        let slot = TimeRange::Absolute {
            start,
            end: start + Duration::hours(1),
        };
        let overlapping = TimeRange::Absolute {
            start: start + Duration::minutes(30),
            end: start + Duration::minutes(90),
        };

        printer.assign_slot(slot.clone());
        assert!(!printer.is_free_during(&overlapping, None));
        assert!(printer.is_free_during(&overlapping, Some(&slot)));

        printer.release_slot(&slot);
        assert!(printer.occupied_slots.is_empty());
        assert_eq!(printer.status, PrinterStatus::Available);
    }

    #[test]
    fn printer_in_maintenance_does_not_accept_jobs() {
        let mut printer = Printer::new(1);
        assert!(printer.accepts_jobs());
        printer.status = PrinterStatus::Maintenance;
        assert!(!printer.accepts_jobs());
    }

    #[test]
    fn busy_printer_is_available_for_a_later_slot_but_not_in_maintenance() {
        let mut printer = Printer::new(1);
        let start = Utc.with_ymd_and_hms(2026, 10, 26, 9, 0, 0).unwrap();
        let first = TimeRange::Absolute {
            start,
            end: start + Duration::hours(1),
        };
        let later = TimeRange::Absolute {
            start: start + Duration::hours(1),
            end: start + Duration::hours(2),
        };

        printer.assign_slot(first.clone());
        assert_eq!(printer.status, PrinterStatus::Busy);
        assert!(printer.is_available_at(&later));
        assert!(!printer.is_available_at(&first));

        printer.status = PrinterStatus::Maintenance;
        assert!(!printer.is_available_at(&later));
    }
}
