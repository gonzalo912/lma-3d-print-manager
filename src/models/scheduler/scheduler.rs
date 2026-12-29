use chrono::{DateTime, Utc};
use std::fmt;

use super::calendar::LabHours;
use super::queue::{JobId, JobQueue, JobRequest, JobStatus};
use super::time_range::TimeRange;
use crate::models::lma::printer::Printer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SchedulerError {
    JobNotFound(JobId),
    PrinterNotFound(i64),
    PrinterUnavailable(i64),
    SlotTaken,
}

impl fmt::Display for SchedulerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SchedulerError::JobNotFound((request, piece)) => {
                write!(formatter, "el trabajo {request}-{piece:02}")
            }
            SchedulerError::PrinterNotFound(id) => write!(formatter, "la impresora {id}"),
            SchedulerError::PrinterUnavailable(id) => write!(
                formatter,
                "la impresora {id} está en mantenimiento o apagada"
            ),
            SchedulerError::SlotTaken => {
                write!(formatter, "el horario se superpone con otro trabajo")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScheduledJob {
    pub(crate) printer_id: i64,
    pub(crate) job: JobRequest,
    pub(crate) slot: TimeRange,
}

// El estado vive en la base (db/agenda.rs): para cada operación se arma un Scheduler con
// lo que hay guardado, se calcula y se guarda el resultado.
pub(crate) struct Scheduler {
    pub(crate) queue: JobQueue,
    pub(crate) printers: Vec<Printer>,
    pub(crate) scheduled_jobs: Vec<ScheduledJob>,
    pub(crate) hours: LabHours,
}

impl Scheduler {
    pub(crate) fn new(printers: Vec<Printer>, hours: LabHours) -> Self {
        Self {
            queue: JobQueue::new(),
            printers,
            scheduled_jobs: Vec::new(),
            hours,
        }
    }

    pub(crate) fn enqueue_job(&mut self, job: JobRequest) {
        self.queue.enqueue(job);
    }

    // Saca de la cola el próximo trabajo y lo ubica en la impresora donde pueda empezar
    // antes (si dos empiezan a la misma hora, gana la primera). Si ninguna puede
    // recibirlo, vuelve a la cola.
    pub(crate) fn dispatch_next_job(
        &mut self,
        current_time: DateTime<Utc>,
    ) -> Option<(i64, JobRequest, TimeRange)> {
        let job = self.queue.dequeue()?;
        let mut best: Option<(usize, TimeRange, DateTime<Utc>)> = None;
        for (index, printer) in self.printers.iter().enumerate() {
            if !printer.accepts_jobs() || !printer.supports(&job) {
                continue;
            }

            let Some(proposed_slot) =
                printer.find_next_slot(current_time, job.duration_minutes, &self.hours)
            else {
                continue;
            };
            let Some((start, _)) = slot_bounds(&proposed_slot) else {
                continue;
            };

            let starts_earlier = best
                .as_ref()
                .is_none_or(|(_, _, best_start)| start < *best_start);
            if printer.is_available_at(&proposed_slot) && starts_earlier {
                best = Some((index, proposed_slot, start));
            }
        }

        if let Some((index, proposed_slot, _)) = best {
            let printer = &mut self.printers[index];
            printer.assign_slot(proposed_slot.clone());
            let mut scheduled_job = job;
            scheduled_job.status = JobStatus::Scheduled;
            self.scheduled_jobs.push(ScheduledJob {
                printer_id: printer.id,
                job: scheduled_job.clone(),
                slot: proposed_slot.clone(),
            });
            return Some((printer.id, scheduled_job, proposed_slot));
        }

        self.queue.enqueue(job);
        None
    }

    // Despacha toda la cola, en orden, con `dispatch_next_job`. Devuelve lo que se agendó.
    // Un trabajo que no entra en ninguna impresora vuelve a quedar primero en la cola: se
    // aparta para seguir con los demás (sigue esperando en la base y se vuelve a intentar
    // en la próxima planificación).
    pub(crate) fn dispatch_all(&mut self, current_time: DateTime<Utc>) -> Vec<ScheduledJob> {
        let mut scheduled = Vec::new();
        while !self.queue.is_empty() {
            match self.dispatch_next_job(current_time) {
                Some((printer_id, job, slot)) => scheduled.push(ScheduledJob {
                    printer_id,
                    job,
                    slot,
                }),
                None => {
                    self.queue.dequeue();
                }
            }
        }
        scheduled
    }

    // Mueve un trabajo agendado a otra impresora u horario, con la misma duración.
    pub(crate) fn reschedule_job(
        &mut self,
        job_id: JobId,
        printer_id: i64,
        start: DateTime<Utc>,
    ) -> Result<(), SchedulerError> {
        let index = self.scheduled_index(job_id)?;
        let current = self.scheduled_jobs[index].clone();

        let new_slot = match slot_bounds(&current.slot) {
            Some((old_start, old_end)) => TimeRange::Absolute {
                start,
                end: start + (old_end - old_start),
            },
            None => current.slot.clone(),
        };
        let ignored = (current.printer_id == printer_id).then_some(&current.slot);
        self.check_printer_can_take(printer_id, &new_slot, ignored)?;

        self.release_from_printer(current.printer_id, &current.slot);
        self.assign_to_printer(printer_id, new_slot.clone());
        let scheduled = &mut self.scheduled_jobs[index];
        scheduled.printer_id = printer_id;
        scheduled.slot = new_slot;
        Ok(())
    }

    // Devuelve un trabajo agendado.
    pub(crate) fn scheduled_job(&self, job_id: JobId) -> Result<&ScheduledJob, SchedulerError> {
        Ok(&self.scheduled_jobs[self.scheduled_index(job_id)?])
    }

    fn scheduled_index(&self, job_id: JobId) -> Result<usize, SchedulerError> {
        self.scheduled_jobs
            .iter()
            .position(|scheduled| scheduled.job.id() == job_id)
            .ok_or(SchedulerError::JobNotFound(job_id))
    }

    fn check_printer_can_take(
        &self,
        printer_id: i64,
        slot: &TimeRange,
        ignored: Option<&TimeRange>,
    ) -> Result<(), SchedulerError> {
        let printer = self
            .printers
            .iter()
            .find(|printer| printer.id == printer_id)
            .ok_or(SchedulerError::PrinterNotFound(printer_id))?;
        if !printer.accepts_jobs() {
            return Err(SchedulerError::PrinterUnavailable(printer_id));
        }
        if !printer.is_free_during(slot, ignored) {
            return Err(SchedulerError::SlotTaken);
        }
        Ok(())
    }

    fn assign_to_printer(&mut self, printer_id: i64, slot: TimeRange) {
        if let Some(printer) = self.printers.iter_mut().find(|p| p.id == printer_id) {
            printer.assign_slot(slot);
        }
    }

    fn release_from_printer(&mut self, printer_id: i64, slot: &TimeRange) {
        if let Some(printer) = self.printers.iter_mut().find(|p| p.id == printer_id) {
            printer.release_slot(slot);
        }
    }
}

pub(crate) fn slot_bounds(slot: &TimeRange) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    match slot {
        TimeRange::Absolute { start, end } => Some((*start, *end)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::lma::PrinterStatus;
    use crate::models::lma::ticket::Ticket;
    use crate::models::scheduler::queue::Priority;
    use chrono::TimeZone;

    fn job(ticket_id: i64, email: &str, duration_minutes: u32) -> JobRequest {
        JobRequest {
            ticket: Ticket::new(ticket_id),
            piece_number: 1,
            priority: Priority::from_email(email),
            duration_minutes,
            required_capacity_mm3: None,
            required_material: None,
            status: JobStatus::Pending,
        }
    }

    fn piece(request: i64, number: i64, email: &str, minutes: u32) -> JobRequest {
        let mut piece = job(request, email, minutes);
        piece.piece_number = number;
        piece
    }

    /// De lunes a viernes de 9 a 17, sugiriendo hasta el cierre mismo.
    fn office_hours() -> LabHours {
        let day = Some((9, 17));
        LabHours::from_hours(&[day, day, day, day, day, None, None], 0)
    }

    fn summary(scheduled: &[ScheduledJob]) -> Vec<(JobId, i64, DateTime<Utc>)> {
        scheduled
            .iter()
            .map(|s| (s.job.id(), s.printer_id, slot_bounds(&s.slot).unwrap().0))
            .collect()
    }

    /// Lunes 9 de noviembre de 2026 a la hora indicada.
    fn monday(hour: u32, minute: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 9, hour, minute, 0).unwrap()
    }

    // La capacidad y el material no se guardan todavía en la base, así que este filtro se
    // prueba solo acá.
    #[test]
    fn dispatch_selects_printer_matching_job_capabilities() {
        let limited_printer = Printer::with_details(1, "Impresora 1".to_string(), Some(100));
        let capable_printer = Printer::with_details(2, "Impresora 2".to_string(), Some(1_000));
        let mut scheduler = Scheduler::new(vec![limited_printer, capable_printer], office_hours());
        let mut requested_job = job(25, "alumno@fi.uba.ar", 30);
        requested_job.required_capacity_mm3 = Some(500);
        requested_job.required_material = Some("pla".to_string());
        scheduler.enqueue_job(requested_job);

        let scheduled = scheduler.dispatch_all(monday(9, 0));

        assert_eq!(scheduled[0].printer_id, 2);
        assert_eq!(scheduled[0].job.status, JobStatus::Scheduled);
        assert_eq!(scheduled[0].job.ticket.id, 25);
    }

    #[test]
    fn dispatch_all_spreads_jobs_on_the_printer_that_starts_first() {
        let mut scheduler = Scheduler::new(vec![Printer::new(1), Printer::new(2)], office_hours());
        scheduler.enqueue_job(piece(1, 1, "a@gmail.com", 120));
        scheduler.enqueue_job(piece(2, 1, "b@fi.uba.ar", 120));
        scheduler.enqueue_job(piece(2, 2, "b@fi.uba.ar", 60));

        let scheduled = scheduler.dispatch_all(monday(13, 0));

        assert_eq!(
            summary(&scheduled),
            vec![
                ((2, 2), 1, monday(13, 0)),
                ((2, 1), 2, monday(13, 0)),
                ((1, 1), 1, monday(14, 0)),
            ]
        );
    }

    #[test]
    fn dispatch_all_skips_printers_that_do_not_accept_jobs() {
        let mut in_maintenance = Printer::new(1);
        in_maintenance.status = PrinterStatus::Maintenance;
        let mut scheduler = Scheduler::new(vec![in_maintenance, Printer::new(2)], office_hours());
        scheduler.enqueue_job(piece(1, 1, "a@fi.uba.ar", 60));
        assert_eq!(
            summary(&scheduler.dispatch_all(monday(13, 0))),
            vec![((1, 1), 2, monday(13, 0))]
        );

        scheduler.printers[1].status = PrinterStatus::Offline;
        scheduler.enqueue_job(piece(2, 1, "a@fi.uba.ar", 60));
        assert!(scheduler.dispatch_all(monday(13, 0)).is_empty());
    }

    #[test]
    fn overnight_print_blocks_printer_next_day() {
        // Una pieza de 24 h que arranca el lunes a las 21:45 ocupa la impresora hasta el martes
        // a las 21:45, así que ahí lo siguiente arranca recién el miércoles a las 13.
        let mut scheduler = Scheduler::new(vec![Printer::new(1)], LabHours::standard());
        scheduler.enqueue_job(piece(1, 1, "a@fi.uba.ar", 24 * 60));
        scheduler.enqueue_job(piece(2, 1, "b@gmail.com", 60));

        let scheduled = scheduler.dispatch_all(monday(21, 45));

        let tuesday = Utc.with_ymd_and_hms(2026, 11, 10, 21, 45, 0).unwrap();
        let wednesday = Utc.with_ymd_and_hms(2026, 11, 11, 13, 0, 0).unwrap();
        assert_eq!(
            slot_bounds(&scheduled[0].slot),
            Some((monday(21, 45), tuesday))
        );
        assert_eq!(slot_bounds(&scheduled[1].slot).unwrap().0, wednesday);
    }

    #[test]
    fn dispatch_all_sets_aside_a_job_that_fits_nowhere_and_goes_on() {
        let mut scheduler = Scheduler::new(vec![Printer::new(1)], office_hours());
        // El de mayor prioridad pide un material que ninguna impresora tiene.
        let mut unplaceable = piece(1, 1, "a@fi.uba.ar", 30);
        unplaceable.required_material = Some("madera".to_string());
        scheduler.enqueue_job(unplaceable);
        scheduler.enqueue_job(piece(2, 1, "b@uba.ar", 60));
        scheduler.enqueue_job(piece(3, 1, "c@gmail.com", 60));

        let scheduled = scheduler.dispatch_all(monday(13, 0));

        assert_eq!(
            summary(&scheduled),
            vec![((2, 1), 1, monday(13, 0)), ((3, 1), 1, monday(14, 0))]
        );
        assert!(scheduler.queue.is_empty());
    }

    #[test]
    fn dispatch_all_without_printers_schedules_nothing() {
        let mut scheduler = Scheduler::new(Vec::new(), office_hours());
        scheduler.enqueue_job(piece(1, 1, "a@uba.ar", 60));
        assert!(scheduler.dispatch_all(monday(13, 0)).is_empty());
    }
}
