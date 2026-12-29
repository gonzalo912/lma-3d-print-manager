//! Ruta de las estadísticas: `GET /api/v1/stats`. Quién puede usarla se controla en
//! router.rs; el cálculo está en service/stats_service.rs.

use chrono::{Datelike, Duration, NaiveDate};

use crate::db::Database;
use crate::models::print_stats::{Granularity, grams_from_mm};
use crate::models::stats_report::StatsReport;
use crate::server::http::{Request, json_response, parse_form};
use crate::service::agenda_service::lab_now;
use crate::service::stats_service::build_report;
use crate::utils::error::ApplicationError;
use crate::utils::json::json_escape;

pub(crate) const STATS_PATH: &str = "/api/v1/stats";

const DATE_FORMAT: &str = "%Y-%m-%d";
/// Hasta cuántos días se agrupa por día por defecto; más que eso, por mes.
const MAX_DAYS_GROUPED_BY_DAY: i64 = 62;
const DEFAULT_DAYS: i64 = 30;

fn bad_request(reason: &str) -> ApplicationError {
    ApplicationError::BadRequest(reason.to_string())
}

fn date(value: Option<&String>, field: &str) -> Result<Option<NaiveDate>, ApplicationError> {
    match value
        .map(|text| text.trim())
        .filter(|text| !text.is_empty())
    {
        None => Ok(None),
        Some(text) => NaiveDate::parse_from_str(text, DATE_FORMAT)
            .map(Some)
            .map_err(|_| bad_request(&format!("'{field}' debe tener el formato AAAA-MM-DD"))),
    }
}

/// El período de un atajo, siempre hasta hoy: `today`, `week` (desde el lunes), `month`
/// (desde el día 1) o `year` (desde el 1 de enero).
fn preset(name: &str, today: NaiveDate) -> Result<(NaiveDate, NaiveDate), ApplicationError> {
    let from = match name {
        "today" => today,
        "week" => today - Duration::days(today.weekday().num_days_from_monday() as i64),
        "month" => today.with_day(1).unwrap_or(today),
        "year" => today.with_ordinal(1).unwrap_or(today),
        _ => return Err(bad_request("'period' debe ser today, week, month o year")),
    };
    Ok((from, today))
}

/// `GET /api/v1/stats`, con el período como `from=AAAA-MM-DD&to=AAAA-MM-DD` (los dos días
/// incluidos) o con el atajo `period=today|week|month|year`. Sin nada, los últimos 30 días.
/// `group=day|week|month|year` elige cómo se agrupan los trabajos realizados.
pub(crate) fn get_stats(
    request: &Request,
    database: &Database,
) -> Result<String, ApplicationError> {
    let query = parse_form(&request.query);
    let now = lab_now();
    let today = now.date_naive();

    let (from, to) = match query
        .get("period")
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
    {
        Some(name) => preset(name, today)?,
        None => {
            let to = date(query.get("to"), "to")?.unwrap_or(today);
            let from =
                date(query.get("from"), "from")?.unwrap_or(to - Duration::days(DEFAULT_DAYS - 1));
            (from, to)
        }
    };

    let granularity = match query
        .get("group")
        .map(|group| group.trim())
        .filter(|group| !group.is_empty())
    {
        Some(group) => Granularity::parse(group)
            .ok_or_else(|| bad_request("'group' debe ser day, week, month o year"))?,
        None if (to - from).num_days() < MAX_DAYS_GROUPED_BY_DAY => Granularity::Day,
        None => Granularity::Month,
    };

    let report = build_report(database, from, to, granularity, now)?;
    Ok(json_response(200, &stats_report_to_json(&report)))
}

// ── Serialización de transporte (movida desde src/models/stats_report.rs) ──

fn stats_report_to_json(report: &StatsReport) -> String {
    let jobs = &report.jobs;
    let prints = &report.prints;
    format!(
        "{{\"from\":\"{}\",\"to\":\"{}\",\"group\":\"{}\",\
         \"requests\":{{\"received\":{},\"approved\":{},\"rejected\":{},\"requests_cancelled\":{},\"pieces\":{},\"finished\":{},\"cancelled\":{},\"pending\":{}}},\
         \"prints\":{{\"total\":{},\"successes\":{},\"failures\":{},\"success_rate\":{},\"reprints\":{},\
         \"total_hours\":{},\"failed_hours\":{},\"average_minutes\":{},\"average_wait_minutes\":{},\
         \"average_deviation_minutes\":{},\"overruns\":{}}},\
         \"material\":{{\"filament_mm\":{},\"filament_grams\":{},\"produced_grams\":{},\
         \"wasted_grams\":{},\"prints_without_data\":{}}},\
         \"printers\":{},\"by_user_type\":{},\"by_material\":{},\"per_period\":{}}}",
        report.from.format("%Y-%m-%d"),
        report.to.format("%Y-%m-%d"),
        report.granularity.as_str(),
        jobs.requests_received,
        jobs.approved,
        jobs.rejected,
        jobs.requests_cancelled,
        jobs.pieces,
        jobs.finished,
        jobs.cancelled,
        jobs.pending,
        prints.total,
        prints.successes,
        prints.failures,
        number(prints.success_rate),
        prints.reprints,
        minutes_to_hours(
            report
                .printers
                .iter()
                .map(|printer| printer.used_minutes)
                .sum()
        ),
        minutes_to_hours(
            report
                .printers
                .iter()
                .map(|printer| printer.failed_minutes)
                .sum()
        ),
        number(prints.average_minutes),
        number(prints.average_wait_minutes),
        number(prints.average_deviation_minutes),
        prints.overruns,
        prints.filament_mm,
        grams(prints.filament_mm),
        grams(prints.produced_mm),
        grams(prints.wasted_mm),
        prints.without_filament,
        array(&report.printers, |printer| {
            format!(
                "{{\"id\":{},\"name\":\"{}\",\"prints\":{},\"successes\":{},\"failures\":{},\
                 \"used_hours\":{},\"available_hours\":{},\"occupancy\":{},\"filament_mm\":{},\
                 \"filament_grams\":{},\"produced_grams\":{},\"prints_without_data\":{}}}",
                printer.id,
                json_escape(&printer.name),
                printer.prints,
                printer.successes,
                printer.failures,
                minutes_to_hours(printer.used_minutes),
                minutes_to_hours(printer.available_minutes),
                number(printer.occupancy),
                printer.filament_mm,
                grams(printer.filament_mm),
                grams(printer.produced_mm),
                printer.without_filament,
            )
        }),
        array(&report.by_user_type, |(priority, count)| {
            format!("{{\"type\":\"{}\",\"jobs\":{}}}", priority.as_str(), count)
        }),
        array(&report.by_material, |(material, count)| {
            format!(
                "{{\"material\":\"{}\",\"jobs\":{}}}",
                json_escape(material),
                count
            )
        }),
        array(&report.per_period, |(label, count)| {
            format!(
                "{{\"label\":\"{}\",\"jobs\":{}}}",
                json_escape(label),
                count
            )
        }),
    )
}

fn minutes_to_hours(minutes: i64) -> f64 {
    (minutes as f64 / 60.0 * 100.0).round() / 100.0
}

fn number(value: Option<f64>) -> String {
    value.map_or_else(|| "null".to_string(), |number| format!("{number}"))
}

/// Gramos con un decimal: son una estimación, no tiene sentido mostrar más.
fn grams(millimeters: f64) -> f64 {
    (grams_from_mm(millimeters) * 10.0).round() / 10.0 + 0.0
}

fn array<T>(items: &[T], to_json: impl Fn(&T) -> String) -> String {
    let items: Vec<String> = items.iter().map(to_json).collect();
    format!("[{}]", items.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::router::test_support::{body_text, send, session_for, status};
    use crate::db::test_support::test_database;
    use crate::models::print_stats::{JobCounts, PrinterUsage};
    use crate::models::scheduler::Priority;
    use crate::models::user::Role;

    fn day(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    #[test]
    fn the_presets_run_up_to_today() {
        let wednesday = day(2026, 11, 18);

        assert_eq!(preset("today", wednesday).unwrap(), (wednesday, wednesday));
        assert_eq!(
            preset("week", wednesday).unwrap(),
            (day(2026, 11, 16), wednesday)
        );
        assert_eq!(
            preset("month", wednesday).unwrap(),
            (day(2026, 11, 1), wednesday)
        );
        assert_eq!(
            preset("year", wednesday).unwrap(),
            (day(2026, 1, 1), wednesday)
        );
        // un lunes, la semana es solo ese día
        assert_eq!(
            preset("week", day(2026, 11, 16)).unwrap().0,
            day(2026, 11, 16)
        );
        assert!(matches!(
            preset("siglo", wednesday),
            Err(ApplicationError::BadRequest(_))
        ));
    }

    #[test]
    fn it_answers_to_operators_only() {
        let database = test_database();
        let token = session_for(&database, Role::Operador, "jperez");

        assert_eq!(status(&send(&database, "GET", STATS_PATH, None, "")), 401);
        let response = send(&database, "GET", STATS_PATH, Some(&token), "");

        assert_eq!(status(&response), 200);
        let body = body_text(&response);
        assert!(body.contains("\"requests\":{\"received\":0"), "{body}");
        assert!(body.contains("\"prints\":{\"total\":0"), "{body}");
        assert!(body.contains("\"printers\":[{\"id\":1,"), "{body}");
    }

    #[test]
    fn the_query_picks_the_period_and_the_grouping() {
        let database = test_database();
        let token = session_for(&database, Role::Operador, "jperez");
        let get = |query: &str| {
            send(
                &database,
                "GET",
                &format!("{STATS_PATH}?{query}"),
                Some(&token),
                "",
            )
        };

        let custom = body_text(&get("from=2030-01-01&to=2030-01-31&group=week"));
        let long_period = body_text(&get("from=2030-01-01&to=2030-12-31"));
        let preset = body_text(&get("period=year"));

        assert!(
            custom.contains("\"from\":\"2030-01-01\",\"to\":\"2030-01-31\",\"group\":\"week\""),
            "{custom}"
        );
        // más de dos meses: por mes
        assert!(long_period.contains("\"group\":\"month\""), "{long_period}");
        assert!(preset.contains("-01-01\""), "{preset}");
    }

    #[test]
    fn bad_queries_are_a_bad_request() {
        let database = test_database();
        let token = session_for(&database, Role::Operador, "jperez");

        for query in [
            "from=ayer",
            "to=2030-13-45",
            "from=2030-02-01&to=2030-01-01",
            "from=2020-01-01&to=2030-01-01",
            "group=hora",
            "period=siglo",
        ] {
            let response = send(
                &database,
                "GET",
                &format!("{STATS_PATH}?{query}"),
                Some(&token),
                "",
            );

            assert_eq!(status(&response), 400, "query: {query}");
        }
    }

    fn report() -> StatsReport {
        StatsReport {
            from: NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(),
            to: NaiveDate::from_ymd_opt(2026, 11, 30).unwrap(),
            granularity: Granularity::Week,
            jobs: JobCounts {
                requests_received: 5,
                approved: 3,
                rejected: 1,
                requests_cancelled: 1,
                pieces: 7,
                finished: 4,
                cancelled: 1,
                pending: 2,
            },
            prints: crate::models::print_stats::summarize(&[]),
            printers: vec![PrinterUsage {
                id: 1,
                name: "Impresora \"1\"".to_string(),
                prints: 3,
                successes: 2,
                failures: 1,
                used_minutes: 150,
                failed_minutes: 30,
                available_minutes: 600,
                occupancy: Some(0.25),
                filament_mm: 335_000.0,
                produced_mm: 0.0,
                without_filament: 1,
            }],
            by_user_type: vec![(Priority::Fiuba, 3)],
            by_material: vec![("PLA".to_string(), 3)],
            per_period: vec![("2026-W47".to_string(), 3)],
        }
    }

    #[test]
    fn the_json_has_every_section() {
        let json = stats_report_to_json(&report());

        assert!(
            json.starts_with("{\"from\":\"2026-11-01\",\"to\":\"2026-11-30\",\"group\":\"week\",")
        );
        assert!(json.contains("\"requests\":{\"received\":5,\"approved\":3,\"rejected\":1,\"requests_cancelled\":1,\"pieces\":7,\"finished\":4,\"cancelled\":1,\"pending\":2}"));
        assert!(json.contains("\"success_rate\":null"));
        assert!(
            json.contains("\"total_hours\":2.5,\"failed_hours\":0.5,"),
            "{json}"
        );
        assert!(json.contains(
            "\"printers\":[{\"id\":1,\"name\":\"Impresora \\\"1\\\"\",\"prints\":3,\"successes\":2,\"failures\":1,\
             \"used_hours\":2.5,\"available_hours\":10,\"occupancy\":0.25,\"filament_mm\":335000,\
             \"filament_grams\":999.2,"
        ), "{json}");
        assert!(json.contains("\"by_user_type\":[{\"type\":\"fiuba\",\"jobs\":3}]"));
        assert!(json.contains("\"by_material\":[{\"material\":\"PLA\",\"jobs\":3}]"));
        assert!(json.ends_with("\"per_period\":[{\"label\":\"2026-W47\",\"jobs\":3}]}"));
    }
}
