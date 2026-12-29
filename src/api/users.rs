use std::collections::HashMap;

use super::session::{
    authenticate, authorize, clear_session_cookie_header, session_cookie_header, session_token,
};
use crate::config::AuthConfig;
use crate::db::Database;
use crate::models::agenda::EmailSenderMode;
use crate::models::user::{NewOperator, OperatorChanges, User};
use crate::server::http::{Request, json_response, parse_form, with_header};
use crate::service::auth_service::{self, SUPERADMIN, change_password, login, logout};
use crate::service::email_service::{self, EmailNotifier};
use crate::utils::error::ApplicationError;
use crate::utils::json::json_escape;

pub(super) const OPERATORS_PREFIX: &str = "/api/v1/operators/";

fn body_form(request: &Request) -> HashMap<String, String> {
    parse_form(&String::from_utf8_lossy(&request.body))
}

fn form_value<'a>(
    form: &'a HashMap<String, String>,
    name: &str,
) -> Result<&'a str, ApplicationError> {
    form.get(name)
        .map(String::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApplicationError::BadRequest(format!("falta el campo '{}'", name)))
}

/// Serializa un `User` al formato JSON de la API.
/// Esta lógica vivía antes en `src/models/user.rs` (`User::to_json`) y se movió
/// a la capa de transporte para no acoplar el dominio al formato de salida.
fn user_to_json(user: &User) -> String {
    let username = match &user.username {
        Some(username) => format!("\"{}\"", json_escape(username)),
        None => "null".to_string(),
    };
    format!(
        "{{\"id\":{},\"username\":{},\"email\":\"{}\",\"first_name\":\"{}\",\"last_name\":\"{}\",\"role\":\"{}\",\"active\":{},\"created_at\":\"{}\"}}",
        user.id,
        username,
        json_escape(&user.email),
        json_escape(&user.first_name),
        json_escape(&user.last_name),
        user.role.as_str(),
        user.active,
        json_escape(&user.created_at),
    )
}

pub(super) fn handle_login(
    request: &Request,
    database: &Database,
    auth_config: &AuthConfig,
) -> Result<String, ApplicationError> {
    let form = body_form(request);
    let (token, user) = login(
        database,
        form_value(&form, "login")?,
        form_value(&form, "password")?,
        auth_config.session_hours,
    )?;
    // El token viaja solo en la cookie: el JavaScript de la página nunca lo ve.
    Ok(with_header(
        json_response(200, &format!("{{\"user\":{}}}", user_to_json(&user))),
        &session_cookie_header(&token, auth_config.session_hours, auth_config.cookie_secure),
    ))
}

/// Borra la sesión de la base y le pide al navegador que tire la cookie.
pub(super) fn handle_logout(
    request: &Request,
    database: &Database,
    auth_config: &AuthConfig,
) -> Result<String, ApplicationError> {
    logout(database, session_token(request))?;
    Ok(with_header(
        json_response(200, "{\"message\":\"sesión cerrada\"}"),
        &clear_session_cookie_header(auth_config.cookie_secure),
    ))
}

pub(super) fn current_user(
    request: &Request,
    database: &Database,
) -> Result<String, ApplicationError> {
    let user = authenticate(request, database)?;
    Ok(json_response(200, &user_to_json(&user)))
}

pub(super) fn update_own_password(
    request: &Request,
    database: &Database,
) -> Result<String, ApplicationError> {
    let user = authenticate(request, database)?;
    let form = body_form(request);
    change_password(
        database,
        &user,
        session_token(request).unwrap_or_default(),
        form_value(&form, "current_password")?,
        form.get("new_password").map(String::as_str).unwrap_or(""),
    )?;
    Ok(json_response(
        200,
        "{\"message\":\"contraseña actualizada\"}",
    ))
}

pub(super) fn list_operators(
    request: &Request,
    database: &Database,
) -> Result<String, ApplicationError> {
    authorize(request, database, SUPERADMIN)?;
    let operators: Vec<String> = auth_service::list_operators(database)?
        .iter()
        .map(user_to_json)
        .collect();
    Ok(json_response(200, &format!("[{}]", operators.join(","))))
}

pub(super) fn create_operator(
    request: &Request,
    database: &Database,
) -> Result<String, ApplicationError> {
    authorize(request, database, SUPERADMIN)?;
    let operator = NewOperator::from_form(&body_form(request))?;
    let created = auth_service::create_operator(database, &operator)?;
    Ok(json_response(201, &user_to_json(&created)))
}

pub(super) fn update_operator(
    request: &Request,
    database: &Database,
) -> Result<String, ApplicationError> {
    authorize(request, database, SUPERADMIN)?;
    let id = operator_id_from_path(&request.path, "")?;
    let changes = OperatorChanges::from_form(&body_form(request))?;
    let updated = auth_service::update_operator(database, id, &changes)?;
    Ok(json_response(200, &user_to_json(&updated)))
}

pub(super) fn set_operator_active(
    request: &Request,
    database: &Database,
) -> Result<String, ApplicationError> {
    authorize(request, database, SUPERADMIN)?;
    let id = operator_id_from_path(&request.path, "/active")?;
    let active = match form_value(&body_form(request), "active")? {
        "true" => true,
        "false" => false,
        _ => {
            return Err(ApplicationError::BadRequest(
                "'active' tiene que ser true o false".to_string(),
            ));
        }
    };

    let updated = auth_service::set_operator_active(database, id, active)?;
    Ok(json_response(200, &user_to_json(&updated)))
}

fn email_settings_json(mode: EmailSenderMode, global_from: &str) -> String {
    format!(
        "{{\"sender_mode\":\"{}\",\"global_from\":\"{}\"}}",
        mode.as_str(),
        json_escape(global_from)
    )
}

pub(super) fn get_email_settings(
    request: &Request,
    database: &Database,
    email_notifier: &EmailNotifier,
) -> Result<String, ApplicationError> {
    authorize(request, database, SUPERADMIN)?;
    let mode = email_service::sender_mode(database)?;
    Ok(json_response(
        200,
        &email_settings_json(mode, email_notifier.global_from()),
    ))
}

pub(super) fn update_email_settings(
    request: &Request,
    database: &Database,
    email_notifier: &EmailNotifier,
) -> Result<String, ApplicationError> {
    authorize(request, database, SUPERADMIN)?;
    let form = body_form(request);
    let raw_mode = form_value(&form, "sender_mode")?;
    let mode = EmailSenderMode::parse(raw_mode).ok_or_else(|| {
        ApplicationError::BadRequest(
            "'sender_mode' tiene que ser 'global' o 'operator'".to_string(),
        )
    })?;
    email_service::set_sender_mode(database, mode)?;
    Ok(json_response(
        200,
        &email_settings_json(mode, email_notifier.global_from()),
    ))
}

fn operator_id_from_path(path: &str, suffix: &str) -> Result<i64, ApplicationError> {
    let id_text = path
        .strip_prefix(OPERATORS_PREFIX)
        .and_then(|rest| rest.strip_suffix(suffix))
        .unwrap_or("");
    id_text
        .parse()
        .map_err(|_| ApplicationError::BadRequest(format!("'{}' no es un id válido", id_text)))
}

#[cfg(test)]
mod tests {
    use super::super::router::test_support::{body_text, send, session_for, status};
    use super::user_to_json;
    use crate::db::test_support::test_database;
    use crate::models::user::{Role, User};
    use crate::service::agenda_operations;
    use crate::service::auth_service::{ensure_superadmin, hash_password};

    const OPERATOR_FORM: &str = "username=jperez&email=jperez%40fi.uba.ar&first_name=Juan&last_name=P%C3%A9rez&password=ClaveSegura2026%21";

    fn superadmin_token(database: &crate::db::Database) -> String {
        session_for(database, Role::Superadmin, "lmafiuba")
    }

    fn create_operator(database: &crate::db::Database, token: &str) -> i64 {
        let response = send(
            database,
            "POST",
            "/api/v1/operators",
            Some(token),
            OPERATOR_FORM,
        );
        assert_eq!(status(&response), 201);
        let body = body_text(&response);
        let id_text = body
            .strip_prefix("{\"id\":")
            .and_then(|rest| rest.split(',').next())
            .unwrap();
        id_text.parse().unwrap()
    }

    fn login_body(login: &str, password: &str) -> String {
        format!("login={}&password={}", login, password)
    }

    #[test]
    fn test_login_and_me() {
        let database = test_database();
        ensure_superadmin(&database, &crate::api::router::test_support::auth_config()).unwrap();

        let response = send(
            &database,
            "POST",
            "/api/v1/auth/login",
            None,
            &login_body("LMAFIUBA", "ClaveAdminSegura12!"),
        );
        assert_eq!(status(&response), 200);
        let body = body_text(&response);
        assert!(body.contains("\"role\":\"superadmin\""));
        assert!(!body.contains("token"));

        let token = session_cookie_token(&response);
        let me = send(&database, "GET", "/api/v1/auth/me", Some(&token), "");
        assert_eq!(status(&me), 200);
        assert!(body_text(&me).contains("\"username\":\"lmafiuba\""));
    }

    fn session_cookie_token(response: &[u8]) -> String {
        let text = String::from_utf8_lossy(response);
        let header = text
            .lines()
            .find_map(|line| line.strip_prefix("Set-Cookie: lma_session="))
            .expect("la respuesta no pone la cookie de sesión");
        assert!(header.contains("HttpOnly"));
        assert!(header.contains("SameSite=Strict"));
        assert!(header.contains("Max-Age=28800"));
        header.split(';').next().unwrap().to_string()
    }

    #[test]
    fn test_logout_clears_cookie() {
        let database = test_database();
        let token = superadmin_token(&database);
        let response = send(&database, "POST", "/api/v1/auth/logout", Some(&token), "");
        assert!(String::from_utf8_lossy(&response).contains(
            "\r\nSet-Cookie: lma_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0\r\n"
        ));
    }

    #[test]
    fn test_login_unknown_user() {
        let database = test_database();
        let response = send(
            &database,
            "POST",
            "/api/v1/auth/login",
            None,
            &login_body("nadie", "ClaveAdminSegura12!"),
        );
        assert_eq!(status(&response), 401);
        assert!(body_text(&response).contains("usuario inexistente"));

        let missing = send(&database, "POST", "/api/v1/auth/login", None, "login=nadie");
        assert_eq!(status(&missing), 400);
    }

    #[test]
    fn test_logout_invalidates_token() {
        let database = test_database();
        let token = superadmin_token(&database);
        assert_eq!(
            status(&send(
                &database,
                "POST",
                "/api/v1/auth/logout",
                Some(&token),
                ""
            )),
            200
        );
        assert_eq!(
            status(&send(&database, "GET", "/api/v1/auth/me", Some(&token), "")),
            401
        );
    }

    #[test]
    fn test_operator_cannot_manage_operators() {
        let database = test_database();
        let token = session_for(&database, Role::Operador, "jperez");
        assert_eq!(
            status(&send(
                &database,
                "GET",
                "/api/v1/operators",
                Some(&token),
                ""
            )),
            403
        );
        assert_eq!(
            status(&send(
                &database,
                "POST",
                "/api/v1/operators",
                Some(&token),
                OPERATOR_FORM
            )),
            403
        );
        assert_eq!(
            status(&send(&database, "GET", "/api/v1/operators", None, "")),
            401
        );
    }

    #[test]
    fn test_superadmin_creates_operator_who_can_log_in() {
        let database = test_database();
        let token = superadmin_token(&database);
        create_operator(&database, &token);

        let list = send(&database, "GET", "/api/v1/operators", Some(&token), "");
        assert_eq!(status(&list), 200);
        assert!(body_text(&list).contains("\"username\":\"jperez\""));

        let login = send(
            &database,
            "POST",
            "/api/v1/auth/login",
            None,
            &login_body("jperez%40fi.uba.ar", "ClaveSegura2026!"),
        );
        assert_eq!(status(&login), 200);

        let repeated = send(
            &database,
            "POST",
            "/api/v1/operators",
            Some(&token),
            OPERATOR_FORM,
        );
        assert_eq!(status(&repeated), 409);
    }

    #[test]
    fn test_update_operator() {
        let database = test_database();
        let token = superadmin_token(&database);
        let id = create_operator(&database, &token);

        let response = send(
            &database,
            "PATCH",
            &format!("/api/v1/operators/{}", id),
            Some(&token),
            "first_name=Juana&password=",
        );
        assert_eq!(status(&response), 200);
        assert!(body_text(&response).contains("\"first_name\":\"Juana\""));

        let (superadmin, _) = database.find_user_for_login("lmafiuba").unwrap().unwrap();
        let response = send(
            &database,
            "PATCH",
            &format!("/api/v1/operators/{}", superadmin.id),
            Some(&token),
            "first_name=Otro",
        );
        assert_eq!(status(&response), 404);
    }

    #[test]
    fn test_new_password_from_superadmin_closes_operator_sessions() {
        let database = test_database();
        let token = superadmin_token(&database);
        let operator_token = session_for(&database, Role::Operador, "mgomez");
        let (operator, _) = database.find_user_for_login("mgomez").unwrap().unwrap();
        let me = |token: &str| status(&send(&database, "GET", "/api/v1/auth/me", Some(token), ""));

        let rename = send(
            &database,
            "PATCH",
            &format!("/api/v1/operators/{}", operator.id),
            Some(&token),
            "first_name=Maria",
        );
        assert_eq!(status(&rename), 200);
        assert_eq!(me(&operator_token), 200);

        let new_password = send(
            &database,
            "PATCH",
            &format!("/api/v1/operators/{}", operator.id),
            Some(&token),
            "password=otra-clave-segura",
        );
        assert_eq!(status(&new_password), 200);
        assert_eq!(me(&operator_token), 401);
        assert_eq!(me(&token), 200);
    }

    #[test]
    fn test_disabled_operator_loses_session() {
        let database = test_database();
        let token = superadmin_token(&database);
        let operator_token = session_for(&database, Role::Operador, "mgomez");
        let (operator, _) = database.find_user_for_login("mgomez").unwrap().unwrap();

        assert_eq!(
            status(&send(
                &database,
                "GET",
                "/api/v1/auth/me",
                Some(&operator_token),
                ""
            )),
            200
        );

        let response = send(
            &database,
            "PATCH",
            &format!("/api/v1/operators/{}/active", operator.id),
            Some(&token),
            "active=false",
        );
        assert_eq!(status(&response), 200);
        assert!(body_text(&response).contains("\"active\":false"));
        assert_eq!(
            status(&send(
                &database,
                "GET",
                "/api/v1/auth/me",
                Some(&operator_token),
                ""
            )),
            401
        );

        let invalid = send(
            &database,
            "PATCH",
            &format!("/api/v1/operators/{}/active", operator.id),
            Some(&token),
            "active=quizas",
        );
        assert_eq!(status(&invalid), 400);
    }

    #[test]
    fn test_change_own_password() {
        let database = test_database();
        let token = superadmin_token(&database);
        let (superadmin, _) = database.find_user_for_login("lmafiuba").unwrap().unwrap();
        database
            .update_password(
                superadmin.id,
                &hash_password("ClaveAdminSegura12!").unwrap(),
            )
            .unwrap();

        let wrong = send(
            &database,
            "PATCH",
            "/api/v1/auth/password",
            Some(&token),
            "current_password=otra&new_password=NuevaClaveSegura12!",
        );
        assert_eq!(status(&wrong), 400);

        let short = send(
            &database,
            "PATCH",
            "/api/v1/auth/password",
            Some(&token),
            "current_password=ClaveAdminSegura12!&new_password=corta123",
        );
        assert_eq!(status(&short), 400);

        let ok = send(
            &database,
            "PATCH",
            "/api/v1/auth/password",
            Some(&token),
            "current_password=ClaveAdminSegura12!&new_password=NuevaClaveSegura12!",
        );
        assert_eq!(status(&ok), 200);
    }

    #[test]
    fn test_email_settings_require_superadmin_and_toggle_sender_mode() {
        let database = test_database();
        let admin_token = superadmin_token(&database);
        let operator_token = session_for(&database, Role::Operador, "pepe");

        assert_eq!(
            status(&send(&database, "GET", "/api/v1/email-settings", None, "")),
            401
        );
        assert_eq!(
            status(&send(
                &database,
                "GET",
                "/api/v1/email-settings",
                Some(&operator_token),
                ""
            )),
            403
        );
        assert_eq!(
            status(&send(
                &database,
                "PATCH",
                "/api/v1/email-settings",
                Some(&operator_token),
                "sender_mode=operator"
            )),
            403
        );

        let initial = send(
            &database,
            "GET",
            "/api/v1/email-settings",
            Some(&admin_token),
            "",
        );
        assert_eq!(status(&initial), 200);
        assert!(body_text(&initial).contains("\"sender_mode\":\"global\""));
        assert!(body_text(&initial).contains("\"global_from\":\"lab.ma@fi.uba.ar\""));

        let invalid = send(
            &database,
            "PATCH",
            "/api/v1/email-settings",
            Some(&admin_token),
            "sender_mode=otro",
        );
        assert_eq!(status(&invalid), 400);

        let updated = send(
            &database,
            "PATCH",
            "/api/v1/email-settings",
            Some(&admin_token),
            "sender_mode=operator",
        );
        assert_eq!(status(&updated), 200);
        assert!(body_text(&updated).contains("\"sender_mode\":\"operator\""));

        let fetched = send(
            &database,
            "GET",
            "/api/v1/email-settings",
            Some(&admin_token),
            "",
        );
        assert!(body_text(&fetched).contains("\"sender_mode\":\"operator\""));
    }

    #[test]
    fn test_operator_approval_sets_sender_email_only_in_operator_mode() {
        use crate::db::test_support::unknown_parameters;
        use crate::models::print_file::FileKey;
        use crate::models::print_request::{NewPrintFile, NewPrintRequest};
        use crate::slicer::gcode_info::read_gcode;

        let database = test_database();
        let admin_token = superadmin_token(&database);
        let pepe_token = session_for(&database, Role::Operador, "pepe");
        let otro_token = session_for(&database, Role::Operador, "laura");

        let make_request = |name: &str| {
            let (request, _, _) = database
                .create_print_request_with_files(
                    &NewPrintRequest {
                        name: name.to_string(),
                        email: "solicitante@fi.uba.ar".to_string(),
                        description: "Pieza".to_string(),
                        parameters: unknown_parameters(),
                    },
                    &[NewPrintFile {
                        file_name: "pieza.stl".to_string(),
                        bytes: b"solid a".to_vec(),
                        copies: 1,
                    }],
                )
                .unwrap();
            agenda_operations::save_sliced_gcode(
                &database,
                FileKey {
                    print_request_id: request.id,
                    file_number: 1,
                },
                &read_gcode(";TIME:600\nG28\n"),
            )
            .unwrap();
            request.id
        };

        // 1) Modo global: aunque apruebe pepe, todas las notificaciones quedan con sender_email = None.
        let req_global = make_request("Global");
        assert_eq!(
            status(&send(
                &database,
                "POST",
                &format!("/api/v1/print-requests/{}/approve", req_global),
                Some(&pepe_token),
                ""
            )),
            200
        );
        let entry_global = database
            .list_agenda("2000-01-01T00:00", "2100-01-01T00:00")
            .unwrap()
            .into_iter()
            .find(|entry| entry.print_request_id == req_global)
            .unwrap()
            .id;
        agenda_operations::confirm_entry(&database, entry_global).unwrap();
        agenda_operations::start_entry(&database, entry_global, chrono::Utc::now()).unwrap();
        agenda_operations::finish_entry(&database, entry_global, true, None, chrono::Utc::now())
            .unwrap();

        let pending_global: Vec<_> = database
            .pending_notifications()
            .unwrap()
            .into_iter()
            .filter(|item| item.print_request_id == req_global)
            .collect();
        assert_eq!(pending_global.len(), 4);
        assert!(
            pending_global
                .iter()
                .all(|item| item.sender_email.is_none())
        );

        // 2) Modo operador: 'recibida' usa None (global); 'aprobada', 'inicio' y 'listo' usan el email de quien aprobó.
        assert_eq!(
            status(&send(
                &database,
                "PATCH",
                "/api/v1/email-settings",
                Some(&admin_token),
                "sender_mode=operator"
            )),
            200
        );

        let req_pepe = make_request("Pepe");
        let req_laura = make_request("Laura");
        assert_eq!(
            status(&send(
                &database,
                "POST",
                &format!("/api/v1/print-requests/{}/approve", req_pepe),
                Some(&pepe_token),
                ""
            )),
            200
        );
        assert_eq!(
            status(&send(
                &database,
                "POST",
                &format!("/api/v1/print-requests/{}/approve", req_laura),
                Some(&otro_token),
                ""
            )),
            200
        );

        for req_id in [req_pepe, req_laura] {
            let entry_id = database
                .list_agenda("2000-01-01T00:00", "2100-01-01T00:00")
                .unwrap()
                .into_iter()
                .find(|entry| entry.print_request_id == req_id)
                .unwrap()
                .id;
            agenda_operations::confirm_entry(&database, entry_id).unwrap();
            agenda_operations::start_entry(&database, entry_id, chrono::Utc::now()).unwrap();
            agenda_operations::finish_entry(&database, entry_id, true, None, chrono::Utc::now())
                .unwrap();
        }

        let senders_for = |req_id: i64| -> Vec<(String, Option<String>)> {
            database
                .pending_notifications()
                .unwrap()
                .into_iter()
                .filter(|item| item.print_request_id == req_id)
                .map(|item| (item.kind, item.sender_email))
                .collect()
        };

        assert_eq!(
            senders_for(req_pepe),
            vec![
                ("recibida".to_string(), None),
                ("aprobada".to_string(), Some("pepe@fi.uba.ar".to_string())),
                ("inicio".to_string(), Some("pepe@fi.uba.ar".to_string())),
                ("listo".to_string(), Some("pepe@fi.uba.ar".to_string())),
            ]
        );
        assert_eq!(
            senders_for(req_laura),
            vec![
                ("recibida".to_string(), None),
                ("aprobada".to_string(), Some("laura@fi.uba.ar".to_string())),
                ("inicio".to_string(), Some("laura@fi.uba.ar".to_string())),
                ("listo".to_string(), Some("laura@fi.uba.ar".to_string())),
            ]
        );
    }

    #[test]
    fn test_user_to_json() {
        let user = User {
            id: 2,
            username: None,
            email: "ana@fi.uba.ar".to_string(),
            first_name: "Ana \"la\"".to_string(),
            last_name: "Gómez".to_string(),
            role: Role::Solicitante,
            active: true,
            created_at: "2026-10-31 12:00:00".to_string(),
        };
        assert_eq!(
            user_to_json(&user),
            "{\"id\":2,\"username\":null,\"email\":\"ana@fi.uba.ar\",\"first_name\":\"Ana \\\"la\\\"\",\"last_name\":\"Gómez\",\"role\":\"solicitante\",\"active\":true,\"created_at\":\"2026-10-31 12:00:00\"}"
        );
    }
}
