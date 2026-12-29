use std::io;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};

use crate::config::SlicerConfig;
use crate::db::Database;
use crate::models::print_file::FileKey;
use crate::service::agenda_operations;
use crate::slicer::gcode_info::read_gcode;
use crate::slicer::slicer::slice;
use crate::utils::workers::{WorkerSet, process_each};
use crate::utils::{log_error, log_info};

pub(crate) fn start_worker(
    config: SlicerConfig,
    database: Arc<Database>,
    workers: &mut WorkerSet,
) -> io::Result<Sender<FileKey>> {
    let (sender, receiver) = mpsc::channel::<FileKey>();
    let stop = workers.stop_flag();

    workers.spawn("slicer", move || {
        process_each(
            &receiver,
            &stop,
            |file| process_file(&config, &database, *file),
            |file, message| mark_panicked(&database, *file, message),
        );
    })?;

    Ok(sender)
}

/// Si el laminado paniquea, el archivo queda en `error` en vez de `pending`: el arranque
/// reencola los `pending`, así que dejarlo así lo reprocesaría en cada reinicio.
fn mark_panicked(database: &Database, file: FileKey, message: &str) {
    let reason = format!("error interno al laminar: {message}");
    if let Err(err) = database.save_slicing_error(file, &reason) {
        log_error(&format!(
            "Could not mark file {} as failed after a panic: {}",
            file, err
        ));
    }
}

/// Lamina con los parámetros vigentes al momento de procesar el archivo: si el operador
/// los cambió mientras esperaba en la cola, ya se usan los nuevos.
pub(crate) fn process_file(config: &SlicerConfig, database: &Database, file: FileKey) {
    let model_and_parameters = database.model_location(file).and_then(|model_path| {
        let parameters = database.get_slicing_parameters(file.print_request_id)?;
        Ok(model_path.zip(parameters))
    });
    let (model_path, parameters) = match model_and_parameters {
        Ok(Some(found)) => found,
        Ok(None) => {
            log_error(&format!("File {} does not exist, nothing to slice", file));
            return;
        }
        Err(err) => {
            log_error(&format!("Could not read file {}: {}", file, err));
            return;
        }
    };

    log_info(&format!("Slicing file {}...", file));

    let saved = match slice(config, file, &model_path, &parameters) {
        Ok(gcode) => {
            log_info(&format!("File {} sliced", file));
            agenda_operations::save_sliced_gcode(database, file, &read_gcode(&gcode))
        }
        Err(message) => {
            log_error(&format!("File {} could not be sliced: {}", file, message));
            database.save_slicing_error(file, &message)
        }
    };

    if let Err(err) = saved {
        log_error(&format!(
            "Could not save the slicing result of file {}: {}",
            file, err
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::{test_database, unknown_parameters};
    use crate::models::print_request::{NewPrintFile, NewPrintRequest};
    use crate::models::status::SlicingStatus;

    #[test]
    fn test_panicked_slicing_is_marked_as_error_in_the_database() {
        let database = test_database();
        let request = database
            .create_print_request_with_files(
                &NewPrintRequest {
                    name: "Ana".to_string(),
                    email: "ana@fi.uba.ar".to_string(),
                    description: "Engranaje".to_string(),
                    parameters: unknown_parameters(),
                },
                &[NewPrintFile {
                    file_name: "pieza.stl".to_string(),
                    bytes: b"solid a".to_vec(),
                    copies: 1,
                }],
            )
            .unwrap()
            .0;
        let key = FileKey {
            print_request_id: request.id,
            file_number: 1,
        };

        mark_panicked(&database, key, "índice fuera de rango");

        let (_, files, _) = &database.list_print_requests_with_files().unwrap()[0];
        assert_eq!(files[0].slicing_status, SlicingStatus::Error);
        assert!(
            files[0]
                .slicing_error
                .as_deref()
                .is_some_and(|reason| reason.contains("índice fuera de rango"))
        );
        assert!(database.pending_stl_keys().unwrap().is_empty());
    }
}
