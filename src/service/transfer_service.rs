use std::sync::mpsc::Sender;

use crate::db::Database;
use crate::models::print_file::{FileKey, gcode_file_name, model_download_name};
use crate::models::print_request::validate_new_file;
use crate::models::status::PrintRequestStatus;
use crate::protocol::file_handler::FileHandler;
use crate::protocol::{
    Direction, InitialHeader, TransferFile, TransferRegistry, TransferStarted, UploadProgress,
};
use crate::slicer::stl_validation::check_model;
use crate::utils::error::ApplicationError;
use crate::utils::logger::log_error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileKind {
    Model,
    Gcode,
}

pub(crate) fn start_upload(
    database: &Database,
    transfers: &TransferRegistry,
    print_request_id: i64,
    copies: u32,
    header: &InitialHeader,
) -> Result<TransferStarted, ApplicationError> {
    require_pending_request(database, print_request_id)?;
    validate_new_file(database.count_files(print_request_id)?, copies)?;
    let key = database.create_empty_stl_file(
        print_request_id,
        &header.name,
        header.total_size,
        copies,
    )?;
    Ok(transfers.start(Direction::Upload, TransferFile::model(key), header))
}

fn require_pending_request(
    database: &Database,
    print_request_id: i64,
) -> Result<(), ApplicationError> {
    let mut transaction = database.begin()?;
    let request = transaction
        .request_summary(print_request_id)?
        .ok_or_else(|| ApplicationError::NotFound(format!("la solicitud {}", print_request_id)))?;
    transaction.commit()?;
    if request.status != PrintRequestStatus::Pendiente {
        return Err(ApplicationError::Conflict(
            "solo se pueden agregar archivos a una solicitud pendiente".to_string(),
        ));
    }
    Ok(())
}

/// Cuando llega el último segmento valida el modelo: si es válido lo encola para laminar,
/// si no, le saca las piezas y deja el error a la vista del laboratorio.
pub(crate) fn receive_chunk(
    database: &Database,
    transfers: &TransferRegistry,
    slicer_queue: &Sender<FileKey>,
    segment: &FileHandler,
    session_token: &str,
) -> Result<UploadProgress, ApplicationError> {
    let progress = transfers.receive_segment(segment, session_token, |file, offset, chunk| {
        database.append_stl_chunk(file.key, offset, chunk)
    })?;
    if progress.finished && database.mark_stl_ready(progress.file.key)? {
        finish_upload(database, slicer_queue, progress.file.key)?;
    }
    Ok(progress)
}

fn finish_upload(
    database: &Database,
    slicer_queue: &Sender<FileKey>,
    key: FileKey,
) -> Result<(), ApplicationError> {
    if let (Some(file), Some(bytes)) = (database.get_file(key)?, database.get_stl(key)?)
        && let Err(error) = check_model(&file.file_name, &bytes)
    {
        let reason = match &error {
            ApplicationError::BadRequest(message) => message.clone(),
            other => other.to_string(),
        };
        database.delete_pieces_for_file(key)?;
        database.save_slicing_error(key, &reason)?;
        return Err(error);
    }
    if slicer_queue.send(key).is_err() {
        log_error("The slicer is not running; the files will be sliced on the next restart");
    }
    Ok(())
}

/// Devuelve la transferencia y el nombre con el que el navegador guarda el archivo.
pub(crate) fn start_download(
    database: &Database,
    transfers: &TransferRegistry,
    key: FileKey,
    kind: FileKind,
    session_token: &str,
) -> Result<(TransferStarted, String), ApplicationError> {
    let is_gcode = kind == FileKind::Gcode;
    if is_gcode {
        ensure_gcode_is_ready(database, key)?;
    }
    let (raw_name, size_bytes) = database
        .get_transfer_download_info(key, is_gcode)?
        .ok_or_else(|| ApplicationError::NotFound("archivo".into()))?;
    let total_size = u32::try_from(size_bytes)
        .map_err(|_| ApplicationError::BadRequest("archivo > 4GB".into()))?;
    let download_name = if is_gcode {
        gcode_file_name(&raw_name)
    } else {
        model_download_name(&raw_name)
    };
    let header = InitialHeader::new(
        download_name.clone(),
        String::new(),
        total_size,
        session_token.to_string(),
    )
    .map_err(ApplicationError::BadRequest)?;
    Ok((
        transfers.start(Direction::Download, TransferFile { key, is_gcode }, &header),
        download_name,
    ))
}

pub(crate) fn next_chunk(
    database: &Database,
    transfers: &TransferRegistry,
    transfer_id: &str,
    session_token: &str,
) -> Result<FileHandler, ApplicationError> {
    transfers.next_segment(transfer_id, session_token, |file, offset, len| {
        database.get_transfer_chunk(file.key, file.is_gcode, offset, len)
    })
}

fn ensure_gcode_is_ready(database: &Database, key: FileKey) -> Result<(), ApplicationError> {
    let file = database.get_file(key)?.ok_or_else(|| {
        ApplicationError::NotFound(format!(
            "el archivo {} de la solicitud {}",
            key.file_number, key.print_request_id
        ))
    })?;
    match file.slicing_status.as_str() {
        "done" => Ok(()),
        "pending" => Err(ApplicationError::Conflict(
            "el G-code todavía se está generando".to_string(),
        )),
        _ => Err(ApplicationError::Conflict(format!(
            "no se pudo generar el G-code: {}",
            file.slicing_error.unwrap_or_default()
        ))),
    }
}
