use std::sync::mpsc::Sender;

use super::session::session_token;
use crate::db::Database;
use crate::models::print_file::FileKey;
use crate::protocol::file_handler::FileHandler;
use crate::protocol::{InitialHeader, TransferRegistry};
use crate::server::http::{Request, binary_response, json_response, parse_form};
use crate::service::transfer_service::{self, FileKind};
use crate::utils::error::ApplicationError;
use crate::utils::json::json_escape;

pub(crate) const TRANSFERS_PREFIX: &str = "/api/v1/transfers/";

/// POST /api/v1/transfers/upload
/// Body/Query: `print_request_id`, `name`, `total_size`, y opcional `copies` (default 1).
pub(crate) fn start_upload(
    request: &Request,
    database: &Database,
    transfers: &TransferRegistry,
) -> Result<Vec<u8>, ApplicationError> {
    let print_request_id = parse_i64_param(request, "print_request_id")?;
    let copies = parse_optional_u32_param(request, "copies")?.unwrap_or(1);
    let name = parse_required_str_param(request, "name")?;
    let total_size = parse_required_str_param(request, "total_size")?
        .parse::<u32>()
        .map_err(|_| ApplicationError::BadRequest("total_size inválido".into()))?;
    let created_at = parse_optional_str_param(request, "created_at").unwrap_or_default();
    let token = session_token(request).unwrap_or("public").to_string();
    let header = InitialHeader::new(name, created_at, total_size, token)
        .map_err(ApplicationError::BadRequest)?;

    let started =
        transfer_service::start_upload(database, transfers, print_request_id, copies, &header)?;
    Ok(json_response(
        201,
        &format!(
            "{{\"transfer_id\":\"{}\",\"total_segments\":{},\"total_size\":{}}}",
            json_escape(&started.transfer_id),
            started.total_segments,
            started.total_size
        ),
    )
    .into_bytes())
}

/// POST /api/v1/transfers/upload/chunk
pub(crate) fn upload_chunk(
    request: &Request,
    database: &Database,
    slicer_queue: &Sender<FileKey>,
    transfers: &TransferRegistry,
) -> Result<Vec<u8>, ApplicationError> {
    let segment = FileHandler::from_bytes(&request.body)?;
    let token = session_token(request).unwrap_or("public");
    let progress =
        transfer_service::receive_chunk(database, transfers, slicer_queue, &segment, token)?;
    Ok(json_response(
        200,
        &format!(
            "{{\"finished\":{},\"received_segments\":{},\"total_segments\":{}}}",
            progress.finished, progress.received_segments, progress.total_segments
        ),
    )
    .into_bytes())
}

/// POST /api/v1/transfers/download
/// Body/Query: `print_request_id`, `file_number`, y opcional `kind` ("stl" | "gcode", default "stl").
pub(crate) fn start_download(
    request: &Request,
    database: &Database,
    transfers: &TransferRegistry,
) -> Result<Vec<u8>, ApplicationError> {
    let token = session_token(request)
        .ok_or_else(|| ApplicationError::Unauthorized("Missing session_token".into()))?;
    let key = FileKey {
        print_request_id: parse_i64_param(request, "print_request_id")?,
        file_number: parse_i64_param(request, "file_number")?,
    };
    let kind = match parse_optional_str_param(request, "kind")
        .as_deref()
        .unwrap_or("stl")
    {
        "stl" => FileKind::Model,
        "gcode" => FileKind::Gcode,
        _ => {
            return Err(ApplicationError::BadRequest(
                "kind debe ser 'stl' o 'gcode'".into(),
            ));
        }
    };

    let (started, file_name) =
        transfer_service::start_download(database, transfers, key, kind, token)?;
    Ok(json_response(
        200,
        &format!(
            "{{\"transfer_id\":\"{}\",\"file_name\":\"{}\",\"total_segments\":{},\"total_size\":{}}}",
            json_escape(&started.transfer_id),
            json_escape(&file_name),
            started.total_segments,
            started.total_size
        ),
    )
    .into_bytes())
}

/// GET /api/v1/transfers/download/next
/// Body: `transfer_id`
pub(crate) fn download_next(
    request: &Request,
    database: &Database,
    transfers: &TransferRegistry,
) -> Result<Vec<u8>, ApplicationError> {
    let token = session_token(request).unwrap_or("");
    let transfer_id = parse_required_str_param(request, "transfer_id")?;
    let segment = transfer_service::next_chunk(database, transfers, &transfer_id, token)?;
    Ok(binary_response(&segment.to_bytes()))
}

fn parse_optional_str_param(request: &Request, key: &str) -> Option<String> {
    std::str::from_utf8(&request.body)
        .ok()
        .and_then(|text| parse_form(text).get(key).cloned())
        .or_else(|| parse_form(&request.query).get(key).cloned())
}

fn parse_required_str_param(request: &Request, key: &str) -> Result<String, ApplicationError> {
    parse_optional_str_param(request, key)
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| ApplicationError::BadRequest(format!("falta {}", key)))
}

fn parse_i64_param(request: &Request, key: &str) -> Result<i64, ApplicationError> {
    let raw = parse_required_str_param(request, key)?;
    raw.parse::<i64>()
        .map_err(|_| ApplicationError::BadRequest(format!("{} inválido: '{}'", key, raw)))
}

fn parse_optional_u32_param(request: &Request, key: &str) -> Result<Option<u32>, ApplicationError> {
    match parse_optional_str_param(request, key) {
        Some(raw) => raw
            .parse::<u32>()
            .map(Some)
            .map_err(|_| ApplicationError::BadRequest(format!("{} inválido: '{}'", key, raw))),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use crate::service::{agenda_operations, print_requests_service};
    use std::sync::mpsc::channel;

    use crate::models::status::SlicingStatus;
    use crate::slicer::gcode_info::read_gcode;

    use crate::api::router::test_support::{body_text, send_bytes_with_state, session_for, status};
    use crate::db::test_support::test_database;
    use crate::models::print_file::FileKey;
    use crate::models::user::Role;
    use crate::protocol::TransferRegistry;
    use crate::protocol::file_handler::FileHandler;
    use crate::protocol::transfer_session::FILE_SEGMENT_BYTES;

    fn body_bytes(response: &[u8]) -> &[u8] {
        let sep = b"\r\n\r\n";
        let pos = response.windows(sep.len()).position(|w| w == sep).unwrap();
        &response[pos + sep.len()..]
    }

    fn extract_json_str(body: &str, key: &str) -> String {
        let needle = format!("\"{}\":\"", key);
        let start = body.find(&needle).unwrap() + needle.len();
        let end = body[start..].find('"').unwrap() + start;
        body[start..end].to_string()
    }

    fn extract_json_u64(body: &str, key: &str) -> u64 {
        let needle = format!("\"{}\":", key);
        let start = body.find(&needle).unwrap() + needle.len();
        let end = body[start..]
            .find(|c: char| !c.is_ascii_digit())
            .map(|i| start + i)
            .unwrap_or(body.len());
        body[start..end].parse().unwrap()
    }

    #[test]
    fn test_init_and_chunked_upload_creates_request_pieces_and_queues_slicer() {
        let database = test_database();
        let (slicer_tx, slicer_rx) = channel();
        let transfers = TransferRegistry::new();

        // 1. Crear solicitud vacía (pública, sin cookie de sesión)
        let init_body = b"name=Ana&email=ana%40fi.uba.ar&description=Soporte&params_unknown=true";
        let init_res = send_bytes_with_state(
            &database,
            "POST",
            "/api/v1/print-requests",
            None,
            None,
            init_body,
            &slicer_tx,
            &transfers,
        );
        assert_eq!(status(&init_res), 201);
        let req_id = extract_json_u64(&body_text(&init_res), "id") as i64;
        assert!(database.notification_kinds(req_id).unwrap().is_empty());

        // 2. Iniciar subida de archivo de 2 segmentos (64 KB + 120 B) con 3 copias
        let mut stl_bytes =
            b"v 0 0 0\nv 10 0 0\nv 0 10 0\nv 0 0 10\nf 1 3 2\nf 1 2 4\nf 1 4 3\nf 2 3 4\n".to_vec();
        stl_bytes.resize(FILE_SEGMENT_BYTES + 40, b' ');

        let start_body = format!(
            "print_request_id={}&name=soporte.obj&total_size={}&copies=3",
            req_id,
            stl_bytes.len()
        );
        let start_res = send_bytes_with_state(
            &database,
            "POST",
            "/api/v1/transfers/upload",
            None,
            None,
            start_body.as_bytes(),
            &slicer_tx,
            &transfers,
        );
        assert_eq!(status(&start_res), 201);
        let start_json = body_text(&start_res);
        assert_eq!(extract_json_u64(&start_json, "total_segments"), 2);
        let transfer_id = extract_json_str(&start_json, "transfer_id");

        // 3. Enviar segmento 0 (no debe encolar todavía en el slicer)
        let seg0 = FileHandler {
            sqn: 0,
            transfer_id: transfer_id.clone(),
            file: stl_bytes[..FILE_SEGMENT_BYTES].to_vec(),
        };
        let res0 = send_bytes_with_state(
            &database,
            "POST",
            "/api/v1/transfers/upload/chunk",
            None,
            None,
            &seg0.to_bytes(),
            &slicer_tx,
            &transfers,
        );
        assert_eq!(status(&res0), 200);
        assert!(body_text(&res0).contains("\"finished\":false"));
        assert!(slicer_rx.try_recv().is_err());

        // 4. Enviar segmento 1 -> finaliza, persiste BLOB completo y encola en slicer
        let seg1 = FileHandler {
            sqn: 1,
            transfer_id,
            file: stl_bytes[FILE_SEGMENT_BYTES..].to_vec(),
        };
        let res1 = send_bytes_with_state(
            &database,
            "POST",
            "/api/v1/transfers/upload/chunk",
            None,
            None,
            &seg1.to_bytes(),
            &slicer_tx,
            &transfers,
        );
        assert_eq!(status(&res1), 200);
        assert!(body_text(&res1).contains("\"finished\":true"));

        let expected_key = FileKey {
            print_request_id: req_id,
            file_number: 1,
        };
        assert_eq!(slicer_rx.try_recv().unwrap(), expected_key);
        assert_eq!(database.get_stl(expected_key).unwrap().unwrap(), stl_bytes);

        let (_, files, pieces) = &database.list_print_requests_with_files().unwrap()[0];
        assert_eq!(files.len(), 1);
        assert_eq!(pieces.len(), 3);
    }

    #[test]
    fn test_upload_requires_valid_print_request_id() {
        let database = test_database();
        let (slicer_tx, _) = channel();
        let transfers = TransferRegistry::new();

        let missing = send_bytes_with_state(
            &database,
            "POST",
            "/api/v1/transfers/upload",
            None,
            None,
            b"name=a.stl&total_size=100",
            &slicer_tx,
            &transfers,
        );
        assert_eq!(status(&missing), 400);

        let not_found = send_bytes_with_state(
            &database,
            "POST",
            "/api/v1/transfers/upload",
            None,
            None,
            b"print_request_id=999&name=a.stl&total_size=100",
            &slicer_tx,
            &transfers,
        );
        assert_eq!(status(&not_found), 404);
    }

    #[test]
    fn test_staff_chunked_download_stl_and_gcode() {
        let database = test_database();
        let (slicer_tx, _) = channel();
        let transfers = TransferRegistry::new();
        let token = session_for(&database, Role::Operador, "jperez");

        let req = print_requests_service::create_request(
            &database,
            &crate::models::print_request::NewPrintRequest {
                name: "Ana".into(),
                email: "ana@fi.uba.ar".into(),
                description: "Pieza".into(),
                parameters: crate::db::test_support::unknown_parameters(),
            },
        )
        .unwrap();

        let mut stl_data = vec![0x00; 80];
        stl_data.extend((0..(FILE_SEGMENT_BYTES + 15)).map(|i| (i % 199) as u8));
        let key = database
            .create_empty_stl_file(req.id, "engranaje.stl", stl_data.len() as u32, 1)
            .unwrap();
        database
            .append_stl_chunk(key, 0, &stl_data[..FILE_SEGMENT_BYTES])
            .unwrap();
        database
            .append_stl_chunk(
                key,
                FILE_SEGMENT_BYTES as u64,
                &stl_data[FILE_SEGMENT_BYTES..],
            )
            .unwrap();
        agenda_operations::save_sliced_gcode(&database, key, &read_gcode("G28\nG1 X50 Y50\n"))
            .unwrap();

        // Sin sesión -> 401
        let unauth = send_bytes_with_state(
            &database,
            "POST",
            "/api/v1/transfers/download",
            None,
            None,
            format!("print_request_id={}&file_number=1&kind=stl", req.id).as_bytes(),
            &slicer_tx,
            &transfers,
        );
        assert_eq!(status(&unauth), 401);

        // Descarga STL en 2 segmentos con transfer_id en el body
        let dl_stl = send_bytes_with_state(
            &database,
            "POST",
            "/api/v1/transfers/download",
            Some(&token),
            None,
            format!("print_request_id={}&file_number=1&kind=stl", req.id).as_bytes(),
            &slicer_tx,
            &transfers,
        );
        assert_eq!(status(&dl_stl), 200);
        let dl_json = body_text(&dl_stl);
        let transfer_id = extract_json_str(&dl_json, "transfer_id");
        let total_segments = extract_json_u64(&dl_json, "total_segments");
        assert_eq!(total_segments, 2);

        let mut reconstructed = Vec::new();
        for sqn in 0..total_segments as u16 {
            let next_res = send_bytes_with_state(
                &database,
                "GET",
                "/api/v1/transfers/download/next",
                Some(&token),
                None,
                format!("transfer_id={}", transfer_id).as_bytes(),
                &slicer_tx,
                &transfers,
            );
            assert_eq!(status(&next_res), 200);
            let packet = FileHandler::from_bytes(body_bytes(&next_res)).unwrap();
            assert_eq!(packet.sqn, sqn);
            reconstructed.extend_from_slice(&packet.file);
        }
        assert_eq!(reconstructed, stl_data);

        // Una vez terminada la descarga, la sesión se limpia y pedir otro chunk da 404
        let extra = send_bytes_with_state(
            &database,
            "GET",
            "/api/v1/transfers/download/next",
            Some(&token),
            None,
            format!("transfer_id={}", transfer_id).as_bytes(),
            &slicer_tx,
            &transfers,
        );
        assert_eq!(status(&extra), 404);

        // Descarga G-code
        let dl_gcode = send_bytes_with_state(
            &database,
            "POST",
            "/api/v1/transfers/download",
            Some(&token),
            None,
            format!("print_request_id={}&file_number=1&kind=gcode", req.id).as_bytes(),
            &slicer_tx,
            &transfers,
        );
        assert_eq!(status(&dl_gcode), 200);
        let gcode_tx = extract_json_str(&body_text(&dl_gcode), "transfer_id");
        let gcode_next = send_bytes_with_state(
            &database,
            "GET",
            "/api/v1/transfers/download/next",
            Some(&token),
            None,
            format!("transfer_id={}", gcode_tx).as_bytes(),
            &slicer_tx,
            &transfers,
        );
        let gcode_pkt = FileHandler::from_bytes(body_bytes(&gcode_next)).unwrap();
        assert_eq!(gcode_pkt.file, b"G28\nG1 X50 Y50\n");
    }
    #[test]
    fn test_invalid_stl_upload_deletes_pieces_and_marks_file_as_error() {
        let database = test_database();
        let (slicer_tx, slicer_rx) = channel();
        let transfers = TransferRegistry::new();

        let init_res = send_bytes_with_state(
            &database,
            "POST",
            "/api/v1/print-requests",
            None,
            None,
            b"name=Ana&email=ana%40fi.uba.ar&description=Pieza&params_unknown=true",
            &slicer_tx,
            &transfers,
        );
        let req_id = extract_json_u64(&body_text(&init_res), "id") as i64;

        let corrupt_bytes = b"esto no es un stl valido";
        let start_body = format!(
            "print_request_id={}&name=roto.stl&total_size={}&copies=2",
            req_id,
            corrupt_bytes.len()
        );
        let start_res = send_bytes_with_state(
            &database,
            "POST",
            "/api/v1/transfers/upload",
            None,
            None,
            start_body.as_bytes(),
            &slicer_tx,
            &transfers,
        );
        let transfer_id = extract_json_str(&body_text(&start_res), "transfer_id");

        let seg = FileHandler {
            sqn: 0,
            transfer_id,
            file: corrupt_bytes.to_vec(),
        };
        let chunk_res = send_bytes_with_state(
            &database,
            "POST",
            "/api/v1/transfers/upload/chunk",
            None,
            None,
            &seg.to_bytes(),
            &slicer_tx,
            &transfers,
        );
        assert_eq!(status(&chunk_res), 400);
        assert!(slicer_rx.try_recv().is_err());

        let (_, files, pieces) = &database.list_print_requests_with_files().unwrap()[0];
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].slicing_status, SlicingStatus::Error);
        assert!(files[0].slicing_error.is_some());
        assert!(pieces.is_empty());
    }

    #[test]
    fn test_chunked_download_checks_the_file_and_reads_gcode_as_bytes() {
        let database = test_database();
        let (slicer_tx, _) = channel();
        let transfers = TransferRegistry::new();
        let token = session_for(&database, Role::Operador, "jperez");
        let req = print_requests_service::create_request(
            &database,
            &crate::models::print_request::NewPrintRequest {
                name: "Ana".into(),
                email: "ana@fi.uba.ar".into(),
                description: "Pieza".into(),
                parameters: crate::db::test_support::unknown_parameters(),
            },
        )
        .unwrap();
        let key = database
            .create_empty_stl_file(req.id, "pieza.stl", 10, 1)
            .unwrap();
        let start = |file_number: i64, kind: &str| {
            send_bytes_with_state(
                &database,
                "POST",
                "/api/v1/transfers/download",
                Some(&token),
                None,
                format!(
                    "print_request_id={}&file_number={}&kind={}",
                    req.id, file_number, kind
                )
                .as_bytes(),
                &slicer_tx,
                &transfers,
            )
        };

        assert_eq!(status(&start(9, "stl")), 404);
        assert_eq!(status(&start(9, "gcode")), 404);
        assert_eq!(status(&start(1, "gcode")), 409);

        let gcode = "; perímetro con acentos: ñandú\nG28\n";
        agenda_operations::save_sliced_gcode(&database, key, &read_gcode(gcode)).unwrap();
        let started = start(1, "gcode");
        assert_eq!(status(&started), 200);
        let transfer_id = extract_json_str(&body_text(&started), "transfer_id");
        let next = send_bytes_with_state(
            &database,
            "GET",
            "/api/v1/transfers/download/next",
            Some(&token),
            None,
            format!("transfer_id={}", transfer_id).as_bytes(),
            &slicer_tx,
            &transfers,
        );
        let packet = FileHandler::from_bytes(body_bytes(&next)).unwrap();
        assert_eq!(packet.file, gcode.as_bytes());
    }
}

#[cfg(test)]
mod approved_request_regression {
    use std::sync::mpsc::channel;

    use crate::api::router::test_support::{body_text, send_bytes_with_state, status};
    use crate::db::test_support::test_database;
    use crate::protocol::TransferRegistry;
    use crate::service::agenda_operations;

    #[test]
    fn anonymous_upload_and_submit_are_refused_once_the_request_is_approved() {
        let database = test_database();
        let (slicer_tx, _slicer_rx) = channel();
        let transfers = TransferRegistry::new();

        let init = send_bytes_with_state(
            &database,
            "POST",
            "/api/v1/print-requests",
            None,
            None,
            b"name=Ana&email=ana%40fi.uba.ar&description=Pieza&params_unknown=true",
            &slicer_tx,
            &transfers,
        );
        let text = body_text(&init);
        let start = text.find("\"id\":").unwrap() + 5;
        let end = text[start..].find(|c: char| !c.is_ascii_digit()).unwrap() + start;
        let id: i64 = text[start..end].parse().unwrap();
        agenda_operations::approve(&database, id, None).unwrap();

        let upload = send_bytes_with_state(
            &database,
            "POST",
            "/api/v1/transfers/upload",
            None,
            None,
            format!(
                "print_request_id={}&name=inyectado.stl&total_size=100&copies=1",
                id
            )
            .as_bytes(),
            &slicer_tx,
            &transfers,
        );
        assert_eq!(status(&upload), 409);

        let submitted = send_bytes_with_state(
            &database,
            "POST",
            &format!("/api/v1/print-requests/{}/submitted", id),
            None,
            None,
            b"",
            &slicer_tx,
            &transfers,
        );
        assert_eq!(status(&submitted), 409);

        let (_, files, pieces) = &database.list_print_requests_with_files().unwrap()[0];
        assert!(files.is_empty());
        assert!(pieces.is_empty());
        assert!(
            !database
                .notification_kinds(id)
                .unwrap()
                .iter()
                .any(|kind| kind == "recibida")
        );
    }
}
