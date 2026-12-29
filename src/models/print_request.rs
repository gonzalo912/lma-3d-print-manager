use std::collections::HashMap;

use chrono::NaiveDate;

use crate::constants::model_constants::{MAX_COPIES_PER_FILE, MAX_FILES_PER_REQUEST};
use crate::models::print_file::StlFile;
use crate::models::status::{PieceStatus, PrintRequestStatus};
use crate::utils::error::ApplicationError;

const MAX_NAME: usize = 100;
const MAX_EMAIL: usize = 254;
const MAX_DESCRIPTION: usize = 2000;
const MAX_ORIENTATION: usize = 200;

/// Valores aceptados para los parámetros de lista. Si se agregan materiales,
/// patrones o calidades en el laboratorio, se actualizan acá y en el frontend.
pub(crate) const MATERIALS: [&str; 4] = ["PLA", "PETG", "ABS", "TPU"];
pub(crate) const INFILL_PATTERNS: [&str; 5] =
    ["rectilíneo", "giroide", "panal", "concéntrico", "grilla"];
pub(crate) const QUALITIES: [&str; 4] = ["rapido", "solido", "resistente", "vase"];

const LAYER_HEIGHT_MIN: f64 = 0.08;
const LAYER_HEIGHT_MAX: f64 = 0.40;
const INFILL_MIN: i64 = 0;
const INFILL_MAX: i64 = 100;

/// Parámetros de impresión que el solicitante puede indicar. Todos son opcionales:
/// completa los que conoce y deja en `None` los que no. Si queda alguno en `None`,
/// `params_unknown` queda en `true` y el operador los completa luego con el perfil
/// de la impresora.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PrintParameters {
    pub(crate) material: Option<String>,
    pub(crate) layer_height: Option<f64>,
    pub(crate) infill_percent: Option<i64>,
    pub(crate) infill_pattern: Option<String>,
    pub(crate) supports: Option<bool>,
    pub(crate) orientation: Option<String>,
    pub(crate) quality: Option<String>,
    pub(crate) params_unknown: bool,
}

impl PrintParameters {
    fn from_form(form: &HashMap<String, String>) -> Result<Self, ApplicationError> {
        let unknown = parse_bool_flag(form, "params_unknown");
        let quality = optional_choice(form, "quality", &QUALITIES, unknown)?;
        let is_vase = quality.as_deref() == Some("vase");
        let supports = optional_bool(form, "supports", unknown || is_vase)?;
        reject_vase_supports(quality.as_deref(), supports)?;

        let parameters = Self {
            material: optional_choice(form, "material", &MATERIALS, unknown)?,
            // El formulario actual usa configuraciones rápidas (`quality`); estos 3 campos
            // se conservan opcionales solo por compatibilidad con solicitudes/payloads previos.
            layer_height: optional_number(
                form,
                "layer_height",
                LAYER_HEIGHT_MIN,
                LAYER_HEIGHT_MAX,
                true,
            )?,
            infill_percent: optional_int(form, "infill_percent", INFILL_MIN, INFILL_MAX, true)?,
            infill_pattern: optional_choice(form, "infill_pattern", &INFILL_PATTERNS, true)?,
            supports,
            orientation: optional_text(form, "orientation", MAX_ORIENTATION, unknown)?,
            quality,
            params_unknown: unknown,
        };

        Ok(parameters)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PrintRequest {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) email: String,
    pub(crate) description: String,
    pub(crate) created_at: String,
    /// 'pendiente' | 'aprobada' | 'en_ejecucion' | 'finalizada' | 'rechazada' | 'cancelada'
    pub(crate) status: PrintRequestStatus,
    pub(crate) rejection_reason: Option<String>,
    pub(crate) parameters: PrintParameters,
    pub(crate) updated_parameters: UpdatedParameters,
}

/// Los parámetros que ajustó el laboratorio. `None` es "sin ajuste": al imprimir se usa
/// el del solicitante.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct UpdatedParameters {
    pub(crate) material: Option<String>,
    pub(crate) layer_height: Option<f64>,
    pub(crate) infill_percent: Option<i64>,
    pub(crate) infill_pattern: Option<String>,
    pub(crate) supports: Option<bool>,
    pub(crate) orientation: Option<String>,
    pub(crate) quality: Option<String>,
}

impl UpdatedParameters {
    /// Lee el formulario del operador, con los mismos nombres de campo que el del
    /// solicitante. Puede dejar campos en blanco; los que completa se validan igual.
    pub(crate) fn from_form(form: &HashMap<String, String>) -> Result<Self, ApplicationError> {
        let quality = optional_choice(form, "quality", &QUALITIES, true)?;
        let supports = optional_bool(form, "supports", true)?;
        reject_vase_supports(quality.as_deref(), supports)?;

        Ok(Self {
            material: optional_choice(form, "material", &MATERIALS, true)?,
            layer_height: optional_number(
                form,
                "layer_height",
                LAYER_HEIGHT_MIN,
                LAYER_HEIGHT_MAX,
                true,
            )?,
            infill_percent: optional_int(form, "infill_percent", INFILL_MIN, INFILL_MAX, true)?,
            infill_pattern: optional_choice(form, "infill_pattern", &INFILL_PATTERNS, true)?,
            supports,
            orientation: optional_text(form, "orientation", MAX_ORIENTATION, true)?,
            quality,
        })
    }
}

impl PrintRequest {
    pub(crate) fn ticket(&self) -> String {
        ticket_code(self.id, &self.created_at)
    }
}

/// Lo ve cualquiera que tenga el ticket y el email: no lleva datos personales.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RequestProgress {
    pub(crate) ticket: String,
    pub(crate) created_at: String,
    pub(crate) status: PrintRequestStatus,
    pub(crate) rejection_reason: Option<String>,
    pub(crate) printed: i64,
    pub(crate) pieces: i64,
    pub(crate) ready_date: Option<NaiveDate>,
    pub(crate) cancelled_text: String,
}

/// El código del ticket: año y mes de creación y el id de la solicitud, "LMA-2026-11-00042".
pub(crate) fn ticket_code(id: i64, created_at: &str) -> String {
    let year_month = created_at.get(..7).unwrap_or("0000-00");
    format!("LMA-{}-{:05}", year_month, id)
}

/// El subticket: el código del ticket y el número de pieza, "LMA-2026-11-00042-03".
pub(crate) fn piece_code(ticket: &str, piece_number: i64) -> String {
    format!("{}-{:02}", ticket, piece_number)
}

/// Una cosa a imprimir. Se identifica con (solicitud, número de pieza), que es el
/// subticket, y apunta al archivo que hay que imprimir.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Piece {
    pub(crate) piece_number: i64,
    pub(crate) file_number: i64,
    pub(crate) status: PieceStatus,
}

impl Piece {
    pub(crate) fn code(&self, ticket: &str) -> String {
        piece_code(ticket, self.piece_number)
    }
}

/// Un STL que llega con una solicitud nueva, con la cantidad de copias pedidas.
/// Se guarda una vez y se crea una pieza por cada copia.
#[cfg(test)]
#[derive(Debug, PartialEq)]
pub(crate) struct NewPrintFile {
    pub(crate) file_name: String,
    pub(crate) bytes: Vec<u8>,
    pub(crate) copies: u32,
}
/// Una solicitud puede recibir un archivo más mientras no llegue al máximo de archivos,
/// y cada archivo pide entre 1 y el máximo de copias.
pub(crate) fn validate_new_file(existing_files: i64, copies: u32) -> Result<(), ApplicationError> {
    if existing_files >= MAX_FILES_PER_REQUEST {
        return Err(ApplicationError::BadRequest(format!(
            "se pueden subir hasta {} archivos por solicitud",
            MAX_FILES_PER_REQUEST
        )));
    }
    if !(1..=MAX_COPIES_PER_FILE).contains(&copies) {
        return Err(ApplicationError::BadRequest(format!(
            "la cantidad de copias tiene que ser un número entre 1 y {}",
            MAX_COPIES_PER_FILE
        )));
    }
    Ok(())
}

/// Una solicitud con sus archivos y piezas, como la lista la devuelve.
pub(crate) type PrintRequestDetail = (PrintRequest, Vec<StlFile>, Vec<Piece>);

#[derive(Debug, PartialEq)]
pub(crate) struct NewPrintRequest {
    pub(crate) name: String,
    pub(crate) email: String,
    pub(crate) description: String,
    pub(crate) parameters: PrintParameters,
}

impl NewPrintRequest {
    pub(crate) fn from_form(form: &HashMap<String, String>) -> Result<Self, ApplicationError> {
        let name = required_field(form, "name", MAX_NAME)?;
        let email = required_field(form, "email", MAX_EMAIL)?;
        let description = required_field(form, "description", MAX_DESCRIPTION)?;

        if !is_valid_email(&email) {
            return Err(ApplicationError::BadRequest(
                "el email no es válido".to_string(),
            ));
        }

        let parameters = PrintParameters::from_form(form)?;

        Ok(Self {
            name,
            email,
            description,
            parameters,
        })
    }
}

pub(crate) fn required_field(
    form: &HashMap<String, String>,
    name: &str,
    max_length: usize,
) -> Result<String, ApplicationError> {
    let value = form.get(name).map(|value| value.trim()).unwrap_or("");

    if value.is_empty() {
        return Err(ApplicationError::BadRequest(format!(
            "falta el campo '{}'",
            name
        )));
    }
    if value.chars().count() > max_length {
        return Err(ApplicationError::BadRequest(format!(
            "el campo '{}' supera los {} caracteres",
            name, max_length
        )));
    }
    Ok(value.to_string())
}

pub(crate) fn is_valid_email(email: &str) -> bool {
    match email.split_once('@') {
        Some((user, domain)) => {
            !user.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
        }
        None => false,
    }
}

fn reject_vase_supports(
    quality: Option<&str>,
    supports: Option<bool>,
) -> Result<(), ApplicationError> {
    if quality == Some("vase") && supports == Some(true) {
        return Err(ApplicationError::BadRequest(
            "la configuración rápida 'Modo vaso (Vase)' no admite soportes".to_string(),
        ));
    }
    Ok(())
}

/// Nombre legible de cada parámetro, para los mensajes de error.
fn param_label(name: &str) -> &str {
    match name {
        "material" => "material",
        "layer_height" => "altura de capa",
        "infill_percent" => "porcentaje de relleno",
        "infill_pattern" => "patrón de relleno",
        "supports" => "soportes",
        "orientation" => "orientación",
        "quality" => "configuración rápida",
        other => other,
    }
}

/// Error cuando un parámetro quedó vacío sin marcar "no conozco los parámetros".
fn missing_param(name: &str) -> ApplicationError {
    ApplicationError::BadRequest(format!(
        "falta el parámetro '{}'; completalo o marcá 'No conozco los parámetros no completados'",
        param_label(name)
    ))
}

fn parse_bool_flag(form: &HashMap<String, String>, name: &str) -> bool {
    matches!(
        form.get(name)
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref(),
        Some("true" | "on" | "1" | "si" | "sí")
    )
}

/// Devuelve el valor recortado, o `None` si vino vacío. Si está vacío y no se marcó
/// "no conozco", es un error.
fn optional_raw<'a>(
    form: &'a HashMap<String, String>,
    name: &str,
    unknown: bool,
) -> Result<Option<&'a str>, ApplicationError> {
    let value = form.get(name).map(|value| value.trim()).unwrap_or("");
    if value.is_empty() {
        if unknown {
            Ok(None)
        } else {
            Err(missing_param(name))
        }
    } else {
        Ok(Some(value))
    }
}

fn optional_text(
    form: &HashMap<String, String>,
    name: &str,
    max_length: usize,
    unknown: bool,
) -> Result<Option<String>, ApplicationError> {
    match optional_raw(form, name, unknown)? {
        None => Ok(None),
        Some(value) => {
            if value.chars().count() > max_length {
                return Err(ApplicationError::BadRequest(format!(
                    "el campo '{}' supera los {} caracteres",
                    param_label(name),
                    max_length
                )));
            }
            Ok(Some(value.to_string()))
        }
    }
}

fn optional_choice(
    form: &HashMap<String, String>,
    name: &str,
    allowed: &[&str],
    unknown: bool,
) -> Result<Option<String>, ApplicationError> {
    match optional_raw(form, name, unknown)? {
        None => Ok(None),
        Some(value) if allowed.contains(&value) => Ok(Some(value.to_string())),
        Some(_) => Err(ApplicationError::BadRequest(format!(
            "el parámetro '{}' debe ser uno de: {}",
            param_label(name),
            allowed.join(", ")
        ))),
    }
}

fn optional_number(
    form: &HashMap<String, String>,
    name: &str,
    min: f64,
    max: f64,
    unknown: bool,
) -> Result<Option<f64>, ApplicationError> {
    match optional_raw(form, name, unknown)? {
        None => Ok(None),
        Some(value) => {
            // En Argentina el separador decimal es la coma: se aceptan "0,2" y "0.2".
            let number: f64 = value.replace(',', ".").parse().map_err(|_| {
                ApplicationError::BadRequest(format!(
                    "el parámetro '{}' debe ser un número",
                    param_label(name)
                ))
            })?;
            if !(min..=max).contains(&number) {
                return Err(ApplicationError::BadRequest(format!(
                    "el parámetro '{}' debe estar entre {} y {}",
                    param_label(name),
                    min,
                    max
                )));
            }
            Ok(Some(number))
        }
    }
}

fn optional_int(
    form: &HashMap<String, String>,
    name: &str,
    min: i64,
    max: i64,
    unknown: bool,
) -> Result<Option<i64>, ApplicationError> {
    match optional_raw(form, name, unknown)? {
        None => Ok(None),
        Some(value) => {
            let number: i64 = value.parse().map_err(|_| {
                ApplicationError::BadRequest(format!(
                    "el parámetro '{}' debe ser un número entero",
                    param_label(name)
                ))
            })?;
            if number < min || number > max {
                return Err(ApplicationError::BadRequest(format!(
                    "el parámetro '{}' debe estar entre {} y {}",
                    param_label(name),
                    min,
                    max
                )));
            }
            Ok(Some(number))
        }
    }
}

fn optional_bool(
    form: &HashMap<String, String>,
    name: &str,
    unknown: bool,
) -> Result<Option<bool>, ApplicationError> {
    match optional_raw(form, name, unknown)? {
        None => Ok(None),
        Some(value) => match value.to_ascii_lowercase().as_str() {
            "si" | "sí" | "true" | "1" => Ok(Some(true)),
            "no" | "false" | "0" => Ok(Some(false)),
            _ => Err(ApplicationError::BadRequest(format!(
                "el parámetro '{}' debe ser 'si' o 'no'",
                param_label(name)
            ))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// Un formulario con los tres campos de siempre y todos los parámetros en blanco,
    /// marcando que no se conocen (el caso mínimo válido).
    fn basic_form(extra: &[(&str, &str)]) -> HashMap<String, String> {
        let mut pairs = vec![
            ("name", "Ana"),
            ("email", "ana@fi.uba.ar"),
            ("description", "Engranaje"),
            ("params_unknown", "true"),
        ];
        pairs.extend_from_slice(extra);
        form(&pairs)
    }

    #[test]
    fn test_valid_form() {
        let new_request = NewPrintRequest::from_form(&basic_form(&[])).unwrap();
        assert_eq!(new_request.name, "Ana");
        assert!(new_request.parameters.params_unknown);
        assert_eq!(new_request.parameters.material, None);
    }

    #[test]
    fn test_missing_field() {
        let result =
            NewPrintRequest::from_form(&form(&[("name", "Ana"), ("email", "ana@fi.uba.ar")]));
        assert!(result.is_err());
    }

    #[test]
    fn test_invalid_email() {
        let result = NewPrintRequest::from_form(&form(&[
            ("name", "Ana"),
            ("email", "ana.fi.uba.ar"),
            ("description", "Engranaje"),
            ("params_unknown", "true"),
        ]));
        assert!(result.is_err());
    }

    #[test]
    fn test_empty_param_without_unknown_flag_fails() {
        // Sin params_unknown y sin completar los parámetros: debe fallar.
        let result = NewPrintRequest::from_form(&form(&[
            ("name", "Ana"),
            ("email", "ana@fi.uba.ar"),
            ("description", "Engranaje"),
        ]));
        assert!(result.is_err());
    }

    #[test]
    fn test_all_params_provided() {
        let new_request = NewPrintRequest::from_form(&form(&[
            ("name", "Ana"),
            ("email", "ana@fi.uba.ar"),
            ("description", "Engranaje"),
            ("material", "PLA"),
            ("layer_height", "0.2"),
            ("infill_percent", "20"),
            ("infill_pattern", "giroide"),
            ("supports", "no"),
            ("orientation", "cara plana abajo"),
            ("quality", "rapido"),
        ]))
        .unwrap();
        let params = &new_request.parameters;
        assert_eq!(params.material.as_deref(), Some("PLA"));
        assert_eq!(params.layer_height, Some(0.2));
        assert_eq!(params.infill_percent, Some(20));
        assert_eq!(params.quality.as_deref(), Some("rapido"));
        assert_eq!(params.supports, Some(false));
        assert!(!params.params_unknown);
    }

    #[test]
    fn test_clean_form_without_legacy_inputs_succeeds() {
        let new_request = NewPrintRequest::from_form(&form(&[
            ("name", "Ana"),
            ("email", "ana@fi.uba.ar"),
            ("description", "Engranaje"),
            ("material", "PLA"),
            ("supports", "no"),
            ("orientation", "cara plana abajo"),
            ("quality", "resistente"),
        ]))
        .unwrap();
        let params = &new_request.parameters;
        assert_eq!(params.quality.as_deref(), Some("resistente"));
        assert_eq!(params.layer_height, None);
        assert_eq!(params.infill_percent, None);
        assert_eq!(params.infill_pattern, None);
    }

    #[test]
    fn test_vase_allows_blank_supports_and_rejects_supports_yes() {
        let ok = NewPrintRequest::from_form(&form(&[
            ("name", "Ana"),
            ("email", "ana@fi.uba.ar"),
            ("description", "Maceta"),
            ("material", "PLA"),
            ("orientation", "vertical"),
            ("quality", "vase"),
        ]))
        .unwrap();
        assert_eq!(ok.parameters.quality.as_deref(), Some("vase"));
        assert_eq!(ok.parameters.supports, None);

        let err =
            NewPrintRequest::from_form(&basic_form(&[("quality", "vase"), ("supports", "si")]));
        assert!(err.is_err());

        let updated_err =
            UpdatedParameters::from_form(&form(&[("quality", "vase"), ("supports", "si")]));
        assert!(updated_err.is_err());
    }

    #[test]
    fn test_partial_params_with_unknown_flag() {
        // Conoce el material pero no el resto, y marca "no conozco los no completados".
        let new_request = NewPrintRequest::from_form(&basic_form(&[("material", "PETG")])).unwrap();
        assert_eq!(new_request.parameters.material.as_deref(), Some("PETG"));
        assert_eq!(new_request.parameters.layer_height, None);
    }

    #[test]
    fn test_invalid_material() {
        let result = NewPrintRequest::from_form(&basic_form(&[("material", "madera")]));
        assert!(result.is_err());
    }

    #[test]
    fn test_layer_height_accepts_comma_or_dot() {
        for value in ["0,2", "0.2", " 0,2 "] {
            let request =
                NewPrintRequest::from_form(&basic_form(&[("layer_height", value)])).unwrap();
            assert_eq!(request.parameters.layer_height, Some(0.2), "{value}");
        }
    }

    #[test]
    fn test_layer_height_out_of_range() {
        let result = NewPrintRequest::from_form(&basic_form(&[("layer_height", "5")]));
        assert!(result.is_err());
    }

    #[test]
    fn test_infill_out_of_range() {
        let result = NewPrintRequest::from_form(&basic_form(&[("infill_percent", "150")]));
        assert!(result.is_err());
    }

    #[test]
    fn test_updated_parameters_allow_blanks_but_validate_values() {
        let updated = UpdatedParameters::from_form(&form(&[
            ("material", "PLA"),
            ("layer_height", "0.16"),
            ("supports", "si"),
        ]))
        .unwrap();
        assert_eq!(
            updated,
            UpdatedParameters {
                material: Some("PLA".to_string()),
                layer_height: Some(0.16),
                supports: Some(true),
                ..UpdatedParameters::default()
            }
        );

        assert_eq!(
            UpdatedParameters::from_form(&form(&[])).unwrap(),
            UpdatedParameters::default()
        );
        assert!(UpdatedParameters::from_form(&form(&[("material", "madera")])).is_err());
        assert!(UpdatedParameters::from_form(&form(&[("infill_percent", "150")])).is_err());
    }

    #[test]
    fn test_validate_new_file_limits() {
        assert!(validate_new_file(0, 1).is_ok());
        assert!(validate_new_file(MAX_FILES_PER_REQUEST - 1, MAX_COPIES_PER_FILE).is_ok());
        assert!(validate_new_file(MAX_FILES_PER_REQUEST, 1).is_err());
        assert!(validate_new_file(0, 0).is_err());
        assert!(validate_new_file(0, MAX_COPIES_PER_FILE + 1).is_err());
    }
}
