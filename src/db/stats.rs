//! Lecturas para las estadísticas: los intentos de impresión terminados, con lo que hace
//! falta de su solicitud, y las listas de solicitudes, piezas e impresoras.

use chrono::{DateTime, Local, NaiveDateTime, Utc};

use super::Database;
use crate::models::print_run::PrintRun;
use crate::models::print_stats::{BusyPeriod, PieceRow, PrinterInfo, RequestRow};
use crate::models::scheduler::agenda_time::parse_agenda_date_time;
use crate::models::status::{PieceStatus, PrintRequestStatus};
use crate::utils::error::ApplicationError;

/// (id, solicitud, pieza, impresora, inicio real, fin real, turno desde, turno hasta,
///  salió bien, notas, es reimpresión, filamento, material, mail, solicitud creada)
type RunRow = (
    i64,
    i64,
    i64,
    i64,
    String,
    String,
    String,
    String,
    bool,
    Option<String>,
    bool,
    Option<f64>,
    Option<String>,
    String,
    String,
);

/// Los intentos terminados que empezaron en `[from, to)` (formato de la agenda). Si un
/// intento no tiene hora real (terminó antes de que se registrara), se usa la del turno.
const RUNS_SQL: &str = "SELECT e.id, e.print_request_id, e.piece_number, e.printer_id, \
        COALESCE(e.started_at, e.start_at), COALESCE(e.finished_at, e.end_at), e.start_at, e.end_at, \
        e.result = 'finalizada', e.notes, \
        EXISTS (SELECT 1 FROM agenda_entries o \
                WHERE o.print_request_id = e.print_request_id AND o.piece_number = e.piece_number \
                  AND o.id < e.id AND o.result = 'fallida'), \
        COALESCE(e.filament_mm, f.filament_mm), COALESCE(r.material_updated, r.material), \
        r.email, r.created_at \
     FROM agenda_entries e \
     JOIN pieces p ON p.print_request_id = e.print_request_id AND p.piece_number = e.piece_number \
     JOIN print_files f ON f.print_request_id = p.print_request_id AND f.file_number = p.file_number \
     JOIN print_requests r ON r.id = e.print_request_id \
     WHERE e.result IN ('finalizada', 'fallida') \
       AND COALESCE(e.started_at, e.start_at) >= $1 AND COALESCE(e.started_at, e.start_at) < $2 \
     ORDER BY COALESCE(e.started_at, e.start_at), e.id";

const BUSY_SQL: &str = "SELECT e.printer_id, COALESCE(e.started_at, e.start_at), \
        CASE WHEN e.result IS NULL THEN NULL ELSE COALESCE(e.finished_at, e.end_at) END, \
        e.result IS NOT DISTINCT FROM 'fallida' \
     FROM agenda_entries e \
     JOIN pieces p ON p.print_request_id = e.print_request_id AND p.piece_number = e.piece_number \
     WHERE (e.result IN ('finalizada', 'fallida') OR (e.result IS NULL AND p.status = 'en_ejecucion')) \
       AND COALESCE(e.started_at, e.start_at) < $2 \
       AND (e.result IS NULL OR COALESCE(e.finished_at, e.end_at) > $1)";

fn invalid_date(text: &str) -> ApplicationError {
    ApplicationError::InternalServerError(format!("fecha inválida en la base: {text}"))
}

fn agenda_time(text: &str) -> Result<DateTime<Utc>, ApplicationError> {
    parse_agenda_date_time(text).ok_or_else(|| invalid_date(text))
}

/// La base guarda `created_at` en UTC ("YYYY-MM-DD HH:MM:SS") y la agenda en la hora del
/// laboratorio: se pasa de una a la otra para poder compararlas.
fn utc_to_lab_time(text: &str) -> Result<DateTime<Utc>, ApplicationError> {
    let naive =
        NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").map_err(|_| invalid_date(text))?;
    Ok(naive
        .and_utc()
        .with_timezone(&Local)
        .naive_local()
        .and_utc())
}

fn row_to_run(row: RunRow) -> Result<PrintRun, ApplicationError> {
    let (
        entry_id,
        print_request_id,
        piece_number,
        printer_id,
        started_at,
        finished_at,
        scheduled_start,
        scheduled_end,
        succeeded,
        notes,
        is_reprint,
        filament_mm,
        material,
        requester_email,
        request_created_at,
    ) = row;

    Ok(PrintRun {
        entry_id,
        print_request_id,
        piece_number,
        printer_id,
        started_at: agenda_time(&started_at)?,
        finished_at: agenda_time(&finished_at)?,
        scheduled_start: agenda_time(&scheduled_start)?,
        scheduled_end: agenda_time(&scheduled_end)?,
        succeeded,
        notes,
        is_reprint,
        filament_mm,
        material,
        requester_email,
        request_created_at: utc_to_lab_time(&request_created_at)?,
    })
}

impl Database {
    /// Los intentos de impresión terminados (finalizados o fallidos) que empezaron entre
    /// `from` (incluido) y `to` (excluido), en el formato "AAAA-MM-DDTHH:MM" de la agenda.
    pub(crate) fn list_print_runs(
        &self,
        from: &str,
        to: &str,
    ) -> Result<Vec<PrintRun>, ApplicationError> {
        let rows: Vec<RunRow> = self.runtime.block_on(
            sqlx::query_as(RUNS_SQL)
                .bind(from)
                .bind(to)
                .fetch_all(&self.pool),
        )?;
        rows.into_iter().map(row_to_run).collect()
    }

    pub(crate) fn list_busy_periods(
        &self,
        from: &str,
        to: &str,
    ) -> Result<Vec<BusyPeriod>, ApplicationError> {
        let rows: Vec<(i64, String, Option<String>, bool)> = self.runtime.block_on(
            sqlx::query_as(BUSY_SQL)
                .bind(from)
                .bind(to)
                .fetch_all(&self.pool),
        )?;
        rows.into_iter()
            .map(|(printer_id, start, end, failed)| {
                Ok(BusyPeriod {
                    printer_id,
                    start: agenda_time(&start)?,
                    end: end.as_deref().map(agenda_time).transpose()?,
                    failed,
                })
            })
            .collect()
    }

    pub(crate) fn list_requests_for_stats(&self) -> Result<Vec<RequestRow>, ApplicationError> {
        let rows: Vec<(i64, String, String)> = self.runtime.block_on(
            sqlx::query_as("SELECT id, created_at, status FROM print_requests ORDER BY id")
                .fetch_all(&self.pool),
        )?;
        rows.into_iter()
            .map(|(id, created_at, status)| {
                Ok(RequestRow {
                    id,
                    created_at: utc_to_lab_time(&created_at)?,
                    status: PrintRequestStatus::parse(&status)?,
                })
            })
            .collect()
    }

    pub(crate) fn list_pieces_for_stats(&self) -> Result<Vec<PieceRow>, ApplicationError> {
        let rows: Vec<(i64, String)> = self.runtime.block_on(
            sqlx::query_as("SELECT print_request_id, status FROM pieces").fetch_all(&self.pool),
        )?;
        rows.into_iter()
            .map(|(print_request_id, status)| {
                Ok(PieceRow {
                    print_request_id,
                    status: PieceStatus::parse(&status)?,
                })
            })
            .collect::<Result<Vec<PieceRow>, ApplicationError>>()
    }

    pub(crate) fn list_printers_for_stats(&self) -> Result<Vec<PrinterInfo>, ApplicationError> {
        let rows: Vec<(i64, String, bool, String)> = self.runtime.block_on(
            sqlx::query_as("SELECT id, name, active, created_at FROM printers ORDER BY id")
                .fetch_all(&self.pool),
        )?;
        rows.into_iter()
            .map(|(id, name, active, created_at)| {
                Ok(PrinterInfo {
                    id,
                    name,
                    active,
                    created_at: utc_to_lab_time(&created_at)?,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::{test_database, unknown_parameters};
    use crate::models::print_file::FileKey;
    use crate::models::print_file::Gcode;
    use crate::models::print_request::{NewPrintFile, NewPrintRequest};
    use crate::models::scheduler::LabHours;
    use crate::models::status::PieceStatus;
    use crate::service::agenda_operations;
    use crate::slicer::gcode_info::read_gcode;

    const FROM: &str = "2000-01-01T00:00";
    const TO: &str = "2100-01-01T00:00";

    /// Lunes 7 de enero de 2030: el laboratorio abre de 13 a 22.
    fn monday(hour: u32, minute: u32) -> DateTime<Utc> {
        parse_agenda_date_time(&format!("2030-01-07T{hour:02}:{minute:02}")).unwrap()
    }

    /// Una solicitud aprobada de una pieza, cuyo G-code estima `minutes` y gasta `filament_mm`.
    fn approved_request(
        database: &Database,
        email: &str,
        minutes: u32,
        filament_mm: Option<u32>,
    ) -> i64 {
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
        let mut gcode = format!(";TIME:{}\n", minutes * 60);
        if let Some(mm) = filament_mm {
            gcode.push_str(&format!("; filament used [mm] = {mm}\n"));
        }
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

    /// Planifica, confirma y arranca todo lo pendiente en el lunes a las 13. Devuelve los
    /// ids de los turnos.
    fn start_everything(database: &Database) -> Vec<i64> {
        agenda_operations::plan_suggestions(database, monday(13, 0), &LabHours::standard())
            .unwrap();
        let ids: Vec<i64> = database
            .list_agenda(FROM, TO)
            .unwrap()
            .iter()
            .map(|entry| entry.id)
            .collect();
        for id in &ids {
            agenda_operations::confirm_entry(database, *id).unwrap();
        }
        agenda_operations::start_due_entries(database, monday(13, 0)).unwrap();
        ids
    }

    fn runs(database: &Database) -> Vec<PrintRun> {
        database.list_print_runs(FROM, TO).unwrap()
    }

    #[test]
    fn nothing_finished_means_no_runs() {
        let database = test_database();
        approved_request(&database, "ana@fi.uba.ar", 60, None);
        start_everything(&database);

        // empezó a imprimirse pero no terminó: todavía no es un resultado
        assert!(runs(&database).is_empty());
    }

    #[test]
    fn a_finished_print_keeps_real_times_and_the_filament_of_its_gcode() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 60, Some(2500));
        let ids = start_everything(&database);

        agenda_operations::finish_entry(&database, ids[0], true, None, monday(15, 10)).unwrap();

        let run = &runs(&database)[0];
        assert_eq!(run.print_request_id, request);
        assert!(run.succeeded);
        assert_eq!(run.started_at, monday(13, 0));
        assert_eq!(run.finished_at, monday(15, 10));
        assert_eq!(run.duration_minutes(), 130);
        // el turno planeado: 60 min de impresión + 60 de márgenes
        assert_eq!(
            (run.scheduled_start, run.scheduled_end),
            (monday(13, 0), monday(15, 0))
        );
        assert_eq!(run.filament_mm, Some(2500.0));
        assert_eq!(run.requester_email, "ana@fi.uba.ar");
        assert_eq!(
            run.printer_id,
            database.get_agenda_entry(ids[0]).unwrap().printer_id
        );
        assert!(!run.is_reprint);
    }

    #[test]
    fn a_failure_keeps_its_notes() {
        let database = test_database();
        approved_request(&database, "ana@fi.uba.ar", 60, None);
        let ids = start_everything(&database);

        agenda_operations::finish_entry(
            &database,
            ids[0],
            false,
            Some("  se despegó a la mitad  "),
            monday(14, 0),
        )
        .unwrap();

        let run = &runs(&database)[0];
        assert!(!run.succeeded);
        assert_eq!(run.notes.as_deref(), Some("se despegó a la mitad"));
        assert_eq!(run.filament_mm, None);
    }

    #[test]
    fn notes_that_are_too_long_are_rejected_and_change_nothing() {
        let database = test_database();
        approved_request(&database, "ana@fi.uba.ar", 60, None);
        let ids = start_everything(&database);

        let error = agenda_operations::finish_entry(
            &database,
            ids[0],
            false,
            Some(&"a".repeat(501)),
            monday(14, 0),
        )
        .unwrap_err();

        assert!(matches!(error, ApplicationError::BadRequest(_)));
        assert!(runs(&database).is_empty());
        assert!(
            agenda_operations::finish_entry(&database, ids[0], false, None, monday(14, 0)).is_ok()
        );
    }

    #[test]
    fn it_never_finishes_before_it_started() {
        let database = test_database();
        approved_request(&database, "ana@fi.uba.ar", 60, None);
        let ids = start_everything(&database);

        // un reloj atrasado: "ahora" es antes del comienzo
        agenda_operations::finish_entry(&database, ids[0], true, None, monday(9, 0)).unwrap();

        let run = &runs(&database)[0];
        assert_eq!(run.finished_at, run.started_at);
        assert_eq!(run.duration_minutes(), 0);
    }

    #[test]
    fn a_new_attempt_after_a_failure_is_a_reprint() {
        let database = test_database();
        approved_request(&database, "ana@fi.uba.ar", 60, None);
        let ids = start_everything(&database);
        agenda_operations::finish_entry(&database, ids[0], false, None, monday(14, 0)).unwrap();

        // la pieza vuelve a la agenda: se sugiere, se confirma y se imprime otra vez
        agenda_operations::plan_suggestions(&database, monday(14, 30), &LabHours::standard())
            .unwrap();
        let retry = database
            .list_agenda(FROM, TO)
            .unwrap()
            .into_iter()
            .find(|entry| entry.result.is_none())
            .unwrap();
        agenda_operations::confirm_entry(&database, retry.id).unwrap();
        agenda_operations::start_entry(&database, retry.id, monday(15, 0)).unwrap();
        agenda_operations::finish_entry(&database, retry.id, true, None, monday(16, 0)).unwrap();

        let all = runs(&database);
        assert_eq!(all.len(), 2);
        assert!(!all[0].is_reprint && !all[0].succeeded);
        assert!(all[1].is_reprint && all[1].succeeded);
        assert_eq!(all[1].started_at, monday(15, 0));
    }

    #[test]
    fn cancelled_attempts_are_not_runs() {
        let database = test_database();
        approved_request(&database, "ana@fi.uba.ar", 60, None);
        agenda_operations::plan_suggestions(&database, monday(13, 0), &LabHours::standard())
            .unwrap();
        let id = database.list_agenda(FROM, TO).unwrap()[0].id;

        agenda_operations::cancel_entry(&database, id, "No hace falta", Utc::now()).unwrap();

        assert!(runs(&database).is_empty());
    }

    #[test]
    fn the_period_filter_uses_the_real_start() {
        let database = test_database();
        approved_request(&database, "ana@fi.uba.ar", 60, None);
        let ids = start_everything(&database);
        agenda_operations::finish_entry(&database, ids[0], true, None, monday(15, 0)).unwrap();

        let day = |from: &str, to: &str| database.list_print_runs(from, to).unwrap().len();

        assert_eq!(day("2030-01-07T00:00", "2030-01-08T00:00"), 1);
        assert_eq!(day("2030-01-07T13:00", "2030-01-07T14:00"), 1); // el comienzo cuenta
        assert_eq!(day("2030-01-07T13:01", "2030-01-08T00:00"), 0);
        assert_eq!(day("2030-01-08T00:00", "2030-01-09T00:00"), 0);
        assert_eq!(day("2030-01-06T00:00", "2030-01-07T13:00"), 0); // el final no cuenta
    }

    #[test]
    fn the_filament_of_a_run_is_not_changed_by_a_later_gcode() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 60, Some(1000));
        let ids = start_everything(&database);
        agenda_operations::finish_entry(&database, ids[0], false, None, monday(14, 0)).unwrap();

        // el operador sube otro G-code después de la falla
        agenda_operations::replace_gcode(
            &database,
            FileKey {
                print_request_id: request,
                file_number: 1,
            },
            &Gcode {
                estimated_minutes: Some(30.0),
                ..read_gcode("; filament used [mm] = 9999\n")
            },
        )
        .unwrap();

        assert_eq!(runs(&database)[0].filament_mm, Some(1000.0));
    }

    #[test]
    fn a_gcode_without_filament_leaves_it_empty() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 60, Some(1000));

        agenda_operations::replace_gcode(
            &database,
            FileKey {
                print_request_id: request,
                file_number: 1,
            },
            &Gcode {
                estimated_minutes: Some(10.0),
                ..read_gcode(";TIME:600\n")
            },
        )
        .unwrap();
        let ids = start_everything(&database);
        agenda_operations::finish_entry(&database, ids[0], true, None, monday(14, 0)).unwrap();

        assert_eq!(runs(&database)[0].filament_mm, None);
    }

    #[test]
    fn the_material_is_the_one_the_lab_adjusted() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 60, None);
        let ids = start_everything(&database);
        agenda_operations::finish_entry(&database, ids[0], true, None, monday(14, 0)).unwrap();
        database
            .runtime
            .block_on(
                sqlx::query("UPDATE print_requests SET material = 'pla', material_updated = 'PETG' WHERE id = $1")
                    .bind(request)
                    .execute(&database.pool),
            )
            .unwrap();

        assert_eq!(runs(&database)[0].material.as_deref(), Some("PETG"));
    }

    #[test]
    fn busy_periods_include_the_piece_being_printed_and_overlapping_runs() {
        let database = test_database();
        approved_request(&database, "ana@fi.uba.ar", 60, None);
        approved_request(&database, "beto@fi.uba.ar", 60, None);
        let ids = start_everything(&database);
        agenda_operations::finish_entry(&database, ids[0], true, None, monday(15, 0)).unwrap();
        let printer = |id| database.get_agenda_entry(id).unwrap().printer_id;
        let busy = |from: &str, to: &str| database.list_busy_periods(from, to).unwrap();

        let mut whole_day = busy("2030-01-07T00:00", "2030-01-08T00:00");
        whole_day.sort_by_key(|period| period.end.is_none());

        assert_eq!(
            whole_day,
            vec![
                BusyPeriod {
                    printer_id: printer(ids[0]),
                    start: monday(13, 0),
                    end: Some(monday(15, 0)),
                    failed: false
                },
                BusyPeriod {
                    printer_id: printer(ids[1]),
                    start: monday(13, 0),
                    end: None,
                    failed: false
                },
            ]
        );
        assert_eq!(busy("2030-01-07T14:00", "2030-01-07T14:30").len(), 2);
        let after_the_first_one = busy("2030-01-07T15:00", "2030-01-08T00:00");
        assert_eq!(after_the_first_one.len(), 1);
        assert_eq!(after_the_first_one[0].end, None);
        assert!(busy("2030-01-07T00:00", "2030-01-07T13:00").is_empty());
    }

    #[test]
    fn lists_for_the_other_statistics() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 60, None);

        let requests = database.list_requests_for_stats().unwrap();
        let pieces = database.list_pieces_for_stats().unwrap();
        let printers = database.list_printers_for_stats().unwrap();

        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].id, request);
        // se creó hace instantes, en la hora del laboratorio
        let now = Local::now().naive_local().and_utc();
        assert!((now - requests[0].created_at).num_minutes().abs() < 5);
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0].status, PieceStatus::Pendiente);
        // las dos impresoras que crea la migración
        assert_eq!(printers.len(), 2);
        assert!(printers.iter().all(|printer| printer.active));
        assert_eq!(printers[0].name, "Impresora 1");
    }
}
