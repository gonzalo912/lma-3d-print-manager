//! El informe de estadísticas de un período, tal como se arma y se devuelve por la API.

use chrono::NaiveDate;

use crate::models::print_stats::{Granularity, JobCounts, PrintStats, PrinterUsage};
use crate::models::scheduler::Priority;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StatsReport {
    /// Primer y último día del período (los dos incluidos).
    pub(crate) from: NaiveDate,
    pub(crate) to: NaiveDate,
    pub(crate) granularity: Granularity,
    pub(crate) jobs: JobCounts,
    pub(crate) prints: PrintStats,
    pub(crate) printers: Vec<PrinterUsage>,
    pub(crate) by_user_type: Vec<(Priority, usize)>,
    pub(crate) by_material: Vec<(String, usize)>,
    pub(crate) per_period: Vec<(String, usize)>,
}
