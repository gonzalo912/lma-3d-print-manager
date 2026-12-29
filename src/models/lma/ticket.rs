#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Ticket {
    pub(crate) id: i64,
}

impl Ticket {
    pub(crate) fn new(id: i64) -> Self {
        Self { id }
    }
}
