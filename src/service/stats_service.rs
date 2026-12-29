//! Arma el informe de estadísticas de un período leyendo la agenda y calculando con
//! `models::print_stats`.

use chrono::{DateTime, Duration, NaiveDate, Utc};

use crate::db::Database;
use crate::models::print_stats::{
    Granularity, job_counts, jobs_by_material, jobs_by_user_type, jobs_per_period, printer_usage,
    summarize,
};
use crate::models::scheduler::agenda_time::format_agenda_date_time;
use crate::models::stats_report::StatsReport;
use crate::utils::error::ApplicationError;

/// El período más largo que se puede consultar, en días.
pub(crate) const MAX_PERIOD_DAYS: i64 = 366;

fn midnight(day: NaiveDate) -> DateTime<Utc> {
    day.and_time(chrono::NaiveTime::MIN).and_utc()
}

/// Las estadísticas entre `from` y `to` (los dos días incluidos). `now` es la hora del
/// laboratorio: el tiempo disponible de las impresoras no cuenta el futuro.
pub(crate) fn build_report(
    database: &Database,
    from: NaiveDate,
    to: NaiveDate,
    granularity: Granularity,
    now: DateTime<Utc>,
) -> Result<StatsReport, ApplicationError> {
    if from > to {
        return Err(ApplicationError::BadRequest(
            "'from' no puede ser posterior a 'to'".to_string(),
        ));
    }
    if (to - from).num_days() >= MAX_PERIOD_DAYS {
        return Err(ApplicationError::BadRequest(format!(
            "el período no puede superar los {MAX_PERIOD_DAYS} días"
        )));
    }

    let start = midnight(from);
    let end = midnight(to + Duration::days(1));

    let (start_text, end_text) = (format_agenda_date_time(start), format_agenda_date_time(end));
    let runs = database.list_print_runs(&start_text, &end_text)?;
    let busy = database.list_busy_periods(&start_text, &end_text)?;
    let requests = database.list_requests_for_stats()?;
    let pieces = database.list_pieces_for_stats()?;
    let printers = database.list_printers_for_stats()?;

    Ok(StatsReport {
        from,
        to,
        granularity,
        jobs: job_counts(&requests, &pieces, start, end),
        prints: summarize(&runs),
        printers: printer_usage(&runs, &busy, &printers, start, end, now),
        by_user_type: jobs_by_user_type(&runs),
        by_material: jobs_by_material(&runs),
        per_period: jobs_per_period(&runs, granularity),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::{test_database, unknown_parameters};
    use crate::models::print_file::FileKey;
    use crate::models::print_request::{NewPrintFile, NewPrintRequest};
    use crate::models::scheduler::LabHours;
    use crate::models::scheduler::agenda_time::parse_agenda_date_time;
    use crate::service::agenda_operations;
    use crate::slicer::gcode_info::read_gcode;

    fn monday(hour: u32, minute: u32) -> DateTime<Utc> {
        parse_agenda_date_time(&format!("2030-01-07T{hour:02}:{minute:02}")).unwrap()
    }

    fn day(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2030, 1, day).unwrap()
    }

    fn approved_request(database: &Database, email: &str, minutes: u32, filament_mm: u32) -> i64 {
        let (request, _, _) = database
            .create_print_request_with_files(
                &NewPrintRequest {
                    name: "Ana".to_string(),
                    email: email.to_string(),
                    description: "Pieza".to_string(),
                    parameters: unknown_parameters(),
                },
                &[NewPrintFile {
                    file_name: "pieza.stl".to_string(),
                    bytes: b"solid pieza".to_vec(),
                    copies: 1,
                }],
            )
            .unwrap();
        let gcode = format!(
            ";TIME:{}\n; filament used [mm] = {filament_mm}\n",
            minutes * 60
        );
        agenda_operations::save_sliced_gcode(
            database,
            FileKey {
                print_request_id: request.id,
                file_number: 1,
            },
            &read_gcode(&gcode),
        )
        .unwrap();
        agenda_operations::approve(database, request.id, None).unwrap();
        request.id
    }

    /// Dos solicitudes: una impresa bien (2 h) y otra que falló (30 min).
    /// Las dos arrancan el lunes 7 de enero de 2030 a las 13.
    fn scenario(database: &Database) {
        approved_request(database, "ana@fi.uba.ar", 60, 3000);
        approved_request(database, "beto@gmail.com", 60, 1000);
        agenda_operations::plan_suggestions(database, monday(13, 0), &LabHours::standard())
            .unwrap();
        let entries = database
            .list_agenda("2000-01-01T00:00", "2100-01-01T00:00")
            .unwrap();
        for entry in &entries {
            agenda_operations::confirm_entry(database, entry.id).unwrap();
        }
        agenda_operations::start_due_entries(database, monday(13, 0)).unwrap();
        // son dos impresoras: cada pieza arrancó en la suya
        agenda_operations::finish_entry(database, entries[0].id, true, None, monday(15, 0))
            .unwrap();
        agenda_operations::finish_entry(database, entries[1].id, false, None, monday(13, 30))
            .unwrap();
    }

    #[test]
    fn the_report_adds_everything_up() {
        let database = test_database();
        scenario(&database);

        let report =
            build_report(&database, day(7), day(7), Granularity::Day, monday(23, 59)).unwrap();

        assert_eq!(report.prints.total, 2);
        assert_eq!((report.prints.successes, report.prints.failures), (1, 1));
        assert_eq!(report.prints.success_rate, Some(0.5));
        assert_eq!(report.prints.filament_mm, 4000.0);
        assert_eq!(report.prints.produced_mm, 3000.0);
        assert_eq!(report.prints.wasted_mm, 1000.0);
        assert_eq!(report.per_period, vec![("2030-01-07".to_string(), 1)]);
        assert_eq!(report.by_user_type.len(), 1); // solo cuenta el trabajo que salió bien
        assert_eq!(report.jobs.requests_received, 0); // las solicitudes se crearon hoy, no en 2030
        let used: i64 = report
            .printers
            .iter()
            .map(|printer| printer.used_minutes)
            .sum();
        assert_eq!(used, 150);
        let failed: i64 = report
            .printers
            .iter()
            .map(|printer| printer.failed_minutes)
            .sum();
        assert_eq!(failed, 30);
        // cada impresora tuvo todo el día disponible, menos el futuro: 2030-01-07 de 00:00 a 23:59
        assert!(
            report
                .printers
                .iter()
                .all(|printer| printer.available_minutes == 23 * 60 + 59)
        );
    }

    #[test]
    fn a_period_without_prints_still_lists_the_printers() {
        let database = test_database();
        scenario(&database);

        let report = build_report(
            &database,
            day(8),
            day(9),
            Granularity::Day,
            monday(23, 59) + Duration::days(5),
        )
        .unwrap();

        assert_eq!(report.prints.total, 0);
        assert_eq!(report.printers.len(), 2);
        assert!(
            report
                .printers
                .iter()
                .all(|printer| printer.used_minutes == 0 && printer.occupancy == Some(0.0))
        );
        assert!(report.per_period.is_empty());
    }

    #[test]
    fn requests_are_counted_by_the_day_they_were_created() {
        let database = test_database();
        approved_request(&database, "ana@fi.uba.ar", 60, 1000);
        let today = Utc::now().date_naive();

        let report = build_report(
            &database,
            today - Duration::days(1),
            today + Duration::days(1),
            Granularity::Day,
            Utc::now(),
        )
        .unwrap();

        assert_eq!(report.jobs.requests_received, 1);
        assert_eq!((report.jobs.pieces, report.jobs.pending), (1, 1));
        assert_eq!(report.prints.total, 0);
    }

    #[test]
    fn bad_periods_are_rejected() {
        let database = test_database();

        let backwards = build_report(&database, day(9), day(7), Granularity::Day, monday(0, 0));
        let too_long = build_report(
            &database,
            day(1),
            day(1) + Duration::days(MAX_PERIOD_DAYS),
            Granularity::Month,
            monday(0, 0),
        );
        let one_year = build_report(
            &database,
            day(1),
            day(1) + Duration::days(MAX_PERIOD_DAYS - 1),
            Granularity::Month,
            monday(0, 0),
        );

        assert!(matches!(backwards, Err(ApplicationError::BadRequest(_))));
        assert!(matches!(too_long, Err(ApplicationError::BadRequest(_))));
        assert!(one_year.is_ok());
    }
}
