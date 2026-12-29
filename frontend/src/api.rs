use std::sync::atomic::{AtomicBool, Ordering};

use js_sys::{Array, Uint8Array};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Blob, File, HtmlAnchorElement, Url};

use crate::json::{self, JsonValue};
const CHUNK_SIZE: usize = 64 * 1024; // 64 KB, igual que FILE_SEGMENT_BYTES en el back

const API_BASE: &str = "/api/v1";
/// Marca que deja una sesión vencida para avisarlo en el login después de recargar.
const SESSION_EXPIRED_KEY: &str = "lma_session_expired";

/// Una solicitud con sus archivos y piezas, tal como la devuelve el backend. Los datos
/// personales solo se muestran en la página del laboratorio, nunca en la pública.
#[derive(Debug, Clone, PartialEq)]
pub struct PrintRequest {
    pub id: i64,
    /// El código del ticket, por ejemplo "LMA-2026-11-00042".
    pub ticket: String,
    pub name: String,
    pub email: String,
    pub description: String,
    pub created_at: String,
    /// "pendiente" | "aprobada" | "en_ejecucion" | "finalizada" | "rechazada" | "cancelada"
    pub status: String,
    pub rejection_reason: Option<String>,
    pub files: Vec<PrintFile>,
    pub pieces: Vec<Piece>,
    /// Lo que pidió el solicitante.
    pub parameters: PrintParams,
    /// Lo que ajustó el laboratorio; al imprimir reemplaza a lo del solicitante.
    pub updated: PrintParams,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PrintParams {
    pub material: Option<String>,
    pub layer_height: Option<f64>,
    pub infill_percent: Option<i64>,
    pub infill_pattern: Option<String>,
    pub supports: Option<bool>,
    pub orientation: Option<String>,
    pub quality: Option<String>,
    pub params_unknown: bool,
}

impl PrintParams {
    fn from_json(value: &JsonValue) -> Self {
        let text = |key: &str| {
            value
                .get(key)
                .and_then(JsonValue::as_str)
                .map(str::to_string)
        };
        Self {
            material: text("material"),
            layer_height: value.get("layer_height").and_then(JsonValue::as_f64),
            infill_percent: value.get("infill_percent").and_then(JsonValue::as_i64),
            infill_pattern: text("infill_pattern"),
            supports: value.get("supports").and_then(JsonValue::as_bool),
            orientation: text("orientation"),
            quality: text("quality"),
            params_unknown: value
                .get("params_unknown")
                .and_then(JsonValue::as_bool)
                .unwrap_or(false),
        }
    }
}

/// Un STL de la solicitud y en qué quedó el laminado (la generación del G-code).
#[derive(Debug, Clone, PartialEq)]
pub struct PrintFile {
    /// El número de archivo dentro de la solicitud: 1, 2, …
    pub file_number: i64,
    pub file_name: String,
    pub size_bytes: i64,
    pub slicing_status: SlicingStatus,
    /// Solo viene cuando el estado es `Error`: es el mensaje del slicer.
    pub slicing_error: Option<String>,
    /// true si el G-code vigente lo subió un operador (reemplaza al automático).
    pub operator_gcode: bool,
    /// Duración estimada del G-code vigente.
    pub estimated_minutes: Option<i64>,
}

/// Una cosa a imprimir: si piden 2 copias de un archivo, son 2 piezas.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// El subticket, por ejemplo "LMA-2026-11-00042-03".
    pub code: String,
    pub file_number: i64,
    /// "pendiente" | "programada" | "en_ejecucion" | "finalizada" | "cancelada"
    pub status: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SlicingStatus {
    Pending,
    Done,
    Error,
}

impl PrintRequest {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        Ok(Self {
            id: value
                .get("id")
                .and_then(JsonValue::as_i64)
                .ok_or("falta el campo 'id'")?,
            ticket: text_field(value, "ticket")?,
            name: text_field(value, "name")?,
            email: text_field(value, "email")?,
            description: text_field(value, "description")?,
            created_at: text_field(value, "created_at")?,
            status: text_field(value, "status").unwrap_or_else(|_| "pendiente".to_string()),
            rejection_reason: value
                .get("rejection_reason")
                .and_then(JsonValue::as_str)
                .map(str::to_string),
            files: list_field(value, "files", PrintFile::from_json)?,
            pieces: list_field(value, "pieces", Piece::from_json)?,
            parameters: PrintParams::from_json(value),
            updated: value
                .get("updated")
                .map(PrintParams::from_json)
                .unwrap_or_default(),
        })
    }

    pub fn pieces_of(&self, file_number: i64) -> impl Iterator<Item = &Piece> {
        self.pieces
            .iter()
            .filter(move |piece| piece.file_number == file_number)
    }

    /// Suma lo que estima el G-code de cada pieza no cancelada. `None` mientras algún
    /// archivo no tenga estimación (por ejemplo, con el G-code todavía generándose).
    pub fn estimated_minutes(&self) -> Option<i64> {
        self.pieces
            .iter()
            .filter(|piece| piece.status != "cancelada")
            .map(|piece| {
                self.files
                    .iter()
                    .find(|file| file.file_number == piece.file_number)
                    .and_then(|file| file.estimated_minutes)
            })
            .sum()
    }
}

impl PrintFile {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let slicing_error = match value.get("slicing_error") {
            None => None,
            Some(error) if error.is_null() => None,
            Some(error) => Some(
                error
                    .as_str()
                    .ok_or("el campo 'slicing_error' no es un texto")?
                    .to_string(),
            ),
        };
        Ok(Self {
            file_number: value
                .get("file_number")
                .and_then(JsonValue::as_i64)
                .ok_or("falta el campo 'file_number' del archivo")?,
            file_name: text_field(value, "file_name")?,
            size_bytes: value
                .get("size_bytes")
                .and_then(JsonValue::as_i64)
                .ok_or("falta el campo 'size_bytes'")?,
            slicing_status: SlicingStatus::from_text(&text_field(value, "slicing_status")?)?,
            slicing_error,
            operator_gcode: value.get("gcode_origin").and_then(JsonValue::as_str)
                == Some("operador"),
            estimated_minutes: value.get("estimated_minutes").and_then(JsonValue::as_i64),
        })
    }
}

impl Piece {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        Ok(Self {
            code: text_field(value, "code")?,
            file_number: value
                .get("file_number")
                .and_then(JsonValue::as_i64)
                .ok_or("falta el campo 'file_number' de la pieza")?,
            status: text_field(value, "status").unwrap_or_else(|_| "pendiente".to_string()),
        })
    }
}

/// Una lista de la respuesta. Si el campo no viene, es una lista vacía.
fn list_field<T>(
    value: &JsonValue,
    key: &str,
    parse: fn(&JsonValue) -> Result<T, String>,
) -> Result<Vec<T>, String> {
    match value.get(key) {
        None => Ok(Vec::new()),
        Some(list) => list
            .as_array()
            .ok_or(format!("el campo '{}' no es una lista", key))?
            .iter()
            .map(parse)
            .collect(),
    }
}

impl SlicingStatus {
    fn from_text(text: &str) -> Result<Self, String> {
        match text {
            "pending" => Ok(SlicingStatus::Pending),
            "done" => Ok(SlicingStatus::Done),
            "error" => Ok(SlicingStatus::Error),
            _ => Err(format!("estado de laminado desconocido: {}", text)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Role {
    Solicitante,
    Operador,
    Superadmin,
}

impl Role {
    fn from_text(text: &str) -> Result<Self, String> {
        match text {
            "solicitante" => Ok(Role::Solicitante),
            "operador" => Ok(Role::Operador),
            "superadmin" => Ok(Role::Superadmin),
            _ => Err(format!("rol desconocido: {}", text)),
        }
    }
}

/// Una cuenta del sistema, tal como la devuelve el backend (nunca trae la contraseña).
#[derive(Debug, Clone, PartialEq)]
pub struct StaffUser {
    pub id: i64,
    pub username: Option<String>,
    pub email: String,
    pub first_name: String,
    pub last_name: String,
    pub role: Role,
    pub active: bool,
}

impl StaffUser {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let username = match value.get("username") {
            None => None,
            Some(username) if username.is_null() => None,
            Some(username) => Some(
                username
                    .as_str()
                    .ok_or("el campo 'username' no es un texto")?
                    .to_string(),
            ),
        };
        Ok(Self {
            id: value
                .get("id")
                .and_then(JsonValue::as_i64)
                .ok_or("falta el campo 'id' del usuario")?,
            username,
            email: text_field(value, "email")?,
            first_name: text_field(value, "first_name")?,
            last_name: text_field(value, "last_name")?,
            role: Role::from_text(&text_field(value, "role")?)?,
            active: value
                .get("active")
                .and_then(JsonValue::as_bool)
                .ok_or("falta el campo 'active'")?,
        })
    }
}

/// Lo que se manda al crear o editar un operador. En la edición, un campo vacío no se cambia.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OperatorForm {
    pub username: String,
    pub email: String,
    pub first_name: String,
    pub last_name: String,
    pub password: String,
}

impl OperatorForm {
    fn to_form(&self) -> String {
        [
            ("username", &self.username),
            ("email", &self.email),
            ("first_name", &self.first_name),
            ("last_name", &self.last_name),
            ("password", &self.password),
        ]
        .iter()
        .filter(|(_, value)| !value.trim().is_empty())
        .map(|(key, value)| format!("{}={}", key, url_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
    }
}

fn text_field(value: &JsonValue, key: &str) -> Result<String, String> {
    value
        .get(key)
        .and_then(JsonValue::as_str)
        .map(str::to_string)
        .ok_or(format!("falta el campo '{}' en la respuesta", key))
}

pub fn gcode_url(print_request_id: i64, file_number: i64) -> String {
    format!(
        "{}/print-requests/{}/files/{}/gcode",
        API_BASE, print_request_id, file_number
    )
}

pub async fn list_print_requests() -> Result<Vec<PrintRequest>, String> {
    let (status, body) = send("GET", &format!("{}/print-requests", API_BASE), None).await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    let value = json::parse(&body)?;
    let items = value.as_array().ok_or("la respuesta no es una lista")?;
    items.iter().map(PrintRequest::from_json).collect()
}

/// Parámetros de impresión tal como vienen del formulario: cada uno es texto, y el
/// vacío significa "no lo completó". Solo se envían los que tienen valor.
#[derive(Default)]
pub struct PrintParamsForm {
    pub material: String,
    pub supports: String,
    pub orientation: String,
    pub quality: String,
    pub params_unknown: bool,
}

impl PrintParamsForm {
    fn fields(&self) -> [(&'static str, &str); 4] {
        [
            ("material", self.material.as_str()),
            ("supports", self.supports.as_str()),
            ("orientation", self.orientation.as_str()),
            ("quality", self.quality.as_str()),
        ]
    }
}

/// Manda los datos y los STL juntos, como `multipart/form-data`: cada archivo va como
/// "stl_1", "stl_2", … con su cantidad de copias en "quantity_1", … El backend guarda
/// todo o nada, así que nunca queda una solicitud a medias.
pub async fn init_print_request(
    name: &str,
    email: &str,
    description: &str,
    parameters: &PrintParamsForm,
) -> Result<PrintRequest, String> {
    let mut pairs = vec![
        format!("name={}", url_encode(name)),
        format!("email={}", url_encode(email)),
        format!("description={}", url_encode(description)),
        format!(
            "params_unknown={}",
            if parameters.params_unknown {
                "true"
            } else {
                "false"
            }
        ),
    ];

    for (field, value) in parameters.fields() {
        if !value.is_empty() {
            pairs.push(format!("{}={}", field, url_encode(value)));
        }
    }

    let (status, body) = send(
        "POST",
        &format!("{}/print-requests", API_BASE),
        Some(form_body(pairs.join("&"))),
    )
    .await?;
    if status != 201 {
        return Err(error_message(status, &body));
    }
    PrintRequest::from_json(&json::parse(&body)?)
}

/// Guarda los ajustes del laboratorio a los parámetros (pisan los anteriores; un campo
/// vacío queda sin ajuste). Devuelve lo que quedó guardado.
pub async fn update_parameters(
    print_request_id: i64,
    parameters: &PrintParamsForm,
) -> Result<PrintParams, String> {
    let form = parameters
        .fields()
        .iter()
        .map(|(field, value)| format!("{}={}", field, url_encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    let url = format!(
        "{}/print-requests/{}/parameters",
        API_BASE, print_request_id
    );
    let (status, body) = send("PATCH", &url, Some(form_body(form))).await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    let value = json::parse(&body)?;
    let updated = value
        .get("updated")
        .ok_or("falta el campo 'updated' en la respuesta")?;
    Ok(PrintParams::from_json(updated))
}

/// Aprueba una solicitud: sus piezas pasan a la agenda como sugerencias.
pub async fn approve_request(print_request_id: i64) -> Result<(), String> {
    let url = format!("{}/print-requests/{}/approve", API_BASE, print_request_id);
    let (status, body) = send("POST", &url, None).await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    Ok(())
}

pub async fn close_request(
    print_request_id: i64,
    action: &str,
    reason: &str,
) -> Result<(), String> {
    let url = format!(
        "{}/print-requests/{}/{}",
        API_BASE, print_request_id, action
    );
    let form = format!("reason={}", url_encode(reason));
    let (status, body) = send("POST", &url, Some(form_body(form))).await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub struct RequestProgress {
    pub ticket: String,
    pub created_at: String,
    pub status: String,
    pub rejection_reason: Option<String>,
    pub printed: i64,
    pub pieces: i64,
    pub ready_date: Option<String>,
    pub cancelled_text: String,
}

impl RequestProgress {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        Ok(Self {
            ticket: text_field(value, "ticket")?,
            created_at: text_field(value, "created_at")?,
            status: text_field(value, "status")?,
            rejection_reason: text_field(value, "rejection_reason").ok(),
            printed: integer_field(value, "printed")?,
            pieces: integer_field(value, "pieces")?,
            ready_date: text_field(value, "ready_date").ok(),
            cancelled_text: text_field(value, "cancelled_text")?,
        })
    }
}

pub async fn request_progress(ticket: &str, email: &str) -> Result<RequestProgress, String> {
    let form = format!("ticket={}&email={}", url_encode(ticket), url_encode(email));
    let url = format!("{}/print-requests/status", API_BASE);
    let (status, body) = send("POST", &url, Some(form_body(form))).await?;
    match status {
        200 => RequestProgress::from_json(&json::parse(&body)?),
        404 => Err(
            "No existe una solicitud con ese ticket y ese email. Revisá que estén bien escritos."
                .to_string(),
        ),
        _ => Err(error_message(status, &body)),
    }
}

/// Avisa que terminaron de subirse todos los archivos: el backend manda el mail de recibida.
pub async fn confirm_request_received(print_request_id: i64) -> Result<(), String> {
    let url = format!("{}/print-requests/{}/submitted", API_BASE, print_request_id);
    let (status, body) = send("POST", &url, None).await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    Ok(())
}

/// Sube el G-code del operador para un archivo; reemplaza al automático.
pub async fn upload_gcode(
    print_request_id: i64,
    file_number: i64,
    file: &File,
) -> Result<(), String> {
    let buf = JsFuture::from(file.array_buffer()).await.map_err(js_error)?;
    let bytes = Uint8Array::new(&buf).to_vec();
    let part = reqwest::multipart::Part::bytes(bytes).file_name(file.name());
    let form = reqwest::multipart::Form::new().part("gcode", part);
    let (status, body) = send_multipart(&gcode_url(print_request_id, file_number), form).await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    Ok(())
}
/// Entra con username o email. El token no pasa por acá: el backend lo pone en una cookie
/// que el navegador guarda y manda solo en cada pedido (también en los enlaces de descarga).
pub async fn login(login: &str, password: &str) -> Result<StaffUser, String> {
    let form = format!(
        "login={}&password={}",
        url_encode(login),
        url_encode(password)
    );
    let (status, body) = send(
        "POST",
        &format!("{}/auth/login", API_BASE),
        Some(form_body(form)),
    )
    .await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    let value = json::parse(&body)?;
    let user = StaffUser::from_json(
        value
            .get("user")
            .ok_or("falta el usuario en la respuesta")?,
    )?;
    set_logged_in(true);
    Ok(user)
}

/// El backend borra la sesión y le pide al navegador que tire la cookie.
pub async fn logout() {
    set_logged_in(false);
    let _ = send("POST", &format!("{}/auth/logout", API_BASE), None).await;
}

/// El usuario de la cookie de sesión, si sigue vigente. Sirve para no pedir el login al recargar.
pub async fn current_user() -> Option<StaffUser> {
    let (status, body) = send("GET", &format!("{}/auth/me", API_BASE), None)
        .await
        .ok()?;
    if status != 200 {
        return None;
    }
    let user = StaffUser::from_json(&json::parse(&body).ok()?).ok()?;
    set_logged_in(true);
    Some(user)
}

pub async fn change_password(current: &str, new: &str) -> Result<(), String> {
    let form = format!(
        "current_password={}&new_password={}",
        url_encode(current),
        url_encode(new)
    );
    let (status, body) = send(
        "PATCH",
        &format!("{}/auth/password", API_BASE),
        Some(form_body(form)),
    )
    .await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    Ok(())
}

pub async fn list_operators() -> Result<Vec<StaffUser>, String> {
    let (status, body) = send("GET", &format!("{}/operators", API_BASE), None).await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    let value = json::parse(&body)?;
    let items = value.as_array().ok_or("la respuesta no es una lista")?;
    items.iter().map(StaffUser::from_json).collect()
}

pub async fn create_operator(form: &OperatorForm) -> Result<StaffUser, String> {
    let (status, body) = send(
        "POST",
        &format!("{}/operators", API_BASE),
        Some(form_body(form.to_form())),
    )
    .await?;
    if status != 201 {
        return Err(error_message(status, &body));
    }
    StaffUser::from_json(&json::parse(&body)?)
}

pub async fn update_operator(id: i64, form: &OperatorForm) -> Result<StaffUser, String> {
    let (status, body) = send(
        "PATCH",
        &format!("{}/operators/{}", API_BASE, id),
        Some(form_body(form.to_form())),
    )
    .await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    StaffUser::from_json(&json::parse(&body)?)
}

pub async fn set_operator_active(id: i64, active: bool) -> Result<StaffUser, String> {
    let (status, body) = send(
        "PATCH",
        &format!("{}/operators/{}/active", API_BASE, id),
        Some(form_body(format!("active={}", active))),
    )
    .await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    StaffUser::from_json(&json::parse(&body)?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailSenderMode {
    Global,
    Operator,
}

impl EmailSenderMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            EmailSenderMode::Global => "global",
            EmailSenderMode::Operator => "operator",
        }
    }

    fn from_text(text: &str) -> Result<Self, String> {
        match text {
            "global" => Ok(EmailSenderMode::Global),
            "operator" => Ok(EmailSenderMode::Operator),
            _ => Err(format!("modo de remitente desconocido: {}", text)),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EmailSettings {
    pub sender_mode: EmailSenderMode,
    pub global_from: String,
}

impl EmailSettings {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        Ok(Self {
            sender_mode: EmailSenderMode::from_text(&text_field(value, "sender_mode")?)?,
            global_from: text_field(value, "global_from")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StatsReport {
    pub from: String,
    pub to: String,
    pub requests: RequestCounts,
    pub prints: PrintSummary,
    pub material: MaterialSummary,
    pub printers: Vec<PrinterStats>,
    pub by_user_type: Vec<(String, i64)>,
    pub by_material: Vec<(String, i64)>,
    pub per_period: Vec<(String, i64)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RequestCounts {
    pub received: i64,
    pub approved: i64,
    pub rejected: i64,
    pub requests_cancelled: i64,
    pub pieces: i64,
    pub finished: i64,
    pub cancelled: i64,
    pub pending: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrintSummary {
    pub total: i64,
    pub successes: i64,
    pub failures: i64,
    pub success_rate: Option<f64>,
    pub reprints: i64,
    pub total_hours: f64,
    pub failed_hours: f64,
    pub average_minutes: Option<f64>,
    pub average_wait_minutes: Option<f64>,
    pub average_deviation_minutes: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MaterialSummary {
    pub filament_grams: f64,
    pub produced_grams: f64,
    pub wasted_grams: f64,
    pub prints_without_data: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrinterStats {
    pub name: String,
    pub prints: i64,
    pub failures: i64,
    pub used_hours: f64,
    pub available_hours: f64,
    pub occupancy: Option<f64>,
    pub filament_grams: f64,
}

fn section<'a>(value: &'a JsonValue, key: &str) -> Result<&'a JsonValue, String> {
    value
        .get(key)
        .ok_or(format!("falta el campo '{}' en la respuesta", key))
}

fn number_field(value: &JsonValue, key: &str) -> Result<f64, String> {
    section(value, key)?
        .as_f64()
        .ok_or(format!("el campo '{}' no es un número", key))
}

fn integer_field(value: &JsonValue, key: &str) -> Result<i64, String> {
    number_field(value, key).map(|number| number as i64)
}

fn optional_number(value: &JsonValue, key: &str) -> Option<f64> {
    value.get(key).and_then(JsonValue::as_f64)
}

fn counts_field(value: &JsonValue, key: &str, label: &str) -> Result<Vec<(String, i64)>, String> {
    section(value, key)?
        .as_array()
        .ok_or(format!("el campo '{}' no es una lista", key))?
        .iter()
        .map(|item| Ok((text_field(item, label)?, integer_field(item, "jobs")?)))
        .collect()
}

impl PrinterStats {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        Ok(Self {
            name: text_field(value, "name")?,
            prints: integer_field(value, "prints")?,
            failures: integer_field(value, "failures")?,
            used_hours: number_field(value, "used_hours")?,
            available_hours: number_field(value, "available_hours")?,
            occupancy: optional_number(value, "occupancy"),
            filament_grams: number_field(value, "filament_grams")?,
        })
    }
}

pub async fn get_email_settings() -> Result<EmailSettings, String> {
    let (status, body) = send("GET", &format!("{}/email-settings", API_BASE), None).await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    EmailSettings::from_json(&json::parse(&body)?)
}

#[derive(Debug, Clone, PartialEq)]
pub struct EmailNotification {
    pub id: i64,
    pub print_request_id: i64,
    pub ticket: String,
    pub requester: String,
    pub kind: String,
    pub from: String,
    pub reply_to: Option<String>,
    pub is_operator_sender: bool,
    pub to: String,
    pub subject: String,
    pub body: String,
    pub created_at: String,
    pub sent_at: Option<String>,
}

impl EmailNotification {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let reply_to = match value.get("reply_to") {
            None => None,
            Some(v) if v.is_null() => None,
            Some(v) => Some(
                v.as_str()
                    .ok_or("el campo 'reply_to' no es un texto")?
                    .to_string(),
            ),
        };
        let sent_at = match value.get("sent_at") {
            None => None,
            Some(v) if v.is_null() => None,
            Some(v) => Some(
                v.as_str()
                    .ok_or("el campo 'sent_at' no es un texto")?
                    .to_string(),
            ),
        };
        Ok(Self {
            id: value
                .get("id")
                .and_then(JsonValue::as_i64)
                .ok_or("falta el campo 'id'")?,
            print_request_id: value
                .get("print_request_id")
                .and_then(JsonValue::as_i64)
                .ok_or("falta el campo 'print_request_id'")?,
            ticket: text_field(value, "ticket")?,
            requester: text_field(value, "requester")?,
            kind: text_field(value, "kind")?,
            from: text_field(value, "from")?,
            reply_to,
            is_operator_sender: value
                .get("is_operator_sender")
                .and_then(JsonValue::as_bool)
                .unwrap_or(false),
            to: text_field(value, "to")?,
            subject: text_field(value, "subject")?,
            body: text_field(value, "body")?,
            created_at: text_field(value, "created_at")?,
            sent_at,
        })
    }
}

pub async fn list_notifications() -> Result<Vec<EmailNotification>, String> {
    let (status, body) = send("GET", &format!("{}/notifications", API_BASE), None).await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    let value = json::parse(&body)?;
    let items = value.as_array().ok_or("la respuesta no es una lista")?;
    items.iter().map(EmailNotification::from_json).collect()
}

pub async fn update_email_settings(mode: EmailSenderMode) -> Result<EmailSettings, String> {
    let (status, body) = send(
        "PATCH",
        &format!("{}/email-settings", API_BASE),
        Some(form_body(format!("sender_mode={}", mode.as_str()))),
    )
    .await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    EmailSettings::from_json(&json::parse(&body)?)
}

impl StatsReport {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let requests = section(value, "requests")?;
        let prints = section(value, "prints")?;
        let material = section(value, "material")?;
        Ok(Self {
            from: text_field(value, "from")?,
            to: text_field(value, "to")?,
            requests: RequestCounts {
                received: integer_field(requests, "received")?,
                approved: integer_field(requests, "approved")?,
                rejected: integer_field(requests, "rejected")?,
                requests_cancelled: integer_field(requests, "requests_cancelled")?,
                pieces: integer_field(requests, "pieces")?,
                finished: integer_field(requests, "finished")?,
                cancelled: integer_field(requests, "cancelled")?,
                pending: integer_field(requests, "pending")?,
            },
            prints: PrintSummary {
                total: integer_field(prints, "total")?,
                successes: integer_field(prints, "successes")?,
                failures: integer_field(prints, "failures")?,
                success_rate: optional_number(prints, "success_rate"),
                reprints: integer_field(prints, "reprints")?,
                total_hours: number_field(prints, "total_hours")?,
                failed_hours: number_field(prints, "failed_hours")?,
                average_minutes: optional_number(prints, "average_minutes"),
                average_wait_minutes: optional_number(prints, "average_wait_minutes"),
                average_deviation_minutes: optional_number(prints, "average_deviation_minutes"),
            },
            material: MaterialSummary {
                filament_grams: number_field(material, "filament_grams")?,
                produced_grams: number_field(material, "produced_grams")?,
                wasted_grams: number_field(material, "wasted_grams")?,
                prints_without_data: integer_field(material, "prints_without_data")?,
            },
            printers: list_field(value, "printers", PrinterStats::from_json)?,
            by_user_type: counts_field(value, "by_user_type", "type")?,
            by_material: counts_field(value, "by_material", "material")?,
            per_period: counts_field(value, "per_period", "label")?,
        })
    }
}

pub async fn fetch_stats(query: &str) -> Result<StatsReport, String> {
    let (status, body) = send("GET", &format!("{}/stats?{}", API_BASE, query), None).await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    StatsReport::from_json(&json::parse(&body)?)
}

/// Si hay una sesión abierta en esta página. El token está en una cookie que el código no
/// puede leer (HttpOnly), así que esto es lo único que se sabe acá: sirve para distinguir
/// "se venció la sesión" de "todavía no se inició" cuando llega un 401.
static LOGGED_IN: AtomicBool = AtomicBool::new(false);

fn set_logged_in(value: bool) {
    LOGGED_IN.store(value, Ordering::Relaxed);
}

/// Solo guarda el aviso de sesión vencida. Si el navegador lo bloquea, no se muestra y listo.
fn session_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.session_storage().ok()?
}

/// Devuelve true una sola vez después de que una sesión venció (y borra la marca).
pub fn take_session_expired() -> bool {
    let Some(storage) = session_storage() else {
        return false;
    };
    let expired = storage
        .get_item(SESSION_EXPIRED_KEY)
        .ok()
        .flatten()
        .is_some();
    let _ = storage.remove_item(SESSION_EXPIRED_KEY);
    expired
}

/// La sesión venció o la cuenta se deshabilitó: se recarga la página, que vuelve a
/// mostrar el login con el aviso.
fn expire_session() {
    set_logged_in(false);
    if let Some(storage) = session_storage() {
        let _ = storage.set_item(SESSION_EXPIRED_KEY, "1");
    }
    if let Some(window) = web_sys::window() {
        let _ = window.location().reload();
    }
}

pub(crate) fn form_body(form: String) -> HttpBody {
    HttpBody {
        content: form.into_bytes(),
        content_type: "application/x-www-form-urlencoded",
    }
}

pub(crate) struct HttpBody {
    content: Vec<u8>,
    content_type: &'static str,
}

fn resolve_url(origin: &str, url: &str) -> String {
    if url.starts_with("http://") || url.starts_with("https://") {
        return url.to_string();
    }
    let clean_origin = origin.trim_end_matches('/');
    if url.starts_with('/') {
        format!("{clean_origin}{url}")
    } else {
        format!("{clean_origin}/{url}")
    }
}

fn absolute_url(url: &str) -> Result<String, String> {
    if url.starts_with("http://") || url.starts_with("https://") {
        return Ok(url.to_string());
    }
    let window = web_sys::window().ok_or("no hay ventana del navegador")?;
    let origin = window.location().origin().map_err(js_error)?;
    Ok(resolve_url(&origin, url))
}

fn parse_method(method: &str) -> Result<reqwest::Method, String> {
    method
        .parse::<reqwest::Method>()
        .map_err(|err| format!("método HTTP inválido: {err}"))
}

fn build_request(method: &str, url: &str) -> Result<reqwest::RequestBuilder, String> {
    let parsed_method = parse_method(method)?;
    let full_url = absolute_url(url)?;
    Ok(reqwest::Client::new().request(parsed_method, full_url))
}

async fn execute_request(builder: reqwest::RequestBuilder) -> Result<reqwest::Response, String> {
    #[cfg(target_arch = "wasm32")]
    let builder = builder.fetch_credentials_same_origin();

    let response = builder
        .send()
        .await
        .map_err(|_| "no se pudo conectar con el servidor".to_string())?;

    if response.status().as_u16() == 401 && LOGGED_IN.load(Ordering::Relaxed) {
        expire_session();
        return Err("la sesión venció".to_string());
    }
    Ok(response)
}

async fn read_text_response(builder: reqwest::RequestBuilder) -> Result<(u16, String), String> {
    let response = execute_request(builder).await?;
    let status = response.status().as_u16();
    let text = response
        .text()
        .await
        .map_err(|err| format!("error al leer respuesta: {err}"))?;
    Ok((status, text))
}

/// Hace el pedido con reqwest y devuelve el código y el cuerpo. La cookie de sesión la
/// adjunta el navegador porque el pedido va al mismo origen
pub(crate) async fn send(
    method: &str,
    url: &str,
    body: Option<HttpBody>,
) -> Result<(u16, String), String> {
    let mut builder = build_request(method, url)?;
    if let Some(body) = body {
        builder = builder
            .header("Content-Type", body.content_type)
            .body(body.content);
    }
    read_text_response(builder).await
}

async fn send_multipart(url: &str, form: reqwest::multipart::Form) -> Result<(u16, String), String> {
    let builder = build_request("POST", url)?.multipart(form);
    read_text_response(builder).await
}

pub(crate) fn error_message(status: u16, body: &str) -> String {
    json::parse(body)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .and_then(JsonValue::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| format!("error del servidor (código {})", status))
}

fn js_error(error: JsValue) -> String {
    format!("error del navegador: {:?}", error)
}

pub fn url_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char)
            }
            b' ' => encoded.push('+'),
            _ => encoded.push_str(&format!("%{:02X}", byte)),
        }
    }
    encoded
}

/// Empaqueta `[sqn: u16][len_id: u16][transfer_id][bytes]` igual que `FileHandler::to_bytes`.
fn pack_file_handler(sqn: u16, transfer_id: &str, chunk: &[u8]) -> Vec<u8> {
    let id_bytes = transfer_id.as_bytes();
    let id_len = id_bytes.len() as u16;
    let mut out = Vec::with_capacity(4 + id_bytes.len() + chunk.len());
    out.extend_from_slice(&sqn.to_be_bytes());
    out.extend_from_slice(&id_len.to_be_bytes());
    out.extend_from_slice(id_bytes);
    out.extend_from_slice(chunk);
    out
}

/// Desempaqueta la respuesta binaria del backend `FileHandler::from_bytes`.
fn unpack_file_handler(data: &[u8]) -> Result<(u16, String, Vec<u8>), String> {
    if data.len() < 4 {
        return Err("segmento binario demasiado corto".to_string());
    }
    let sqn = u16::from_be_bytes([data[0], data[1]]);
    let id_len = u16::from_be_bytes([data[2], data[3]]) as usize;
    if data.len() < 4 + id_len {
        return Err("transfer_id truncado en respuesta".to_string());
    }
    let transfer_id = std::str::from_utf8(&data[4..4 + id_len])
        .map_err(|_| "transfer_id no es UTF-8".to_string())?
        .to_string();
    let file_bytes = data[4 + id_len..].to_vec();
    Ok((sqn, transfer_id, file_bytes))
}

/// Variante binaria de send() que devuelve los bytes crudos (`Bytes` -> `Vec<u8>`).
async fn send_bytes(
    method: &str,
    url: &str,
    body: Option<&[u8]>,
    content_type: Option<&str>,
) -> Result<(u16, Vec<u8>), String> {
    let mut builder = build_request(method, url)?;
    if let Some(ct) = content_type {
        builder = builder.header("Content-Type", ct);
    }
    if let Some(bytes) = body {
        builder = builder.body(bytes.to_vec());
    }
    let response = execute_request(builder).await?;
    let status = response.status().as_u16();
    let bytes = response
        .bytes()
        .await
        .map_err(|err| format!("error al leer bytes: {err}"))?
        .to_vec();
    Ok((status, bytes))
}

/// UPLOAD EN SEGUNDO PLANO:
pub async fn upload_file_chunked<F>(
    print_request_id: i64,
    copies: u32,
    file: &File,
    mut on_progress: F,
) -> Result<String, String>
where
    F: FnMut(u16, u16),
{
    let total_size = file.size() as u64;
    let init_form = format!(
        "print_request_id={}&name={}&total_size={}&copies={}",
        print_request_id,
        url_encode(&file.name()),
        total_size,
        copies
    );

    let (status, body) = send(
        "POST",
        &format!("{}/transfers/upload", API_BASE),
        Some(form_body(init_form)),
    )
    .await?;
    if status != 201 && status != 200 {
        return Err(error_message(status, &body));
    }

    let parsed = json::parse(&body)?;
    let transfer_id = text_field(&parsed, "transfer_id")?;
    let total_segments = parsed
        .get("total_segments")
        .and_then(JsonValue::as_i64)
        .ok_or("falta total_segments")? as u16;

    for sqn in 0..total_segments {
        let start = (sqn as u64) * (CHUNK_SIZE as u64);
        let end = (start + CHUNK_SIZE as u64).min(total_size);

        let blob = file
            .slice_with_f64_and_f64(start as f64, end as f64)
            .map_err(js_error)?;
        let ab = JsFuture::from(blob.array_buffer())
            .await
            .map_err(js_error)?;
        let chunk = Uint8Array::new(&ab).to_vec();

        let packet = pack_file_handler(sqn, &transfer_id, &chunk);
        let (seg_status, seg_body) = send_bytes(
            "POST",
            &format!("{}/transfers/upload/chunk", API_BASE),
            Some(&packet),
            Some("application/octet-stream"),
        )
        .await?;

        if seg_status != 200 {
            let text = String::from_utf8_lossy(&seg_body);
            return Err(error_message(seg_status, &text));
        }

        on_progress(sqn + 1, total_segments);
    }

    Ok(transfer_id)
}

/// DOWNLOAD EN SEGUNDO PLANO:
pub async fn download_file_chunked<F>(
    print_request_id: i64,
    file_number: i64,
    kind: &str,
    mut on_progress: F,
) -> Result<String, String>
where
    F: FnMut(u16, u16),
{
    let init_form = format!(
        "print_request_id={}&file_number={}&kind={}",
        print_request_id,
        file_number,
        url_encode(kind)
    );

    let (status, body) = send(
        "POST",
        &format!("{}/transfers/download", API_BASE),
        Some(form_body(init_form)),
    )
    .await?;
    if status != 200 {
        return Err(error_message(status, &body));
    }

    let parsed = json::parse(&body)?;
    let transfer_id = text_field(&parsed, "transfer_id")?;
    let file_name = text_field(&parsed, "file_name").or_else(|_| text_field(&parsed, "name"))?;
    let total_segments = parsed
        .get("total_segments")
        .and_then(JsonValue::as_i64)
        .ok_or("falta total_segments")? as u16;

    let parts = Array::new();
    for step in 0..total_segments {
        let (seg_status, seg_bytes) = send_bytes(
            "GET",
            &format!(
                "{}/transfers/download/next?transfer_id={}",
                API_BASE,
                url_encode(&transfer_id)
            ),
            None,
            None,
        )
        .await?;

        if seg_status != 200 {
            let text = String::from_utf8_lossy(&seg_bytes);
            return Err(error_message(seg_status, &text));
        }

        let (sqn, _id, chunk) = unpack_file_handler(&seg_bytes)?;
        if sqn != step {
            return Err(format!(
                "segmento desordenado: esperado {}, recibido {}",
                step, sqn
            ));
        }

        let uint8 = Uint8Array::from(chunk.as_slice());
        parts.push(&uint8);
        on_progress(step + 1, total_segments);
    }

    let blob = Blob::new_with_u8_array_sequence(&parts).map_err(js_error)?;
    let object_url = Url::create_object_url_with_blob(&blob).map_err(js_error)?;

    let document = web_sys::window()
        .and_then(|w| w.document())
        .ok_or("no hay document")?;
    let anchor: HtmlAnchorElement = document
        .create_element("a")
        .map_err(js_error)?
        .dyn_into()
        .map_err(|_| "no se pudo crear el enlace de descarga".to_string())?;
    anchor.set_href(&object_url);
    anchor.set_download(&file_name);
    anchor.click();
    let _ = Url::revoke_object_url(&object_url);

    Ok(file_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_request_progress_from_json() {
        let value = json::parse(
            r#"{"ticket":"LMA-2026-11-00042","created_at":"2026-11-24 15:00:00","status":"en_ejecucion","rejection_reason":null,"printed":2,"pieces":4,"ready_date":"04/12","cancelled_text":"La pieza fue cancelada."}"#,
        )
        .unwrap();

        let progress = RequestProgress::from_json(&value).unwrap();

        assert_eq!((progress.printed, progress.pieces), (2, 4));
        assert_eq!(progress.ready_date.as_deref(), Some("04/12"));
        assert_eq!(progress.rejection_reason, None);
        assert_eq!(progress.cancelled_text, "La pieza fue cancelada.");
    }

    #[test]
    fn test_stats_report_from_json() {
        let value = json::parse(
            r#"{"from":"2026-11-01","to":"2026-11-30","group":"week","requests":{"received":5,"approved":3,"rejected":1,"requests_cancelled":1,"pieces":7,"finished":4,"cancelled":1,"pending":2},"prints":{"total":3,"successes":2,"failures":1,"success_rate":0.6666666666666666,"reprints":1,"total_hours":2.5,"failed_hours":0.5,"average_minutes":60,"average_wait_minutes":null,"average_deviation_minutes":-5,"overruns":0},"material":{"filament_mm":335000,"filament_grams":999.2,"produced_grams":800,"wasted_grams":199.2,"prints_without_data":1},"printers":[{"id":1,"name":"Impresora 1","prints":3,"successes":2,"failures":1,"used_hours":2.5,"available_hours":10,"occupancy":0.25,"filament_mm":335000,"filament_grams":999.2,"produced_grams":800,"prints_without_data":1}],"by_user_type":[{"type":"fiuba","jobs":2}],"by_material":[{"material":"PLA","jobs":2}],"per_period":[{"label":"2026-W47","jobs":2}]}"#,
        )
        .unwrap();

        let report = StatsReport::from_json(&value).unwrap();

        assert_eq!(
            (report.from.as_str(), report.to.as_str()),
            ("2026-11-01", "2026-11-30")
        );
        assert_eq!(report.requests.pending, 2);
        assert_eq!(report.requests.requests_cancelled, 1);
        assert_eq!((report.prints.total, report.prints.failures), (3, 1));
        assert_eq!(report.prints.average_wait_minutes, None);
        assert_eq!(report.prints.average_deviation_minutes, Some(-5.0));
        assert_eq!(report.material.prints_without_data, 1);
        assert_eq!(report.printers[0].occupancy, Some(0.25));
        assert_eq!(report.by_user_type, vec![("fiuba".to_string(), 2)]);
        assert_eq!(report.per_period, vec![("2026-W47".to_string(), 2)]);
    }

    #[test]
    fn test_staff_user_from_json() {
        let value = json::parse(
            r#"{"id":2,"username":"jperez","email":"jperez@fi.uba.ar","first_name":"Juan","last_name":"Pérez","role":"operador","active":true,"created_at":"2026-10-31 12:00:00"}"#,
        )
        .unwrap();
        let user = StaffUser::from_json(&value).unwrap();
        assert_eq!(user.username, Some("jperez".to_string()));
        assert_eq!(user.role, Role::Operador);
        assert!(user.active);
    }

    #[test]
    fn test_staff_user_without_username() {
        let value = json::parse(
            r#"{"id":3,"username":null,"email":"ana@fi.uba.ar","first_name":"Ana","last_name":"Gómez","role":"solicitante","active":false}"#,
        )
        .unwrap();
        let user = StaffUser::from_json(&value).unwrap();
        assert_eq!(user.username, None);
        assert!(!user.active);
    }

    #[test]
    fn test_staff_user_with_unknown_role() {
        let value = json::parse(
            r#"{"id":3,"username":null,"email":"a@b.c","first_name":"A","last_name":"B","role":"admin","active":true}"#,
        )
        .unwrap();
        assert!(StaffUser::from_json(&value).is_err());
    }

    #[test]
    fn test_operator_form_skips_empty_fields() {
        let form = OperatorForm {
            email: "jperez@fi.uba.ar".to_string(),
            first_name: "Juan José".to_string(),
            password: "  ".to_string(),
            ..OperatorForm::default()
        };
        assert_eq!(
            form.to_form(),
            "email=jperez%40fi.uba.ar&first_name=Juan+Jos%C3%A9"
        );
    }

    #[test]
    fn test_url_encode() {
        assert_eq!(url_encode("Ana Pérez"), "Ana+P%C3%A9rez");
        assert_eq!(url_encode("ana@fi.uba.ar"), "ana%40fi.uba.ar");
        assert_eq!(url_encode("a&b=c"), "a%26b%3Dc");
    }

    #[test]
    fn test_print_request_without_files() {
        let value = json::parse(
            r#"{"id":7,"ticket":"LMA-2026-10-00007","name":"Ana","email":"ana@fi.uba.ar","description":"Engranaje","created_at":"2026-10-11 12:00:00"}"#,
        )
        .unwrap();
        let request = PrintRequest::from_json(&value).unwrap();
        assert_eq!(request.id, 7);
        assert_eq!(request.ticket, "LMA-2026-10-00007");
        assert!(request.files.is_empty());
        assert!(request.pieces.is_empty());
        assert_eq!(request.rejection_reason, None);

        let rejected = json::parse(
            r#"{"id":8,"ticket":"LMA-2026-10-00008","name":"Ana","email":"ana@fi.uba.ar","description":"X","created_at":"x","status":"rechazada","rejection_reason":"No entra en la cama"}"#,
        )
        .unwrap();
        assert_eq!(
            PrintRequest::from_json(&rejected)
                .unwrap()
                .rejection_reason
                .as_deref(),
            Some("No entra en la cama")
        );
    }

    #[test]
    fn test_estimated_minutes_sums_every_piece_but_cancelled() {
        let value = json::parse(
            r#"{"id":42,"ticket":"LMA-2026-11-00042","name":"Ana","email":"ana@fi.uba.ar","description":"Avión","created_at":"x","status":"aprobada",
                "files":[{"file_number":1,"file_name":"fuselaje.stl","size_bytes":10,"created_at":"x","slicing_status":"done","slicing_error":null,"estimated_minutes":90},
                         {"file_number":2,"file_name":"ala.stl","size_bytes":20,"created_at":"x","slicing_status":"done","slicing_error":null,"estimated_minutes":30}],
                "pieces":[{"piece_number":1,"code":"a","file_number":1,"status":"pendiente"},
                          {"piece_number":2,"code":"b","file_number":2,"status":"finalizada"},
                          {"piece_number":3,"code":"c","file_number":2,"status":"programada"},
                          {"piece_number":4,"code":"d","file_number":2,"status":"cancelada"}]}"#,
        )
        .unwrap();
        let mut request = PrintRequest::from_json(&value).unwrap();
        assert_eq!(request.estimated_minutes(), Some(150));
        request.files[1].estimated_minutes = None;
        assert_eq!(request.estimated_minutes(), None);
    }

    #[test]
    fn test_print_request_with_files_and_pieces() {
        let value = json::parse(
            r#"{"id":42,"ticket":"LMA-2026-11-00042","name":"Ana","email":"ana@fi.uba.ar","description":"Avión","created_at":"2026-11-09 15:00:00","status":"pendiente",
                "files":[{"file_number":1,"file_name":"fuselaje.stl","size_bytes":10,"created_at":"x","slicing_status":"done","slicing_error":null,"gcode_origin":"operador","estimated_minutes":90},
                         {"file_number":2,"file_name":"ala.stl","size_bytes":20,"created_at":"x","slicing_status":"pending","slicing_error":null}],
                "pieces":[{"piece_number":1,"code":"LMA-2026-11-00042-01","file_number":1,"status":"pendiente"},
                          {"piece_number":2,"code":"LMA-2026-11-00042-02","file_number":2,"status":"pendiente"},
                          {"piece_number":3,"code":"LMA-2026-11-00042-03","file_number":2,"status":"pendiente"}]}"#,
        )
        .unwrap();
        let request = PrintRequest::from_json(&value).unwrap();
        assert_eq!(
            request.files[1],
            PrintFile {
                file_number: 2,
                file_name: "ala.stl".to_string(),
                size_bytes: 20,
                slicing_status: SlicingStatus::Pending,
                slicing_error: None,
                operator_gcode: false,
                estimated_minutes: None,
            }
        );
        assert_eq!(request.status, "pendiente");
        assert!(request.files[0].operator_gcode);
        assert_eq!(request.files[0].estimated_minutes, Some(90));
        let wing_codes: Vec<&str> = request
            .pieces_of(2)
            .map(|piece| piece.code.as_str())
            .collect();
        assert_eq!(
            wing_codes,
            vec!["LMA-2026-11-00042-02", "LMA-2026-11-00042-03"]
        );
    }

    #[test]
    fn test_print_request_parameters() {
        let value = json::parse(
            r#"{"id":1,"ticket":"LMA-2026-11-00001","name":"Ana","email":"ana@fi.uba.ar","description":"x","created_at":"x",
                "material":"PLA","layer_height":0.2,"infill_percent":20,"infill_pattern":null,"supports":false,
                "orientation":null,"quality":"alta","params_unknown":true,
                "updated":{"material":"ABS","layer_height":0.16,"infill_percent":null,"infill_pattern":null,"supports":null,"orientation":null,"quality":null}}"#,
        )
        .unwrap();
        let request = PrintRequest::from_json(&value).unwrap();
        assert_eq!(
            request.updated,
            PrintParams {
                material: Some("ABS".to_string()),
                layer_height: Some(0.16),
                ..PrintParams::default()
            }
        );
        assert_eq!(
            request.parameters,
            PrintParams {
                material: Some("PLA".to_string()),
                layer_height: Some(0.2),
                infill_percent: Some(20),
                infill_pattern: None,
                supports: Some(false),
                orientation: None,
                quality: Some("alta".to_string()),
                params_unknown: true,
            }
        );
    }

    #[test]
    fn test_print_file_with_slicing_error() {
        let value = json::parse(
            r#"{"file_number":3,"file_name":"roto.stl","size_bytes":10,"created_at":"2026-10-25 03:11:25",
                "slicing_status":"error","slicing_error":"el modelo no es v\u00e1lido"}"#,
        )
        .unwrap();
        let file = PrintFile::from_json(&value).unwrap();
        assert_eq!(file.slicing_status, SlicingStatus::Error);
        assert_eq!(
            file.slicing_error.as_deref(),
            Some("el modelo no es válido")
        );
    }

    #[test]
    fn test_print_file_with_invalid_status() {
        let value = json::parse(
            r#"{"file_number":3,"file_name":"a.stl","size_bytes":10,"slicing_status":"otro","slicing_error":null}"#,
        )
        .unwrap();
        assert!(PrintFile::from_json(&value).is_err());
    }

    #[test]
    fn test_error_message() {
        assert_eq!(
            error_message(400, r#"{"error":"el email no es válido"}"#),
            "el email no es válido"
        );
        assert_eq!(
            error_message(500, "basura"),
            "error del servidor (código 500)"
        );
    }

    #[test]
    fn test_email_settings_from_json() {
        let value =
            json::parse(r#"{"sender_mode":"operator","global_from":"lab.ma@fi.uba.ar"}"#).unwrap();
        let settings = EmailSettings::from_json(&value).unwrap();
        assert_eq!(settings.sender_mode, EmailSenderMode::Operator);
        assert_eq!(settings.global_from, "lab.ma@fi.uba.ar");

        let invalid =
            json::parse(r#"{"sender_mode":"otro","global_from":"lab.ma@fi.uba.ar"}"#).unwrap();
        assert!(EmailSettings::from_json(&invalid).is_err());
    }

    #[test]
    fn test_email_notification_from_json() {
        let value = json::parse(
            r#"{"id":3,"print_request_id":12,"ticket":"LMA-2026-11-00012","requester":"Ana","kind":"inicio","from":"lab.ma@fi.uba.ar","reply_to":"op@fi.uba.ar","is_operator_sender":true,"to":"ana@fi.uba.ar","subject":"Tu impresión comenzó","body":"Hola Ana","created_at":"2026-11-18 10:00:00","sent_at":"2026-11-18 10:00:02"}"#,
        )
        .unwrap();
        let notification = EmailNotification::from_json(&value).unwrap();
        assert_eq!(notification.id, 3);
        assert_eq!(notification.ticket, "LMA-2026-11-00012");
        assert_eq!(notification.from, "lab.ma@fi.uba.ar");
        assert_eq!(notification.reply_to.as_deref(), Some("op@fi.uba.ar"));
        assert!(notification.is_operator_sender);
        assert_eq!(notification.sent_at.as_deref(), Some("2026-11-18 10:00:02"));

        let pending = json::parse(
            r#"{"id":4,"print_request_id":12,"ticket":"LMA-2026-11-00012","requester":"Ana","kind":"listo","from":"lab.ma@fi.uba.ar","reply_to":null,"is_operator_sender":false,"to":"ana@fi.uba.ar","subject":"Lista","body":"Retirala","created_at":"2026-11-18 10:05:00","sent_at":null}"#,
        )
        .unwrap();
        let pending = EmailNotification::from_json(&pending).unwrap();
        assert_eq!(pending.reply_to, None);
        assert_eq!(pending.sent_at, None);
        assert!(!pending.is_operator_sender);
    }

    #[test]
    fn test_resolve_url_preserves_origin_for_relative_paths() {
        assert_eq!(
            resolve_url("https://lma.fi.uba.ar/", "/api/v1/printers"),
            "https://lma.fi.uba.ar/api/v1/printers"
        );
        assert_eq!(
            resolve_url("http://localhost:8080", "api/v1/health"),
            "http://localhost:8080/api/v1/health"
        );
        assert_eq!(
            resolve_url("https://lma.fi.uba.ar", "https://otro.ejemplo/api"),
            "https://otro.ejemplo/api"
        );
    }

    #[test]
    fn test_parse_method_accepts_standard_verbs() {
        assert_eq!(parse_method("GET").unwrap(), reqwest::Method::GET);
        assert_eq!(parse_method("PATCH").unwrap(), reqwest::Method::PATCH);
        assert!(parse_method("BAD METHOD").is_err());
    }
}
