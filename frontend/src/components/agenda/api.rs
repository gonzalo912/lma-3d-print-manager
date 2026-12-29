use super::types::{AgendaEntry, Printer};
use crate::api::{error_message, form_body, send, url_encode};
use crate::calendar::{CalendarDate, parse_date_time};
use crate::json::{self, JsonValue};

pub async fn fetch_backend_printers() -> Result<Vec<Printer>, String> {
    let (status, body) = send("GET", "/api/v1/printers", None).await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    let value = json::parse(&body)?;
    let items = value.as_array().ok_or("Respuesta inválida")?;

    let mut list = Vec::new();
    for item in items {
        if let Some(id) = item.get("id").and_then(JsonValue::as_i64) {
            let name = item
                .get("name")
                .and_then(JsonValue::as_str)
                .unwrap_or_default()
                .to_string();
            let status = item
                .get("status")
                .and_then(JsonValue::as_str)
                .unwrap_or_default()
                .to_string();
            let cap_str =
                if let Some(cap) = item.get("max_capacity_mm3").and_then(JsonValue::as_i64) {
                    format!("{cap} mm³")
                } else {
                    String::new()
                };
            list.push(Printer {
                id,
                name,
                status,
                max_capacity: cap_str,
            });
        }
    }
    Ok(list)
}

/// Los turnos de la agenda entre dos días (los dos incluidos).
pub async fn fetch_agenda(
    from: CalendarDate,
    to: CalendarDate,
) -> Result<Vec<AgendaEntry>, String> {
    let url = format!("/api/v1/agenda?from={}&to={}", from.iso(), to.iso());
    let (status, body) = send("GET", &url, None).await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    let value = json::parse(&body)?;
    value
        .as_array()
        .ok_or("Respuesta inválida")?
        .iter()
        .map(parse_entry)
        .collect()
}

fn parse_entry(item: &JsonValue) -> Result<AgendaEntry, String> {
    let text = |key: &str| -> String {
        item.get(key)
            .and_then(JsonValue::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let number = |key: &str| {
        item.get(key)
            .and_then(JsonValue::as_i64)
            .unwrap_or_default()
    };
    let flag = |key: &str| {
        item.get(key)
            .and_then(JsonValue::as_bool)
            .unwrap_or_default()
    };
    let (date, start_minutes) =
        parse_date_time(&text("start")).ok_or("un turno no tiene una fecha válida")?;
    Ok(AgendaEntry {
        id: number("id"),
        code: text("code"),
        file_name: text("file_name"),
        requester: text("requester"),
        email: text("email"),
        priority: text("priority"),
        printer_id: number("printer_id"),
        date,
        start_minutes,
        duration_minutes: number("duration_minutes").max(0) as u32,
        confirmed: flag("confirmed"),
        result: item
            .get("result")
            .and_then(JsonValue::as_str)
            .map(str::to_string),
        piece_status: text("piece_status"),
        gcode_source: text("gcode_source"),
    })
}

/// Las acciones sobre un turno: "confirm", "start", "finish", "fail" o "cancel".
pub async fn send_entry_action(entry_id: i64, action: &str, notes: &str) -> Result<(), String> {
    let body = (!notes.trim().is_empty()).then(|| form_body(format!("notes={}", url_encode(notes))));
    let (status, resp) = send("POST", &format!("/api/v1/agenda/{entry_id}/{action}"), body).await?;
    if status == 200 {
        Ok(())
    } else {
        Err(error_message(status, &resp))
    }
}

/// El mensaje con el que el servidor rechaza un turno que arranca fuera del horario del
/// laboratorio (OUTSIDE_LAB_HOURS en service/agenda_service.rs del backend).
const OUTSIDE_LAB_HOURS: &str = "comienzo de impresión fuera de horario laboral";

pub enum MoveError {
    /// Arranca fuera del horario del laboratorio: se puede volver a pedir con
    /// `outside_hours` si el operador lo acepta.
    OutsideHours,
    Other(String),
}

/// Mueve un turno a otra impresora u horario ("AAAA-MM-DDTHH:MM"), con la misma duración.
/// Con `outside_hours` el servidor lo acepta aunque arranque fuera del horario del laboratorio.
pub async fn send_move_entry(
    entry_id: i64,
    printer_id: i64,
    start: &str,
    outside_hours: bool,
) -> Result<(), MoveError> {
    let mut form = format!("printer_id={}&start={}", printer_id, url_encode(start));
    if outside_hours {
        form.push_str("&outside_hours=1");
    }
    let (status, resp) = send(
        "PATCH",
        &format!("/api/v1/agenda/{entry_id}"),
        Some(form_body(form)),
    )
    .await
    .map_err(MoveError::Other)?;
    match status {
        200 => Ok(()),
        _ => match error_message(status, &resp) {
            message if status == 409 && message == OUTSIDE_LAB_HOURS => {
                Err(MoveError::OutsideHours)
            }
            message => Err(MoveError::Other(message)),
        },
    }
}

pub async fn send_delete_printer(printer_id: i64) -> Result<(), String> {
    let (status, resp) = send("DELETE", &format!("/api/v1/printers/{printer_id}"), None).await?;
    if status == 200 || status == 204 {
        Ok(())
    } else {
        Err(error_message(status, &resp))
    }
}

pub async fn send_printer_status(printer_id: i64, new_status: &str) -> Result<(), String> {
    let form = format!("status={}", url_encode(new_status));
    let (status, resp) = send(
        "PATCH",
        &format!("/api/v1/printers/{printer_id}/status"),
        Some(form_body(form)),
    )
    .await?;
    if status == 200 || status == 201 {
        Ok(())
    } else {
        Err(error_message(status, &resp))
    }
}

pub async fn send_create_printer(name: &str, max_capacity_mm3: Option<i64>) -> Result<(), String> {
    let cap_param = max_capacity_mm3
        .map(|c| format!("&max_capacity_mm3={c}"))
        .unwrap_or_default();
    let form = format!("name={}{}", url_encode(name), cap_param);
    let (status, resp) = send("POST", "/api/v1/printers", Some(form_body(form))).await?;
    if status == 200 || status == 201 {
        Ok(())
    } else {
        Err(error_message(status, &resp))
    }
}
