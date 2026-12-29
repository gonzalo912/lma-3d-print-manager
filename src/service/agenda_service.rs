//! Reglas de la agenda que combinan varias operaciones. Todo cambio que libera turnos o
//! deja piezas esperando vuelve a calcular las sugerencias.
//!
//! Los cambios a la agenda se hacen de a uno (con `AGENDA_LOCK`): así dos pedidos al
//! mismo tiempo no pueden proponer el mismo horario en la misma impresora.

use std::sync::Mutex;

use chrono::{DateTime, Local, Utc};

use crate::db::Database;
use crate::models::agenda::{AgendaEntry, Notification};
use crate::models::lma::Printer;
use crate::models::print_file::FileKey;
use crate::models::scheduler::LabHours;
use crate::service::agenda_operations;
use crate::service::email_service::EmailNotifier;
use crate::slicer::gcode_info::read_gcode;
use crate::utils::error::ApplicationError;
use crate::utils::logger::log_info;

/// Bloqueo de proceso para la planificación de la agenda.
///
/// Bajo la restricción operativa de despliegue con `replicas: 1` y
/// `update_config.order: stop-first` en Docker Swarm, este `Mutex` de proceso es suficiente
/// para evitar que dos pedidos concurrentes propongan el mismo horario en la misma
/// impresora dentro de una misma réplica.
///
/// Para operaciones que modifican la agenda, el código de acceso a datos (`db::database::begin_write`)
/// además adquiere un bloqueo asesor transaccional de PostgreSQL
/// (`pg_advisory_xact_lock`), que protege entre transacciones y sobreviviría a un futuro
/// escalado a múltiples réplicas si se elimina este `Mutex` de proceso.
static AGENDA_LOCK: Mutex<()> = Mutex::new(());

/// La hora del laboratorio. La agenda guarda horas "de reloj" (sin zona horaria), así
/// que se usa la hora local del servidor (TZ en docker-compose.yml).
pub(crate) fn lab_now() -> DateTime<Utc> {
    Local::now().naive_local().and_utc()
}

fn locked<T>(
    operation: impl FnOnce() -> Result<T, ApplicationError>,
) -> Result<T, ApplicationError> {
    // Si otro hilo entró en pánico con el lock tomado, la base sigue consistente
    // (cada operación es una transacción), así que se puede seguir usando.
    let _guard = AGENDA_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    operation()
}

fn replan(database: &Database) -> Result<(), ApplicationError> {
    let created = agenda_operations::plan_suggestions(database, lab_now(), &LabHours::standard())?;
    if created > 0 {
        log_info(&format!("{} new agenda suggestion(s)", created));
    }
    Ok(())
}

/// Los mails quedan registrados en la tabla `notifications`; acá se avisa en el log
/// y se despierta al worker de envío.
fn notify(notification: Option<Notification>, email_notifier: &EmailNotifier) {
    if let Some(notification) = notification {
        log_info(&format!(
            "Email queued for {}: {}",
            notification.email, notification.subject
        ));
        email_notifier.wake();
    }
}

/// Calcula las sugerencias pendientes (al arrancar el servidor, por ejemplo).
pub(crate) fn refresh_suggestions(database: &Database) -> Result<(), ApplicationError> {
    locked(|| replan(database))
}

/// Los turnos del período, con las sugerencias al día y los que ya tenían que empezar
/// arrancados.
pub(crate) fn agenda(
    database: &Database,
    from: &str,
    to: &str,
    email_notifier: &EmailNotifier,
) -> Result<Vec<AgendaEntry>, ApplicationError> {
    let (notifications, entries) = locked(|| {
        let notifications = start_due_entries(database)?;
        replan(database)?;
        let entries = database.list_agenda(from, to)?;
        Ok((notifications, entries))
    })?;
    for notification in notifications {
        notify(Some(notification), email_notifier);
    }
    Ok(entries)
}

/// Arranca los turnos confirmados cuya hora llegó. El servidor lo llama cada tanto
/// (ver main.rs) para que la pieza pase a imprimiéndose aunque nadie mire la agenda.
pub(crate) fn start_due(
    database: &Database,
    email_notifier: &EmailNotifier,
) -> Result<(), ApplicationError> {
    let notifications = locked(|| start_due_entries(database))?;
    for notification in notifications {
        notify(Some(notification), email_notifier);
    }
    Ok(())
}

fn start_due_entries(database: &Database) -> Result<Vec<Notification>, ApplicationError> {
    agenda_operations::start_due_entries(database, lab_now())
}

pub(crate) fn approve_request(
    database: &Database,
    print_request_id: i64,
    approved_by_user_id: Option<i64>,
    email_notifier: &EmailNotifier,
) -> Result<(), ApplicationError> {
    let notification = locked(|| {
        let notification =
            agenda_operations::approve(database, print_request_id, approved_by_user_id)?;
        replan(database)?;
        Ok(notification)
    })?;
    notify(Some(notification), email_notifier);
    Ok(())
}

pub(crate) fn reject_request(
    database: &Database,
    print_request_id: i64,
    reason: &str,
    rejected_by_user_id: Option<i64>,
    email_notifier: &EmailNotifier,
) -> Result<(), ApplicationError> {
    let notification = locked(|| {
        agenda_operations::reject(database, print_request_id, reason, rejected_by_user_id)
    })?;
    notify(Some(notification), email_notifier);
    Ok(())
}

pub(crate) fn cancel_request(
    database: &Database,
    print_request_id: i64,
    reason: &str,
    email_notifier: &EmailNotifier,
) -> Result<(), ApplicationError> {
    let notification = locked(|| {
        agenda_operations::cancel_request(database, print_request_id, reason, lab_now())
    })?;
    notify(notification, email_notifier);
    Ok(())
}

pub(crate) fn upload_gcode(
    database: &Database,
    key: FileKey,
    gcode: &str,
) -> Result<(), ApplicationError> {
    locked(|| {
        agenda_operations::replace_gcode(database, key, &read_gcode(gcode))?;
        replan(database)
    })
}

pub(crate) fn confirm(database: &Database, id: i64) -> Result<(), ApplicationError> {
    locked(|| agenda_operations::confirm_entry(database, id))
}

pub(crate) fn start(
    database: &Database,
    id: i64,
    email_notifier: &EmailNotifier,
) -> Result<(), ApplicationError> {
    let notification = locked(|| agenda_operations::start_entry(database, id, lab_now()))?;
    notify(notification, email_notifier);
    Ok(())
}

/// Si la impresión falló, la pieza vuelve a la agenda con una sugerencia nueva.
pub(crate) fn finish(
    database: &Database,
    id: i64,
    succeeded: bool,
    notes: Option<&str>,
    email_notifier: &EmailNotifier,
) -> Result<(), ApplicationError> {
    let notification = locked(|| {
        let notification =
            agenda_operations::finish_entry(database, id, succeeded, notes, lab_now())?;
        if !succeeded {
            replan(database)?;
        }
        Ok(notification)
    })?;
    notify(notification, email_notifier);
    Ok(())
}

pub(crate) fn cancel(
    database: &Database,
    id: i64,
    reason: &str,
    email_notifier: &EmailNotifier,
) -> Result<(), ApplicationError> {
    let notification = locked(|| agenda_operations::cancel_entry(database, id, reason, lab_now()))?;
    notify(notification, email_notifier);
    Ok(())
}

/// El mensaje con el que se rechaza mover un turno fuera del horario. El frontend lo
/// reconoce para preguntarle al operador si igual quiere hacerlo.
pub(crate) const OUTSIDE_LAB_HOURS: &str = "comienzo de impresión fuera de horario laboral";

/// Mueve un turno a un horario que todavía no pasó. Si arranca fuera del horario del
/// laboratorio solo se acepta cuando el operador lo pidió explícitamente
/// (`allow_outside_hours`).
pub(crate) fn move_entry(
    database: &Database,
    id: i64,
    printer_id: i64,
    start: DateTime<Utc>,
    allow_outside_hours: bool,
) -> Result<(), ApplicationError> {
    if start < lab_now() {
        return Err(ApplicationError::Conflict(
            "no se puede mover un turno a un horario que ya pasó".to_string(),
        ));
    }
    if !allow_outside_hours && !LabHours::standard().allows_start(start) {
        return Err(ApplicationError::Conflict(OUTSIDE_LAB_HOURS.to_string()));
    }
    locked(|| agenda_operations::relocate_entry(database, id, printer_id, start))
}

pub(crate) fn printers(database: &Database) -> Result<Vec<Printer>, ApplicationError> {
    database.list_printers()
}

pub(crate) fn entry(database: &Database, id: i64) -> Result<AgendaEntry, ApplicationError> {
    database.get_agenda_entry(id)
}

pub(crate) fn create_printer(
    database: &Database,
    name: &str,
    max_capacity_mm3: Option<i64>,
) -> Result<i64, ApplicationError> {
    locked(|| {
        let id = database.create_printer(name, max_capacity_mm3)?;
        replan(database)?;
        Ok(id)
    })
}

pub(crate) fn set_printer_status(
    database: &Database,
    printer_id: i64,
    status: &str,
) -> Result<(), ApplicationError> {
    locked(|| {
        agenda_operations::change_printer_status(database, printer_id, status)?;
        replan(database)
    })
}

pub(crate) fn deactivate_printer(
    database: &Database,
    printer_id: i64,
) -> Result<(), ApplicationError> {
    locked(|| {
        agenda_operations::retire_printer(database, printer_id)?;
        replan(database)
    })
}
