use crate::db::Database;

pub(crate) fn database_is_healthy(database: &Database) -> bool {
    database.is_healthy()
}
