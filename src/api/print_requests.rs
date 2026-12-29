use std::sync::mpsc::Sender;

use crate::config::max_upload_bytes;
use crate::db::Database;
use crate::models::print_file::{FileKey, StlFile};
use crate::models::print_request::{
    NewPrintRequest, Piece, PrintParameters, PrintRequest, PrintRequestDetail, RequestProgress,
    UpdatedParameters,
};
use crate::server::http::{Request, json_response, parse_form};
use crate::server::multipart::parse_multipart;
use crate::service::email_service::EmailNotifier;
use crate::service::{agenda_service, print_requests_service};
use crate::utils::error::ApplicationError;
use crate::utils::json::json_escape;

pub(super) const PRINT_REQUEST_PREFIX: &str = "/api/v1/print-requests/";

// ── Serialización de transporte (movida desde src/models/print_request.rs) ──

/// Serializa los parámetros de impresión al formato JSON inline de la API.
fn print_parameters_json_fields(params: &PrintParameters) -> String {
    format!(
        "\"material\":{},\"layer_height\":{},\"infill_percent\":{},\"infill_pattern\":{},\
         \"supports\":{},\"orientation\":{},\"quality\":{},\"params_unknown\":{}",
        json_opt_string(&params.material),
        json_opt_number(params.layer_height),
        json_opt_int(params.infill_percent),
        json_opt_string(&params.infill_pattern),
        json_opt_bool(params.supports),
        json_opt_string(&params.orientation),
        json_opt_string(&params.quality),
        params.params_unknown,
    )
}

/// Serializa los parámetros actualizados por el laboratorio al formato JSON inline de la API.
pub(super) fn updated_parameters_to_json(updated: &UpdatedParameters) -> String {
    format!(
        "{{\"material\":{},\"layer_height\":{},\"infill_percent\":{},\"infill_pattern\":{},\
         \"supports\":{},\"orientation\":{},\"quality\":{}}}",
        json_opt_string(&updated.material),
        json_opt_number(updated.layer_height),
        json_opt_int(updated.infill_percent),
        json_opt_string(&updated.infill_pattern),
        json_opt_bool(updated.supports),
        json_opt_string(&updated.orientation),
        json_opt_string(&updated.quality),
    )
}

/// Serializa los campos planos de una solicitud de impresión al formato JSON inline de la API.
fn print_request_json_fields(request: &PrintRequest) -> String {
    format!(
        "\"id\":{},\"name\":\"{}\",\"email\":\"{}\",\"description\":\"{}\",\"created_at\":\"{}\",\"status\":\"{}\",\"rejection_reason\":{},{},\"updated\":{}",
        request.id,
        json_escape(&request.name),
        json_escape(&request.email),
        json_escape(&request.description),
        json_escape(&request.created_at),
        request.status.as_str(),
        json_opt_string(&request.rejection_reason),
        print_parameters_json_fields(&request.parameters),
        updated_parameters_to_json(&request.updated_parameters),
    )
}

/// Serializa una pieza individual al formato JSON inline de la API.
fn piece_to_json(piece: &Piece, ticket: &str) -> String {
    format!(
        "{{\"piece_number\":{},\"code\":\"{}\",\"file_number\":{},\"status\":\"{}\"}}",
        piece.piece_number,
        piece.code(ticket),
        piece.file_number,
        piece.status.as_str(),
    )
}

/// Serializa un archivo STL al formato JSON inline de la API.
/// Movido desde `src/models/print_file.rs` (`StlFile::to_json`).
fn stl_file_to_json(file: &StlFile) -> String {
    let slicing_error = match &file.slicing_error {
        Some(message) => format!("\"{}\"", json_escape(message)),
        None => "null".to_string(),
    };
    let estimated_minutes = file
        .estimated_minutes
        .map_or_else(|| "null".to_string(), |minutes| format!("{minutes:.0}"));
    format!(
        "{{\"file_number\":{},\"file_name\":\"{}\",\"size_bytes\":{},\"created_at\":\"{}\",\"slicing_status\":\"{}\",\"slicing_error\":{},\"gcode_origin\":\"{}\",\"estimated_minutes\":{}}}",
        file.file_number,
        json_escape(&file.file_name),
        file.size_bytes,
        json_escape(&file.created_at),
        file.slicing_status.as_str(),
        slicing_error,
        file.gcode_origin.as_str(),
        estimated_minutes,
    )
}

/// Serializa una solicitud con sus archivos y piezas al formato JSON de la API.
pub(super) fn print_request_to_json_with_files(
    request: &PrintRequest,
    files: &[StlFile],
    pieces: &[Piece],
) -> String {
    let ticket = request.ticket();
    let files: Vec<String> = files.iter().map(stl_file_to_json).collect();
    let pieces: Vec<String> = pieces
        .iter()
        .map(|piece| piece_to_json(piece, &ticket))
        .collect();
    format!(
        "{{{},\"ticket\":\"{}\",\"files\":[{}],\"pieces\":[{}]}}",
        print_request_json_fields(request),
        ticket,
        files.join(","),
        pieces.join(","),
    )
}

/// Serializa una lista de (solicitud, archivos, piezas) al formato JSON de la API.
pub(super) fn print_requests_to_json(items: &[PrintRequestDetail]) -> String {
    let items: Vec<String> = items
        .iter()
        .map(|(request, files, pieces)| print_request_to_json_with_files(request, files, pieces))
        .collect();
    format!("[{}]", items.join(","))
}

fn json_opt_string(value: &Option<String>) -> String {
    match value {
        Some(text) => format!("\"{}\"", json_escape(text)),
        None => "null".to_string(),
    }
}

fn json_opt_number(value: Option<f64>) -> String {
    match value {
        Some(number) => format!("{}", number),
        None => "null".to_string(),
    }
}

fn json_opt_int(value: Option<i64>) -> String {
    match value {
        Some(number) => number.to_string(),
        None => "null".to_string(),
    }
}

fn json_opt_bool(value: Option<bool>) -> String {
    match value {
        Some(flag) => flag.to_string(),
        None => "null".to_string(),
    }
}

/// Crea la solicitud sin archivos para obtener su `id` antes de subir los STL por chunks.
pub(super) fn create_print_requests(
    request: &Request,
    database: &Database,
) -> Result<String, ApplicationError> {
    let text = std::str::from_utf8(&request.body)
        .map_err(|_| ApplicationError::BadRequest("el cuerpo no es UTF-8".into()))?;
    let form = parse_form(text);
    let new_request = NewPrintRequest::from_form(&form)?;
    let created = print_requests_service::create_request(database, &new_request)?;
    Ok(json_response(
        201,
        &print_request_to_json_with_files(&created, &[], &[]),
    ))
}
pub(super) fn list_print_requests(database: &Database) -> Result<String, ApplicationError> {
    let items = print_requests_service::list_requests(database)?;
    Ok(json_response(200, &print_requests_to_json(&items)))
}

/// Un operador aprueba la solicitud: sus piezas pasan a la agenda como sugerencias.
pub(super) fn approve_print_request(
    request: &Request,
    database: &Database,
    approved_by_user_id: i64,
    email_notifier: &EmailNotifier,
) -> Result<String, ApplicationError> {
    let id = request_id_from_path(&request.path, "/approve")?;
    agenda_service::approve_request(database, id, Some(approved_by_user_id), email_notifier)?;
    Ok(json_response(200, "{\"message\":\"Solicitud aprobada\"}"))
}

/// Un operador rechaza la solicitud (campo `reason`): el motivo le llega al solicitante.
pub(super) fn reject_print_request(
    request: &Request,
    database: &Database,
    rejected_by_user_id: i64,
    email_notifier: &EmailNotifier,
) -> Result<String, ApplicationError> {
    let id = request_id_from_path(&request.path, "/reject")?;
    agenda_service::reject_request(
        database,
        id,
        &reason_field(request),
        Some(rejected_by_user_id),
        email_notifier,
    )?;
    Ok(json_response(200, "{\"message\":\"Solicitud rechazada\"}"))
}

pub(super) fn cancel_print_request(
    request: &Request,
    database: &Database,
    email_notifier: &EmailNotifier,
) -> Result<String, ApplicationError> {
    let id = request_id_from_path(&request.path, "/cancel")?;
    agenda_service::cancel_request(database, id, &reason_field(request), email_notifier)?;
    Ok(json_response(200, "{\"message\":\"Solicitud cancelada\"}"))
}

fn reason_field(request: &Request) -> String {
    parse_form(std::str::from_utf8(&request.body).unwrap_or(""))
        .remove("reason")
        .unwrap_or_default()
}

/// El ticket y el email van en el cuerpo y no en la URL, para que el email no quede en el
/// historial.
pub(super) fn get_request_progress(
    request: &Request,
    database: &Database,
) -> Result<String, ApplicationError> {
    let form = parse_form(std::str::from_utf8(&request.body).unwrap_or(""));
    let field = |name: &str| form.get(name).map_or("", String::as_str);
    let progress = print_requests_service::request_progress(
        database,
        field("ticket"),
        field("email"),
        agenda_service::lab_now().date_naive(),
    )?;
    Ok(json_response(200, &request_progress_to_json(&progress)))
}

fn request_progress_to_json(progress: &RequestProgress) -> String {
    format!(
        "{{\"ticket\":\"{}\",\"created_at\":\"{}\",\"status\":\"{}\",\"rejection_reason\":{},\
         \"printed\":{},\"pieces\":{},\"ready_date\":{},\"cancelled_text\":\"{}\"}}",
        json_escape(&progress.ticket),
        json_escape(&progress.created_at),
        progress.status.as_str(),
        json_opt_string(&progress.rejection_reason),
        progress.printed,
        progress.pieces,
        json_opt_string(
            &progress
                .ready_date
                .map(|date| date.format("%d/%m").to_string())
        ),
        json_escape(progress.cancelled_text.trim_end()),
    )
}

/// El solicitante avisa que terminó de subir sus archivos: se le manda el mail de recibida.
pub(super) fn confirm_print_request_received(
    request: &Request,
    database: &Database,
    email_notifier: &EmailNotifier,
) -> Result<String, ApplicationError> {
    let id = request_id_from_path(&request.path, "/submitted")?;
    print_requests_service::confirm_received(database, email_notifier, id)?;
    Ok(json_response(200, "{\"message\":\"Solicitud recibida\"}"))
}

/// Un operador ajusta los parámetros de impresión (formulario con los mismos campos que
/// el del solicitante). Devuelve los ajustes guardados.
/// Si cambia algo que usa el slicer, los G-code automáticos se vuelven a generar.
pub(super) fn update_print_parameters(
    request: &Request,
    database: &Database,
    slicer_queue: &Sender<FileKey>,
) -> Result<String, ApplicationError> {
    let id = request_id_from_path(&request.path, "/parameters")?;
    let form = parse_form(std::str::from_utf8(&request.body).unwrap_or(""));
    let updated = UpdatedParameters::from_form(&form)?;
    print_requests_service::update_parameters(database, slicer_queue, id, &updated)?;
    Ok(json_response(
        200,
        &format!("{{\"updated\":{}}}", updated_parameters_to_json(&updated)),
    ))
}

/// Lee "/api/v1/print-requests/{id}{sufijo}".
fn request_id_from_path(path: &str, suffix: &str) -> Result<i64, ApplicationError> {
    let id_text = path
        .strip_prefix(PRINT_REQUEST_PREFIX)
        .and_then(|rest| rest.strip_suffix(suffix))
        .unwrap_or("");
    id_text
        .parse()
        .map_err(|_| ApplicationError::BadRequest(format!("'{}' no es un id válido", id_text)))
}

/// El G-code que sube un operador (campo "gcode" de un multipart) reemplaza al automático.
pub(super) fn upload_gcode(
    request: &Request,
    database: &Database,
) -> Result<String, ApplicationError> {
    let key = file_key_from_path(&request.path, "/gcode")?;
    let content_type = request
        .headers
        .get("content-type")
        .map(String::as_str)
        .unwrap_or("");
    let mut multipart = parse_multipart(content_type, &request.body)?;
    let file = multipart
        .files
        .remove("gcode")
        .ok_or_else(|| ApplicationError::BadRequest("falta el archivo G-code".to_string()))?;
    let gcode = validate_gcode(&file.file_name, file.bytes)?;

    agenda_service::upload_gcode(database, key, &gcode)?;
    Ok(json_response(200, "{\"message\":\"G-code guardado\"}"))
}

fn validate_gcode(file_name: &str, bytes: Vec<u8>) -> Result<String, ApplicationError> {
    validate_gcode_with_limit(
        file_name,
        bytes,
        usize::try_from(max_upload_bytes()).unwrap_or(usize::MAX),
    )
}

fn validate_gcode_with_limit(
    file_name: &str,
    bytes: Vec<u8>,
    max_bytes: usize,
) -> Result<String, ApplicationError> {
    let extension = file_name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_lowercase());
    if !matches!(extension.as_deref(), Some("gcode" | "gco")) {
        return Err(ApplicationError::BadRequest(
            "el archivo tiene que ser un G-code de texto (.gcode o .gco)".to_string(),
        ));
    }
    if bytes.len() > max_bytes {
        return Err(ApplicationError::BadRequest(
            "el archivo G-code supera el tamaño máximo permitido (50 MB)".to_string(),
        ));
    }
    let gcode = String::from_utf8(bytes).map_err(|_| {
        ApplicationError::BadRequest("el G-code no es un archivo de texto".to_string())
    })?;
    if gcode.trim().is_empty() {
        return Err(ApplicationError::BadRequest(
            "el G-code está vacío".to_string(),
        ));
    }
    Ok(gcode)
}

/// Lee "/api/v1/print-requests/{id}/files/{número}{sufijo}".
fn file_key_from_path(path: &str, suffix: &str) -> Result<FileKey, ApplicationError> {
    let rest = path
        .strip_prefix(PRINT_REQUEST_PREFIX)
        .and_then(|rest| rest.strip_suffix(suffix))
        .unwrap_or("");
    let invalid =
        || ApplicationError::BadRequest(format!("'{}' no es una ruta de archivo válida", path));
    let (id, file_number) = rest.split_once("/files/").ok_or_else(invalid)?;
    Ok(FileKey {
        print_request_id: id.parse().map_err(|_| invalid())?,
        file_number: file_number.parse().map_err(|_| invalid())?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::router::test_support::{body_text, send, send_bytes, session_for, status};
    use crate::db::test_support::{create_test_request, test_database};
    use crate::models::status::{GcodeOrigin, PieceStatus, PrintRequestStatus, SlicingStatus};
    use crate::models::user::Role;
    use crate::server::multipart::test_support::multipart_body;

    fn get(database: &Database, path: &str, token: &str) -> Vec<u8> {
        send(database, "GET", path, Some(token), "")
    }

    fn file_key(print_request_id: i64, file_number: i64) -> FileKey {
        FileKey {
            print_request_id,
            file_number,
        }
    }

    fn file_path(print_request_id: i64, file_number: i64, suffix: &str) -> String {
        format!(
            "/api/v1/print-requests/{}/files/{}/{}",
            print_request_id, file_number, suffix
        )
    }

    fn seed_request_with_stl(database: &Database) -> i64 {
        let (request, _, _) = database
            .create_print_request_with_files(
                &NewPrintRequest {
                    name: "Ana".to_string(),
                    email: "ana@fi.uba.ar".to_string(),
                    description: "Engranaje".to_string(),
                    parameters: crate::db::test_support::unknown_parameters(),
                },
                &[crate::models::print_request::NewPrintFile {
                    file_name: "pieza.stl".to_string(),
                    bytes: b"solid t\nendsolid t\n".to_vec(),
                    copies: 1,
                }],
            )
            .unwrap();
        request.id
    }

    #[test]
    fn test_creating_print_request_is_still_public() {
        let database = test_database();
        let body = "name=Ana&email=ana%40fi.uba.ar&description=Engranaje&params_unknown=true";
        let response = send(&database, "POST", "/api/v1/print-requests", None, body);
        assert_eq!(status(&response), 201);

        let text = body_text(&response);
        assert!(text.contains("\"status\":\"pendiente\""));
        assert!(text.contains("\"files\":[]"));
        assert!(text.contains("\"pieces\":[]"));

        let requests = database.list_print_requests().unwrap();
        assert_eq!(requests.len(), 1);
        let id = requests[0].id;
        assert!(database.notification_kinds(id).unwrap().is_empty());

        let path = format!("/api/v1/print-requests/{}/submitted", id);
        assert_eq!(status(&send(&database, "POST", &path, None, "")), 200);
        assert_eq!(database.notification_kinds(id).unwrap(), vec!["recibida"]);
    }

    #[test]
    fn test_create_print_request_validates_form_and_utf8() {
        let database = test_database();

        let bad_utf8 = send_bytes(
            &database,
            "POST",
            "/api/v1/print-requests",
            None,
            None,
            &[0xff],
        );
        assert_eq!(status(&bad_utf8), 400);

        let missing_email = send(
            &database,
            "POST",
            "/api/v1/print-requests",
            None,
            "name=Ana",
        );
        assert_eq!(status(&missing_email), 400);

        let bad_material = send(
            &database,
            "POST",
            "/api/v1/print-requests",
            None,
            "name=Ana&email=ana%40fi.uba.ar&description=Engranaje&material=madera",
        );
        assert_eq!(status(&bad_material), 400);

        assert!(database.list_print_requests().unwrap().is_empty());
    }

    fn upload(
        database: &Database,
        path: &str,
        token: Option<&str>,
        file_name: &str,
        gcode: &[u8],
    ) -> Vec<u8> {
        let (content_type, body) = multipart_body(&[], &[("gcode", file_name, gcode)]);
        send_bytes(database, "POST", path, token, Some(&content_type), &body)
    }

    #[test]
    fn test_operator_approves_and_uploads_gcode() {
        let database = test_database();
        let token = session_for(&database, Role::Operador, "jperez");
        let id = seed_request_with_stl(&database);
        let approve = format!("/api/v1/print-requests/{}/approve", id);
        let gcode_path = file_path(id, 1, "gcode");

        // Sin sesión no se puede ni aprobar ni subir.
        assert_eq!(status(&send(&database, "POST", &approve, None, "")), 401);
        assert_eq!(
            status(&upload(&database, &gcode_path, None, "pieza.gcode", b"G28")),
            401
        );

        assert_eq!(
            status(&send(&database, "POST", &approve, Some(&token), "")),
            200
        );
        assert_eq!(
            status(&send(&database, "POST", &approve, Some(&token), "")),
            409
        );
        assert_eq!(
            database.list_print_requests().unwrap()[0].status,
            PrintRequestStatus::Aprobada
        );

        let wrong = upload(&database, &gcode_path, Some(&token), "pieza.3mf", b"G28");
        assert_eq!(status(&wrong), 400);
        let empty = upload(&database, &gcode_path, Some(&token), "pieza.gcode", b"  ");
        assert_eq!(status(&empty), 400);
        let missing = upload(
            &database,
            &file_path(id, 9, "gcode"),
            Some(&token),
            "pieza.gcode",
            b"G28",
        );
        assert_eq!(status(&missing), 404);
        assert!(matches!(
            validate_gcode_with_limit("pieza.gcode", vec![b'G'; 11], 10),
            Err(ApplicationError::BadRequest(_))
        ));

        let gcode = b"; estimated printing time (normal mode) = 1h 30m 0s\nG28\n";
        assert_eq!(
            status(&upload(
                &database,
                &gcode_path,
                Some(&token),
                "pieza.gcode",
                gcode
            )),
            200
        );
        assert_eq!(
            database
                .get_gcode(file_key(id, 1))
                .unwrap()
                .unwrap()
                .as_bytes(),
            gcode
        );
        let list = body_text(&get(&database, "/api/v1/print-requests", &token));
        assert!(
            list.contains("\"gcode_origin\":\"operador\",\"estimated_minutes\":90"),
            "{list}"
        );
    }

    #[test]
    fn test_operator_updates_print_parameters() {
        let database = test_database();
        let token = session_for(&database, Role::Operador, "jperez");
        let id = seed_request_with_stl(&database);
        let path = format!("/api/v1/print-requests/{}/parameters", id);

        assert_eq!(
            status(&send(&database, "PATCH", &path, None, "material=PLA")),
            401
        );
        assert_eq!(
            status(&send(
                &database,
                "PATCH",
                &path,
                Some(&token),
                "material=madera"
            )),
            400
        );
        assert_eq!(
            status(&send(
                &database,
                "PATCH",
                "/api/v1/print-requests/999/parameters",
                Some(&token),
                ""
            )),
            404
        );

        let response = send(
            &database,
            "PATCH",
            &path,
            Some(&token),
            "material=PLA&infill_pattern=conc%C3%A9ntrico&orientation=",
        );
        assert_eq!(status(&response), 200);
        assert!(body_text(&response).contains("\"material\":\"PLA\""));

        let list = body_text(&get(&database, "/api/v1/print-requests", &token));
        assert!(list.contains("\"material\":null"), "{list}");
        assert!(list.contains("\"updated\":{\"material\":\"PLA\",\"layer_height\":null,\"infill_percent\":null,\"infill_pattern\":\"concéntrico\""), "{list}");
    }

    #[test]
    fn test_separate_stl_upload_no_longer_exists() {
        let database = test_database();
        let id = create_test_request(&database).id;
        let response = send(
            &database,
            "POST",
            &format!("/api/v1/print-requests/{}/stl?file_name=x.stl", id),
            None,
            "solid x",
        );
        assert_eq!(status(&response), 404);
        assert!(database.get_file(file_key(id, 1)).unwrap().is_none());
    }

    #[test]
    fn test_print_request_to_json_escapes_text() {
        let print_request = PrintRequest {
            id: 1,
            name: "Ana \"la\" ingeniera".to_string(),
            email: "ana@fi.uba.ar".to_string(),
            description: "línea 1\nlínea 2".to_string(),
            created_at: "2026-10-11 12:00:00".to_string(),
            status: PrintRequestStatus::Pendiente,
            rejection_reason: None,
            parameters: PrintParameters {
                material: Some("PLA".to_string()),
                layer_height: Some(0.2),
                infill_percent: Some(20),
                infill_pattern: None,
                supports: Some(true),
                orientation: None,
                quality: None,
                params_unknown: true,
            },
            updated_parameters: UpdatedParameters {
                material: Some("PETG".to_string()),
                ..UpdatedParameters::default()
            },
        };
        assert_eq!(
            print_request_to_json_with_files(&print_request, &[], &[]),
            "{\"id\":1,\"name\":\"Ana \\\"la\\\" ingeniera\",\"email\":\"ana@fi.uba.ar\",\"description\":\"línea 1\\nlínea 2\",\"created_at\":\"2026-10-11 12:00:00\",\"status\":\"pendiente\",\"rejection_reason\":null,\"material\":\"PLA\",\"layer_height\":0.2,\"infill_percent\":20,\"infill_pattern\":null,\"supports\":true,\"orientation\":null,\"quality\":null,\"params_unknown\":true,\"updated\":{\"material\":\"PETG\",\"layer_height\":null,\"infill_percent\":null,\"infill_pattern\":null,\"supports\":null,\"orientation\":null,\"quality\":null},\"ticket\":\"LMA-2026-10-00001\",\"files\":[],\"pieces\":[]}"
        );
    }

    #[test]
    fn test_ticket_and_piece_codes() {
        let request = PrintRequest {
            id: 42,
            name: "Ana".to_string(),
            email: "ana@fi.uba.ar".to_string(),
            description: "Avión".to_string(),
            created_at: "2026-11-09 15:30:00".to_string(),
            status: PrintRequestStatus::Pendiente,
            rejection_reason: None,
            parameters: crate::db::test_support::unknown_parameters(),
            updated_parameters: UpdatedParameters::default(),
        };
        let piece = Piece {
            piece_number: 3,
            file_number: 2,
            status: PieceStatus::Pendiente,
        };
        assert_eq!(request.ticket(), "LMA-2026-11-00042");
        assert_eq!(piece.code(&request.ticket()), "LMA-2026-11-00042-03");
        assert!(
            print_request_to_json_with_files(&request, &[], &[piece])
                .ends_with("\"pieces\":[{\"piece_number\":3,\"code\":\"LMA-2026-11-00042-03\",\"file_number\":2,\"status\":\"pendiente\"}]}")
        );
    }

    #[test]
    fn test_stl_file_to_json_with_and_without_error() {
        let mut file = StlFile {
            print_request_id: 2,
            file_number: 1,
            file_name: "beagle.stl".to_string(),
            size_bytes: 10,
            created_at: "2026-10-25 03:00:00".to_string(),
            slicing_status: SlicingStatus::Pending,
            slicing_error: None,
            gcode_origin: GcodeOrigin::Auto,
            estimated_minutes: None,
        };
        assert!(stl_file_to_json(&file).ends_with(
            "\"slicing_status\":\"pending\",\"slicing_error\":null,\"gcode_origin\":\"auto\",\"estimated_minutes\":null}"
        ));

        file.slicing_status = SlicingStatus::Error;
        file.slicing_error = Some("falló".to_string());
        file.estimated_minutes = Some(83.6);
        let json = stl_file_to_json(&file);
        assert!(json.contains("\"slicing_error\":\"falló\""));
        assert!(json.ends_with("\"estimated_minutes\":84}"));
    }

    #[test]
    fn test_operator_cancels_an_approved_request() {
        let database = test_database();
        let id = seed_request_with_stl(&database);
        let token = session_for(&database, Role::Operador, "jperez");
        let path = format!("/api/v1/print-requests/{id}/cancel");
        let cancel = |body: &str| send(&database, "POST", &path, Some(&token), body);

        assert_eq!(status(&cancel("reason=Error")), 409);
        crate::service::agenda_operations::approve(&database, id, None).unwrap();
        assert_eq!(status(&cancel("reason=+")), 400);
        assert_eq!(status(&cancel("reason=Pedido+duplicado")), 200);

        let list = get(&database, "/api/v1/print-requests", &token);
        assert!(body_text(&list).contains("\"status\":\"cancelada\""));
        assert_eq!(status(&cancel("reason=otra+vez")), 409);
    }

    #[test]
    fn test_request_progress_is_public_and_hides_personal_data() {
        let database = test_database();
        let id = seed_request_with_stl(&database);
        let request = database.list_print_requests().unwrap().remove(0);
        let ask = |ticket: &str, email: &str| {
            let body = format!("ticket={ticket}&email={email}");
            send(
                &database,
                "POST",
                "/api/v1/print-requests/status",
                None,
                &body,
            )
        };

        let found = ask(&request.ticket(), &request.email);
        assert_eq!(status(&found), 200);
        let text = body_text(&found);
        assert!(text.contains("\"status\":\"pendiente\""), "{text}");
        for private in ["name", "email", "description", "files"] {
            assert!(!text.contains(&format!("\"{private}\"")), "{text}");
        }
        assert!(!text.contains(&request.email), "{text}");

        let wrong_email = ask(&request.ticket(), "otra@fi.uba.ar");
        assert_eq!(status(&wrong_email), 404);
        let missing = format!("LMA-2026-11-{:05}", id + 1);
        for ticket in [missing.as_str(), "LMA-1999-01-00001", "1", "hola", ""] {
            assert_eq!(ask(ticket, &request.email), wrong_email, "{ticket}");
        }
    }
}
