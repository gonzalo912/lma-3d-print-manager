//! Las operaciones de la agenda con sus reglas. Cada una es una transacción: el intento,
//! la pieza, la solicitud y el mail cambian juntos o no cambia nada. `agenda_service`
//! las usa de a una (con su lock) y después vuelve a calcular las sugerencias.

use chrono::{DateTime, Days, NaiveDate, Utc};

use crate::constants::model_constants::{LAB_HOURS, READY_MARGIN_DAYS, TOTAL_MARGIN_MINUTES};
use crate::db::{Database, Transaction};
use crate::models::agenda::{
    EmailSenderMode, EntryState, NewNotification, Notification, PieceCounts, RequestPiece,
    RequestSummary, WaitingPiece,
};
use crate::models::lma::Ticket;
use crate::models::print_file::{FileKey, Gcode};
use crate::models::print_request::{piece_code, ticket_code};
use crate::models::print_run::validate_notes;
use crate::models::scheduler::agenda_time::parse_agenda_date_time;
use crate::models::scheduler::{
    JobRequest, JobStatus, LabHours, Priority, ScheduledJob, Scheduler, SchedulerError, TimeRange,
    slot_bounds,
};
use crate::models::status::{PieceStatus, PrintRequestStatus};
use crate::utils::error::ApplicationError;

/// Duración que se supone para una pieza cuyo G-code no trae la estimación.
const DEFAULT_PIECE_MINUTES: f64 = 60.0;

const MISSING_CANCELLATION_REASON: &str = "hay que indicar el motivo de la cancelación";

fn conflict(reason: &str) -> ApplicationError {
    ApplicationError::Conflict(reason.to_string())
}

fn scheduler_error(error: SchedulerError) -> ApplicationError {
    match error {
        SchedulerError::JobNotFound(_) | SchedulerError::PrinterNotFound(_) => {
            ApplicationError::NotFound(error.to_string())
        }
        _ => conflict(&error.to_string()),
    }
}

fn require_active(state: &EntryState) -> Result<(), ApplicationError> {
    if state.active {
        Ok(())
    } else {
        Err(conflict("ese intento ya terminó"))
    }
}

fn to_job(piece: WaitingPiece) -> JobRequest {
    JobRequest {
        ticket: Ticket::new(piece.print_request_id),
        piece_number: piece.piece_number,
        priority: Priority::from_email(&piece.email),
        duration_minutes: (piece.estimated_minutes.unwrap_or(DEFAULT_PIECE_MINUTES)
            + TOTAL_MARGIN_MINUTES)
            .ceil() as u32,
        // Las impresoras todavía no registran capacidad usable ni materiales en la base.
        required_capacity_mm3: None,
        required_material: None,
        status: JobStatus::Pending,
    }
}

/// Busca turno para todas las piezas de solicitudes aprobadas que no tienen uno y los
/// guarda como sugerencias. Antes descarta las sugerencias que quedaron en el pasado
/// sin confirmar, para proponerlas de nuevo. Devuelve cuántas sugerencias creó.
pub(crate) fn plan_suggestions(
    database: &Database,
    now: DateTime<Utc>,
    hours: &LabHours,
) -> Result<usize, ApplicationError> {
    let mut transaction = database.begin()?;
    transaction.discard_past_suggestions(now)?;

    let mut scheduler = Scheduler::new(transaction.printers()?, hours.clone());
    for piece in transaction.waiting_pieces()? {
        scheduler.enqueue_job(to_job(piece));
    }

    let suggestions = scheduler.dispatch_all(now);
    for suggestion in &suggestions {
        let Some((start, end)) = slot_bounds(&suggestion.slot) else {
            continue;
        };
        transaction.insert_suggestion(
            suggestion.job.ticket.id,
            suggestion.job.piece_number,
            suggestion.printer_id,
            start,
            end,
        )?;
    }
    transaction.commit()?;
    Ok(suggestions.len())
}

/// Aprueba una solicitud pendiente y registra quién la aprobó. A partir de ahí sus piezas
/// entran en la agenda.
pub(crate) fn approve(
    database: &Database,
    print_request_id: i64,
    approved_by_user_id: Option<i64>,
) -> Result<Notification, ApplicationError> {
    let mut transaction = database.begin()?;
    let request = pending_request(&mut transaction, print_request_id)?;
    transaction.set_request_approved(print_request_id, approved_by_user_id)?;
    let ticket = ticket_code(print_request_id, &request.created_at);
    let notification = queue_requester_mail(
        &mut transaction,
        print_request_id,
        &request,
        approved_by_user_id,
        "aprobada",
        format!("Tu solicitud {} fue aprobada", ticket),
        format!(
            "Hola {}: aprobamos tu solicitud {}. El laboratorio la va a programar en sus \
             impresoras. Cuando empiece a imprimirse te vamos a avisar por mail con la fecha \
             estimada de finalización.",
            request.name, ticket
        ),
    )?;
    transaction.commit()?;
    Ok(notification)
}

/// Rechaza una solicitud pendiente: es definitivo. Sus piezas quedan canceladas y el
/// solicitante recibe el motivo por mail.
pub fn reject(
    database: &Database,
    print_request_id: i64,
    reason: &str,
    rejected_by_user_id: Option<i64>,
) -> Result<Notification, ApplicationError> {
    let reason = required_reason(reason, "hay que indicar el motivo del rechazo")?;
    let mut transaction = database.begin()?;
    let request = pending_request(&mut transaction, print_request_id)?;
    transaction.set_request_rejected(print_request_id, reason, rejected_by_user_id)?;
    let ticket = ticket_code(print_request_id, &request.created_at);
    let notification = queue_requester_mail(
        &mut transaction,
        print_request_id,
        &request,
        rejected_by_user_id,
        "rechazada",
        format!("Tu solicitud {} fue rechazada", ticket),
        format!(
            "Hola {}: tu solicitud {} no fue aprobada por el laboratorio. Motivo: {}",
            request.name,
            ticket,
            with_final_period(reason)
        ),
    )?;
    transaction.commit()?;
    Ok(notification)
}

/// Las piezas ya impresas se conservan: si hay alguna, la solicitud queda lista para
/// retirar en lugar de cancelada.
pub(crate) fn cancel_request(
    database: &Database,
    print_request_id: i64,
    reason: &str,
    now: DateTime<Utc>,
) -> Result<Option<Notification>, ApplicationError> {
    let reason = required_reason(reason, MISSING_CANCELLATION_REASON)?;
    let mut transaction = database.begin()?;
    let request = transaction
        .request_summary(print_request_id)?
        .ok_or_else(|| ApplicationError::NotFound(format!("la solicitud {}", print_request_id)))?;
    if !matches!(
        request.status,
        PrintRequestStatus::Aprobada | PrintRequestStatus::EnEjecucion
    ) {
        return Err(conflict(
            "solo se puede cancelar una solicitud aprobada o en ejecución",
        ));
    }
    let counts = transaction.piece_counts(print_request_id)?;
    if counts.started > counts.finished {
        return Err(conflict(
            "la solicitud tiene una pieza imprimiéndose: primero marcala como finalizada o fallida",
        ));
    }
    for piece in transaction.request_pieces(print_request_id)? {
        let takes_reason = match piece.status {
            PieceStatus::Pendiente | PieceStatus::Programada => true,
            // Las que se cancelaron antes de la migración 0016 no tienen motivo.
            PieceStatus::Cancelada => piece.cancellation_reason.is_none(),
            PieceStatus::EnEjecucion | PieceStatus::Finalizada => false,
        };
        if takes_reason {
            transaction.set_piece_cancelled(print_request_id, piece.piece_number, reason)?;
        }
    }
    transaction.close_active_entries(print_request_id, "cancelada")?;
    let notification = refresh_request_status(&mut transaction, print_request_id, now)?;
    transaction.commit()?;
    Ok(notification)
}

fn required_reason<'a>(reason: &'a str, missing: &str) -> Result<&'a str, ApplicationError> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(ApplicationError::BadRequest(missing.to_string()));
    }
    validate_notes(Some(reason))?;
    Ok(reason)
}

fn pending_request(
    transaction: &mut Transaction,
    print_request_id: i64,
) -> Result<RequestSummary, ApplicationError> {
    let request = transaction
        .request_summary(print_request_id)?
        .ok_or_else(|| ApplicationError::NotFound(format!("la solicitud {}", print_request_id)))?;
    match request.status {
        PrintRequestStatus::Pendiente => Ok(request),
        PrintRequestStatus::Rechazada => Err(conflict("la solicitud ya fue rechazada")),
        _ => Err(conflict("la solicitud ya estaba aprobada")),
    }
}

fn with_final_period(text: &str) -> String {
    if text.ends_with(['.', '!', '?']) {
        text.to_string()
    } else {
        format!("{}.", text)
    }
}

/// Guarda el G-code que subió un operador: reemplaza al automático. Si alguna pieza de
/// ese archivo ya tenía turno (sin empezar), se saca para volver a sugerirla con la
/// duración nueva y que el operador la revise y confirme otra vez.
pub(crate) fn replace_gcode(
    database: &Database,
    key: FileKey,
    gcode: &Gcode,
) -> Result<(), ApplicationError> {
    let mut transaction = database.begin()?;
    let (exists, printing) = transaction.file_state(key)?;
    if !exists {
        return Err(ApplicationError::NotFound(format!(
            "el archivo {} de la solicitud {}",
            key.file_number, key.print_request_id
        )));
    }
    if printing {
        return Err(conflict(
            "una pieza de este archivo se está imprimiendo: no se puede cambiar su G-code",
        ));
    }
    transaction.save_operator_gcode(key, gcode)?;
    transaction.unschedule_file(key, false)?;
    transaction.commit()
}

/// Guarda el G-code que generó el slicer, salvo que un operador ya haya subido el suyo.
/// Las sugerencias sin confirmar de ese archivo se descartan, porque se calcularon sin
/// saber cuánto dura: la agenda las vuelve a proponer con la duración real.
pub(crate) fn save_sliced_gcode(
    database: &Database,
    key: FileKey,
    gcode: &Gcode,
) -> Result<(), ApplicationError> {
    let mut transaction = database.begin()?;
    if transaction.save_auto_gcode(key, gcode)? {
        transaction.unschedule_file(key, true)?;
    }
    transaction.commit()
}

/// El operador confirma la sugerencia y la pieza queda programada. Se imprime con el
/// G-code del operador si lo subió, o con el automático si le sirve ese.
pub(crate) fn confirm_entry(database: &Database, id: i64) -> Result<(), ApplicationError> {
    let mut transaction = database.begin()?;
    let state = transaction.entry_state(id)?;
    require_active(&state)?;
    if state.confirmed {
        return Err(conflict("ese turno ya estaba confirmado"));
    }
    if !state.has_gcode {
        return Err(conflict(
            "esta pieza todavía no tiene G-code: esperá a que se genere el automático o subí el tuyo",
        ));
    }
    transaction.mark_entry_confirmed(id)?;
    transaction.set_piece_status(state.print_request_id, state.piece_number, "programada")?;
    transaction.commit()
}

/// Arranca a mano la impresión de una pieza confirmada (por ejemplo, antes de su hora).
pub(crate) fn start_entry(
    database: &Database,
    id: i64,
    now: DateTime<Utc>,
) -> Result<Option<Notification>, ApplicationError> {
    let mut transaction = database.begin()?;
    let state = transaction.entry_state(id)?;
    require_active(&state)?;
    if !state.confirmed || state.piece_status != PieceStatus::Programada {
        return Err(conflict("primero hay que confirmar el turno"));
    }
    if transaction.printer_is_printing(state.printer_id)? {
        return Err(conflict(
            "la impresora todavía está imprimiendo otra pieza: primero marcala como finalizada o fallida",
        ));
    }
    let notification = start_printing(&mut transaction, &state, id, now)?;
    transaction.commit()?;
    Ok(notification)
}

/// Arranca solos los turnos confirmados cuya hora ya llegó. Si la impresora sigue con
/// otra pieza (porque se atrasó), ese turno espera hasta que la anterior termine.
pub(crate) fn start_due_entries(
    database: &Database,
    now: DateTime<Utc>,
) -> Result<Vec<Notification>, ApplicationError> {
    let mut transaction = database.begin()?;
    let mut notifications = Vec::new();
    for id in transaction.due_entries(now)? {
        let state = transaction.entry_state(id)?;
        // Se vuelve a mirar en cada vuelta: si dos turnos de la misma impresora ya
        // vencieron, arranca solo el primero.
        if transaction.printer_is_printing(state.printer_id)? {
            continue;
        }
        notifications.extend(start_printing(&mut transaction, &state, id, now)?);
    }
    transaction.commit()?;
    Ok(notifications)
}

/// Termina la impresión de una pieza: bien (queda finalizada) o mal (el intento queda
/// como fallido y la pieza vuelve a esperar turno). Guarda cuándo terminó y, si el
/// operador las indicó, las notas.
pub(crate) fn finish_entry(
    database: &Database,
    id: i64,
    succeeded: bool,
    notes: Option<&str>,
    now: DateTime<Utc>,
) -> Result<Option<Notification>, ApplicationError> {
    validate_notes(notes)?;
    let mut transaction = database.begin()?;
    let state = transaction.entry_state(id)?;
    require_active(&state)?;
    if !state.is_printing() {
        return Err(conflict("la pieza no se está imprimiendo"));
    }
    let (result, piece_status) = if succeeded {
        ("finalizada", "finalizada")
    } else {
        ("fallida", "pendiente")
    };
    let notes = notes.map(str::trim).filter(|notes| !notes.is_empty());
    transaction.record_finish(id, result, now, notes)?;
    transaction.set_piece_status(state.print_request_id, state.piece_number, piece_status)?;
    let notification = refresh_request_status(&mut transaction, state.print_request_id, now)?;
    transaction.commit()?;
    Ok(notification)
}

/// La pieza no se va a imprimir. Si se está imprimiendo, hay que marcarla como fallida.
pub(crate) fn cancel_entry(
    database: &Database,
    id: i64,
    reason: &str,
    now: DateTime<Utc>,
) -> Result<Option<Notification>, ApplicationError> {
    let reason = required_reason(reason, MISSING_CANCELLATION_REASON)?;
    let mut transaction = database.begin()?;
    let state = transaction.entry_state(id)?;
    require_active(&state)?;
    if state.is_printing() {
        return Err(conflict(
            "la pieza se está imprimiendo: marcala como fallida",
        ));
    }
    transaction.set_entry_result(id, "cancelada")?;
    transaction.set_piece_cancelled(state.print_request_id, state.piece_number, reason)?;
    let notification = refresh_request_status(&mut transaction, state.print_request_id, now)?;
    transaction.commit()?;
    Ok(notification)
}

/// Mueve un turno que no empezó a otra impresora u horario, con la misma duración. El
/// scheduler valida el cambio: que la impresora exista y reciba trabajos, y que el turno
/// no se superponga con otro (sin contar el suyo).
pub(crate) fn relocate_entry(
    database: &Database,
    id: i64,
    printer_id: i64,
    start: DateTime<Utc>,
) -> Result<(), ApplicationError> {
    let mut transaction = database.begin()?;
    let state = transaction.entry_state(id)?;
    require_active(&state)?;
    if state.is_printing() {
        return Err(conflict("la pieza se está imprimiendo: no se puede mover"));
    }
    let (Some(old_start), Some(old_end)) = (
        parse_agenda_date_time(&state.start_at),
        parse_agenda_date_time(&state.end_at),
    ) else {
        return Err(ApplicationError::InternalServerError(format!(
            "turno {} con fecha inválida",
            id
        )));
    };

    let job_id = (state.print_request_id, state.piece_number);
    let job = to_job(transaction.piece_to_schedule(state.print_request_id, state.piece_number)?);
    let mut scheduler = Scheduler::new(transaction.printers()?, LabHours::standard());
    scheduler.scheduled_jobs.push(ScheduledJob {
        printer_id: state.printer_id,
        job,
        slot: TimeRange::Absolute {
            start: old_start,
            end: old_end,
        },
    });
    scheduler
        .reschedule_job(job_id, printer_id, start)
        .map_err(scheduler_error)?;
    let moved = scheduler.scheduled_job(job_id).map_err(scheduler_error)?;
    let Some((start, end)) = slot_bounds(&moved.slot) else {
        return Err(ApplicationError::InternalServerError(format!(
            "turno {} sin horario",
            id
        )));
    };

    transaction.update_entry_slot(id, printer_id, start, end)?;
    transaction.commit()
}

/// Cambia el estado de una impresora. Si deja de estar disponible, sus turnos que no
/// empezaron se sacan para volver a sugerirlos en otra.
pub(crate) fn change_printer_status(
    database: &Database,
    printer_id: i64,
    status: &str,
) -> Result<(), ApplicationError> {
    let mut transaction = database.begin()?;
    if !transaction.set_printer_status(printer_id, status)? {
        return Err(ApplicationError::NotFound(format!(
            "la impresora {}",
            printer_id
        )));
    }
    if status != "available" {
        release_printer(&mut transaction, printer_id)?;
    }
    transaction.commit()
}

/// Da de baja una impresora y saca sus turnos que no empezaron.
pub(crate) fn retire_printer(database: &Database, printer_id: i64) -> Result<(), ApplicationError> {
    let mut transaction = database.begin()?;
    if !transaction.deactivate_printer(printer_id)? {
        return Err(ApplicationError::NotFound(format!(
            "la impresora {}",
            printer_id
        )));
    }
    release_printer(&mut transaction, printer_id)?;
    transaction.commit()
}

/// Saca de la agenda los intentos de una impresora que todavía no empezaron (para que se
/// vuelvan a sugerir en otra). Si tiene una pieza imprimiéndose, no se puede.
fn release_printer(transaction: &mut Transaction, printer_id: i64) -> Result<(), ApplicationError> {
    if transaction.printer_is_printing(printer_id)? {
        return Err(conflict(
            "la impresora tiene una pieza imprimiéndose: primero marcala como finalizada o fallida",
        ));
    }
    transaction.unschedule_printer(printer_id)
}

/// Pasa a imprimiéndose la pieza de un turno confirmado y actualiza su solicitud.
fn start_printing(
    transaction: &mut Transaction,
    state: &EntryState,
    entry_id: i64,
    now: DateTime<Utc>,
) -> Result<Option<Notification>, ApplicationError> {
    transaction.set_piece_status(state.print_request_id, state.piece_number, "en_ejecucion")?;
    transaction.record_start(entry_id, state.print_request_id, state.piece_number, now)?;
    refresh_request_status(transaction, state.print_request_id, now)
}

fn status_rank(status: &str) -> u8 {
    match status {
        "aprobada" => 1,
        "en_ejecucion" => 2,
        "finalizada" | "cancelada" => 3,
        _ => 0,
    }
}

fn request_status_from(counts: PieceCounts) -> &'static str {
    if counts.pieces == 0 {
        "cancelada"
    } else if counts.finished == counts.pieces {
        "finalizada"
    } else if counts.started > 0 {
        "en_ejecucion"
    } else {
        "aprobada"
    }
}

/// Recalcula el estado de una solicitud aprobada a partir de sus piezas (las canceladas
/// no cuentan; si están todas canceladas, la solicitud también). Solo avanza, nunca
/// retrocede: si la única pieza que empezó falla, la solicitud sigue en ejecución, así el
/// mail de inicio no se manda dos veces.
/// Si el estado cambia, deja registrado el mail para el solicitante.
fn refresh_request_status(
    transaction: &mut Transaction,
    print_request_id: i64,
    now: DateTime<Utc>,
) -> Result<Option<Notification>, ApplicationError> {
    let request = transaction
        .request_summary(print_request_id)?
        .ok_or_else(|| ApplicationError::NotFound(format!("la solicitud {}", print_request_id)))?;
    if request.status == PrintRequestStatus::Pendiente {
        return Ok(None);
    }
    let counts = transaction.piece_counts(print_request_id)?;
    let computed = request_status_from(counts);
    if status_rank(computed) <= status_rank(request.status.as_str()) {
        return Ok(None);
    }
    transaction.set_request_status(print_request_id, computed)?;

    let ticket = ticket_code(print_request_id, &request.created_at);
    let cancelled = cancelled_pieces(transaction, print_request_id)?;
    let cancelled_text = cancelled_pieces_text(&ticket, &cancelled);
    let (kind, subject, body) = match computed {
        "en_ejecucion" => {
            let finish = transaction.latest_planned_end(print_request_id)?;
            (
                "inicio",
                format!("Tu pedido {} empezó a imprimirse", ticket),
                format!(
                    "Hola {}: empezamos a imprimir tu pedido {}. {}{}Cuando {} piezas \
                     estén terminadas te vamos a mandar otro mail para que pases a retirarlo; \
                     hasta que no te llegue ese mail, las piezas no están listas para retirar.",
                    request.name,
                    ticket,
                    cancelled_text,
                    ready_estimate(now.date_naive(), finish.map(|end| end.date_naive())),
                    if cancelled.is_empty() {
                        "todas las"
                    } else {
                        "las demás"
                    },
                ),
            )
        }
        "finalizada" => {
            let printed = if cancelled.is_empty() {
                format!("ya imprimimos todas las piezas de tu pedido {}. ", ticket)
            } else {
                format!(
                    "tu pedido {} está listo: imprimimos {} de {} piezas. {}",
                    ticket,
                    counts.finished,
                    counts.finished + cancelled.len() as i64,
                    cancelled_text
                )
            };
            (
                "listo",
                format!("Tu pedido {} está listo para retirar", ticket),
                format!(
                    "Hola {}: {}Podés pasar a retirarlo por el Laboratorio de Manufactura \
                     Aditiva, Av. Paseo Colón 850. Horario de atención: {}.",
                    request.name,
                    printed,
                    lab_hours_text()
                ),
            )
        }
        "cancelada" => (
            "cancelada",
            format!("Tu trabajo {} fue cancelado", ticket),
            format!(
                "Hola {}: el laboratorio canceló tu trabajo {} y no se va a imprimir. {}",
                request.name, ticket, cancelled_text
            )
            .trim_end()
            .to_string(),
        ),
        _ => return Ok(None),
    };
    queue_requester_mail(
        transaction,
        print_request_id,
        &request,
        request.approved_by_user_id,
        kind,
        subject,
        body,
    )
    .map(Some)
}

pub(crate) fn cancelled_pieces(
    transaction: &mut Transaction,
    print_request_id: i64,
) -> Result<Vec<RequestPiece>, ApplicationError> {
    let mut pieces = transaction.request_pieces(print_request_id)?;
    pieces.retain(|piece| piece.status == PieceStatus::Cancelada);
    Ok(pieces)
}

pub(crate) fn cancelled_pieces_text(ticket: &str, pieces: &[RequestPiece]) -> String {
    let mut by_reason: Vec<(Option<&str>, Vec<String>)> = Vec::new();
    for piece in pieces {
        let reason = piece.cancellation_reason.as_deref();
        let name = format!(
            "{} ({})",
            piece_code(ticket, piece.piece_number),
            piece.file_name
        );
        match by_reason.iter_mut().find(|(known, _)| *known == reason) {
            Some((_, names)) => names.push(name),
            None => by_reason.push((reason, vec![name])),
        }
    }
    by_reason
        .into_iter()
        .map(|(reason, names)| {
            let cancelled = if names.len() == 1 {
                format!("La pieza {} fue cancelada. ", names[0])
            } else {
                format!("Las piezas {} fueron canceladas. ", join_list(&names))
            };
            let reason = reason.map_or_else(String::new, |reason| {
                format!("Motivo: {} ", with_final_period(reason))
            });
            cancelled + &reason
        })
        .collect()
}

fn join_list(items: &[String]) -> String {
    match items.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} y {}", rest.join(", "), last),
        Some((last, _)) => last.clone(),
        None => String::new(),
    }
}

/// Deja registrado un mail para el solicitante. Sale con el remitente que corresponda
/// al modo activo (`operator_sender`).
fn queue_requester_mail(
    transaction: &mut Transaction,
    print_request_id: i64,
    request: &RequestSummary,
    operator_user_id: Option<i64>,
    kind: &'static str,
    subject: String,
    body: String,
) -> Result<Notification, ApplicationError> {
    let sender_email = operator_sender(transaction, operator_user_id)?;
    transaction.insert_notification(&NewNotification {
        print_request_id,
        kind,
        sender_email,
        email: request.email.clone(),
        subject: subject.clone(),
        body,
    })?;
    Ok(Notification {
        email: request.email.clone(),
        subject,
    })
}

pub(crate) fn ready_date(last_day: NaiveDate) -> Option<NaiveDate> {
    last_day.checked_add_days(Days::new(READY_MARGIN_DAYS as u64))
}

/// Cuándo estaría listo el pedido según el último turno de la agenda (confirmado o
/// sugerido), con `READY_MARGIN_DAYS` de margen. Vacío si no tiene turnos.
fn ready_estimate(today: NaiveDate, last_day: Option<NaiveDate>) -> String {
    let Some(ready) = last_day.and_then(ready_date) else {
        return String::new();
    };
    let days = (ready - today).num_days().max(1);
    let when = if days == 1 {
        format!("mañana ({})", ready.format("%d/%m"))
    } else {
        format!(
            "en aproximadamente {} días (alrededor del {})",
            days,
            ready.format("%d/%m")
        )
    };
    format!(
        "Estimamos que va a estar listo {}. Es un tiempo aproximado y puede cambiar según la \
         agenda del laboratorio. ",
        when
    )
}

/// El horario de `LAB_HOURS` en palabras: "lunes de 13 a 22 h, martes de 14 a 20 h y ...".
fn lab_hours_text() -> String {
    const DAYS: [&str; 7] = [
        "lunes",
        "martes",
        "miércoles",
        "jueves",
        "viernes",
        "sábados",
        "domingos",
    ];
    let days: Vec<String> = DAYS
        .iter()
        .zip(LAB_HOURS)
        .filter_map(|(day, hours)| {
            hours.map(|(open, close)| format!("{} de {} a {} h", day, open, close))
        })
        .collect();
    join_list(&days)
}

/// Si el modo activo es por operador y la solicitud la aprobó un usuario, su email es el
/// remitente; si no, `None` (sale con el remitente global).
fn operator_sender(
    transaction: &mut Transaction,
    approved_by_user_id: Option<i64>,
) -> Result<Option<String>, ApplicationError> {
    if transaction.email_sender_mode()? != EmailSenderMode::Operator {
        return Ok(None);
    }
    match approved_by_user_id {
        Some(user_id) => transaction.user_email(user_id),
        None => Ok(None),
    }
}

/// Los casos que el scheduler de Martín probaba en memoria, ahora contra la base: el
/// scheduler calcula y lo que queda guardado en `agenda_entries` es lo que se verifica.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::{test_database, unknown_parameters};
    use crate::models::agenda::AgendaEntry;
    use crate::models::lma::PrinterStatus;
    use crate::models::print_request::{NewPrintFile, NewPrintRequest};
    use crate::models::status::PieceStatus;
    use crate::slicer::gcode_info::read_gcode;

    const FROM: &str = "2000-01-01T00:00";
    const TO: &str = "2100-01-01T00:00";

    /// Enero de 2030 (el lunes 7 abre de 13 a 22, el viernes 11 de 14 a 20).
    fn january(day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
        parse_agenda_date_time(&format!("2030-01-{day:02}T{hour:02}:{minute:02}")).unwrap()
    }

    fn monday(hour: u32, minute: u32) -> DateTime<Utc> {
        january(7, hour, minute)
    }

    /// Una solicitud aprobada con `copies` piezas cuyo G-code estima `minutes` minutos. El
    /// turno dura eso más `TOTAL_MARGIN_MINUTES` (60).
    fn approved_request(database: &Database, email: &str, copies: u32, minutes: u32) -> i64 {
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
                    copies,
                }],
            )
            .unwrap();
        let file = FileKey {
            print_request_id: request.id,
            file_number: 1,
        };
        save_sliced_gcode(
            database,
            file,
            &read_gcode(&format!(";TIME:{}\n", minutes * 60)),
        )
        .unwrap();
        approve(database, request.id, None).unwrap();
        request.id
    }

    fn plan(database: &Database, now: DateTime<Utc>) -> usize {
        plan_suggestions(database, now, &LabHours::standard()).unwrap()
    }

    fn active_entries(database: &Database) -> Vec<AgendaEntry> {
        database
            .list_agenda(FROM, TO)
            .unwrap()
            .into_iter()
            .filter(|entry| entry.result.is_none())
            .collect()
    }

    fn printer_status(database: &Database, printer_id: i64) -> PrinterStatus {
        database
            .list_printers()
            .unwrap()
            .into_iter()
            .find(|printer| printer.id == printer_id)
            .unwrap()
            .status
    }

    fn slot(entry: &AgendaEntry) -> (i64, &str, &str) {
        (entry.printer_id, entry.start.as_str(), entry.end.as_str())
    }

    #[test]
    fn test_scheduler_priority_then_sjf_ordering() {
        let database = test_database();
        retire_printer(&database, 2).unwrap();
        let external = approved_request(&database, "user@external.com", 1, 30);
        let long_fiuba = approved_request(&database, "user@fi.uba.ar", 1, 120);
        let short_fiuba = approved_request(&database, "user2@fi.uba.ar", 1, 45);

        assert_eq!(plan(&database, monday(13, 0)), 3);

        // Primero FIUBA y, entre los de FIUBA, el más corto; una pieza detrás de la otra.
        let entries = active_entries(&database);
        let order: Vec<i64> = entries.iter().map(|entry| entry.print_request_id).collect();
        assert_eq!(order, vec![short_fiuba, long_fiuba, external]);
        assert_eq!(
            slot(&entries[0]),
            (1, "2030-01-07T13:00", "2030-01-07T14:45")
        );
        assert_eq!(
            slot(&entries[1]),
            (1, "2030-01-07T14:45", "2030-01-07T17:45")
        );
    }

    #[test]
    fn test_scheduler_after_closing_moves_to_the_next_open_day() {
        let database = test_database();
        approved_request(&database, "alumno@fi.uba.ar", 1, 60);

        // El viernes cierra a las 20: la pieza va al lunes a la apertura.
        plan(&database, january(11, 20, 30));

        assert_eq!(active_entries(&database)[0].start, "2030-01-14T13:00");
    }

    #[test]
    fn test_scheduler_operator_confirmation_flow() {
        let database = test_database();
        approved_request(&database, "docente@uba.ar", 1, 60);
        plan(&database, monday(13, 0));
        let entry = active_entries(&database)[0].clone();

        confirm_entry(&database, entry.id).unwrap();
        assert_eq!(
            start_due_entries(&database, monday(13, 0)).unwrap().len(),
            1
        );
        assert_eq!(
            printer_status(&database, entry.printer_id),
            PrinterStatus::Busy
        );

        finish_entry(&database, entry.id, true, None, monday(15, 0)).unwrap();
        assert_eq!(
            printer_status(&database, entry.printer_id),
            PrinterStatus::Available
        );
        let finished = database.get_agenda_entry(entry.id).unwrap();
        assert_eq!(finished.result.as_deref(), Some("finalizada"));
        assert_eq!(finished.piece_status, PieceStatus::Finalizada);
    }

    #[test]
    fn placing_a_waiting_piece_by_hand_takes_it_out_of_the_queue() {
        let database = test_database();
        approved_request(&database, "a@fi.uba.ar", 1, 30);
        plan(&database, monday(13, 0));
        let entry = active_entries(&database)[0].id;

        relocate_entry(&database, entry, 2, monday(15, 30)).unwrap();

        let moved = database.get_agenda_entry(entry).unwrap();
        assert_eq!(slot(&moved), (2, "2030-01-07T15:30", "2030-01-07T17:00"));
        // Ya tiene su turno: al volver a planificar no se sugiere de nuevo.
        assert_eq!(plan(&database, monday(13, 0)), 0);
        assert_eq!(active_entries(&database).len(), 1);
    }

    #[test]
    fn moves_reject_overlaps_and_unknown_ids() {
        let database = test_database();
        approved_request(&database, "a@fi.uba.ar", 2, 60);
        plan(&database, monday(13, 0));
        let entries = active_entries(&database);
        let (first, second) = (&entries[0], &entries[1]);

        let overlap = relocate_entry(&database, second.id, first.printer_id, monday(13, 30));
        assert!(
            matches!(overlap, Err(ApplicationError::Conflict(message)) if message.contains("se superpone"))
        );
        assert!(matches!(
            relocate_entry(&database, second.id, 9, monday(13, 30)),
            Err(ApplicationError::NotFound(_))
        ));
        assert!(matches!(
            relocate_entry(&database, 999, 1, monday(13, 30)),
            Err(ApplicationError::NotFound(_))
        ));
        // Nada cambió.
        assert_eq!(
            slot(&database.get_agenda_entry(second.id).unwrap()),
            slot(second)
        );
    }

    #[test]
    fn reschedule_job_moves_printer_and_time() {
        let database = test_database();
        approved_request(&database, "a@fi.uba.ar", 1, 60);
        plan(&database, monday(13, 0));
        let entry = active_entries(&database)[0].clone();
        assert_eq!(slot(&entry), (1, "2030-01-07T13:00", "2030-01-07T15:00"));

        relocate_entry(&database, entry.id, 2, monday(14, 30)).unwrap();
        assert_eq!(
            slot(&database.get_agenda_entry(entry.id).unwrap()),
            (2, "2030-01-07T14:30", "2030-01-07T16:30")
        );

        // El turno que dejó libre en la impresora 1 se puede usar.
        let other = approved_request(&database, "b@fi.uba.ar", 1, 60);
        plan(&database, monday(13, 0));
        let new_entry = active_entries(&database)
            .into_iter()
            .find(|entry| entry.print_request_id == other)
            .unwrap();
        assert_eq!(
            slot(&new_entry),
            (1, "2030-01-07T13:00", "2030-01-07T15:00")
        );
    }

    #[test]
    fn reschedule_job_within_same_printer_ignores_its_own_slot() {
        let database = test_database();
        approved_request(&database, "a@fi.uba.ar", 1, 60);
        plan(&database, monday(13, 0));
        let entry = active_entries(&database)[0].clone();

        relocate_entry(&database, entry.id, entry.printer_id, monday(13, 30)).unwrap();

        assert_eq!(
            database.get_agenda_entry(entry.id).unwrap().start,
            "2030-01-07T13:30"
        );
    }

    #[test]
    fn reschedule_job_rejects_printer_in_maintenance() {
        let database = test_database();
        approved_request(&database, "a@fi.uba.ar", 1, 60);
        plan(&database, monday(13, 0));
        let entry = active_entries(&database)[0].id;
        change_printer_status(&database, 2, "maintenance").unwrap();

        let result = relocate_entry(&database, entry, 2, monday(13, 0));

        assert!(
            matches!(result, Err(ApplicationError::Conflict(message)) if message.contains("mantenimiento"))
        );
    }

    #[test]
    fn ready_estimate_adds_the_margin_day() {
        let today = NaiveDate::from_ymd_opt(2030, 1, 7).unwrap();
        assert!(ready_estimate(today, Some(today)).contains("listo mañana (08/01)"));
        assert!(
            ready_estimate(today, Some(NaiveDate::from_ymd_opt(2030, 1, 9).unwrap()))
                .contains("listo en aproximadamente 3 días (alrededor del 10/01)")
        );
        assert_eq!(ready_estimate(today, None), "");
    }

    #[test]
    fn start_email_estimates_from_the_last_planned_entry() {
        let database = test_database();
        let request = approved_request(&database, "a@fi.uba.ar", 3, 300);
        plan(&database, monday(13, 0));
        let entries = active_entries(&database);
        let last_day = entries
            .iter()
            .map(|entry| parse_agenda_date_time(&entry.end).unwrap())
            .max()
            .unwrap()
            .date_naive();

        confirm_entry(&database, entries[0].id).unwrap();
        start_entry(&database, entries[0].id, monday(13, 0)).unwrap();

        let notification = database
            .list_notifications()
            .unwrap()
            .into_iter()
            .find(|notification| {
                notification.print_request_id == request && notification.kind == "inicio"
            })
            .unwrap();
        assert!(
            notification
                .body
                .contains(&ready_estimate(monday(13, 0).date_naive(), Some(last_day))),
            "{}",
            notification.body
        );
        assert!(notification.body.contains("Estimamos que va a estar listo"));
        assert!(
            notification.body.contains(
                "hasta que no te llegue ese mail, las piezas no están listas para retirar"
            )
        );
    }

    fn mail(database: &Database, request: i64, kind: &str) -> String {
        database
            .list_notifications()
            .unwrap()
            .into_iter()
            .find(|notification| {
                notification.print_request_id == request && notification.kind == kind
            })
            .unwrap()
            .body
    }

    fn pending_request(database: &Database, copies: u32) -> i64 {
        let (request, _, _) = database
            .create_print_request_with_files(
                &NewPrintRequest {
                    name: "Ana".to_string(),
                    email: "ana@fi.uba.ar".to_string(),
                    description: "Pieza".to_string(),
                    parameters: unknown_parameters(),
                },
                &[NewPrintFile {
                    file_name: "pieza.stl".to_string(),
                    bytes: b"solid pieza".to_vec(),
                    copies,
                }],
            )
            .unwrap();
        request.id
    }

    #[test]
    fn approving_queues_the_approval_mail() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 1, 60);

        assert!(mail(&database, request, "aprobada").contains("aprobamos tu solicitud"));
        assert!(matches!(
            approve(&database, request, None),
            Err(ApplicationError::Conflict(_))
        ));
    }

    #[test]
    fn rejecting_needs_a_reason_and_is_final() {
        let database = test_database();
        let request = pending_request(&database, 2);

        assert!(matches!(
            reject(&database, request, "   ", None),
            Err(ApplicationError::BadRequest(_))
        ));
        assert!(matches!(
            reject(&database, request, &"x".repeat(501), None),
            Err(ApplicationError::BadRequest(_))
        ));
        reject(&database, request, "  La pieza no entra en la cama  ", None).unwrap();

        let rejected = database
            .list_print_requests()
            .unwrap()
            .into_iter()
            .find(|item| item.id == request)
            .unwrap();
        assert_eq!(rejected.status, PrintRequestStatus::Rechazada);
        assert_eq!(
            rejected.rejection_reason.as_deref(),
            Some("La pieza no entra en la cama")
        );
        assert!(
            mail(&database, request, "rechazada").contains("Motivo: La pieza no entra en la cama.")
        );
        assert!(
            database
                .list_pieces_for_stats()
                .unwrap()
                .iter()
                .filter(|piece| piece.print_request_id == request)
                .all(|piece| piece.status == PieceStatus::Cancelada)
        );
        assert!(matches!(
            approve(&database, request, None),
            Err(ApplicationError::Conflict(message)) if message.contains("rechazada")
        ));
        assert!(matches!(
            reject(&database, request, "otra vez", None),
            Err(ApplicationError::Conflict(_))
        ));
        assert_eq!(plan(&database, monday(13, 0)), 0);
    }

    #[test]
    fn only_pending_requests_can_be_rejected() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 1, 60);

        assert!(matches!(
            reject(&database, request, "tarde", None),
            Err(ApplicationError::Conflict(message)) if message.contains("aprobada")
        ));
        assert!(matches!(
            reject(&database, 999, "no existe", None),
            Err(ApplicationError::NotFound(_))
        ));
    }

    #[test]
    fn lab_hours_text_lists_the_open_days() {
        assert_eq!(
            lab_hours_text(),
            "lunes de 13 a 22 h, martes de 14 a 20 h, miércoles de 13 a 22 h, jueves de 13 a 20 h \
             y viernes de 14 a 20 h"
        );
    }

    #[test]
    fn cancel_and_complete_release_the_printer() {
        let database = test_database();
        approved_request(&database, "a@fi.uba.ar", 2, 60);
        plan(&database, monday(13, 0));
        let entries = active_entries(&database);
        let (cancelled, completed) = (entries[0].id, entries[1].id);

        cancel_entry(&database, cancelled, "No hace falta", monday(13, 0)).unwrap();
        confirm_entry(&database, completed).unwrap();
        start_entry(&database, completed, monday(13, 0)).unwrap();
        finish_entry(&database, completed, true, None, monday(14, 0)).unwrap();

        assert!(active_entries(&database).is_empty());
        assert!(
            database
                .list_printers()
                .unwrap()
                .iter()
                .all(|printer| printer.occupied_slots.is_empty()
                    && printer.status == PrinterStatus::Available)
        );
        // Los dos turnos quedaron libres: una pieza nueva arranca a las 13 en la impresora 1.
        approved_request(&database, "b@fi.uba.ar", 1, 60);
        plan(&database, monday(13, 0));
        assert_eq!(
            slot(&active_entries(&database)[0]),
            (1, "2030-01-07T13:00", "2030-01-07T15:00")
        );
    }

    fn status_of(database: &Database, request: i64) -> PrintRequestStatus {
        database
            .list_print_requests()
            .unwrap()
            .into_iter()
            .find(|item| item.id == request)
            .unwrap()
            .status
    }

    fn code(database: &Database, request: i64, piece_number: i64) -> String {
        let ticket = database
            .list_print_requests()
            .unwrap()
            .into_iter()
            .find(|item| item.id == request)
            .unwrap()
            .ticket();
        piece_code(&ticket, piece_number)
    }

    fn entry_of(database: &Database, piece_number: i64) -> i64 {
        active_entries(database)
            .into_iter()
            .find(|entry| entry.piece_number == piece_number)
            .unwrap()
            .id
    }

    fn start_piece(database: &Database, piece_number: i64) -> i64 {
        let entry = entry_of(database, piece_number);
        confirm_entry(database, entry).unwrap();
        start_entry(database, entry, monday(13, 0)).unwrap();
        entry
    }

    fn print_piece(database: &Database, piece_number: i64) {
        let entry = start_piece(database, piece_number);
        finish_entry(database, entry, true, None, monday(14, 0)).unwrap();
    }

    #[test]
    fn cancelling_needs_a_valid_reason_or_nothing_changes() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 1, 60);
        plan(&database, monday(13, 0));
        let entry = entry_of(&database, 1);

        for reason in ["   ".to_string(), "x".repeat(501)] {
            assert!(matches!(
                cancel_entry(&database, entry, &reason, monday(13, 0)),
                Err(ApplicationError::BadRequest(_))
            ));
            assert!(matches!(
                cancel_request(&database, request, &reason, monday(13, 0)),
                Err(ApplicationError::BadRequest(_))
            ));
        }

        assert_eq!(active_entries(&database).len(), 1);
        assert_eq!(status_of(&database, request), PrintRequestStatus::Aprobada);
    }

    #[test]
    fn mails_explain_the_pieces_cancelled_before_and_after_starting() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 3, 60);
        plan(&database, monday(13, 0));

        cancel_entry(
            &database,
            entry_of(&database, 1),
            " Muy fina ",
            monday(13, 0),
        )
        .unwrap();
        print_piece(&database, 2);

        let first = format!(
            "La pieza {} (pieza.stl) fue cancelada. Motivo: Muy fina. ",
            code(&database, request, 1)
        );
        let start_mail = mail(&database, request, "inicio");
        assert!(start_mail.contains(&first), "{start_mail}");
        assert!(start_mail.contains("Cuando las demás piezas estén terminadas"));

        cancel_entry(&database, entry_of(&database, 3), "Se rompe", monday(14, 0)).unwrap();

        let ready_mail = mail(&database, request, "listo");
        assert_eq!(
            status_of(&database, request),
            PrintRequestStatus::Finalizada
        );
        assert!(
            ready_mail.contains("imprimimos 1 de 3 piezas"),
            "{ready_mail}"
        );
        assert!(ready_mail.contains(&first), "{ready_mail}");
        assert!(ready_mail.contains(&format!(
            "La pieza {} (pieza.stl) fue cancelada. Motivo: Se rompe. ",
            code(&database, request, 3)
        )));
        assert!(!ready_mail.contains("todas las piezas"));
        assert_eq!(
            database.notification_kinds(request).unwrap(),
            vec!["recibida", "aprobada", "inicio", "listo"]
        );
    }

    #[test]
    fn mails_do_not_mention_cancellations_when_there_are_none() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 1, 60);
        plan(&database, monday(13, 0));

        print_piece(&database, 1);

        let start_mail = mail(&database, request, "inicio");
        assert!(start_mail.contains("Cuando todas las piezas estén terminadas"));
        assert!(!start_mail.contains("cancelada"));
        let ready_mail = mail(&database, request, "listo");
        assert!(ready_mail.contains("ya imprimimos todas las piezas de tu pedido"));
        assert!(!ready_mail.contains("cancelada"));
    }

    #[test]
    fn cancelling_every_piece_cancels_the_request() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 2, 60);
        plan(&database, monday(13, 0));

        let failed = start_piece(&database, 1);
        finish_entry(&database, failed, false, None, monday(14, 0)).unwrap();
        plan(&database, monday(14, 0));
        cancel_entry(
            &database,
            entry_of(&database, 1),
            "Falla siempre",
            monday(14, 0),
        )
        .unwrap();
        assert_eq!(
            status_of(&database, request),
            PrintRequestStatus::EnEjecucion
        );
        cancel_entry(
            &database,
            entry_of(&database, 2),
            "No sirve sola",
            monday(14, 0),
        )
        .unwrap();

        assert_eq!(status_of(&database, request), PrintRequestStatus::Cancelada);
        let cancelled_mail = mail(&database, request, "cancelada");
        assert!(cancelled_mail.contains("canceló tu trabajo"));
        assert!(cancelled_mail.contains("Motivo: Falla siempre."));
        assert!(cancelled_mail.contains("Motivo: No sirve sola."));
        assert_eq!(
            database.notification_kinds(request).unwrap(),
            vec!["recibida", "aprobada", "inicio", "cancelada"]
        );
        assert_eq!(plan(&database, monday(14, 0)), 0);
    }

    #[test]
    fn cancelling_a_request_cancels_pieces_with_and_without_entry() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 3, 60);
        let other = approved_request(&database, "beto@fi.uba.ar", 1, 60);
        plan(&database, monday(13, 0));
        let first = active_entries(&database)
            .into_iter()
            .find(|entry| entry.print_request_id == request && entry.piece_number == 1)
            .unwrap();
        cancel_entry(&database, first.id, "Muy fina", monday(13, 0)).unwrap();
        let confirmed = active_entries(&database)
            .into_iter()
            .find(|entry| entry.print_request_id == request)
            .unwrap();
        confirm_entry(&database, confirmed.id).unwrap();

        cancel_request(&database, request, "Pedido duplicado", monday(13, 0)).unwrap();

        assert_eq!(status_of(&database, request), PrintRequestStatus::Cancelada);
        let cancelled_mail = mail(&database, request, "cancelada");
        assert!(cancelled_mail.contains("fue cancelada. Motivo: Muy fina."));
        assert!(
            cancelled_mail.contains(&format!(
                "Las piezas {} (pieza.stl) y {} (pieza.stl) fueron canceladas. \
                 Motivo: Pedido duplicado.",
                code(&database, request, 2),
                code(&database, request, 3)
            )),
            "{cancelled_mail}"
        );
        assert_eq!(plan(&database, monday(13, 0)), 0);
        assert!(
            active_entries(&database)
                .iter()
                .all(|entry| entry.print_request_id == other)
        );
        assert_eq!(status_of(&database, other), PrintRequestStatus::Aprobada);

        let without_entries = approved_request(&database, "caro@fi.uba.ar", 2, 60);
        cancel_request(&database, without_entries, "Sin filamento", monday(13, 0)).unwrap();
        assert!(
            mail(&database, without_entries, "cancelada")
                .ends_with("fueron canceladas. Motivo: Sin filamento.")
        );
    }

    #[test]
    fn cancelling_a_request_keeps_the_printed_pieces() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 3, 60);
        plan(&database, monday(13, 0));
        print_piece(&database, 1);

        cancel_request(&database, request, "Alcanza con una", monday(14, 0)).unwrap();

        assert_eq!(
            status_of(&database, request),
            PrintRequestStatus::Finalizada
        );
        assert!(mail(&database, request, "listo").contains("imprimimos 1 de 3 piezas"));
        assert_eq!(
            database.notification_kinds(request).unwrap(),
            vec!["recibida", "aprobada", "inicio", "listo"]
        );
    }

    #[test]
    fn a_request_with_a_piece_printing_is_not_cancelled() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 2, 60);
        plan(&database, monday(13, 0));
        start_piece(&database, 1);

        assert!(matches!(
            cancel_request(&database, request, "Tarde", monday(13, 30)),
            Err(ApplicationError::Conflict(message)) if message.contains("imprimiéndose")
        ));

        assert_eq!(
            status_of(&database, request),
            PrintRequestStatus::EnEjecucion
        );
        assert_eq!(active_entries(&database).len(), 2);
    }

    #[test]
    fn only_approved_or_running_requests_can_be_cancelled() {
        let database = test_database();
        let cancel = |request: i64| cancel_request(&database, request, "Error", monday(15, 0));
        let pending = pending_request(&database, 1);
        let rejected = pending_request(&database, 1);
        reject(&database, rejected, "No entra", None).unwrap();
        let finished = approved_request(&database, "ana@fi.uba.ar", 1, 60);
        plan(&database, monday(13, 0));
        print_piece(&database, 1);
        let cancelled = approved_request(&database, "ana@fi.uba.ar", 1, 60);
        cancel(cancelled).unwrap();

        for request in [pending, rejected, finished, cancelled] {
            assert!(matches!(
                cancel(request),
                Err(ApplicationError::Conflict(_))
            ));
        }
        assert!(matches!(cancel(999), Err(ApplicationError::NotFound(_))));
    }

    #[test]
    fn cancelling_a_request_explains_the_pieces_without_a_reason() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 1, 60);
        let mut transaction = database.begin().unwrap();
        transaction
            .set_piece_status(request, 1, "cancelada")
            .unwrap();
        transaction.commit().unwrap();

        cancel_request(&database, request, "No se retiró", monday(13, 0)).unwrap();

        assert_eq!(status_of(&database, request), PrintRequestStatus::Cancelada);
        assert!(mail(&database, request, "cancelada").contains("Motivo: No se retiró."));
    }

    #[test]
    fn cancelled_pieces_text_works_without_a_reason() {
        let piece = |piece_number: i64, reason: Option<&str>| RequestPiece {
            piece_number,
            file_name: "ala.stl".to_string(),
            status: PieceStatus::Cancelada,
            cancellation_reason: reason.map(str::to_string),
        };

        assert_eq!(cancelled_pieces_text("LMA", &[]), "");
        assert_eq!(
            cancelled_pieces_text(
                "LMA",
                &[piece(1, None), piece(2, Some("¡Se rompe!")), piece(3, None)]
            ),
            "Las piezas LMA-01 (ala.stl) y LMA-03 (ala.stl) fueron canceladas. \
             La pieza LMA-02 (ala.stl) fue cancelada. Motivo: ¡Se rompe! "
        );
    }

    fn progress(
        database: &Database,
        request: i64,
        today: DateTime<Utc>,
    ) -> crate::models::print_request::RequestProgress {
        let request = database
            .list_print_requests()
            .unwrap()
            .into_iter()
            .find(|item| item.id == request)
            .unwrap();
        crate::service::print_requests_service::request_progress(
            database,
            &format!(" {} ", request.ticket().to_lowercase()),
            &format!(" {} ", request.email.to_uppercase()),
            today.date_naive(),
        )
        .unwrap()
    }

    #[test]
    fn progress_shows_the_cancellations_only_after_starting() {
        let database = test_database();
        let request = approved_request(&database, "ana@fi.uba.ar", 3, 60);
        plan(&database, monday(13, 0));
        cancel_entry(&database, entry_of(&database, 1), "Muy fina", monday(13, 0)).unwrap();

        let approved = progress(&database, request, monday(13, 0));
        assert_eq!(approved.status, PrintRequestStatus::Aprobada);
        assert_eq!(approved.cancelled_text, "");
        assert_eq!(approved.ready_date, None);

        start_piece(&database, 2);
        let running = progress(&database, request, monday(13, 0));
        assert_eq!(running.status, PrintRequestStatus::EnEjecucion);
        assert_eq!((running.printed, running.pieces), (0, 2));
        assert!(running.cancelled_text.contains("Motivo: Muy fina."));
        assert_eq!(
            running.ready_date,
            Some(january(8, 0, 0).date_naive()),
            "el último turno termina el lunes 7, más un día de margen"
        );
        assert_eq!(
            progress(&database, request, january(9, 0, 0)).ready_date,
            None
        );

        let printing = entry_of(&database, 2);
        finish_entry(&database, printing, true, None, monday(14, 0)).unwrap();
        cancel_request(&database, request, "Alcanza con una", monday(14, 0)).unwrap();
        let finished = progress(&database, request, monday(14, 0));
        assert_eq!(finished.status, PrintRequestStatus::Finalizada);
        assert_eq!(finished.ready_date, None);
        assert!(finished.cancelled_text.contains("Motivo: Alcanza con una."));
    }

    #[test]
    fn progress_of_rejected_and_cancelled_requests_has_the_reason() {
        let database = test_database();
        let rejected = pending_request(&database, 2);
        reject(&database, rejected, "No entra", None).unwrap();
        let cancelled = approved_request(&database, "beto@fi.uba.ar", 2, 60);
        cancel_request(&database, cancelled, "Duplicado", monday(13, 0)).unwrap();

        let rejected = progress(&database, rejected, monday(13, 0));
        assert_eq!(rejected.rejection_reason.as_deref(), Some("No entra"));
        assert_eq!(rejected.cancelled_text, "");
        let cancelled = progress(&database, cancelled, monday(13, 0));
        assert_eq!(cancelled.status, PrintRequestStatus::Cancelada);
        assert!(cancelled.cancelled_text.contains("Motivo: Duplicado."));
    }
}
