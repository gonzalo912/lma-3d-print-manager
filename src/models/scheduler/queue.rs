use std::cmp::Ordering;
use std::collections::BinaryHeap;

use crate::models::lma::ticket::Ticket;

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
pub(crate) enum Priority {
    External,
    Uba,
    Fiuba,
}

impl Priority {
    pub(crate) fn from_email(email: &str) -> Self {
        match email.rsplit_once('@').map(|(_, domain)| domain) {
            Some("fi.uba.ar" | "fiuba") => Priority::Fiuba,
            Some("uba.ar") => Priority::Uba,
            _ => Priority::External,
        }
    }
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Priority::External => "external",
            Priority::Uba => "uba",
            Priority::Fiuba => "fiuba",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum JobStatus {
    Pending,
    Scheduled,
}

/// Un trabajo se identifica por su subticket: (solicitud, número de pieza).
pub(crate) type JobId = (i64, i64);

/// Una pieza a imprimir. `ticket` es la solicitud a la que pertenece.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JobRequest {
    pub(crate) ticket: Ticket,
    pub(crate) piece_number: i64,
    pub(crate) priority: Priority,
    pub(crate) duration_minutes: u32,
    pub(crate) required_capacity_mm3: Option<u64>,
    pub(crate) required_material: Option<String>,
    pub(crate) status: JobStatus,
}

impl JobRequest {
    pub(crate) fn id(&self) -> JobId {
        (self.ticket.id, self.piece_number)
    }
}

/// Sale primero la mayor prioridad (FIUBA, después UBA, después externos); a igual
/// prioridad, el trabajo más corto (SJF); y si duran lo mismo, el que llegó antes.
impl Ord for JobRequest {
    fn cmp(&self, other: &Self) -> Ordering {
        self.priority
            .cmp(&other.priority)
            .then_with(|| other.duration_minutes.cmp(&self.duration_minutes))
            .then_with(|| other.ticket.id.cmp(&self.ticket.id))
            .then_with(|| other.piece_number.cmp(&self.piece_number))
            .then_with(|| self.ticket.cmp(&other.ticket))
            .then_with(|| self.required_capacity_mm3.cmp(&other.required_capacity_mm3))
            .then_with(|| self.required_material.cmp(&other.required_material))
            .then_with(|| self.status.cmp(&other.status))
    }
}

impl PartialOrd for JobRequest {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub(crate) struct JobQueue {
    queue: BinaryHeap<JobRequest>,
}

impl JobQueue {
    pub(crate) fn new() -> Self {
        Self {
            queue: BinaryHeap::new(),
        }
    }

    pub(crate) fn enqueue(&mut self, job: JobRequest) {
        self.queue.push(job);
    }

    pub(crate) fn dequeue(&mut self) -> Option<JobRequest> {
        self.queue.pop()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_job(id: i64, email: &str, duration_minutes: u32) -> JobRequest {
        JobRequest {
            ticket: Ticket::new(id),
            piece_number: 1,
            priority: Priority::from_email(email),
            duration_minutes,
            required_capacity_mm3: None,
            required_material: None,
            status: JobStatus::Pending,
        }
    }

    #[test]
    fn fiuba_priority_matches_exact_email_domain() {
        assert_eq!(Priority::from_email("alumno@fi.uba.ar"), Priority::Fiuba);
        assert_eq!(Priority::from_email("docente@uba.ar"), Priority::Uba);
        assert_eq!(
            Priority::from_email("alumno@otrafi.uba.ar"),
            Priority::External
        );
    }

    #[test]
    fn queue_orders_by_shortest_duration_first() {
        let mut queue = JobQueue::new();
        queue.enqueue(make_job(1, "a@fi.uba.ar", 120));
        queue.enqueue(make_job(2, "b@fi.uba.ar", 30));
        queue.enqueue(make_job(3, "c@fi.uba.ar", 60));

        assert_eq!(queue.dequeue().unwrap().ticket.id, 2);
        assert_eq!(queue.dequeue().unwrap().ticket.id, 3);
        assert_eq!(queue.dequeue().unwrap().ticket.id, 1);
        assert!(queue.is_empty());
    }

    #[test]
    fn queue_orders_by_priority_before_duration() {
        let mut queue = JobQueue::new();
        queue.enqueue(make_job(1, "a@fi.uba.ar", 120));
        queue.enqueue(make_job(2, "b@external.com", 30));
        queue.enqueue(make_job(3, "c@uba.ar", 60));

        assert_eq!(queue.dequeue().unwrap().ticket.id, 1);
        assert_eq!(queue.dequeue().unwrap().ticket.id, 3);
        assert_eq!(queue.dequeue().unwrap().ticket.id, 2);
    }

    #[test]
    fn queue_breaks_ties_by_arrival_order() {
        let mut queue = JobQueue::new();
        let mut second_piece = make_job(1, "a@fi.uba.ar", 60);
        second_piece.piece_number = 2;
        queue.enqueue(second_piece);
        queue.enqueue(make_job(4, "b@fi.uba.ar", 60));
        queue.enqueue(make_job(1, "a@fi.uba.ar", 60));

        assert_eq!(queue.dequeue().unwrap().id(), (1, 1));
        assert_eq!(queue.dequeue().unwrap().id(), (1, 2));
        assert_eq!(queue.dequeue().unwrap().id(), (4, 1));
    }
}
