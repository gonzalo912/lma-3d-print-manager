use super::Database;
use super::database::begin_write;
use crate::db::types::format_db_timestamp;
use crate::models::user::{NewOperator, OperatorChanges, Role, User};
use crate::utils::error::ApplicationError;
use chrono::{Duration, Utc};

type UserRow = (
    i64,
    Option<String>,
    String,
    String,
    String,
    String,
    bool,
    String,
);
type UserWithHashRow = (
    i64,
    Option<String>,
    String,
    String,
    String,
    String,
    bool,
    String,
    String,
);

fn row_to_user(
    (id, username, email, first_name, last_name, role, active, created_at): UserRow,
) -> Result<User, ApplicationError> {
    let role = Role::parse(&role).ok_or_else(|| {
        ApplicationError::InternalServerError(format!("rol desconocido en la base: {}", role))
    })?;
    Ok(User {
        id,
        username,
        email,
        first_name,
        last_name,
        role,
        active,
        created_at,
    })
}

fn rows_to_users(rows: Vec<UserRow>) -> Result<Vec<User>, ApplicationError> {
    rows.into_iter().map(row_to_user).collect()
}

fn unique_violation_to_conflict(error: sqlx::Error) -> ApplicationError {
    if let sqlx::Error::Database(database_error) = &error
        && database_error.is_unique_violation()
    {
        // PostgreSQL informa el nombre de la restricción violada; no se debe
        // depender del texto localizado/detallado del mensaje del motor.
        let reason = match database_error.constraint() {
            Some("users_email_key") => "ya existe un usuario con ese email",
            Some("users_username_key") => "ya existe un usuario con ese nombre de usuario",
            Some("one_superadmin") => "ya existe un superadmin",
            _ => "el usuario ya existe",
        };
        return ApplicationError::Conflict(reason.to_string());
    }
    ApplicationError::from(error)
}

impl Database {
    pub(crate) fn create_user(
        &self,
        user: &NewOperator,
        role: Role,
        password_hash: &str,
    ) -> Result<User, ApplicationError> {
        let row: UserRow = self
            .runtime
            .block_on(
                sqlx::query_as(
                    "INSERT INTO users (username, email, first_name, last_name, password_hash, role) \
                     VALUES ($1, $2, $3, $4, $5, $6) \
                     RETURNING id, username, email, first_name, last_name, role, active, created_at",
                )
                .bind(&user.username)
                .bind(&user.email)
                .bind(&user.first_name)
                .bind(&user.last_name)
                .bind(password_hash)
                .bind(role.as_str())
                .fetch_one(&self.pool),
            )
            .map_err(unique_violation_to_conflict)?;
        row_to_user(row)
    }

    pub(crate) fn find_user_for_login(
        &self,
        login: &str,
    ) -> Result<Option<(User, String)>, ApplicationError> {
        let row: Option<UserWithHashRow> = self.runtime.block_on(
            sqlx::query_as(
                "SELECT id, username, email, first_name, last_name, role, active, created_at, \
                     password_hash FROM users WHERE (username = $1 OR email = $2) AND active",
            )
            .bind(login)
            .bind(login)
            .fetch_optional(&self.pool),
        )?;

        match row {
            Some((id, username, email, first_name, last_name, role, active, created_at, hash)) => {
                let user = row_to_user((
                    id, username, email, first_name, last_name, role, active, created_at,
                ))?;
                Ok(Some((user, hash)))
            }
            None => Ok(None),
        }
    }

    pub(crate) fn superadmin_exists(&self) -> Result<bool, ApplicationError> {
        let (count,): (i64,) = self.runtime.block_on(
            sqlx::query_as("SELECT COUNT(*) FROM users WHERE role = 'superadmin'")
                .fetch_one(&self.pool),
        )?;
        Ok(count > 0)
    }

    pub(crate) fn list_operators(&self) -> Result<Vec<User>, ApplicationError> {
        let rows: Vec<UserRow> = self.runtime.block_on(
            sqlx::query_as(
                "SELECT id, username, email, first_name, last_name, role, active, created_at \
                 FROM users WHERE role = 'operador' ORDER BY last_name, first_name",
            )
            .fetch_all(&self.pool),
        )?;
        rows_to_users(rows)
    }

    pub(crate) fn update_operator(
        &self,
        id: i64,
        changes: &OperatorChanges,
        password_hash: Option<&str>,
    ) -> Result<Option<User>, ApplicationError> {
        let row: Option<UserRow> = self
            .runtime
            .block_on(async {
                let mut transaction = begin_write(&self.pool).await?;

                let row: Option<UserRow> = sqlx::query_as(
                    "UPDATE users SET \
                     username = COALESCE($1, username), \
                     email = COALESCE($2, email), \
                     first_name = COALESCE($3, first_name), \
                     last_name = COALESCE($4, last_name), \
                     password_hash = COALESCE($5, password_hash) \
                     WHERE id = $6 AND role = 'operador' \
                     RETURNING id, username, email, first_name, last_name, role, active, created_at",
                )
                .bind(&changes.username)
                .bind(&changes.email)
                .bind(&changes.first_name)
                .bind(&changes.last_name)
                .bind(password_hash)
                .bind(id)
                .fetch_optional(&mut *transaction)
                .await?;

                if row.is_some() && password_hash.is_some() {
                    sqlx::query("DELETE FROM sessions WHERE user_id = $1")
                        .bind(id)
                        .execute(&mut *transaction)
                        .await?;
                }

                transaction.commit().await?;
                Ok::<_, sqlx::Error>(row)
            })
            .map_err(unique_violation_to_conflict)?;
        row.map(row_to_user).transpose()
    }

    pub(crate) fn set_operator_active(
        &self,
        id: i64,
        active: bool,
    ) -> Result<Option<User>, ApplicationError> {
        let row: Option<UserRow> = self.runtime.block_on(async {
            let mut transaction = begin_write(&self.pool).await?;

            let row: Option<UserRow> = sqlx::query_as(
                "UPDATE users SET active = $1 WHERE id = $2 AND role = 'operador' \
                 RETURNING id, username, email, first_name, last_name, role, active, created_at",
            )
            .bind(active)
            .bind(id)
            .fetch_optional(&mut *transaction)
            .await?;

            if row.is_some() && !active {
                sqlx::query("DELETE FROM sessions WHERE user_id = $1")
                    .bind(id)
                    .execute(&mut *transaction)
                    .await?;
            }

            transaction.commit().await?;
            Ok::<_, sqlx::Error>(row)
        })?;
        row.map(row_to_user).transpose()
    }

    pub(crate) fn password_hash_of(
        &self,
        user_id: i64,
    ) -> Result<Option<String>, ApplicationError> {
        let row: Option<(String,)> = self.runtime.block_on(
            sqlx::query_as("SELECT password_hash FROM users WHERE id = $1")
                .bind(user_id)
                .fetch_optional(&self.pool),
        )?;
        Ok(row.map(|(hash,)| hash))
    }

    pub(crate) fn update_own_password(
        &self,
        user_id: i64,
        password_hash: &str,
        keep_token: &str,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(async {
            let mut transaction = begin_write(&self.pool).await?;

            sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
                .bind(password_hash)
                .bind(user_id)
                .execute(&mut *transaction)
                .await?;

            sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND token <> $2")
                .bind(user_id)
                .bind(keep_token)
                .execute(&mut *transaction)
                .await?;

            transaction.commit().await
        })?;
        Ok(())
    }

    /// Solo para los tests: pone un hash de verdad a un usuario creado con uno de mentira.
    #[cfg(test)]
    pub(crate) fn update_password(
        &self,
        user_id: i64,
        password_hash: &str,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
                .bind(password_hash)
                .bind(user_id)
                .execute(&self.pool),
        )?;
        Ok(())
    }

    pub(crate) fn create_session(
        &self,
        token: &str,
        user_id: i64,
        hours: i64,
    ) -> Result<(), ApplicationError> {
        let expires_at = format_db_timestamp(Utc::now() + Duration::hours(hours));
        self.runtime.block_on(
            sqlx::query("INSERT INTO sessions (token, user_id, expires_at) VALUES ($1, $2, $3)")
                .bind(token)
                .bind(user_id)
                .bind(expires_at)
                .execute(&self.pool),
        )?;
        Ok(())
    }

    pub(crate) fn find_session_user(&self, token: &str) -> Result<Option<User>, ApplicationError> {
        let now = format_db_timestamp(Utc::now());
        let row: Option<UserRow> = self.runtime.block_on(
            sqlx::query_as(
                "SELECT id, username, email, first_name, last_name, role, active, created_at \
                 FROM users WHERE active AND id = ( \
                     SELECT user_id FROM sessions WHERE token = $1 AND expires_at > $2)",
            )
            .bind(token)
            .bind(now)
            .fetch_optional(&self.pool),
        )?;
        row.map(row_to_user).transpose()
    }

    pub(crate) fn delete_session(&self, token: &str) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query("DELETE FROM sessions WHERE token = $1")
                .bind(token)
                .execute(&self.pool),
        )?;
        Ok(())
    }

    pub(crate) fn delete_expired_sessions(&self) -> Result<(), ApplicationError> {
        let now = format_db_timestamp(Utc::now());
        self.runtime.block_on(
            sqlx::query("DELETE FROM sessions WHERE expires_at <= $1")
                .bind(now)
                .execute(&self.pool),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::{create_test_user, test_database};
    use chrono::TimeZone;

    fn session_count(database: &Database) -> i64 {
        let (count,): (i64,) = database
            .runtime
            .block_on(sqlx::query_as("SELECT COUNT(*) FROM sessions").fetch_one(&database.pool))
            .unwrap();
        count
    }

    fn changes() -> OperatorChanges {
        OperatorChanges {
            username: None,
            email: None,
            first_name: None,
            last_name: None,
            password: None,
        }
    }

    #[test]
    fn test_create_user_and_find_for_login() {
        let database = test_database();
        let created = create_test_user(&database, Role::Operador, "jperez");
        assert_eq!(created.role, Role::Operador);
        assert!(created.active);

        let (by_username, hash) = database.find_user_for_login("jperez").unwrap().unwrap();
        assert_eq!(by_username, created);
        assert_eq!(hash, "hash");

        let (by_email, _) = database
            .find_user_for_login("jperez@fi.uba.ar")
            .unwrap()
            .unwrap();
        assert_eq!(by_email, created);

        assert!(database.find_user_for_login("nadie").unwrap().is_none());
    }

    #[test]
    fn test_inactive_user_cannot_log_in() {
        let database = test_database();
        let operator = create_test_user(&database, Role::Operador, "jperez");
        database.set_operator_active(operator.id, false).unwrap();
        assert!(database.find_user_for_login("jperez").unwrap().is_none());
    }

    #[test]
    fn test_duplicated_user_is_conflict() {
        let database = test_database();
        create_test_user(&database, Role::Operador, "jperez");

        let same_username = NewOperator {
            username: "jperez".to_string(),
            email: "otro@fi.uba.ar".to_string(),
            first_name: "Otro".to_string(),
            last_name: "Pérez".to_string(),
            password: String::new(),
        };
        match database.create_user(&same_username, Role::Operador, "hash") {
            Err(ApplicationError::Conflict(reason)) => {
                assert!(reason.contains("nombre de usuario"))
            }
            other => panic!("se esperaba Conflict, llegó {:?}", other),
        }

        let same_email = NewOperator {
            username: "otro".to_string(),
            email: "jperez@fi.uba.ar".to_string(),
            ..same_username
        };
        match database.create_user(&same_email, Role::Operador, "hash") {
            Err(ApplicationError::Conflict(reason)) => assert!(reason.contains("email")),
            other => panic!("se esperaba Conflict, llegó {:?}", other),
        }
    }

    #[test]
    fn test_only_one_superadmin() {
        let database = test_database();
        assert!(!database.superadmin_exists().unwrap());
        create_test_user(&database, Role::Superadmin, "lmafiuba");
        assert!(database.superadmin_exists().unwrap());

        let second = NewOperator {
            username: "otro".to_string(),
            email: "otro@fi.uba.ar".to_string(),
            first_name: "Otro".to_string(),
            last_name: "Admin".to_string(),
            password: String::new(),
        };
        assert!(matches!(
            database.create_user(&second, Role::Superadmin, "hash"),
            Err(ApplicationError::Conflict(_))
        ));
    }

    #[test]
    fn test_list_operators_excludes_superadmin() {
        let database = test_database();
        create_test_user(&database, Role::Superadmin, "lmafiuba");
        let operator = create_test_user(&database, Role::Operador, "jperez");
        assert_eq!(database.list_operators().unwrap(), vec![operator]);
    }

    #[test]
    fn test_update_operator_changes_only_given_fields() {
        let database = test_database();
        let operator = create_test_user(&database, Role::Operador, "jperez");

        let updated = database
            .update_operator(
                operator.id,
                &OperatorChanges {
                    first_name: Some("Juana".to_string()),
                    ..changes()
                },
                Some("hash nuevo"),
            )
            .unwrap()
            .unwrap();
        assert_eq!(updated.first_name, "Juana");
        assert_eq!(updated.email, operator.email);
        assert_eq!(
            database.password_hash_of(operator.id).unwrap().unwrap(),
            "hash nuevo"
        );
    }

    #[test]
    fn test_superadmin_cannot_be_edited_or_disabled() {
        let database = test_database();
        let superadmin = create_test_user(&database, Role::Superadmin, "lmafiuba");

        let edit = OperatorChanges {
            first_name: Some("Otro".to_string()),
            ..changes()
        };
        assert!(
            database
                .update_operator(superadmin.id, &edit, None)
                .unwrap()
                .is_none()
        );
        assert!(
            database
                .set_operator_active(superadmin.id, false)
                .unwrap()
                .is_none()
        );
        assert!(database.find_user_for_login("lmafiuba").unwrap().is_some());
    }

    #[test]
    fn test_disabling_operator_deletes_sessions() {
        let database = test_database();
        let operator = create_test_user(&database, Role::Operador, "jperez");
        database.create_session("token-1", operator.id, 8).unwrap();
        database.create_session("token-2", operator.id, 8).unwrap();

        let disabled = database
            .set_operator_active(operator.id, false)
            .unwrap()
            .unwrap();
        assert!(!disabled.active);
        assert_eq!(session_count(&database), 0);

        let enabled = database
            .set_operator_active(operator.id, true)
            .unwrap()
            .unwrap();
        assert!(enabled.active);
    }

    #[test]
    fn test_find_session_user() {
        let database = test_database();
        let operator = create_test_user(&database, Role::Operador, "jperez");
        database.create_session("vigente", operator.id, 8).unwrap();
        database.create_session("vencida", operator.id, -1).unwrap();

        assert_eq!(
            database.find_session_user("vigente").unwrap(),
            Some(operator)
        );
        assert!(database.find_session_user("vencida").unwrap().is_none());
        assert!(database.find_session_user("inventado").unwrap().is_none());

        database.delete_session("vigente").unwrap();
        assert!(database.find_session_user("vigente").unwrap().is_none());
    }

    #[test]
    fn test_update_own_password_closes_other_sessions() {
        let database = test_database();
        let operator = create_test_user(&database, Role::Operador, "jperez");
        let other = create_test_user(&database, Role::Operador, "mgomez");
        database.create_session("actual", operator.id, 8).unwrap();
        database.create_session("celular", operator.id, 8).unwrap();
        database.create_session("de-otro", other.id, 8).unwrap();

        database
            .update_own_password(operator.id, "hash nuevo", "actual")
            .unwrap();
        assert_eq!(
            database.password_hash_of(operator.id).unwrap().unwrap(),
            "hash nuevo"
        );
        assert!(database.find_session_user("actual").unwrap().is_some());
        assert!(database.find_session_user("celular").unwrap().is_none());
        assert!(database.find_session_user("de-otro").unwrap().is_some());
    }

    /// En PostgreSQL un trigger llama a una función, así que primero se crea la función que falla.
    fn make_session_deletes_fail(database: &Database) {
        database
            .runtime
            .block_on(
                sqlx::query(
                    "CREATE FUNCTION fail_for_test() RETURNS trigger LANGUAGE plpgsql \
                     AS $$ BEGIN RAISE EXCEPTION 'falla de prueba'; END $$",
                )
                .execute(&database.pool),
            )
            .unwrap();
        database
            .runtime
            .block_on(
                sqlx::query(
                    "CREATE TRIGGER fail_session_deletes BEFORE DELETE ON sessions FOR EACH ROW \
                     EXECUTE FUNCTION fail_for_test()",
                )
                .execute(&database.pool),
            )
            .unwrap();
    }

    #[test]
    fn test_update_own_password_is_all_or_nothing() {
        let database = test_database();
        let operator = create_test_user(&database, Role::Operador, "jperez");
        database.create_session("actual", operator.id, 8).unwrap();
        database.create_session("celular", operator.id, 8).unwrap();
        make_session_deletes_fail(&database);

        assert!(
            database
                .update_own_password(operator.id, "hash nuevo", "actual")
                .is_err()
        );
        assert_eq!(
            database.password_hash_of(operator.id).unwrap().unwrap(),
            "hash"
        );
        assert!(database.find_session_user("celular").unwrap().is_some());
    }

    #[test]
    fn test_update_operator_password_closes_their_sessions() {
        let database = test_database();
        let operator = create_test_user(&database, Role::Operador, "jperez");
        database.create_session("compu", operator.id, 8).unwrap();
        database.create_session("celular", operator.id, 8).unwrap();

        let rename = OperatorChanges {
            first_name: Some("Juana".to_string()),
            ..changes()
        };
        database
            .update_operator(operator.id, &rename, None)
            .unwrap();
        assert_eq!(session_count(&database), 2);

        let new_password = OperatorChanges {
            password: Some("otra-clave".to_string()),
            ..changes()
        };
        database
            .update_operator(operator.id, &new_password, Some("hash nuevo"))
            .unwrap()
            .unwrap();
        assert_eq!(session_count(&database), 0);
    }

    #[test]
    fn test_update_operator_is_all_or_nothing() {
        let database = test_database();
        let operator = create_test_user(&database, Role::Operador, "jperez");
        database.create_session("compu", operator.id, 8).unwrap();
        make_session_deletes_fail(&database);

        let edit = OperatorChanges {
            first_name: Some("Juana".to_string()),
            password: Some("otra-clave".to_string()),
            ..changes()
        };
        assert!(
            database
                .update_operator(operator.id, &edit, Some("hash nuevo"))
                .is_err()
        );
        let (unchanged, hash) = database.find_user_for_login("jperez").unwrap().unwrap();
        assert_eq!(unchanged.first_name, "Juan");
        assert_eq!(hash, "hash");
        assert_eq!(session_count(&database), 1);
    }

    #[test]
    fn test_delete_expired_sessions() {
        let database = test_database();
        let operator = create_test_user(&database, Role::Operador, "jperez");
        database.create_session("vigente", operator.id, 8).unwrap();
        database.create_session("vencida", operator.id, -1).unwrap();

        database.delete_expired_sessions().unwrap();
        assert_eq!(session_count(&database), 1);
        assert!(database.find_session_user("vigente").unwrap().is_some());
    }

    #[test]
    fn test_format_db_timestamp_uses_sqlite_compatible_format() {
        // El formato debe ser "YYYY-MM-DD HH:MM:SS" (con espacio, sin T ni Z),
        // igual que datetime('now') de SQLite, para que las comparaciones
        // lexicográficas (expires_at <= ?, expires_at > ?) funcionen correctamente.
        let dt = Utc
            .with_ymd_and_hms(2026, 12, 7, 14, 30, 45)
            .single()
            .unwrap();
        let formatted = format_db_timestamp(dt);
        assert_eq!(formatted, "2026-12-07 14:30:45");
        assert!(!formatted.contains('T'));
        assert!(!formatted.contains('Z'));
        assert!(formatted.contains(' '));
    }

    #[test]
    fn test_session_expires_at_is_stored_in_sqlite_compatible_format() {
        let database = test_database();
        let operator = create_test_user(&database, Role::Operador, "jperez");
        database.create_session("token-1", operator.id, 8).unwrap();

        let (expires_at,): (String,) = database
            .runtime
            .block_on(
                sqlx::query_as("SELECT expires_at FROM sessions WHERE token = $1")
                    .bind("token-1")
                    .fetch_one(&database.pool),
            )
            .unwrap();

        // Debe tener el formato con espacio (no T ni Z) para comparar con <= / >
        assert!(expires_at.contains(' '));
        assert!(!expires_at.contains('T'));
        assert!(!expires_at.contains('Z'));
        // Debe ser aproximadamente ahora + 8 horas
        let now = Utc::now();
        let expected_min = now + Duration::hours(7);
        let expected_max = now + Duration::hours(9);
        let parsed = chrono::NaiveDateTime::parse_from_str(&expires_at, "%Y-%m-%d %H:%M:%S")
            .unwrap()
            .and_utc();
        assert!(
            parsed >= expected_min,
            "esperado >= {}, got {}",
            expected_min,
            parsed
        );
        assert!(
            parsed <= expected_max,
            "esperado <= {}, got {}",
            expected_max,
            parsed
        );
    }
}
