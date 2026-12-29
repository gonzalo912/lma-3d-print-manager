//! Agenda: impresoras, intentos de impresión (agenda_entries) y el estado de las piezas
//! y solicitudes. Acá solo se leen y se escriben datos; las reglas que deciden qué cambia
//! están en `service::agenda_operations`, que usa estas operaciones dentro de una
//! transacción.

use crate::db::types::{DbConnection, format_db_timestamp};
use chrono::{DateTime, Utc};

use super::Database;
use super::database::Transaction;
use super::file_store::FileStore;
use crate::models::agenda::{
    AgendaEntry, EntryState, PieceCounts, RequestPiece, RequestSummary, WaitingPiece,
};
use crate::models::lma::{Printer, PrinterStatus};
use crate::models::print_file::{FileKey, Gcode};
use crate::models::scheduler::TimeRange;
use crate::models::scheduler::agenda_time::{
    format_agenda_date_time as format_time, parse_agenda_date_time,
};
use crate::models::status::{PieceStatus, PrintRequestStatus};
use crate::utils::error::ApplicationError;

/// Una pieza está imprimiéndose en este intento.
const PRINTING_ON_PRINTER: &str = "EXISTS (SELECT 1 FROM agenda_entries e \
     JOIN pieces pc ON pc.print_request_id = e.print_request_id AND pc.piece_number = e.piece_number \
     WHERE e.printer_id = printers.id AND e.result IS NULL AND pc.status = 'en_ejecucion')";

const ENTRY_SELECT: &str = "SELECT e.id, e.print_request_id, e.piece_number, r.created_at, \
     p.file_number, f.file_name, r.name, r.email, e.printer_id, e.start_at, e.end_at, \
     e.confirmed_at IS NOT NULL, e.result, p.status, \
     CASE WHEN f.gcode_origin = 'operador' THEN 'operador' \
          WHEN f.slicing_status = 'done' THEN 'auto' ELSE 'ninguno' END \
     FROM agenda_entries e \
     JOIN pieces p ON p.print_request_id = e.print_request_id AND p.piece_number = e.piece_number \
     JOIN print_requests r ON r.id = e.print_request_id \
     JOIN print_files f ON f.print_request_id = p.print_request_id AND f.file_number = p.file_number";

type EntryRow = (
    i64,            // id
    i64,            // print_request_id
    i64,            // piece_number
    String,         // created_at de la solicitud (para el código)
    i64,            // file_number
    String,         // file_name
    String,         // requester
    String,         // email
    i64,            // printer_id
    String,         // start_at
    String,         // end_at
    bool,           // confirmed
    Option<String>, // result
    String,         // piece_status
    String,         // gcode_source
);

fn row_to_entry(
    (
        id,
        print_request_id,
        piece_number,
        created_at,
        file_number,
        file_name,
        requester,
        email,
        printer_id,
        start,
        end,
        confirmed,
        result,
        piece_status,
        gcode_source,
    ): EntryRow,
) -> Result<AgendaEntry, ApplicationError> {
    Ok(AgendaEntry {
        id,
        print_request_id,
        piece_number,
        request_created_at: created_at,
        file_number,
        file_name,
        requester,
        email,
        printer_id,
        start,
        end,
        confirmed,
        result,
        piece_status: PieceStatus::parse(&piece_status)?,
        gcode_source,
    })
}

/// Las piezas con lo que necesita el scheduler para ordenarlas.
const WAITING_SELECT: &str = "SELECT p.print_request_id, p.piece_number, r.email, f.estimated_minutes \
     FROM pieces p \
     JOIN print_requests r ON r.id = p.print_request_id \
     JOIN print_files f ON f.print_request_id = p.print_request_id AND f.file_number = p.file_number";

type RequestSummaryRow = (String, String, String, String, Option<i64>, Option<String>);

/// (solicitud, pieza, email, minutos estimados)
type WaitingRow = (i64, i64, String, Option<f64>);

fn row_to_waiting(
    (print_request_id, piece_number, email, estimated_minutes): WaitingRow,
) -> WaitingPiece {
    WaitingPiece {
        print_request_id,
        piece_number,
        email,
        estimated_minutes,
    }
}

/// Las impresoras activas como las usa el scheduler: con su estado (ocupada si está
/// imprimiendo una pieza) y los turnos que ya tienen tomados.
async fn load_printers(connection: &mut DbConnection) -> Result<Vec<Printer>, ApplicationError> {
    let query = format!(
        "SELECT id, name, status, max_capacity_mm3, {PRINTING_ON_PRINTER} \
         FROM printers WHERE active ORDER BY id"
    );
    let rows: Vec<(i64, String, String, Option<i64>, bool)> =
        sqlx::query_as(sqlx::AssertSqlSafe(query))
            .fetch_all(&mut *connection)
            .await?;
    let occupied: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT printer_id, start_at, end_at FROM agenda_entries WHERE result IS NULL",
    )
    .fetch_all(&mut *connection)
    .await?;

    Ok(rows
        .into_iter()
        .map(|(id, name, status, max_capacity_mm3, busy)| {
            let mut printer = Printer::with_details(
                id,
                name,
                max_capacity_mm3.and_then(|capacity| u64::try_from(capacity).ok()),
            );
            printer.status = match PrinterStatus::parse(&status) {
                Some(PrinterStatus::Available) if busy => PrinterStatus::Busy,
                Some(status) => status,
                None => PrinterStatus::Offline,
            };
            printer.occupied_slots = occupied
                .iter()
                .filter(|(printer_id, _, _)| *printer_id == id)
                .filter_map(|(_, start, end)| {
                    Some(TimeRange::Absolute {
                        start: parse_agenda_date_time(start)?,
                        end: parse_agenda_date_time(end)?,
                    })
                })
                .collect();
            printer
        })
        .collect())
}

/// (solicitud, pieza, confirmado, activo, estado de la pieza, hay G-code, impresora, inicio, fin)
type EntryStateRow = (i64, i64, bool, bool, String, bool, i64, String, String);

impl Database {
    pub(crate) fn list_printers(&self) -> Result<Vec<Printer>, ApplicationError> {
        self.runtime.block_on(async {
            let mut connection = self.pool.acquire().await?;
            load_printers(&mut connection).await
        })
    }

    pub fn create_printer(
        &self,
        name: &str,
        max_capacity_mm3: Option<i64>,
    ) -> Result<i64, ApplicationError> {
        let (id,): (i64,) = self.runtime.block_on(
            sqlx::query_as(
                "INSERT INTO printers (name, max_capacity_mm3) VALUES ($1, $2) RETURNING id",
            )
            .bind(name)
            .bind(max_capacity_mm3)
            .fetch_one(&self.pool),
        )?;
        Ok(id)
    }

    /// Los intentos que se cruzan con el período [desde, hasta), en "AAAA-MM-DDTHH:MM".
    pub fn list_agenda(&self, from: &str, to: &str) -> Result<Vec<AgendaEntry>, ApplicationError> {
        let query = format!(
            "{ENTRY_SELECT} WHERE e.start_at < $1 AND e.end_at > $2 ORDER BY e.start_at, e.id"
        );
        let rows: Vec<EntryRow> = self.runtime.block_on(
            sqlx::query_as(sqlx::AssertSqlSafe(query))
                .bind(to)
                .bind(from)
                .fetch_all(&self.pool),
        )?;
        rows.into_iter()
            .map(row_to_entry)
            .collect::<Result<Vec<AgendaEntry>, ApplicationError>>()
    }

    pub(crate) fn get_agenda_entry(&self, id: i64) -> Result<AgendaEntry, ApplicationError> {
        let query = format!("{ENTRY_SELECT} WHERE e.id = $1");
        let row: Option<EntryRow> = self.runtime.block_on(
            sqlx::query_as(sqlx::AssertSqlSafe(query))
                .bind(id)
                .fetch_optional(&self.pool),
        )?;
        row.map(row_to_entry)
            .transpose()?
            .ok_or_else(|| ApplicationError::NotFound(format!("el turno {}", id)))
    }
}

impl Transaction<'_> {
    pub(crate) fn printers(&mut self) -> Result<Vec<Printer>, ApplicationError> {
        self.runtime.block_on(load_printers(&mut self.connection))
    }

    pub(crate) fn entry_state(&mut self, id: i64) -> Result<EntryState, ApplicationError> {
        let row: Option<EntryStateRow> = self.runtime.block_on(
            sqlx::query_as(
                "SELECT e.print_request_id, e.piece_number, e.confirmed_at IS NOT NULL, e.result IS NULL, \
                        p.status, f.slicing_status = 'done', e.printer_id, e.start_at, e.end_at \
                 FROM agenda_entries e \
                 JOIN pieces p ON p.print_request_id = e.print_request_id AND p.piece_number = e.piece_number \
                 JOIN print_files f ON f.print_request_id = p.print_request_id AND f.file_number = p.file_number \
                 WHERE e.id = $1",
            )
            .bind(id)
            .fetch_optional(&mut *self.connection),
        )?;
        let (
            print_request_id,
            piece_number,
            confirmed,
            active,
            piece_status,
            has_gcode,
            printer_id,
            start_at,
            end_at,
        ) = row.ok_or_else(|| ApplicationError::NotFound(format!("el turno {}", id)))?;
        Ok(EntryState {
            print_request_id,
            piece_number,
            confirmed,
            active,
            piece_status: PieceStatus::parse(&piece_status)?,
            has_gcode,
            printer_id,
            start_at,
            end_at,
        })
    }

    pub(crate) fn printer_is_printing(
        &mut self,
        printer_id: i64,
    ) -> Result<bool, ApplicationError> {
        let (printing,): (bool,) = self.runtime.block_on(
            sqlx::query_as(
                "SELECT EXISTS (SELECT 1 FROM agenda_entries e \
                     JOIN pieces p ON p.print_request_id = e.print_request_id AND p.piece_number = e.piece_number \
                     WHERE e.printer_id = $1 AND e.result IS NULL AND p.status = 'en_ejecucion')",
            )
            .bind(printer_id)
            .fetch_one(&mut *self.connection),
        )?;
        Ok(printing)
    }

    pub(crate) fn mark_entry_confirmed(&mut self, id: i64) -> Result<(), ApplicationError> {
        let now = format_db_timestamp(Utc::now());
        self.runtime.block_on(
            sqlx::query("UPDATE agenda_entries SET confirmed_at = $1 WHERE id = $2")
                .bind(now)
                .bind(id)
                .execute(&mut *self.connection),
        )?;
        Ok(())
    }

    pub fn set_piece_status(
        &mut self,
        print_request_id: i64,
        piece_number: i64,
        status: &str,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query(
                "UPDATE pieces SET status = $1 WHERE print_request_id = $2 AND piece_number = $3",
            )
            .bind(status)
            .bind(print_request_id)
            .bind(piece_number)
            .execute(&mut *self.connection),
        )?;
        Ok(())
    }

    /// Guarda cuándo empezó de verdad el intento y copia el filamento del G-code con el que
    /// se imprime: si después se cambia el G-code, este intento conserva el suyo.
    pub fn record_start(
        &mut self,
        entry_id: i64,
        print_request_id: i64,
        piece_number: i64,
        now: DateTime<Utc>,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query(
                "UPDATE agenda_entries SET started_at = $1, filament_mm = \
                     (SELECT f.filament_mm FROM print_files f \
                      JOIN pieces p ON p.print_request_id = f.print_request_id AND p.file_number = f.file_number \
                      WHERE p.print_request_id = $2 AND p.piece_number = $3) \
                 WHERE id = $4",
            )
            .bind(format_time(now))
            .bind(print_request_id)
            .bind(piece_number)
            .bind(entry_id)
            .execute(&mut *self.connection),
        )?;
        Ok(())
    }

    /// Nunca termina antes de haber empezado, aunque el reloj se haya movido.
    pub fn record_finish(
        &mut self,
        entry_id: i64,
        result: &str,
        now: DateTime<Utc>,
        notes: Option<&str>,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query(
                "UPDATE agenda_entries SET result = $1, finished_at = CASE WHEN started_at > $2 THEN started_at ELSE $2 END, \
                     notes = $3 WHERE id = $4",
            )
            .bind(result)
            .bind(format_time(now))
            .bind(notes)
            .bind(entry_id)
            .execute(&mut *self.connection),
        )?;
        Ok(())
    }

    pub fn set_entry_result(
        &mut self,
        entry_id: i64,
        result: &str,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query("UPDATE agenda_entries SET result = $1 WHERE id = $2")
                .bind(result)
                .bind(entry_id)
                .execute(&mut *self.connection),
        )?;
        Ok(())
    }

    pub(crate) fn due_entries(&mut self, now: DateTime<Utc>) -> Result<Vec<i64>, ApplicationError> {
        let rows: Vec<(i64,)> = self.runtime.block_on(
            sqlx::query_as(
                "SELECT e.id FROM agenda_entries e \
                 JOIN pieces p ON p.print_request_id = e.print_request_id AND p.piece_number = e.piece_number \
                 JOIN printers pr ON pr.id = e.printer_id \
                 WHERE e.result IS NULL AND e.confirmed_at IS NOT NULL AND p.status = 'programada' \
                   AND e.start_at <= $1 AND pr.active AND pr.status = 'available' \
                 ORDER BY e.start_at, e.id",
            )
            .bind(format_time(now))
            .fetch_all(&mut *self.connection),
        )?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }

    pub fn update_entry_slot(
        &mut self,
        id: i64,
        printer_id: i64,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query(
                "UPDATE agenda_entries SET printer_id = $1, start_at = $2, end_at = $3 WHERE id = $4",
            )
            .bind(printer_id)
            .bind(format_time(start))
            .bind(format_time(end))
            .bind(id)
            .execute(&mut *self.connection),
        )?;
        Ok(())
    }

    pub fn request_summary(
        &mut self,
        print_request_id: i64,
    ) -> Result<Option<RequestSummary>, ApplicationError> {
        let row: Option<RequestSummaryRow> = self.runtime.block_on(
            sqlx::query_as(
                "SELECT status, name, email, created_at, approved_by_user_id, rejection_reason \
                 FROM print_requests WHERE id = $1",
            )
            .bind(print_request_id)
            .fetch_optional(&mut *self.connection),
        )?;
        row.map(
            |(status, name, email, created_at, approved_by_user_id, rejection_reason)| -> Result<RequestSummary, ApplicationError> {
                Ok(RequestSummary {
                    status: PrintRequestStatus::parse(&status)?,
                    name,
                    email,
                    created_at,
                    approved_by_user_id,
                    rejection_reason,
                })
            },
        )
        .transpose()
    }

    pub fn latest_planned_end(
        &mut self,
        print_request_id: i64,
    ) -> Result<Option<DateTime<Utc>>, ApplicationError> {
        let (end,): (Option<String>,) = self.runtime.block_on(
            sqlx::query_as("SELECT MAX(end_at) FROM agenda_entries WHERE print_request_id = $1 AND result IS NULL")
                .bind(print_request_id)
                .fetch_one(&mut *self.connection),
        )?;
        Ok(end.as_deref().and_then(parse_agenda_date_time))
    }

    pub fn piece_counts(&mut self, print_request_id: i64) -> Result<PieceCounts, ApplicationError> {
        let (pieces, started, finished): (i64, i64, i64) = self.runtime.block_on(
            sqlx::query_as(
                "SELECT COUNT(*), \
                        COUNT(*) FILTER (WHERE status IN ('en_ejecucion', 'finalizada')), \
                        COUNT(*) FILTER (WHERE status = 'finalizada') \
                 FROM pieces WHERE print_request_id = $1 AND status <> 'cancelada'",
            )
            .bind(print_request_id)
            .fetch_one(&mut *self.connection),
        )?;
        Ok(PieceCounts {
            pieces,
            started,
            finished,
        })
    }

    pub(crate) fn request_pieces(
        &mut self,
        print_request_id: i64,
    ) -> Result<Vec<RequestPiece>, ApplicationError> {
        let rows: Vec<(i64, String, String, Option<String>)> = self.runtime.block_on(
            sqlx::query_as(
                "SELECT p.piece_number, f.file_name, p.status, p.cancellation_reason \
                 FROM pieces p \
                 JOIN print_files f ON f.print_request_id = p.print_request_id AND f.file_number = p.file_number \
                 WHERE p.print_request_id = $1 ORDER BY p.piece_number",
            )
            .bind(print_request_id)
            .fetch_all(&mut *self.connection),
        )?;
        rows.into_iter()
            .map(|(piece_number, file_name, status, cancellation_reason)| {
                Ok(RequestPiece {
                    piece_number,
                    file_name,
                    status: PieceStatus::parse(&status)?,
                    cancellation_reason,
                })
            })
            .collect()
    }

    pub(crate) fn set_piece_cancelled(
        &mut self,
        print_request_id: i64,
        piece_number: i64,
        reason: &str,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query(
                "UPDATE pieces SET status = 'cancelada', cancellation_reason = $1 \
                 WHERE print_request_id = $2 AND piece_number = $3",
            )
            .bind(reason)
            .bind(print_request_id)
            .bind(piece_number)
            .execute(&mut *self.connection),
        )?;
        Ok(())
    }

    pub(crate) fn close_active_entries(
        &mut self,
        print_request_id: i64,
        result: &str,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query(
                "UPDATE agenda_entries SET result = $1 \
                 WHERE print_request_id = $2 AND result IS NULL",
            )
            .bind(result)
            .bind(print_request_id)
            .execute(&mut *self.connection),
        )?;
        Ok(())
    }

    pub fn set_request_status(
        &mut self,
        print_request_id: i64,
        status: &str,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query("UPDATE print_requests SET status = $1 WHERE id = $2")
                .bind(status)
                .bind(print_request_id)
                .execute(&mut *self.connection),
        )?;
        Ok(())
    }

    pub fn set_request_rejected(
        &mut self,
        print_request_id: i64,
        reason: &str,
        reviewed_by_user_id: Option<i64>,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query(
                "UPDATE print_requests SET status = 'rechazada', rejection_reason = $1, approved_by_user_id = $2 \
                 WHERE id = $3",
            )
            .bind(reason)
            .bind(reviewed_by_user_id)
            .bind(print_request_id)
            .execute(&mut *self.connection),
        )?;
        self.runtime.block_on(
            sqlx::query("UPDATE pieces SET status = 'cancelada' WHERE print_request_id = $1")
                .bind(print_request_id)
                .execute(&mut *self.connection),
        )?;
        Ok(())
    }

    pub fn set_request_approved(
        &mut self,
        print_request_id: i64,
        approved_by_user_id: Option<i64>,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query("UPDATE print_requests SET status = 'aprobada', approved_by_user_id = $1 WHERE id = $2")
                .bind(approved_by_user_id)
                .bind(print_request_id)
                .execute(&mut *self.connection),
        )?;
        Ok(())
    }

    pub(crate) fn waiting_pieces(&mut self) -> Result<Vec<WaitingPiece>, ApplicationError> {
        let query = format!(
            "{WAITING_SELECT} \
             WHERE r.status IN ('aprobada', 'en_ejecucion') AND p.status = 'pendiente' \
               AND NOT EXISTS (SELECT 1 FROM agenda_entries e \
                               WHERE e.print_request_id = p.print_request_id \
                                 AND e.piece_number = p.piece_number AND e.result IS NULL)"
        );
        let rows: Vec<WaitingRow> = self.runtime.block_on(
            sqlx::query_as(sqlx::AssertSqlSafe(query)).fetch_all(&mut *self.connection),
        )?;
        Ok(rows.into_iter().map(row_to_waiting).collect())
    }

    pub fn piece_to_schedule(
        &mut self,
        print_request_id: i64,
        piece_number: i64,
    ) -> Result<WaitingPiece, ApplicationError> {
        let query =
            format!("{WAITING_SELECT} WHERE p.print_request_id = $1 AND p.piece_number = $2");
        let row: WaitingRow = self.runtime.block_on(
            sqlx::query_as(sqlx::AssertSqlSafe(query))
                .bind(print_request_id)
                .bind(piece_number)
                .fetch_one(&mut *self.connection),
        )?;
        Ok(row_to_waiting(row))
    }

    pub(crate) fn discard_past_suggestions(
        &mut self,
        now: DateTime<Utc>,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query("DELETE FROM agenda_entries WHERE result IS NULL AND confirmed_at IS NULL AND start_at < $1")
                .bind(format_time(now))
                .execute(&mut *self.connection),
        )?;
        Ok(())
    }

    pub fn insert_suggestion(
        &mut self,
        print_request_id: i64,
        piece_number: i64,
        printer_id: i64,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query(
                "INSERT INTO agenda_entries (print_request_id, piece_number, printer_id, start_at, end_at) \
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(print_request_id)
            .bind(piece_number)
            .bind(printer_id)
            .bind(format_time(start))
            .bind(format_time(end))
            .execute(&mut *self.connection),
        )?;
        Ok(())
    }

    /// Devuelve si existía una impresora activa con ese id.
    pub fn set_printer_status(
        &mut self,
        printer_id: i64,
        status: &str,
    ) -> Result<bool, ApplicationError> {
        let updated = self.runtime.block_on(
            sqlx::query("UPDATE printers SET status = $1 WHERE id = $2 AND active")
                .bind(status)
                .bind(printer_id)
                .execute(&mut *self.connection),
        )?;
        Ok(updated.rows_affected() > 0)
    }

    /// No se borra para no perder su historial en la agenda. Devuelve si existía activa.
    pub(crate) fn deactivate_printer(&mut self, printer_id: i64) -> Result<bool, ApplicationError> {
        let updated = self.runtime.block_on(
            sqlx::query("UPDATE printers SET active = FALSE WHERE id = $1 AND active")
                .bind(printer_id)
                .execute(&mut *self.connection),
        )?;
        Ok(updated.rows_affected() > 0)
    }

    /// Saca de la agenda los intentos de una impresora que todavía no terminaron, y sus
    /// piezas programadas vuelven a esperar turno.
    pub(crate) fn unschedule_printer(&mut self, printer_id: i64) -> Result<(), ApplicationError> {
        self.runtime.block_on(async {
            sqlx::query(
                "UPDATE pieces SET status = 'pendiente' WHERE status = 'programada' AND \
                 (print_request_id, piece_number) IN \
                     (SELECT print_request_id, piece_number FROM agenda_entries \
                      WHERE printer_id = $1 AND result IS NULL)",
            )
            .bind(printer_id)
            .execute(&mut *self.connection)
            .await?;
            sqlx::query("DELETE FROM agenda_entries WHERE printer_id = $1 AND result IS NULL")
                .bind(printer_id)
                .execute(&mut *self.connection)
                .await?;
            Ok::<_, sqlx::Error>(())
        })?;
        Ok(())
    }

    /// (existe el archivo, alguna de sus piezas se está imprimiendo)
    pub(crate) fn file_state(&mut self, key: FileKey) -> Result<(bool, bool), ApplicationError> {
        Ok(self.runtime.block_on(
            sqlx::query_as(
                "SELECT EXISTS (SELECT 1 FROM print_files WHERE print_request_id = $1 AND file_number = $2), \
                        EXISTS (SELECT 1 FROM pieces WHERE print_request_id = $1 AND file_number = $2 \
                                AND status = 'en_ejecucion')",
            )
            .bind(key.print_request_id)
            .bind(key.file_number)
            .fetch_one(&mut *self.connection),
        )?)
    }

    /// Guarda el G-code de un operador, que reemplaza al automático.
    pub fn save_operator_gcode(
        &mut self,
        key: FileKey,
        gcode: &Gcode,
    ) -> Result<(), ApplicationError> {
        let gcode_path = FileStore::gcode_path(key);
        self.runtime.block_on(
            sqlx::query(
                "UPDATE print_files SET gcode_path = $1, gcode_origin = 'operador', \
                        estimated_minutes = COALESCE($2, estimated_minutes), filament_mm = $3, \
                        slicing_status = 'done', slicing_error = NULL \
                 WHERE print_request_id = $4 AND file_number = $5",
            )
            .bind(&gcode_path)
            .bind(gcode.estimated_minutes)
            .bind(gcode.filament_mm)
            .bind(key.print_request_id)
            .bind(key.file_number)
            .execute(&mut *self.connection),
        )?;
        self.files.write(&gcode_path, gcode.text.as_bytes())?;
        Ok(())
    }

    /// Saca los intentos sin terminar de las piezas de un archivo (solo los sin confirmar
    /// si `only_unconfirmed`), y sus piezas programadas vuelven a esperar turno.
    pub fn unschedule_file(
        &mut self,
        key: FileKey,
        only_unconfirmed: bool,
    ) -> Result<(), ApplicationError> {
        let condition = if only_unconfirmed {
            " AND confirmed_at IS NULL"
        } else {
            ""
        };
        let delete = format!(
            "DELETE FROM agenda_entries WHERE result IS NULL{condition} AND print_request_id = $1 AND piece_number IN \
                 (SELECT piece_number FROM pieces WHERE print_request_id = $1 AND file_number = $2)"
        );
        self.runtime.block_on(async {
            sqlx::query(sqlx::AssertSqlSafe(delete))
                .bind(key.print_request_id)
                .bind(key.file_number)
                .execute(&mut *self.connection)
                .await?;
            sqlx::query(
                "UPDATE pieces SET status = 'pendiente' \
                 WHERE print_request_id = $1 AND file_number = $2 AND status = 'programada' \
                   AND piece_number NOT IN (SELECT piece_number FROM agenda_entries \
                                            WHERE print_request_id = pieces.print_request_id AND result IS NULL)",
            )
            .bind(key.print_request_id)
            .bind(key.file_number)
            .execute(&mut *self.connection)
            .await?;
            Ok::<_, sqlx::Error>(())
        })?;
        Ok(())
    }
}
