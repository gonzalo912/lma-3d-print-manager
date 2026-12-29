use std::collections::HashMap;

use crate::models::print_request::{is_valid_email, required_field};
use crate::utils::error::ApplicationError;

const MAX_USERNAME: usize = 50;
const MAX_NAME: usize = 100;
const MAX_EMAIL: usize = 254;
const MIN_PASSWORD: usize = 12;
const MAX_PASSWORD: usize = 128;

const COMMON_PASSWORDS: &[&str] = &[
    "123456789012",
    "1234567890123",
    "12345678901234",
    "password1234",
    "password12345",
    "contraseña123",
    "contrasena123",
    "qwerty123456",
    "admin1234567",
    "administrador",
    "lmafiuba1234",
    "abcdefghijkl",
    "letmein12345",
    "welcome12345",
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Role {
    Solicitante,
    Operador,
    Superadmin,
}

impl Role {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Role::Solicitante => "solicitante",
            Role::Operador => "operador",
            Role::Superadmin => "superadmin",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Role> {
        match text {
            "solicitante" => Some(Role::Solicitante),
            "operador" => Some(Role::Operador),
            "superadmin" => Some(Role::Superadmin),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct User {
    pub(crate) id: i64,
    pub(crate) username: Option<String>,
    pub(crate) email: String,
    pub(crate) first_name: String,
    pub(crate) last_name: String,
    pub(crate) role: Role,
    pub(crate) active: bool,
    pub(crate) created_at: String,
}

#[derive(Debug, PartialEq)]
pub(crate) struct NewOperator {
    pub(crate) username: String,
    pub(crate) email: String,
    pub(crate) first_name: String,
    pub(crate) last_name: String,
    pub(crate) password: String,
}

impl NewOperator {
    pub(crate) fn from_form(form: &HashMap<String, String>) -> Result<Self, ApplicationError> {
        Ok(Self {
            username: validate_username(form)?,
            email: validate_email(form)?,
            first_name: required_field(form, "first_name", MAX_NAME)?,
            last_name: required_field(form, "last_name", MAX_NAME)?,
            password: validate_password(form)?,
        })
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct OperatorChanges {
    pub(crate) username: Option<String>,
    pub(crate) email: Option<String>,
    pub(crate) first_name: Option<String>,
    pub(crate) last_name: Option<String>,
    pub(crate) password: Option<String>,
}

impl OperatorChanges {
    pub(crate) fn from_form(form: &HashMap<String, String>) -> Result<Self, ApplicationError> {
        let changes = Self {
            username: optional(form, "username", validate_username)?,
            email: optional(form, "email", validate_email)?,
            first_name: optional(form, "first_name", |form| {
                required_field(form, "first_name", MAX_NAME)
            })?,
            last_name: optional(form, "last_name", |form| {
                required_field(form, "last_name", MAX_NAME)
            })?,
            password: optional(form, "password", validate_password)?,
        };

        if changes == Self::none() {
            return Err(ApplicationError::BadRequest("no hay cambios".to_string()));
        }
        Ok(changes)
    }

    fn none() -> Self {
        Self {
            username: None,
            email: None,
            first_name: None,
            last_name: None,
            password: None,
        }
    }
}

fn optional(
    form: &HashMap<String, String>,
    name: &str,
    validate: impl Fn(&HashMap<String, String>) -> Result<String, ApplicationError>,
) -> Result<Option<String>, ApplicationError> {
    match form.get(name) {
        Some(value) if !value.trim().is_empty() => validate(form).map(Some),
        _ => Ok(None),
    }
}

fn validate_username(form: &HashMap<String, String>) -> Result<String, ApplicationError> {
    let username = required_field(form, "username", MAX_USERNAME)?.to_lowercase();
    if username.contains('@') || username.contains(char::is_whitespace) {
        return Err(ApplicationError::BadRequest(
            "el usuario no puede tener '@' ni espacios".to_string(),
        ));
    }
    Ok(username)
}

fn validate_email(form: &HashMap<String, String>) -> Result<String, ApplicationError> {
    let email = required_field(form, "email", MAX_EMAIL)?.to_lowercase();
    if !is_valid_email(&email) {
        return Err(ApplicationError::BadRequest(
            "el email no es válido".to_string(),
        ));
    }
    Ok(email)
}

fn validate_password(form: &HashMap<String, String>) -> Result<String, ApplicationError> {
    let password = form.get("password").cloned().unwrap_or_default();
    check_password(&password)?;
    Ok(password)
}

pub(crate) fn check_password(password: &str) -> Result<(), ApplicationError> {
    let length = password.chars().count();
    if !(MIN_PASSWORD..=MAX_PASSWORD).contains(&length) {
        return Err(ApplicationError::BadRequest(format!(
            "la contraseña debe tener entre {} y {} caracteres",
            MIN_PASSWORD, MAX_PASSWORD
        )));
    }
    let normalized = password.trim().to_lowercase();
    let mut chars = normalized.chars();
    let all_same = chars
        .next()
        .is_some_and(|first| chars.all(|other| other == first));
    if all_same || COMMON_PASSWORDS.contains(&normalized.as_str()) {
        return Err(ApplicationError::BadRequest(
            "la contraseña es demasiado común o fácil de adivinar".to_string(),
        ));
    }
    Ok(())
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

    fn valid_operator_form() -> HashMap<String, String> {
        form(&[
            ("username", "JPerez"),
            ("email", "JPerez@FI.uba.ar"),
            ("first_name", "  Juan "),
            ("last_name", "Pérez"),
            ("password", "ClaveSegura2026!"),
        ])
    }

    #[test]
    fn test_role_round_trip() {
        for role in [Role::Solicitante, Role::Operador, Role::Superadmin] {
            assert_eq!(Role::parse(role.as_str()), Some(role));
        }
        assert_eq!(Role::parse("admin"), None);
    }

    #[test]
    fn test_valid_new_operator() {
        let operator = NewOperator::from_form(&valid_operator_form()).unwrap();
        assert_eq!(operator.username, "jperez");
        assert_eq!(operator.email, "jperez@fi.uba.ar");
        assert_eq!(operator.first_name, "Juan");
        assert_eq!(operator.password, "ClaveSegura2026!");
    }

    #[test]
    fn test_new_operator_missing_field() {
        let mut form = valid_operator_form();
        form.remove("last_name");
        assert!(NewOperator::from_form(&form).is_err());
    }

    #[test]
    fn test_username_cannot_look_like_email() {
        let mut form = valid_operator_form();
        form.insert("username".to_string(), "juan@lma".to_string());
        assert!(NewOperator::from_form(&form).is_err());

        form.insert("username".to_string(), "juan perez".to_string());
        assert!(NewOperator::from_form(&form).is_err());
    }

    #[test]
    fn test_new_operator_invalid_email() {
        let mut form = valid_operator_form();
        form.insert("email".to_string(), "jperez.fi.uba.ar".to_string());
        assert!(NewOperator::from_form(&form).is_err());
    }

    #[test]
    fn test_password_length_and_common_rejection() {
        let mut form = valid_operator_form();
        form.insert("password".to_string(), "a".repeat(MIN_PASSWORD - 1));
        assert!(NewOperator::from_form(&form).is_err());

        form.insert("password".to_string(), "a".repeat(MAX_PASSWORD + 1));
        assert!(NewOperator::from_form(&form).is_err());

        for weak in [
            "123456789012",
            "password1234",
            "aaaaaaaaaaaa",
            "LmaFiuba1234",
        ] {
            assert!(check_password(weak).is_err(), "debió rechazar '{weak}'");
        }
        assert!(check_password("MiClaveUnica!2026").is_ok());
    }

    #[test]
    fn test_password_keeps_spaces() {
        let mut form = valid_operator_form();
        form.insert("password".to_string(), " clave con espacios ".to_string());
        let operator = NewOperator::from_form(&form).unwrap();
        assert_eq!(operator.password, " clave con espacios ");
    }

    #[test]
    fn test_operator_changes_only_some_fields() {
        let changes =
            OperatorChanges::from_form(&form(&[("first_name", "Juana"), ("email", "")])).unwrap();
        assert_eq!(changes.first_name, Some("Juana".to_string()));
        assert_eq!(changes.email, None);
        assert_eq!(changes.password, None);
    }

    #[test]
    fn test_operator_changes_empty() {
        assert!(OperatorChanges::from_form(&form(&[])).is_err());
        assert!(OperatorChanges::from_form(&form(&[("password", "")])).is_err());
    }

    #[test]
    fn test_operator_changes_invalid_email() {
        assert!(OperatorChanges::from_form(&form(&[("email", "no-es-email")])).is_err());
    }
}
