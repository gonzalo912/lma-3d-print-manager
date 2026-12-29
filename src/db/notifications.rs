//! Registro y lectura de correos pendientes en la tabla `notifications`,
//! junto con la configuración del modo de remitente.

use crate::db::types::{DbConnection, format_db_timestamp};
use chrono::Utc;

use super::Database;
use super::database::Transaction;
use crate::models::agenda::{
    EmailSenderMode, NewNotification, NotificationRecord, PendingNotification,
};
use crate::models::print_request::ticket_code;
use crate::utils::error::ApplicationError;

type PendingRow = (i64, i64, String, Option<String>, String, String, String);
type NotificationListRow = (
    i64,
    i64,
    String,
    String,
    String,
    Option<String>,
    String,
    String,
    String,
    String,
    Option<String>,
);

/// Guarda una notificación si todavía no existía una del mismo tipo para esa solicitud.
pub(super) async fn insert_notification(
    connection: &mut DbConnection,
    print_request_id: i64,
    kind: &str,
    sender_email: Option<&str>,
    email: &str,
    subject: &str,
    body: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO notifications (print_request_id, kind, sender_email, email, subject, body) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (print_request_id, kind) DO NOTHING",
    )
    .bind(print_request_id)
    .bind(kind)
    .bind(sender_email)
    .bind(email)
    .bind(subject)
    .bind(body)
    .execute(&mut *connection)
    .await?;
    Ok(())
}

impl Transaction<'_> {
    pub(crate) fn email_sender_mode(&mut self) -> Result<EmailSenderMode, ApplicationError> {
        let (mode,): (String,) = self.runtime.block_on(
            sqlx::query_as("SELECT sender_mode FROM email_settings WHERE id = 1")
                .fetch_one(&mut *self.connection),
        )?;
        parse_sender_mode(&mode)
    }

    pub(crate) fn user_email(&mut self, user_id: i64) -> Result<Option<String>, ApplicationError> {
        let row: Option<(String,)> = self.runtime.block_on(
            sqlx::query_as("SELECT email FROM users WHERE id = $1")
                .bind(user_id)
                .fetch_optional(&mut *self.connection),
        )?;
        Ok(row.map(|(email,)| email))
    }

    /// Guarda el mail si todavía no había uno del mismo tipo para esa solicitud.
    pub(crate) fn insert_notification(
        &mut self,
        notification: &NewNotification,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(insert_notification(
            &mut self.connection,
            notification.print_request_id,
            notification.kind,
            notification.sender_email.as_deref(),
            &notification.email,
            &notification.subject,
            &notification.body,
        ))?;
        Ok(())
    }
}

fn parse_sender_mode(mode: &str) -> Result<EmailSenderMode, ApplicationError> {
    EmailSenderMode::parse(mode).ok_or_else(|| {
        ApplicationError::InternalServerError(format!(
            "invalid email_settings.sender_mode: {}",
            mode
        ))
    })
}

impl Database {
    pub(crate) fn email_sender_mode(&self) -> Result<EmailSenderMode, ApplicationError> {
        let (mode,): (String,) = self.runtime.block_on(
            sqlx::query_as("SELECT sender_mode FROM email_settings WHERE id = 1")
                .fetch_one(&self.pool),
        )?;
        parse_sender_mode(&mode)
    }

    pub(crate) fn set_email_sender_mode(
        &self,
        mode: EmailSenderMode,
    ) -> Result<(), ApplicationError> {
        self.runtime.block_on(
            sqlx::query("UPDATE email_settings SET sender_mode = $1 WHERE id = 1")
                .bind(mode.as_str())
                .execute(&self.pool),
        )?;
        Ok(())
    }

    /// Notificaciones pendientes de envío, en el orden en que se crearon.
    pub(crate) fn pending_notifications(
        &self,
    ) -> Result<Vec<PendingNotification>, ApplicationError> {
        let rows: Vec<PendingRow> = self.runtime.block_on(
            sqlx::query_as(
                "SELECT id, print_request_id, kind, sender_email, email, subject, body \
                 FROM notifications WHERE sent_at IS NULL ORDER BY id",
            )
            .fetch_all(&self.pool),
        )?;
        Ok(rows
            .into_iter()
            .map(
                |(id, print_request_id, kind, sender_email, email, subject, body)| {
                    PendingNotification {
                        id,
                        print_request_id,
                        kind,
                        sender_email,
                        email,
                        subject,
                        body,
                    }
                },
            )
            .collect())
    }

    pub(crate) fn mark_notification_sent(&self, id: i64) -> Result<(), ApplicationError> {
        let now = format_db_timestamp(Utc::now());
        self.runtime.block_on(
            sqlx::query("UPDATE notifications SET sent_at = $1 WHERE id = $2")
                .bind(now)
                .bind(id)
                .execute(&self.pool),
        )?;
        Ok(())
    }

    /// Historial de correos generados (del más nuevo al más viejo).
    pub(crate) fn list_notifications(&self) -> Result<Vec<NotificationRecord>, ApplicationError> {
        let rows: Vec<NotificationListRow> = self.runtime.block_on(
            sqlx::query_as(
                "SELECT n.id, n.print_request_id, r.created_at, r.name, n.kind, \
                 n.sender_email, n.email, n.subject, n.body, n.created_at, n.sent_at \
                 FROM notifications n \
                 JOIN print_requests r ON r.id = n.print_request_id \
                 ORDER BY n.id DESC",
            )
            .fetch_all(&self.pool),
        )?;
        Ok(rows
            .into_iter()
            .map(
                |(
                    id,
                    print_request_id,
                    request_created_at,
                    requester,
                    kind,
                    sender_email,
                    email,
                    subject,
                    body,
                    created_at,
                    sent_at,
                )| NotificationRecord {
                    id,
                    print_request_id,
                    ticket: ticket_code(print_request_id, &request_created_at),
                    requester,
                    kind,
                    sender_email,
                    email,
                    subject,
                    body,
                    created_at,
                    sent_at,
                },
            )
            .collect())
    }

    #[cfg(test)]
    pub(crate) fn notification_kinds(
        &self,
        print_request_id: i64,
    ) -> Result<Vec<String>, ApplicationError> {
        let rows: Vec<(String,)> = self.runtime.block_on(
            sqlx::query_as(
                "SELECT kind FROM notifications WHERE print_request_id = $1 ORDER BY id",
            )
            .bind(print_request_id)
            .fetch_all(&self.pool),
        )?;
        Ok(rows.into_iter().map(|(kind,)| kind).collect())
    }
}
