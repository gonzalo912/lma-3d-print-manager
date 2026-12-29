use std::sync::mpsc::Sender;

use chrono::NaiveDate;

use crate::db::Database;
use crate::models::agenda::NewNotification;
use crate::models::print_file::FileKey;
use crate::models::print_request::{
    NewPrintRequest, PrintRequest, PrintRequestDetail, RequestProgress, UpdatedParameters,
    ticket_code,
};
use crate::models::status::PrintRequestStatus;
use crate::service::agenda_operations::{cancelled_pieces, cancelled_pieces_text, ready_date};
use crate::service::email_service::EmailNotifier;
use crate::utils::error::ApplicationError;
use crate::utils::logger::{log_error, log_info};

/// Crea la solicitud sin archivos, para tener su `id` antes de subir los modelos por chunks.
pub(crate) fn create_request(
    database: &Database,
    new_request: &NewPrintRequest,
) -> Result<PrintRequest, ApplicationError> {
    let mut transaction = database.begin()?;
    let created = transaction.insert_request(new_request)?;
    transaction.commit()?;
    Ok(created)
}

/// El solicitante terminó de subir todos sus archivos: recién ahí se le confirma que la
/// solicitud llegó. Llamarlo de nuevo no manda otro mail.
pub(crate) fn confirm_received(
    database: &Database,
    email_notifier: &EmailNotifier,
    print_request_id: i64,
) -> Result<(), ApplicationError> {
    let mut transaction = database.begin()?;
    let request = transaction
        .request_summary(print_request_id)?
        .ok_or_else(|| ApplicationError::NotFound(format!("la solicitud {}", print_request_id)))?;
    if request.status != PrintRequestStatus::Pendiente {
        return Err(ApplicationError::Conflict(
            "la solicitud ya no está pendiente".to_string(),
        ));
    }
    let ticket = ticket_code(print_request_id, &request.created_at);
    transaction.insert_notification(&NewNotification {
        print_request_id,
        kind: "recibida",
        sender_email: None,
        email: request.email.clone(),
        subject: format!("Recibimos tu solicitud {}", ticket),
        body: format!(
            "Hola {}: recibimos correctamente tu solicitud {} con todos sus archivos. \
             El laboratorio va a evaluar los archivos y los parámetros de impresión, y pronto \
             te va a llegar un mail avisándote si la solicitud fue aprobada.\n\n\
             Te vamos a ir mandando mails con las actualizaciones del proceso de impresión y los \
             próximos pasos. De todas formas, también podés consultar el estado en la página, con \
             el número de ticket {} y el email que ingresaste en la solicitud:\n{}/#estado",
            request.name,
            ticket,
            ticket,
            email_notifier.public_url(),
        ),
    })?;
    transaction.commit()?;
    log_info(&format!(
        "Email queued for {}: Recibimos tu solicitud {}",
        request.email, ticket
    ));
    email_notifier.wake();
    Ok(())
}

/// El estado de una solicitud para quien la hizo. Si el ticket no existe o el email no es
/// el suyo, el error es el mismo: los tickets son correlativos y no hay que revelar cuáles
/// existen.
pub(crate) fn request_progress(
    database: &Database,
    ticket: &str,
    email: &str,
    today: NaiveDate,
) -> Result<RequestProgress, ApplicationError> {
    let not_found =
        || ApplicationError::NotFound("una solicitud con ese ticket y ese email".to_string());
    let ticket = ticket.trim().to_uppercase();
    let id: i64 = ticket
        .rsplit('-')
        .next()
        .and_then(|number| number.parse().ok())
        .ok_or_else(not_found)?;

    let mut transaction = database.begin()?;
    let request = transaction
        .request_summary(id)?
        .filter(|request| {
            ticket_code(id, &request.created_at) == ticket
                && request.email.to_lowercase() == email.trim().to_lowercase()
        })
        .ok_or_else(not_found)?;
    let counts = transaction.piece_counts(id)?;
    let ready_date = if request.status == PrintRequestStatus::EnEjecucion {
        transaction
            .latest_planned_end(id)?
            .and_then(|end| ready_date(end.date_naive()))
            .filter(|ready| *ready >= today)
    } else {
        None
    };
    // Igual que en los mails, recién desde que empieza la impresión.
    let cancelled_text = match request.status {
        PrintRequestStatus::EnEjecucion
        | PrintRequestStatus::Finalizada
        | PrintRequestStatus::Cancelada => {
            cancelled_pieces_text(&ticket, &cancelled_pieces(&mut transaction, id)?)
        }
        _ => String::new(),
    };
    Ok(RequestProgress {
        ticket,
        created_at: request.created_at,
        status: request.status,
        rejection_reason: request.rejection_reason,
        printed: counts.finished,
        pieces: counts.pieces,
        ready_date,
        cancelled_text,
    })
}

pub(crate) fn list_requests(
    database: &Database,
) -> Result<Vec<PrintRequestDetail>, ApplicationError> {
    database.list_print_requests_with_files()
}

/// Si cambia algo que usa el slicer, los G-code automáticos se vuelven a generar.
pub(crate) fn update_parameters(
    database: &Database,
    slicer_queue: &Sender<FileKey>,
    print_request_id: i64,
    updated: &UpdatedParameters,
) -> Result<(), ApplicationError> {
    for file in save_parameters(database, print_request_id, updated)? {
        if slicer_queue.send(file).is_err() {
            log_error("The slicer is not running; the files will be sliced on the next restart");
            break;
        }
    }
    Ok(())
}

/// Guarda los ajustes del laboratorio y pisa los anteriores (un campo en `None` queda sin
/// ajuste); los del solicitante no se tocan. Se puede hasta que alguna pieza empieza a
/// imprimirse. Si cambió algo que usa el slicer, los G-code automáticos quedan viejos y se
/// devuelven para volver a laminarlos.
pub(crate) fn save_parameters(
    database: &Database,
    print_request_id: i64,
    updated: &UpdatedParameters,
) -> Result<Vec<FileKey>, ApplicationError> {
    let mut transaction = database.begin()?;
    let before = transaction
        .slicing_parameters(print_request_id)?
        .ok_or_else(|| ApplicationError::NotFound(format!("la solicitud {}", print_request_id)))?;
    if transaction.started_pieces(print_request_id)? > 0 {
        return Err(ApplicationError::Conflict(
            "no se pueden cambiar los parámetros: una pieza ya empezó a imprimirse".to_string(),
        ));
    }
    transaction.set_updated_parameters(print_request_id, updated)?;
    let to_slice = if transaction.slicing_parameters(print_request_id)?.as_ref() != Some(&before) {
        transaction.mark_auto_gcode_pending(print_request_id)?
    } else {
        Vec::new()
    };
    transaction.commit()?;
    Ok(to_slice)
}
