//! Alias de tipos de acceso a datos para aislar el motor de base de datos.
//!
//! Centraliza los tipos concretos de PostgreSQL (`sqlx::postgres`) para que el
//! resto de los módulos en `src/db/` no se acoplen directamente al driver.

use chrono::{DateTime, Utc};

pub(crate) type DbPool = sqlx::PgPool;
pub(crate) type DbDriver = sqlx::Postgres;
pub(crate) type DbArguments = sqlx::postgres::PgArguments;
pub(crate) type DbConnection = sqlx::PgConnection;
#[allow(dead_code)]
pub(crate) type DbRow = sqlx::postgres::PgRow;
#[allow(dead_code)]
pub(crate) type DbQueryResult = sqlx::postgres::PgQueryResult;

/// Formatea un timestamp de UTC para guardarlo en la base de datos.
///
/// Usa `"YYYY-MM-DD HH:MM:SS"` (con espacio, sin `T` ni `Z`), consistente con el
/// `DEFAULT (to_char(CURRENT_TIMESTAMP AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS'))`
/// de las migraciones para que las comparaciones lexicográficas (`expires_at <= $1`, etc.)
/// sigan siendo ordenables de manera uniforme.
pub(crate) fn format_db_timestamp(dt: DateTime<Utc>) -> String {
    dt.format("%Y-%m-%d %H:%M:%S").to_string()
}
