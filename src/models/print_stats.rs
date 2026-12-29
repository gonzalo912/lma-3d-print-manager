//! Estadísticas de uso del laboratorio a partir de los intentos de impresión terminados.
//!
//! Son funciones puras: reciben los datos ya leídos de la agenda y devuelven los números,
//! sin tocar la base de datos ni la API.
//!
//! Supuestos que conviene tener presentes:
//! - Un "trabajo realizado" es un intento de impresión finalizado con éxito.
//! - Las **horas disponibles** de una impresora son todas las horas del período desde que
//!   existe hasta ahora (24 h por día, también fines de semana), porque una impresión puede
//!   seguir después del cierre del laboratorio. Solo el *comienzo* de una impresión necesita
//!   que haya alguien.
//! - El filamento de una impresión fallida es lo que habría gastado completa: el realmente
//!   gastado no se sabe, así que `wasted_mm` es un máximo.

use std::collections::{BTreeMap, HashMap};
use std::f64::consts::PI;

use chrono::{DateTime, Datelike, NaiveDate, Utc};

use crate::models::print_run::PrintRun;
use crate::models::scheduler::Priority;
use crate::models::status::{PieceStatus, PrintRequestStatus};

/// Diámetro del filamento que usa el LMA (el mismo que `filament_diameter` del perfil).
pub(crate) const FILAMENT_DIAMETER_MM: f64 = 1.75;

/// Densidad que se supone para pasar de largo a gramos: la del PLA. El PETG es parecido
/// (1,27); el ABS es más liviano (1,04), así que para ABS los gramos salen algo altos.
pub(crate) const FILAMENT_DENSITY_G_PER_CM3: f64 = 1.24;

/// Cómo se muestra un trabajo sin material indicado.
pub(crate) const NO_MATERIAL: &str = "sin indicar";

/// Gramos aproximados de un largo de filamento (ver `FILAMENT_DENSITY_G_PER_CM3`).
pub(crate) fn grams_from_mm(millimeters: f64) -> f64 {
    let section_mm2 = PI * (FILAMENT_DIAMETER_MM / 2.0).powi(2);
    millimeters * section_mm2 / 1000.0 * FILAMENT_DENSITY_G_PER_CM3
}

/// Suma de mm de filamento. Una suma vacía de `f64` da `-0.0`, que se formatearía como
/// `-0`: sumarle `0.0` lo deja en `0`.
fn sum_mm(values: impl Iterator<Item = f64>) -> f64 {
    values.sum::<f64>() + 0.0
}

/// `numerator / denominator`, o `None` si el denominador no es positivo.
fn ratio(numerator: f64, denominator: f64) -> Option<f64> {
    (denominator > 0.0).then(|| numerator / denominator)
}

// ---------- resumen de impresiones ----------

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PrintStats {
    pub(crate) total: usize,
    pub(crate) successes: usize,
    pub(crate) failures: usize,
    /// Fracción de impresiones exitosas (de 0 a 1). `None` si no hay impresiones.
    pub(crate) success_rate: Option<f64>,
    /// Cuántas son un nuevo intento de una pieza que había fallado.
    pub(crate) reprints: usize,
    /// Duración promedio de una impresión exitosa (las fallidas se cortan a mitad de camino).
    pub(crate) average_minutes: Option<f64>,
    /// Espera promedio desde que se creó la solicitud hasta que empezó a imprimirse, contando
    /// solo el primer intento de cada pieza.
    pub(crate) average_wait_minutes: Option<f64>,
    /// Lo real menos lo planeado, en promedio. Positivo: tardaron más de lo planeado.
    pub(crate) average_deviation_minutes: Option<f64>,
    /// Cuántas tardaron más de lo planeado.
    pub(crate) overruns: usize,
    /// Filamento total de todas las impresiones, en mm.
    pub(crate) filament_mm: f64,
    /// De ese total, el de las impresiones exitosas: lo que se produjo.
    pub(crate) produced_mm: f64,
    /// De ese total, el de las que fallaron (un máximo, ver arriba).
    pub(crate) wasted_mm: f64,
    /// Impresiones cuyo G-code no traía el filamento: no entran en los totales de material.
    pub(crate) without_filament: usize,
}

pub(crate) fn summarize(runs: &[PrintRun]) -> PrintStats {
    let total = runs.len();
    let failures = runs.iter().filter(|run| !run.succeeded).count();
    let successes = total - failures;

    let successful_minutes: i64 = runs
        .iter()
        .filter(|run| run.succeeded)
        .map(PrintRun::duration_minutes)
        .sum();

    // espera: solo el primer intento de cada pieza, y sin fechas que no cierran
    let waits: Vec<i64> = runs
        .iter()
        .filter(|run| !run.is_reprint)
        .map(PrintRun::wait_minutes)
        .filter(|wait| *wait >= 0)
        .collect();

    let deviations: Vec<i64> = runs
        .iter()
        .map(|run| run.duration_minutes() - run.scheduled_minutes())
        .collect();

    let filament = |filter: fn(&PrintRun) -> bool| -> f64 {
        sum_mm(
            runs.iter()
                .filter(|run| filter(run))
                .filter_map(|run| run.filament_mm),
        )
    };

    PrintStats {
        total,
        successes,
        failures,
        success_rate: ratio(successes as f64, total as f64),
        reprints: runs.iter().filter(|run| run.is_reprint).count(),
        average_minutes: ratio(successful_minutes as f64, successes as f64),
        average_wait_minutes: ratio(waits.iter().sum::<i64>() as f64, waits.len() as f64),
        average_deviation_minutes: ratio(
            deviations.iter().sum::<i64>() as f64,
            deviations.len() as f64,
        ),
        overruns: deviations
            .iter()
            .filter(|deviation| **deviation > 0)
            .count(),
        filament_mm: filament(|_| true),
        produced_mm: filament(|run| run.succeeded),
        wasted_mm: filament(|run| !run.succeeded),
        without_filament: runs.iter().filter(|run| run.filament_mm.is_none()).count(),
    }
}

// ---------- impresoras ----------

/// Una impresora tal como la necesitan las estadísticas.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PrinterInfo {
    pub(crate) id: i64,
    pub(crate) name: String,
    /// Las dadas de baja solo aparecen si imprimieron algo en el período.
    pub(crate) active: bool,
    /// Desde cuándo existe: antes de eso no cuenta como disponible.
    pub(crate) created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PrinterUsage {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) prints: usize,
    pub(crate) successes: usize,
    pub(crate) failures: usize,
    /// Minutos que estuvo imprimiendo.
    pub(crate) used_minutes: i64,
    pub(crate) failed_minutes: i64,
    /// Minutos del período en que existió (ver el supuesto de arriba).
    pub(crate) available_minutes: i64,
    /// `used / available`. `None` si no hubo tiempo disponible.
    pub(crate) occupancy: Option<f64>,
    /// Filamento de todas sus impresiones, en mm.
    pub(crate) filament_mm: f64,
    pub(crate) produced_mm: f64,
    pub(crate) without_filament: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BusyPeriod {
    pub(crate) printer_id: i64,
    pub(crate) start: DateTime<Utc>,
    pub(crate) end: Option<DateTime<Utc>>,
    pub(crate) failed: bool,
}

fn minutes_within(period: &BusyPeriod, from: DateTime<Utc>, to: DateTime<Utc>) -> i64 {
    let end = period.end.map_or(to, |end| end.min(to));
    (end - period.start.max(from)).num_minutes().max(0)
}

/// Uso de cada impresora entre `from` (incluido) y `to` (excluido), sin contar el futuro:
/// el tiempo disponible llega hasta `now`. Ordenadas por id.
pub(crate) fn printer_usage(
    runs: &[PrintRun],
    busy: &[BusyPeriod],
    printers: &[PrinterInfo],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Vec<PrinterUsage> {
    let mut by_printer: BTreeMap<i64, Vec<&PrintRun>> = BTreeMap::new();
    for run in runs {
        by_printer.entry(run.printer_id).or_default().push(run);
    }
    let window_end = to.min(now);

    let mut usage: Vec<PrinterUsage> = printers
        .iter()
        .filter(|printer| {
            printer.active
                || by_printer.contains_key(&printer.id)
                || busy.iter().any(|period| period.printer_id == printer.id)
        })
        .map(|printer| {
            let printer_runs = by_printer
                .get(&printer.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let window_start = from.max(printer.created_at);
            let minutes = |only_failed: bool| -> i64 {
                busy.iter()
                    .filter(|period| {
                        period.printer_id == printer.id && (period.failed || !only_failed)
                    })
                    .map(|period| minutes_within(period, window_start, window_end))
                    .sum()
            };
            let used_minutes = minutes(false);
            let available_minutes = (window_end - window_start).num_minutes().max(0);

            PrinterUsage {
                id: printer.id,
                name: printer.name.clone(),
                prints: printer_runs.len(),
                successes: printer_runs.iter().filter(|run| run.succeeded).count(),
                failures: printer_runs.iter().filter(|run| !run.succeeded).count(),
                used_minutes,
                failed_minutes: minutes(true),
                available_minutes,
                occupancy: ratio(used_minutes as f64, available_minutes as f64),
                filament_mm: sum_mm(printer_runs.iter().filter_map(|run| run.filament_mm)),
                produced_mm: sum_mm(
                    printer_runs
                        .iter()
                        .filter(|run| run.succeeded)
                        .filter_map(|run| run.filament_mm),
                ),
                without_filament: printer_runs
                    .iter()
                    .filter(|run| run.filament_mm.is_none())
                    .count(),
            }
        })
        .collect();
    usage.sort_by_key(|printer| printer.id);
    usage
}

// ---------- trabajos realizados, agrupados ----------

/// Los trabajos realizados son los intentos que terminaron bien.
fn completed(runs: &[PrintRun]) -> impl Iterator<Item = &PrintRun> {
    runs.iter().filter(|run| run.succeeded)
}

/// Trabajos realizados por tipo de usuario (según su mail), de más a menos.
pub(crate) fn jobs_by_user_type(runs: &[PrintRun]) -> Vec<(Priority, usize)> {
    let mut counts: BTreeMap<Priority, usize> = BTreeMap::new();
    for run in completed(runs) {
        *counts
            .entry(Priority::from_email(&run.requester_email))
            .or_insert(0) += 1;
    }
    let mut counts: Vec<(Priority, usize)> = counts.into_iter().collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    counts
}

/// Trabajos realizados por material, de más a menos. Sin material indicado, `NO_MATERIAL`.
pub(crate) fn jobs_by_material(runs: &[PrintRun]) -> Vec<(String, usize)> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for run in completed(runs) {
        let material = run
            .material
            .as_deref()
            .map(str::trim)
            .filter(|material| !material.is_empty())
            .map_or_else(|| NO_MATERIAL.to_string(), str::to_uppercase);
        *counts.entry(material).or_insert(0) += 1;
    }
    let mut counts: Vec<(String, usize)> = counts.into_iter().collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    counts
}

/// Cómo se agrupan los trabajos en el tiempo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Granularity {
    Day,
    Week,
    Month,
    Year,
}

impl Granularity {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text.trim().to_lowercase().as_str() {
            "day" => Some(Granularity::Day),
            "week" => Some(Granularity::Week),
            "month" => Some(Granularity::Month),
            "year" => Some(Granularity::Year),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Granularity::Day => "day",
            Granularity::Week => "week",
            Granularity::Month => "month",
            Granularity::Year => "year",
        }
    }

    /// La etiqueta del grupo al que pertenece un día: "2026-11-16", "2026-W47", "2026-11"
    /// o "2026". Las semanas son las ISO (de lunes a domingo).
    pub(crate) fn key(&self, date: NaiveDate) -> String {
        match self {
            Granularity::Day => date.format("%Y-%m-%d").to_string(),
            Granularity::Week => {
                format!("{}-W{:02}", date.iso_week().year(), date.iso_week().week())
            }
            Granularity::Month => date.format("%Y-%m").to_string(),
            Granularity::Year => date.format("%Y").to_string(),
        }
    }
}

/// Trabajos realizados por período, en orden cronológico. Los períodos sin trabajos no
/// aparecen.
pub(crate) fn jobs_per_period(runs: &[PrintRun], granularity: Granularity) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for run in completed(runs) {
        *counts
            .entry(granularity.key(run.started_at.date_naive()))
            .or_insert(0) += 1;
    }
    counts.into_iter().collect()
}

// ---------- solicitudes y piezas ----------

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RequestRow {
    pub(crate) id: i64,
    /// Cuándo se creó, en la hora del laboratorio.
    pub(crate) created_at: DateTime<Utc>,
    /// Estado actual de la solicitud.
    pub(crate) status: PrintRequestStatus,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PieceRow {
    pub(crate) print_request_id: i64,
    /// 'pendiente', 'programada', 'en_ejecucion', 'finalizada' o 'cancelada'.
    pub(crate) status: PieceStatus,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct JobCounts {
    /// Solicitudes creadas en el período.
    pub(crate) requests_received: usize,
    /// De esas solicitudes, cuántas aprobó un operador (estén o no terminadas o canceladas).
    pub(crate) approved: usize,
    /// Cuántas rechazó un operador.
    pub(crate) rejected: usize,
    pub(crate) requests_cancelled: usize,
    /// Piezas de esas solicitudes.
    pub(crate) pieces: usize,
    /// De esas piezas, cuántas ya se imprimieron.
    pub(crate) finished: usize,
    /// Cuántas piezas se cancelaron (también las de las solicitudes rechazadas).
    pub(crate) cancelled: usize,
    /// Cuántas siguen esperando o imprimiéndose.
    pub(crate) pending: usize,
}

/// Cuenta las solicitudes creadas entre `from` (incluido) y `to` (excluido), y el estado
/// actual de sus piezas.
pub(crate) fn job_counts(
    requests: &[RequestRow],
    pieces: &[PieceRow],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> JobCounts {
    let requests_in_period: Vec<&RequestRow> = requests
        .iter()
        .filter(|request| from <= request.created_at && request.created_at < to)
        .collect();
    let in_period: Vec<i64> = requests_in_period
        .iter()
        .map(|request| request.id)
        .collect();
    let with_status = |statuses: &[PrintRequestStatus]| {
        requests_in_period
            .iter()
            .filter(|request| statuses.contains(&request.status))
            .count()
    };

    let mut counts = JobCounts {
        requests_received: in_period.len(),
        approved: with_status(&[
            PrintRequestStatus::Aprobada,
            PrintRequestStatus::EnEjecucion,
            PrintRequestStatus::Finalizada,
            PrintRequestStatus::Cancelada,
        ]),
        rejected: with_status(&[PrintRequestStatus::Rechazada]),
        requests_cancelled: with_status(&[PrintRequestStatus::Cancelada]),
        pieces: 0,
        finished: 0,
        cancelled: 0,
        pending: 0,
    };
    for piece in pieces
        .iter()
        .filter(|piece| in_period.contains(&piece.print_request_id))
    {
        counts.pieces += 1;
        match piece.status {
            PieceStatus::Finalizada => counts.finished += 1,
            PieceStatus::Cancelada => counts.cancelled += 1,
            _ => counts.pending += 1,
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};

    fn at(day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, day, hour, minute, 0)
            .unwrap()
    }

    /// Un intento de la impresora 1 el lunes 16 a las 9, que duró `minutes` y estaba planeado
    /// para 60 minutos, de una solicitud creada una hora antes.
    fn run(minutes: i64, succeeded: bool) -> PrintRun {
        PrintRun {
            entry_id: 1,
            print_request_id: 1,
            piece_number: 1,
            printer_id: 1,
            started_at: at(16, 9, 0),
            finished_at: at(16, 9, 0) + Duration::minutes(minutes),
            scheduled_start: at(16, 9, 0),
            scheduled_end: at(16, 10, 0),
            succeeded,
            notes: None,
            is_reprint: false,
            filament_mm: None,
            material: None,
            requester_email: "ana@fi.uba.ar".to_string(),
            request_created_at: at(16, 8, 0),
        }
    }

    const OK: bool = true;
    const FAILED: bool = false;

    fn with(run: PrintRun, change: impl FnOnce(&mut PrintRun)) -> PrintRun {
        let mut run = run;
        change(&mut run);
        run
    }

    // ---------- resumen ----------

    #[test]
    fn nothing_printed_means_no_rates() {
        let stats = summarize(&[]);

        assert_eq!(stats.total, 0);
        assert_eq!(stats.success_rate, None);
        assert_eq!(stats.average_minutes, None);
        assert_eq!(stats.average_wait_minutes, None);
        assert_eq!(stats.average_deviation_minutes, None);
        assert_eq!(stats.filament_mm, 0.0);
        // no -0.0: se formatearía como "-0"
        assert!(stats.filament_mm.is_sign_positive() && stats.wasted_mm.is_sign_positive());
    }

    #[test]
    fn counts_rate_and_times() {
        let runs = [
            run(60, OK),
            run(120, OK),
            run(30, FAILED),
            with(run(90, OK), |r| r.is_reprint = true),
        ];

        let stats = summarize(&runs);

        assert_eq!((stats.total, stats.successes, stats.failures), (4, 3, 1));
        assert_eq!(stats.success_rate, Some(0.75));
        // el promedio es de las exitosas: (60 + 120 + 90) / 3
        assert_eq!(stats.average_minutes, Some(90.0));
        assert_eq!(stats.reprints, 1);
    }

    #[test]
    fn deviation_compares_real_against_planned() {
        // planeado 60: reales 90 (+30), 100 (+40) y 50 (-10)
        let runs = [run(90, OK), run(100, OK), run(50, OK)];

        let stats = summarize(&runs);

        assert_eq!(stats.overruns, 2);
        assert_eq!(stats.average_deviation_minutes, Some(20.0));
    }

    #[test]
    fn waiting_time_counts_only_first_attempts_with_sane_dates() {
        let runs = [
            run(30, OK),                                                 // esperó 60
            with(run(30, OK), |r| r.request_created_at = at(16, 7, 0)),  // esperó 120
            with(run(30, OK), |r| r.is_reprint = true), // una reimpresión no cuenta
            with(run(30, OK), |r| r.request_created_at = at(16, 12, 0)), // empezó antes de existir
        ];

        assert_eq!(summarize(&runs).average_wait_minutes, Some(90.0));
        assert_eq!(summarize(&runs[2..3]).average_wait_minutes, None);
    }

    // ---------- material ----------

    #[test]
    fn filament_is_split_between_produced_and_wasted() {
        let runs = [
            with(run(60, OK), |r| r.filament_mm = Some(1000.0)),
            with(run(60, OK), |r| r.filament_mm = Some(500.0)),
            with(run(20, FAILED), |r| r.filament_mm = Some(300.0)),
            run(60, OK), // el G-code no traía el dato
        ];

        let stats = summarize(&runs);

        assert_eq!(stats.filament_mm, 1800.0);
        assert_eq!(stats.produced_mm, 1500.0);
        assert_eq!(stats.wasted_mm, 300.0);
        assert_eq!(stats.without_filament, 1);
    }

    #[test]
    fn a_meter_of_pla_weighs_about_three_grams() {
        let grams = grams_from_mm(1000.0);

        assert!((grams - 2.982).abs() < 0.01, "got {grams}");
        assert_eq!(grams_from_mm(0.0), 0.0);
        // un carrete de 1 kg tiene unos 335 m
        assert!((grams_from_mm(335_000.0) - 1000.0).abs() < 10.0);
    }

    // ---------- impresoras ----------

    fn printer(id: i64, active: bool, created_at: DateTime<Utc>) -> PrinterInfo {
        PrinterInfo {
            id,
            name: format!("Impresora {id}"),
            active,
            created_at,
        }
    }

    fn on_printer(
        printer_id: i64,
        minutes: i64,
        succeeded: bool,
        filament: Option<f64>,
    ) -> PrintRun {
        with(run(minutes, succeeded), |r| {
            r.printer_id = printer_id;
            r.filament_mm = filament;
        })
    }

    fn busy_of(runs: &[PrintRun]) -> Vec<BusyPeriod> {
        runs.iter()
            .map(|run| BusyPeriod {
                printer_id: run.printer_id,
                start: run.started_at,
                end: Some(run.finished_at),
                failed: !run.succeeded,
            })
            .collect()
    }

    #[test]
    fn usage_is_minutes_used_over_minutes_available() {
        // el lunes 16 completo (24 h = 1440 min), todo en el pasado
        let from = at(16, 0, 0);
        let to = at(17, 0, 0);
        let now = at(20, 0, 0);
        let printers = [printer(1, true, at(1, 0, 0)), printer(2, true, at(1, 0, 0))];
        let runs = [
            on_printer(1, 180, OK, Some(1000.0)),
            on_printer(1, 60, FAILED, Some(500.0)),
            on_printer(2, 720, OK, None),
        ];

        let usage = printer_usage(&runs, &busy_of(&runs), &printers, from, to, now);

        assert_eq!(usage.len(), 2);
        assert_eq!(usage[0].id, 1);
        assert_eq!(
            (usage[0].prints, usage[0].successes, usage[0].failures),
            (2, 1, 1)
        );
        assert_eq!(usage[0].used_minutes, 240);
        assert_eq!(usage[0].available_minutes, 1440);
        assert_eq!(usage[0].occupancy, Some(240.0 / 1440.0));
        assert_eq!(
            (usage[0].filament_mm, usage[0].produced_mm),
            (1500.0, 1000.0)
        );
        assert_eq!(usage[1].occupancy, Some(0.5));
        assert_eq!(usage[1].without_filament, 1);
    }

    #[test]
    fn available_time_does_not_count_the_future_or_before_the_printer_existed() {
        let from = at(16, 0, 0);
        let to = at(18, 0, 0); // el período llega hasta el 18...
        let now = at(16, 12, 0); // ...pero ahora es el 16 a las 12
        let printers = [
            printer(1, true, at(1, 0, 0)),
            printer(2, true, at(16, 6, 0)), // se creó el 16 a las 6
        ];

        let usage = printer_usage(&[], &[], &printers, from, to, now);

        assert_eq!(usage[0].available_minutes, 12 * 60);
        assert_eq!(usage[1].available_minutes, 6 * 60);
        assert_eq!(usage[0].occupancy, Some(0.0));
    }

    #[test]
    fn a_period_in_the_future_has_no_availability_and_no_occupancy() {
        let printers = [printer(1, true, at(1, 0, 0))];

        let usage = printer_usage(
            &[],
            &[],
            &printers,
            at(20, 0, 0),
            at(21, 0, 0),
            at(16, 0, 0),
        );

        assert_eq!(usage[0].available_minutes, 0);
        assert_eq!(usage[0].occupancy, None);
    }

    #[test]
    fn inactive_printers_only_show_up_if_they_printed() {
        let printers = [
            printer(1, true, at(1, 0, 0)),
            printer(2, false, at(1, 0, 0)),
            printer(3, false, at(1, 0, 0)),
        ];
        let runs = [on_printer(3, 60, OK, None)];

        let usage = printer_usage(
            &runs,
            &busy_of(&runs),
            &printers,
            at(16, 0, 0),
            at(17, 0, 0),
            at(20, 0, 0),
        );

        let ids: Vec<i64> = usage.iter().map(|printer| printer.id).collect();
        assert_eq!(ids, vec![1, 3]);
    }

    #[test]
    fn a_print_that_crosses_days_splits_its_hours_between_them() {
        let printers = [printer(1, true, at(1, 0, 0))];
        let busy = [BusyPeriod {
            printer_id: 1,
            start: at(16, 21, 0),
            end: Some(at(17, 21, 0)),
            failed: false,
        }];
        let used =
            |from, to| printer_usage(&[], &busy, &printers, from, to, at(20, 0, 0))[0].used_minutes;

        assert_eq!(used(at(16, 0, 0), at(17, 0, 0)), 3 * 60);
        assert_eq!(used(at(17, 0, 0), at(18, 0, 0)), 21 * 60);
        assert_eq!(used(at(16, 0, 0), at(18, 0, 0)), 24 * 60);
        assert_eq!(used(at(18, 0, 0), at(19, 0, 0)), 0);
    }

    #[test]
    fn failed_minutes_are_also_split_between_periods() {
        let printers = [printer(1, true, at(1, 0, 0))];
        let busy = [
            BusyPeriod {
                printer_id: 1,
                start: at(16, 14, 0),
                end: Some(at(16, 17, 0)),
                failed: false,
            },
            BusyPeriod {
                printer_id: 1,
                start: at(16, 22, 0),
                end: Some(at(17, 2, 0)),
                failed: true,
            },
        ];
        let usage =
            |from, to| printer_usage(&[], &busy, &printers, from, to, at(20, 0, 0))[0].clone();

        let monday = usage(at(16, 0, 0), at(17, 0, 0));
        let tuesday = usage(at(17, 0, 0), at(18, 0, 0));

        assert_eq!(
            (monday.used_minutes, monday.failed_minutes),
            (5 * 60, 2 * 60)
        );
        assert_eq!(
            (tuesday.used_minutes, tuesday.failed_minutes),
            (2 * 60, 2 * 60)
        );
    }

    #[test]
    fn a_print_in_progress_counts_until_now() {
        let printers = [printer(1, true, at(1, 0, 0))];
        let busy = [BusyPeriod {
            printer_id: 1,
            start: at(16, 14, 0),
            end: None,
            failed: false,
        }];

        let usage = printer_usage(
            &[],
            &busy,
            &printers,
            at(16, 0, 0),
            at(17, 0, 0),
            at(16, 18, 0),
        );

        assert_eq!(usage[0].used_minutes, 4 * 60);
        assert_eq!(usage[0].available_minutes, 18 * 60);
        assert_eq!(usage[0].prints, 0);
    }

    // ---------- agrupaciones ----------

    #[test]
    fn jobs_by_user_type_count_only_completed_jobs() {
        let runs = [
            run(10, OK),
            run(10, OK),
            run(10, FAILED), // no cuenta: falló
            with(run(10, OK), |r| r.requester_email = "x@uba.ar".to_string()),
            with(run(10, OK), |r| {
                r.requester_email = "x@gmail.com".to_string()
            }),
            with(run(10, OK), |r| {
                r.requester_email = "y@gmail.com".to_string()
            }),
        ];

        assert_eq!(
            jobs_by_user_type(&runs),
            vec![
                (Priority::Fiuba, 2),
                (Priority::External, 2),
                (Priority::Uba, 1)
            ]
        );
    }

    #[test]
    fn jobs_by_material_groups_case_insensitively() {
        let material =
            |name: Option<&str>| with(run(10, OK), |r| r.material = name.map(String::from));
        let runs = [
            material(Some("PLA")),
            material(Some("pla")),
            material(Some(" PETG ")),
            material(None),
            material(Some("   ")),
            with(run(10, FAILED), |r| r.material = Some("ABS".to_string())),
        ];

        assert_eq!(
            jobs_by_material(&runs),
            vec![
                ("PLA".to_string(), 2),
                (NO_MATERIAL.to_string(), 2),
                ("PETG".to_string(), 1)
            ]
        );
    }

    #[test]
    fn granularity_keys() {
        let monday = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let sunday = NaiveDate::from_ymd_opt(2026, 11, 22).unwrap();
        let new_year = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap(); // todavía es la semana 53 de 2026

        assert_eq!(Granularity::Day.key(monday), "2026-11-16");
        assert_eq!(Granularity::Week.key(monday), "2026-W47");
        assert_eq!(Granularity::Week.key(sunday), "2026-W47");
        assert_eq!(Granularity::Week.key(new_year), "2026-W53");
        assert_eq!(Granularity::Month.key(monday), "2026-11");
        assert_eq!(Granularity::Year.key(monday), "2026");
        assert_eq!(Granularity::parse(" Week "), Some(Granularity::Week));
        assert_eq!(Granularity::parse("hora"), None);
        assert_eq!(Granularity::Month.as_str(), "month");
    }

    #[test]
    fn jobs_per_period_are_chronological_and_skip_failures() {
        let on = |day: u32, succeeded: bool| {
            with(run(10, succeeded), |r| {
                r.started_at = at(day, 9, 0);
                r.finished_at = at(day, 10, 0);
            })
        };
        let runs = [
            on(17, OK),
            on(16, OK),
            on(16, OK),
            on(16, FAILED),
            on(23, OK),
        ];

        assert_eq!(
            jobs_per_period(&runs, Granularity::Day),
            vec![
                ("2026-11-16".to_string(), 2),
                ("2026-11-17".to_string(), 1),
                ("2026-11-23".to_string(), 1)
            ]
        );
        assert_eq!(
            jobs_per_period(&runs, Granularity::Week),
            vec![("2026-W47".to_string(), 3), ("2026-W48".to_string(), 1)]
        );
        assert_eq!(
            jobs_per_period(&runs, Granularity::Year),
            vec![("2026".to_string(), 4)]
        );
        assert!(jobs_per_period(&[], Granularity::Day).is_empty());
    }

    // ---------- solicitudes ----------

    #[test]
    fn job_counts_only_look_at_requests_of_the_period() {
        let request = |id: i64, created_at: DateTime<Utc>, status: PrintRequestStatus| RequestRow {
            id,
            created_at,
            status,
        };
        let requests = [
            request(1, at(16, 8, 0), PrintRequestStatus::Finalizada),
            request(2, at(17, 8, 0), PrintRequestStatus::EnEjecucion),
            request(5, at(17, 9, 0), PrintRequestStatus::Rechazada),
            request(6, at(17, 10, 0), PrintRequestStatus::Pendiente),
            request(7, at(17, 11, 0), PrintRequestStatus::Cancelada),
            request(3, at(18, 0, 0), PrintRequestStatus::Aprobada), // el límite final no entra
            request(4, at(10, 8, 0), PrintRequestStatus::Rechazada), // antes del período
        ];
        let piece = |request: i64, status: PieceStatus| PieceRow {
            print_request_id: request,
            status,
        };
        let pieces = [
            piece(1, PieceStatus::Finalizada),
            piece(1, PieceStatus::Cancelada),
            piece(2, PieceStatus::Pendiente),
            piece(2, PieceStatus::Programada),
            piece(2, PieceStatus::EnEjecucion),
            piece(3, PieceStatus::Finalizada),
            piece(4, PieceStatus::Finalizada),
            piece(7, PieceStatus::Cancelada),
        ];

        let counts = job_counts(&requests, &pieces, at(16, 0, 0), at(18, 0, 0));

        assert_eq!(
            counts,
            JobCounts {
                requests_received: 5,
                approved: 3,
                rejected: 1,
                requests_cancelled: 1,
                pieces: 6,
                finished: 1,
                cancelled: 2,
                pending: 3
            }
        );
        assert_eq!(
            job_counts(&[], &[], at(16, 0, 0), at(18, 0, 0)).requests_received,
            0
        );
    }
}
