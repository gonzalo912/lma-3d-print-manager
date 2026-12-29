use std::path::Path;
use std::str::FromStr;
use std::sync::Mutex;
use std::time::Duration;

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::runtime::{EnterGuard, Runtime};

use super::file_store::FileStore;
use crate::db::types::{DbDriver, DbPool};
use crate::utils::error::ApplicationError;
use crate::utils::rate_limit::AttemptLimiter;

const MAX_CONNECTIONS: u32 = 5;
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(3);
const LOGIN_MAX_FAILURES: u32 = 5;
const LOGIN_FAILURE_WINDOW: Duration = Duration::from_secs(15 * 60);
const LOGIN_LOCKOUT: Duration = Duration::from_secs(15 * 60);

pub(crate) struct Database {
    pub(super) runtime: Runtime,
    pub(super) pool: DbPool,
    pub(super) files: FileStore,
    /// Intentos de inicio de sesión fallidos por usuario. Vive con la base porque es el estado
    /// compartido del proceso, y así cada base de prueba arranca con su propio historial.
    pub(crate) login_limiter: Mutex<AttemptLimiter>,
}

impl Database {
    pub(crate) fn connect(database_url: &str, files_dir: &Path) -> Result<Self, ApplicationError> {
        Self::connect_with_schema(database_url, files_dir, None)
    }

    #[cfg(test)]
    fn connect_in_test_schema(
        database_url: &str,
        files_dir: &Path,
        schema: &str,
    ) -> Result<Self, ApplicationError> {
        Self::connect_with_schema(database_url, files_dir, Some(schema))
    }

    fn connect_with_schema(
        database_url: &str,
        files_dir: &Path,
        schema: Option<&str>,
    ) -> Result<Self, ApplicationError> {
        if database_url.trim().is_empty() {
            return Err(ApplicationError::InternalServerError(
                "DATABASE_URL no está configurada".to_string(),
            ));
        }
        let files = FileStore::new(files_dir)?;
        let runtime = Runtime::new()?;
        let mut options = PgConnectOptions::from_str(database_url)?;
        if let Some(schema) = schema {
            options = options.options([("search_path", schema)]);
        }

        let pool = runtime.block_on(
            PgPoolOptions::new()
                .max_connections(if schema.is_some() { 2 } else { MAX_CONNECTIONS })
                .min_connections(0)
                .acquire_timeout(ACQUIRE_TIMEOUT)
                .connect_with(options),
        )?;

        runtime.block_on(sqlx::migrate!("./migrations").run(&pool))?;

        Ok(Self {
            runtime,
            pool,
            files,
            login_limiter: Mutex::new(AttemptLimiter::new(
                LOGIN_MAX_FAILURES,
                LOGIN_FAILURE_WINDOW,
                LOGIN_LOCKOUT,
            )),
        })
    }

    /// Abre una transacción: lo que se haga con ella queda todo junto al llamar a
    /// `commit`, o no queda nada si se descarta.
    /// Conserva la serialización de las operaciones de escritura multi-paso.
    /// El bloqueo asesor es transaccional y se libera al confirmar o revertir.
    /// En una optimización futura puede reemplazarse por bloqueos de filas más específicos.
    pub(crate) fn begin(&self) -> Result<Transaction<'_>, ApplicationError> {
        let connection = self.runtime.block_on(begin_write(&self.pool))?;
        Ok(Transaction {
            connection,
            runtime: &self.runtime,
            files: &self.files,
            _context: self.runtime.enter(),
        })
    }

    pub(crate) fn is_healthy(&self) -> bool {
        self.runtime
            .block_on(sqlx::query("SELECT 1").execute(&self.pool))
            .is_ok()
    }
}

/// Inicia una transacción de escritura y obtiene un bloqueo asesor compartido por
/// todas las operaciones multi-paso. Evita carreras en secuencias que antes quedaban
/// protegidas por el bloqueo de escritura exclusivo del motor anterior.
pub(super) async fn begin_write(
    pool: &DbPool,
) -> Result<sqlx::Transaction<'static, DbDriver>, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(1263359557, 1)")
        .execute(&mut *transaction)
        .await?;
    Ok(transaction)
}

/// Los campos se liberan en el orden en que están declarados: la conexión se descarta
/// (y se deshace lo que no se confirmó) mientras el contexto del runtime sigue activo,
/// que es lo que sqlx necesita para devolverla al pool.
pub(crate) struct Transaction<'a> {
    pub(super) connection: sqlx::Transaction<'static, DbDriver>,
    pub(super) runtime: &'a Runtime,
    pub(super) files: &'a FileStore,
    _context: EnterGuard<'a>,
}

impl Transaction<'_> {
    pub(crate) fn commit(self) -> Result<(), ApplicationError> {
        let Transaction {
            connection,
            runtime,
            _context,
            ..
        } = self;
        runtime.block_on(connection.commit())?;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::Database;
    use crate::models::print_request::{NewPrintRequest, PrintParameters, PrintRequest};
    use crate::models::user::{NewOperator, Role, User};
    use sqlx::postgres::PgPoolOptions;
    use tokio::runtime::Runtime;

    /// Parámetros vacíos marcados como desconocidos, para las solicitudes de prueba.
    pub(crate) fn unknown_parameters() -> PrintParameters {
        PrintParameters {
            material: None,
            layer_height: None,
            infill_percent: None,
            infill_pattern: None,
            supports: None,
            orientation: None,
            quality: None,
            params_unknown: true,
        }
    }

    pub(crate) fn test_database() -> Database {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let number = COUNTER.fetch_add(1, Ordering::SeqCst);
        let database_url = std::env::var("TEST_DATABASE_URL")
            .expect("TEST_DATABASE_URL debe apuntar a una base PostgreSQL exclusiva para tests");
        let schema = format!("lma_test_{}_{}", std::process::id(), number);
        let setup_runtime = Runtime::new().unwrap();
        let admin_pool = setup_runtime
            .block_on(
                PgPoolOptions::new()
                    .max_connections(1)
                    .connect(&database_url),
            )
            .unwrap();
        setup_runtime
            .block_on(
                sqlx::query(sqlx::AssertSqlSafe(format!("CREATE SCHEMA {schema}")))
                    .execute(&admin_pool),
            )
            .unwrap();
        setup_runtime.block_on(admin_pool.close());

        let files_dir =
            std::env::temp_dir().join(format!("lma-test-{}-{}-files", std::process::id(), number));
        let _ = std::fs::remove_dir_all(&files_dir);
        Database::connect_in_test_schema(&database_url, &files_dir, &schema).unwrap()
    }

    pub(crate) fn create_test_request(database: &Database) -> PrintRequest {
        database
            .create_print_request(&NewPrintRequest {
                name: "Ana".to_string(),
                email: "ana@fi.uba.ar".to_string(),
                description: "Engranaje".to_string(),
                parameters: unknown_parameters(),
            })
            .unwrap()
    }

    pub(crate) fn create_test_user(database: &Database, role: Role, username: &str) -> User {
        database
            .create_user(
                &NewOperator {
                    username: username.to_string(),
                    email: format!("{}@fi.uba.ar", username),
                    first_name: "Juan".to_string(),
                    last_name: "Pérez".to_string(),
                    password: String::new(),
                },
                role,
                "hash",
            )
            .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{create_test_request, test_database};

    #[test]
    fn test_connect_applies_all_migrations_and_creates_tables() {
        let database = test_database();
        assert!(database.is_healthy());

        let migrations_applied: i64 = database
            .runtime
            .block_on(
                sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations WHERE success")
                    .fetch_one(&database.pool),
            )
            .unwrap();
        assert_eq!(migrations_applied, 16);

        let table_exists: bool = database
            .runtime
            .block_on(
                sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM information_schema.tables \
                     WHERE table_schema = current_schema() AND table_name = 'print_requests')",
                )
                .fetch_one(&database.pool),
            )
            .unwrap();
        assert!(table_exists);
    }

    #[test]
    fn test_cancel_requests_migration_preserves_existing_rows() {
        use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
        use std::str::FromStr;
        use tokio::runtime::Runtime;

        let database_url = std::env::var("TEST_DATABASE_URL")
            .expect("TEST_DATABASE_URL debe apuntar a una base PostgreSQL exclusiva para tests");
        let schema = format!("lma_migration_test_{}_{}", std::process::id(), 1);
        let runtime = Runtime::new().unwrap();
        let admin_pool = runtime
            .block_on(
                PgPoolOptions::new()
                    .max_connections(1)
                    .connect(&database_url),
            )
            .unwrap();
        runtime
            .block_on(
                sqlx::query(sqlx::AssertSqlSafe(format!("CREATE SCHEMA {schema}")))
                    .execute(&admin_pool),
            )
            .unwrap();
        runtime.block_on(admin_pool.close());

        let options = PgConnectOptions::from_str(&database_url)
            .unwrap()
            .options([("search_path", schema.as_str())]);
        let pool = runtime
            .block_on(
                PgPoolOptions::new()
                    .max_connections(1)
                    .connect_with(options),
            )
            .unwrap();
        let migrator = sqlx::migrate!("./migrations");

        runtime.block_on(async {
            migrator.run_to(15, &pool).await.unwrap();
            sqlx::query(
                "INSERT INTO print_requests (id, name, email, description, status, rejection_reason) \
                 VALUES (1, 'Ana', 'ana@fi.uba.ar', 'Pieza', 'en_ejecucion', NULL), \
                        (2, 'Beto', 'beto@fi.uba.ar', 'Pieza', 'rechazada', 'No entra')",
            )
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO print_files (print_request_id, file_number, file_name, model_path, size_bytes) \
                 VALUES (1, 1, 'ala.stl', '1/1.stl', 100)",
            )
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO pieces (print_request_id, piece_number, file_number, status) \
                 VALUES (1, 1, 1, 'cancelada'), (1, 2, 1, 'programada')",
            )
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO notifications \
                 (id, print_request_id, kind, email, subject, body, sent_at, sender_email) \
                 VALUES (7, 1, 'inicio', 'ana@fi.uba.ar', 'Asunto', 'Texto', \
                         '2026-11-20 10:00:00', 'lab.ma@fi.uba.ar')",
            )
            .execute(&pool)
            .await
            .unwrap();

            migrator.run(&pool).await.unwrap();

            let requests: Vec<(i64, String, Option<String>)> = sqlx::query_as(
                "SELECT id, status, rejection_reason FROM print_requests ORDER BY id",
            )
            .fetch_all(&pool)
            .await
            .unwrap();
            assert_eq!(
                requests,
                vec![
                    (1, "en_ejecucion".to_string(), None),
                    (2, "rechazada".to_string(), Some("No entra".to_string())),
                ]
            );

            let pieces: Vec<(String, Option<String>)> = sqlx::query_as(
                "SELECT status, cancellation_reason FROM pieces ORDER BY piece_number",
            )
            .fetch_all(&pool)
            .await
            .unwrap();
            assert_eq!(
                pieces,
                vec![
                    ("cancelada".to_string(), None),
                    ("programada".to_string(), None),
                ]
            );

            let notification: (i64, String, String, String, String) = sqlx::query_as(
                "SELECT id, kind, body, sent_at, sender_email FROM notifications",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(
                notification,
                (
                    7,
                    "inicio".to_string(),
                    "Texto".to_string(),
                    "2026-11-20 10:00:00".to_string(),
                    "lab.ma@fi.uba.ar".to_string(),
                )
            );
        });
        runtime.block_on(pool.close());
    }

    #[test]
    fn test_concurrent_writes_wait_for_their_turn() {
        const CLIENTS: i64 = 8;
        const FILES_PER_CLIENT: i64 = 10;
        let database = test_database();
        let requests: Vec<i64> = (0..CLIENTS)
            .map(|_| create_test_request(&database).id)
            .collect();

        std::thread::scope(|scope| {
            for request in &requests {
                let database = &database;
                scope.spawn(move || {
                    for _ in 0..FILES_PER_CLIENT {
                        database
                            .create_empty_stl_file(*request, "pieza.stl", 10, 1)
                            .unwrap();
                        let mut transaction = database.begin().unwrap();
                        transaction.request_summary(*request).unwrap();
                        transaction
                            .set_request_status(*request, "aprobada")
                            .unwrap();
                        transaction.commit().unwrap();
                    }
                });
            }
        });

        for request in requests {
            assert_eq!(database.count_files(request).unwrap(), FILES_PER_CLIENT);
        }
    }
}
