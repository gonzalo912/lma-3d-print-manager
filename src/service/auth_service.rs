use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::sync::{MutexGuard, PoisonError};
use std::time::Instant;

use argon2::Argon2;
use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};

use crate::config::AuthConfig;
use crate::db::Database;
use crate::models::user::{NewOperator, OperatorChanges, Role, User, check_password};
use crate::utils::error::ApplicationError;
use crate::utils::log_info;
use crate::utils::rate_limit::AttemptLimiter;

const TOKEN_BYTES: usize = 32;

pub(crate) const STAFF: &[Role] = &[Role::Operador, Role::Superadmin];
pub(crate) const SUPERADMIN: &[Role] = &[Role::Superadmin];

fn random_bytes<const N: usize>() -> Result<[u8; N], ApplicationError> {
    let mut bytes = [0u8; N];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

pub(crate) fn generate_token() -> Result<String, ApplicationError> {
    let bytes = random_bytes::<TOKEN_BYTES>()?;
    Ok(bytes.iter().map(|byte| format!("{:02x}", byte)).collect())
}

/// La sal (un valor aleatorio que hace que dos contraseñas iguales den hashes distintos) la
/// genera argon2 y queda guardada dentro del mismo texto del hash.
pub(crate) fn hash_password(password: &str) -> Result<String, ApplicationError> {
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|err| ApplicationError::InternalServerError(err.to_string()))?;
    Ok(hash.to_string())
}

pub(crate) fn verify_password(password: &str, stored_hash: &str) -> bool {
    match PasswordHash::new(stored_hash) {
        Ok(hash) => Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok(),
        Err(_) => false,
    }
}

fn login_limiter(database: &Database) -> MutexGuard<'_, AttemptLimiter> {
    database
        .login_limiter
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn login(
    database: &Database,
    login: &str,
    password: &str,
    session_hours: i64,
) -> Result<(String, User), ApplicationError> {
    database.delete_expired_sessions()?;

    let login = login.trim().to_lowercase();
    let verdict = login_limiter(database).check(&login, Instant::now());
    if let Err(retry_after) = verdict {
        return Err(ApplicationError::TooManyRequests(
            retry_after.as_secs().max(1),
        ));
    }

    let Some((user, stored_hash)) = database.find_user_for_login(&login)? else {
        login_limiter(database).record_failure(&login, Instant::now());
        return Err(ApplicationError::Unauthorized(
            "usuario inexistente o desabilitado".to_string(),
        ));
    };

    if !verify_password(password, &stored_hash) {
        login_limiter(database).record_failure(&login, Instant::now());
        return Err(ApplicationError::Unauthorized(
            "contraseña incorrecta".to_string(),
        ));
    }
    login_limiter(database).record_success(&login);

    let token = generate_token()?;
    database.create_session(&token, user.id, session_hours)?;
    Ok((token, user))
}

pub(crate) fn logout(database: &Database, token: Option<&str>) -> Result<(), ApplicationError> {
    if let Some(token) = token {
        database.delete_session(token)?;
    }
    Ok(())
}

pub(crate) fn authenticate(
    database: &Database,
    token: Option<&str>,
) -> Result<User, ApplicationError> {
    let token =
        token.ok_or_else(|| ApplicationError::Unauthorized("falta iniciar sesión".to_string()))?;

    database.find_session_user(token)?.ok_or_else(|| {
        ApplicationError::Unauthorized("la sesión venció o no es válida".to_string())
    })
}

pub(crate) fn require_role(user: &User, allowed: &[Role]) -> Result<(), ApplicationError> {
    if allowed.contains(&user.role) {
        Ok(())
    } else {
        Err(ApplicationError::Forbidden(
            "no tenés permiso para esta operación".to_string(),
        ))
    }
}

pub(crate) fn authorize(
    database: &Database,
    token: Option<&str>,
    allowed: &[Role],
) -> Result<User, ApplicationError> {
    let user = authenticate(database, token)?;
    require_role(&user, allowed)?;
    Ok(user)
}

pub(crate) fn change_password(
    database: &Database,
    user: &User,
    current_token: &str,
    current: &str,
    new: &str,
) -> Result<(), ApplicationError> {
    let stored_hash = database
        .password_hash_of(user.id)?
        .ok_or_else(|| ApplicationError::NotFound("el usuario".to_string()))?;

    if !verify_password(current, &stored_hash) {
        return Err(ApplicationError::BadRequest(
            "la contraseña actual es incorrecta".to_string(),
        ));
    }
    check_password(new)?;

    database.update_own_password(user.id, &hash_password(new)?, current_token)
}

pub(crate) fn ensure_superadmin(
    database: &Database,
    config: &AuthConfig,
) -> Result<(), ApplicationError> {
    if database.superadmin_exists()? {
        return Ok(());
    }

    let admin_password = config.admin_password.as_deref().ok_or_else(|| {
        ApplicationError::InternalServerError(
            "falta ADMIN_PASSWORD para crear el superadmin inicial".to_string(),
        )
    })?;

    let form: HashMap<String, String> = [
        ("username", config.admin_username.as_str()),
        ("email", config.admin_email.as_str()),
        ("first_name", "Superadmin"),
        ("last_name", "LMA"),
        ("password", admin_password),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .collect();

    let superadmin = NewOperator::from_form(&form).map_err(|err| {
        ApplicationError::InternalServerError(format!("superadmin inicial inválido: {}", err))
    })?;
    let password_hash = hash_password(&superadmin.password)?;
    database.create_user(&superadmin, Role::Superadmin, &password_hash)?;

    log_info(&format!("Superadmin '{}' created", superadmin.username));
    Ok(())
}

pub(crate) fn list_operators(database: &Database) -> Result<Vec<User>, ApplicationError> {
    database.list_operators()
}

pub(crate) fn create_operator(
    database: &Database,
    operator: &NewOperator,
) -> Result<User, ApplicationError> {
    let password_hash = hash_password(&operator.password)?;
    database.create_user(operator, Role::Operador, &password_hash)
}

pub(crate) fn update_operator(
    database: &Database,
    id: i64,
    changes: &OperatorChanges,
) -> Result<User, ApplicationError> {
    let password_hash = changes.password.as_deref().map(hash_password).transpose()?;
    database
        .update_operator(id, changes, password_hash.as_deref())?
        .ok_or_else(|| ApplicationError::NotFound(format!("el operador {}", id)))
}

pub(crate) fn set_operator_active(
    database: &Database,
    id: i64,
    active: bool,
) -> Result<User, ApplicationError> {
    database
        .set_operator_active(id, active)?
        .ok_or_else(|| ApplicationError::NotFound(format!("el operador {}", id)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::{create_test_user, test_database};

    const TEST_ADMIN_PASS: &str = "ClaveAdminSegura12!";

    fn auth_config(email: &str) -> AuthConfig {
        AuthConfig {
            admin_username: "LMAFIUBA".to_string(),
            admin_email: email.to_string(),
            admin_password: Some(TEST_ADMIN_PASS.to_string()),
            session_hours: 8,
            cookie_secure: false,
        }
    }

    fn database_with_superadmin() -> Database {
        let database = test_database();
        ensure_superadmin(&database, &auth_config("lab.ma@fi.uba.ar")).unwrap();
        database
    }

    fn unauthorized_reason(result: Result<(String, User), ApplicationError>) -> String {
        match result {
            Err(ApplicationError::Unauthorized(reason)) => reason,
            other => panic!("se esperaba Unauthorized, llegó {:?}", other),
        }
    }

    #[test]
    fn test_generate_token() {
        let token = generate_token().unwrap();
        assert_eq!(token.len(), TOKEN_BYTES * 2);
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(token, generate_token().unwrap());
    }

    #[test]
    fn test_hash_and_verify_password() {
        let hash = hash_password("ClaveSegura2026!").unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password("ClaveSegura2026!", &hash));
        assert!(!verify_password("ClaveSegura2026?", &hash));
        assert!(!verify_password("ClaveSegura2026!", "no es un hash"));
        assert_ne!(hash, hash_password("ClaveSegura2026!").unwrap());
    }

    #[test]
    fn test_login_by_username_email_and_uppercase() {
        let database = database_with_superadmin();
        for login_text in ["lmafiuba", "LMAFIUBA", " lab.ma@fi.uba.ar "] {
            let (token, user) = login(&database, login_text, TEST_ADMIN_PASS, 8).unwrap();
            assert_eq!(user.role, Role::Superadmin);
            assert_eq!(token.len(), TOKEN_BYTES * 2);
        }
    }

    #[test]
    fn test_repeated_failures_lock_the_account_even_with_the_right_password() {
        let database = database_with_superadmin();
        for _ in 0..5 {
            assert_eq!(
                unauthorized_reason(login(&database, "lmafiuba", "otra-clave-distinta", 8)),
                "contraseña incorrecta"
            );
        }
        match login(&database, "lmafiuba", TEST_ADMIN_PASS, 8) {
            Err(ApplicationError::TooManyRequests(seconds)) => assert!(seconds > 0),
            other => panic!("se esperaba TooManyRequests, llegó {:?}", other),
        }
    }

    #[test]
    fn test_failed_logins_for_unknown_users_are_limited_too() {
        let database = database_with_superadmin();
        for _ in 0..5 {
            unauthorized_reason(login(&database, "nadie", TEST_ADMIN_PASS, 8));
        }
        assert!(matches!(
            login(&database, "nadie", TEST_ADMIN_PASS, 8),
            Err(ApplicationError::TooManyRequests(_))
        ));
    }

    #[test]
    fn test_login_errors() {
        let database = database_with_superadmin();
        assert_eq!(
            unauthorized_reason(login(&database, "nadie", TEST_ADMIN_PASS, 8)),
            "usuario inexistente o desabilitado"
        );
        assert_eq!(
            unauthorized_reason(login(&database, "lmafiuba", "otra-clave-distinta", 8)),
            "contraseña incorrecta"
        );
    }

    #[test]
    fn test_disabled_operator_cannot_log_in() {
        let database = test_database();
        let operator = create_test_user(&database, Role::Operador, "jperez");
        database
            .update_password(operator.id, &hash_password("ClaveSegura2026!").unwrap())
            .unwrap();
        assert!(login(&database, "jperez", "ClaveSegura2026!", 8).is_ok());

        database.set_operator_active(operator.id, false).unwrap();
        assert_eq!(
            unauthorized_reason(login(&database, "jperez", "ClaveSegura2026!", 8)),
            "usuario inexistente o desabilitado"
        );
    }

    #[test]
    fn test_login_deletes_expired_sessions() {
        let database = database_with_superadmin();
        let (_, user) = login(&database, "lmafiuba", TEST_ADMIN_PASS, 8).unwrap();
        database.create_session("vencida", user.id, -1).unwrap();

        login(&database, "lmafiuba", TEST_ADMIN_PASS, 8).unwrap();
        assert!(database.find_session_user("vencida").unwrap().is_none());
    }

    #[test]
    fn test_authenticate_and_logout() {
        let database = database_with_superadmin();
        let (token, user) = login(&database, "lmafiuba", TEST_ADMIN_PASS, 8).unwrap();

        assert_eq!(authenticate(&database, Some(&token)).unwrap(), user);

        assert!(matches!(
            authenticate(&database, None),
            Err(ApplicationError::Unauthorized(_))
        ));
        assert!(matches!(
            authenticate(&database, Some("inventado")),
            Err(ApplicationError::Unauthorized(_))
        ));

        logout(&database, Some(&token)).unwrap();
        assert!(matches!(
            authenticate(&database, Some(&token)),
            Err(ApplicationError::Unauthorized(_))
        ));
    }

    #[test]
    fn test_require_role() {
        let database = test_database();
        let operator = create_test_user(&database, Role::Operador, "jperez");
        let superadmin = create_test_user(&database, Role::Superadmin, "lmafiuba");

        assert!(require_role(&operator, STAFF).is_ok());
        assert!(matches!(
            require_role(&operator, SUPERADMIN),
            Err(ApplicationError::Forbidden(_))
        ));
        assert!(require_role(&superadmin, STAFF).is_ok());
        assert!(require_role(&superadmin, SUPERADMIN).is_ok());
    }

    #[test]
    fn test_ensure_superadmin_only_once() {
        let database = database_with_superadmin();
        ensure_superadmin(&database, &auth_config("lab.ma@fi.uba.ar")).unwrap();

        let (user, _) = database.find_user_for_login("lmafiuba").unwrap().unwrap();
        assert_eq!(user.email, "lab.ma@fi.uba.ar");
        assert_eq!(user.role, Role::Superadmin);
    }

    #[test]
    fn test_ensure_superadmin_with_invalid_config() {
        let database = test_database();
        assert!(ensure_superadmin(&database, &auth_config("no-es-email")).is_err());
        assert!(!database.superadmin_exists().unwrap());
    }

    #[test]
    fn test_ensure_superadmin_requires_valid_password_only_when_missing() {
        let database = test_database();
        let mut missing_pass = auth_config("lab.ma@fi.uba.ar");
        missing_pass.admin_password = None;
        assert!(ensure_superadmin(&database, &missing_pass).is_err());

        let mut short_pass = auth_config("lab.ma@fi.uba.ar");
        short_pass.admin_password = Some("12345678".to_string());
        assert!(ensure_superadmin(&database, &short_pass).is_err());

        ensure_superadmin(&database, &auth_config("lab.ma@fi.uba.ar")).unwrap();
        // Una vez creado el superadmin, arrancar sin ADMIN_PASSWORD ya no falla.
        ensure_superadmin(&database, &missing_pass).unwrap();
    }

    #[test]
    fn test_change_password() {
        let database = database_with_superadmin();
        let (token, user) = login(&database, "lmafiuba", TEST_ADMIN_PASS, 8).unwrap();
        let (other_token, _) = login(&database, "lmafiuba", TEST_ADMIN_PASS, 8).unwrap();

        assert!(matches!(
            change_password(
                &database,
                &user,
                &token,
                "incorrecta",
                "NuevaClaveSegura12!"
            ),
            Err(ApplicationError::BadRequest(_))
        ));
        assert!(matches!(
            change_password(&database, &user, &token, TEST_ADMIN_PASS, "corta"),
            Err(ApplicationError::BadRequest(_))
        ));
        assert!(database.find_session_user(&other_token).unwrap().is_some());

        change_password(
            &database,
            &user,
            &token,
            TEST_ADMIN_PASS,
            "NuevaClaveSegura12!",
        )
        .unwrap();
        assert!(login(&database, "lmafiuba", TEST_ADMIN_PASS, 8).is_err());
        assert!(login(&database, "lmafiuba", "NuevaClaveSegura12!", 8).is_ok());

        assert!(database.find_session_user(&token).unwrap().is_some());
        assert!(database.find_session_user(&other_token).unwrap().is_none());
    }
}
