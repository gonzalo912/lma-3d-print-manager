pub mod api;
mod icons;
pub mod job_card;
pub mod modals;
pub mod toasts;
pub mod types;
pub mod week_view;

use leptos::prelude::*;
use leptos::task::spawn_local;

use self::api::{
    MoveError, fetch_agenda, fetch_backend_printers, send_create_printer, send_delete_printer,
    send_entry_action, send_move_entry, send_printer_status,
};
use self::icons::{
    ChevronLeftIcon, ChevronRightIcon, GearIcon, PlusIcon, PrintIcon, RotateIcon,
};
use self::job_card::EntryCard;
use self::modals::{EntryDetailModal, NewPrinterModal, OutsideHoursModal, PrinterStatusModal};
use self::toasts::ToastContainer;
pub use self::types::{AgendaEntry, EntryState, Printer, ToastKind, ToastNotification, ViewMode};
use self::week_view::WeekView;
use crate::calendar::{CalendarDate, format_date_time, js_sys, now_minutes};

// Horas visibles en la vista diaria. El horario del laboratorio cambia según el día
// (LAB_HOURS en model_constants.rs del backend) y una impresión larga puede seguir
// después del cierre.
const FIRST_HOUR: u32 = 12;
const LAST_HOUR: u32 = 22;
const START_HOUR: f64 = FIRST_HOUR as f64;
const END_HOUR: f64 = LAST_HOUR as f64;
const SLOT_HEIGHT: f64 = 80.0; // px por hora
/// Cada cuánto se recarga la agenda sola (el servidor arranca los turnos cada 30 s).
const AUTO_REFRESH: std::time::Duration = std::time::Duration::from_secs(30);

/// El mensaje que se muestra cuando una acción sobre un turno sale bien.
fn action_message(action: &str) -> &'static str {
    match action {
        "confirm" => "Turno confirmado",
        "start" => "Impresión iniciada",
        "finish" => "Pieza impresa",
        "fail" => "Falla registrada: la pieza vuelve a la agenda",
        "cancel" => "Pieza cancelada",
        _ => "Turno actualizado",
    }
}

#[component]
pub fn PrinterAgenda() -> impl IntoView {
    let current_date = RwSignal::new(CalendarDate::today());
    let view_mode = RwSignal::new(ViewMode::Day);

    let printers = RwSignal::new(Vec::<Printer>::new());
    let entries = RwSignal::new(Vec::<AgendaEntry>::new());

    let selected_entry = RwSignal::new(Option::<AgendaEntry>::None);
    let selected_printer_for_status = RwSignal::new(Option::<Printer>::None);
    let show_new_printer_modal = RwSignal::new(false);
    // Un movimiento que el servidor rechazó por arrancar fuera de horario, esperando que el
    // operador lo acepte o lo rechace: (turno, impresora, inicio).
    let outside_hours_move = RwSignal::new(Option::<(i64, i64, String)>::None);

    let is_refreshing = RwSignal::new(false);
    let toasts = RwSignal::new(Vec::<ToastNotification>::new());

    let dragged_job_id = RwSignal::new(Option::<i64>::None);
    let drag_over_slot = RwSignal::new(Option::<(i64, f64)>::None);

    let show_toast = move |message: &str, kind: ToastKind| {
        let toast_id = js_sys::Math::random() as u64;
        toasts.update(|list| {
            list.push(ToastNotification {
                id: toast_id,
                message: message.to_string(),
                kind,
            });
        });

        set_timeout(
            move || {
                toasts.update(|list| list.retain(|t| t.id != toast_id));
            },
            std::time::Duration::from_secs(3),
        );
    };

    // Trae del servidor las impresoras y los turnos del día (o de la semana) que se muestra.
    let sync_api_data = move || {
        is_refreshing.set(true);
        let date = current_date.get_untracked();
        let (from, to) = match view_mode.get_untracked() {
            ViewMode::Day => (date, date),
            ViewMode::Week => (date.monday_of_week(), date.monday_of_week().add_days(4)),
        };
        spawn_local(async move {
            match fetch_backend_printers().await {
                Ok(data) => printers.set(data),
                Err(err) => {
                    show_toast(
                        &format!("No se pudieron cargar las impresoras: {err}"),
                        ToastKind::Error,
                    );
                }
            }
            match fetch_agenda(from, to).await {
                Ok(data) => entries.set(data),
                Err(err) => {
                    show_toast(
                        &format!("No se pudo cargar la agenda: {err}"),
                        ToastKind::Error,
                    );
                }
            }
            is_refreshing.set(false);
        });
    };

    // Se vuelve a pedir la agenda cada vez que cambia el día o la vista.
    Effect::new(move |_| {
        current_date.track();
        view_mode.track();
        sync_api_data();
    });

    // Y cada tanto, para ver las piezas que arrancaron solas al llegar su hora.
    if let Ok(handle) = set_interval_with_handle(sync_api_data, AUTO_REFRESH) {
        on_cleanup(move || handle.clear());
    }

    // Las acciones sobre un turno se guardan en el servidor y después se recarga la
    // agenda, porque una acción puede cambiar otros turnos (por ejemplo, una falla crea
    // una sugerencia nueva).
    let run_action = move |entry_id: i64, action: &'static str, notes: String| {
        spawn_local(async move {
            match send_entry_action(entry_id, action, &notes).await {
                Ok(()) => {
                    selected_entry.set(None);
                    show_toast(action_message(action), ToastKind::Success);
                    sync_api_data();
                }
                Err(err) => show_toast(&err, ToastKind::Error),
            }
        });
    };
    let send_move = move |entry_id: i64, printer_id: i64, start: String, outside_hours: bool| {
        spawn_local(async move {
            match send_move_entry(entry_id, printer_id, &start, outside_hours).await {
                Ok(()) => {
                    selected_entry.set(None);
                    show_toast("Turno movido", ToastKind::Success);
                }
                // Se pregunta al operador si igual quiere arrancarla a esa hora.
                Err(MoveError::OutsideHours) => {
                    outside_hours_move.set(Some((entry_id, printer_id, start)))
                }
                Err(MoveError::Other(err)) => show_toast(&err, ToastKind::Error),
            }
            sync_api_data();
        });
    };
    let move_entry = move |entry_id: i64, printer_id: i64, start: String| {
        send_move(entry_id, printer_id, start, false)
    };

    let current_time_decimal = move || (now_minutes() as f64) / 60.0;

    let active_printers_count = move || printers.get().iter().filter(|p| p.is_active()).count();

    view! {
        <div class="space-y-4">
            <div class="bg-white rounded-xl p-4 border border-slate-200 shadow-sm flex flex-col md:flex-row md:items-center justify-between gap-4">
                <div class="flex items-center space-x-3 flex-wrap gap-y-2">
                    <div class="inline-flex rounded-lg border border-slate-200 bg-slate-50 p-1">
                        <button
                            on:click=move |_| {
                                current_date.update(|d| *d = d.add_days(-1));
                            }
                            title="Día anterior"
                            class="px-2.5 py-1 text-slate-600 hover:text-fiuba-blue hover:bg-white rounded-md transition text-sm font-medium"
                        >
                            <ChevronLeftIcon />
                        </button>
                        <button
                            on:click=move |_| {
                                current_date.set(CalendarDate::today());
                            }
                            title="Ir a hoy"
                            class="px-3 py-1 text-slate-700 hover:text-fiuba-blue hover:bg-white rounded-md transition text-sm font-semibold"
                        >
                            "Hoy"
                        </button>
                        <button
                            on:click=move |_| {
                                current_date.update(|d| *d = d.add_days(1));
                            }
                            title="Día siguiente"
                            class="px-2.5 py-1 text-slate-600 hover:text-fiuba-blue hover:bg-white rounded-md transition text-sm font-medium"
                        >
                            <ChevronRightIcon />
                        </button>
                    </div>

                    <span class="text-base font-bold text-slate-800 px-1">
                        {move || current_date.get().long_label()}
                    </span>

                    <div class="hidden lg:flex items-center space-x-2 pl-2">
                        <div class="bg-slate-100 border border-slate-200 rounded-full px-3 py-1 flex items-center gap-2 text-xs">
                            <span class="w-2 h-2 rounded-full bg-emerald-500 animate-pulse"></span>
                            <span class="font-semibold text-emerald-700">"Laboratorio operativo"</span>
                        </div>
                        <div class="bg-slate-100 border border-slate-200 rounded-full px-3 py-1 flex items-center gap-1.5 text-xs text-slate-600">
                            <PrintIcon class="text-fiuba-blue" />
                            <span>
                                "Impresoras activas: "
                                <strong class="text-slate-800">
                                    {move || format!("{}/{}", active_printers_count(), printers.get().len())}
                                </strong>
                            </span>
                        </div>
                    </div>
                </div>

                <div class="flex items-center space-x-3 flex-wrap gap-y-2">
                    <div class="bg-slate-100 p-1 rounded-lg flex text-xs font-semibold border border-slate-200">
                        <button
                            on:click=move |_| view_mode.set(ViewMode::Day)
                            class=move || {
                                if view_mode.get() == ViewMode::Day {
                                    "px-3 py-1.5 rounded-md bg-white text-fiuba-blue shadow-sm font-semibold"
                                } else {
                                    "px-3 py-1.5 rounded-md text-slate-600 hover:text-slate-900"
                                }
                            }
                        >
                            "Día"
                        </button>
                        <button
                            on:click=move |_| view_mode.set(ViewMode::Week)
                            class=move || {
                                if view_mode.get() == ViewMode::Week {
                                    "px-3 py-1.5 rounded-md bg-white text-fiuba-blue shadow-sm font-semibold"
                                } else {
                                    "px-3 py-1.5 rounded-md text-slate-600 hover:text-slate-900"
                                }
                            }
                        >
                            "Semana"
                        </button>
                    </div>

                    <button
                        on:click=move |_| sync_api_data()
                        class="px-3 py-1.5 bg-slate-100 hover:bg-slate-200 text-slate-700 rounded-lg text-xs font-semibold border border-slate-200 transition flex items-center gap-1.5"
                        title="Volver a cargar la agenda"
                    >
                        <RotateIcon spinning=is_refreshing />
                        <span>"Actualizar"</span>
                    </button>

                    <button
                        on:click=move |_| show_new_printer_modal.set(true)
                        class="px-3 py-1.5 bg-fiuba-blue hover:bg-fiuba-celeb text-white rounded-lg text-xs font-semibold transition shadow-sm flex items-center gap-1.5"
                    >
                        <PlusIcon />
                        <span>"Nueva Impresora"</span>
                    </button>
                </div>
            </div>

            // REFERENCIAS: las piezas aparecen solas como sugerencia y se agendan al confirmarlas.
            <div class="flex flex-wrap items-center justify-end gap-3 text-xs text-slate-600 bg-white px-4 py-2 rounded-xl border border-slate-200 shadow-sm">
                <span class="font-semibold text-slate-700">"Turnos:"</span>
                <span class="flex items-center gap-1.5"><span class="legend-swatch entry-suggested border-2 border-dashed border-fiuba-blue"></span>"Sugerido (sin confirmar)"</span>
                <span class="flex items-center gap-1.5"><span class="legend-swatch bg-sky-100 border border-sky-400"></span>"Confirmado (arranca solo a su hora)"</span>
                <span class="flex items-center gap-1.5"><span class="legend-swatch bg-fiuba-blue"></span>"Imprimiendo"</span>
                <span class="flex items-center gap-1.5"><span class="legend-swatch bg-emerald-100 border border-emerald-500"></span>"Impreso"</span>
                <span class="flex items-center gap-1.5"><span class="legend-swatch bg-rose-50 border border-rose-500"></span>"Falló"</span>
            </div>

            <div class="bg-white rounded-xl border border-slate-200 shadow-sm overflow-hidden flex flex-col w-full">
                {move || match view_mode.get() {
                    ViewMode::Week => {
                        view! {
                            <WeekView
                                current_date=current_date.into()
                                printers=printers.into()
                                entries=entries.into()
                            />
                        }
                            .into_any()
                    }
                    ViewMode::Day => {
                        let printer_list = printers.get();
                        let printer_count = printer_list.len().max(1);

                        // Hasta 9 impresoras se visualizan completas sin barra horizontal en escritorios estándar.
                        // A partir de más de 9 impresoras (o si la pantalla es < 1080px), se activa el scroll horizontal.
                        let (grid_style, total_min_width_style) = if printer_count <= 9 {
                            let col_min = 112;
                            let min_total = 64 + (printer_count * col_min);
                            (
                                format!("grid-template-columns: repeat({}, minmax(0, 1fr)); width: 100%;", printer_count),
                                format!("min-width: {}px;", min_total),
                            )
                        } else {
                            let col_min = 130;
                            let min_grid = printer_count * col_min;
                            let min_total = 64 + min_grid;
                            (
                                format!("grid-template-columns: repeat({}, minmax({col_min}px, 1fr)); min-width: {}px;", printer_count, min_grid),
                                format!("min-width: {}px;", min_total),
                            )
                        };

                        let now_dec = current_time_decimal();
                        let is_within_schedule = current_date.get() == CalendarDate::today()
                            && (START_HOUR..=END_HOUR).contains(&now_dec);
                        let time_line_top = (now_dec - START_HOUR) * SLOT_HEIGHT;
                        let time_label = format!(
                            "{:02}:{:02}",
                            now_dec.floor() as u32,
                            ((now_dec - now_dec.floor()) * 60.0).round() as u32,
                        );

                        view! {
                            <div class="relative w-full overflow-x-auto">
                                <div class="w-full" style=total_min_width_style>
                                    <div class="flex border-b border-slate-200 bg-slate-50/90 sticky top-0 z-20 backdrop-blur-sm w-full">
                                        <div class="w-16 shrink-0 border-r border-slate-200 p-2 text-center text-[10px] font-bold text-slate-400 uppercase tracking-wider bg-slate-100 sticky left-0 z-30 flex items-center justify-center">
                                            "HORA"
                                        </div>

                                        <div class="flex-1 grid divide-x divide-slate-200" style=grid_style.clone()>
                                            {printer_list
                                                .into_iter()
                                                .map(|p| {
                                                    let p_for_click = p.clone();
                                                    let printer_name = p.name.clone();
                                                    let status_badge = match p.status.to_lowercase().as_str() {
                                                        "available" => view! {
                                                            <span class="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-full text-[10px] font-medium bg-emerald-50 text-emerald-700 border border-emerald-200 truncate">
                                                                <span class="w-1.5 h-1.5 rounded-full bg-emerald-500 shrink-0"></span>
                                                                <span class="truncate">"Disp."</span>
                                                            </span>
                                                        }.into_any(),
                                                        "busy" => view! {
                                                            <span class="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-full text-[10px] font-medium bg-blue-50 text-blue-700 border border-blue-200 truncate">
                                                                <span class="w-1.5 h-1.5 rounded-full bg-blue-500 animate-pulse shrink-0"></span>
                                                                <span class="truncate">"Ejecución"</span>
                                                            </span>
                                                        }.into_any(),
                                                        "maintenance" => view! {
                                                            <span class="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-full text-[10px] font-medium bg-amber-50 text-amber-700 border border-amber-200 truncate">
                                                                <span class="w-1.5 h-1.5 rounded-full bg-amber-500 shrink-0"></span>
                                                                <span class="truncate">"Mantenim."</span>
                                                            </span>
                                                        }.into_any(),
                                                        _ => view! {
                                                            <span class="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-full text-[10px] font-medium bg-slate-100 text-slate-600 border border-slate-200 truncate">
                                                                <span class="w-1.5 h-1.5 rounded-full bg-slate-400 shrink-0"></span>
                                                                <span class="truncate">"Offline"</span>
                                                            </span>
                                                        }.into_any(),
                                                    };

                                                    view! {
                                                        <div
                                                            on:click=move |_| selected_printer_for_status.set(Some(p_for_click.clone()))
                                                            class="p-2 bg-white hover:bg-slate-50 transition cursor-pointer select-none group min-w-0 flex flex-col justify-between"
                                                            title=printer_name.clone()
                                                        >
                                                            <div class="flex items-center justify-between gap-1 min-w-0">
                                                                <h3 class="font-bold text-xs text-slate-800 group-hover:text-fiuba-blue transition truncate">
                                                                    {printer_name.clone()}
                                                                </h3>
                                                                <GearIcon class="text-slate-300 group-hover:text-fiuba-blue text-[10px] shrink-0" />
                                                            </div>
                                                            <div class="mt-1 flex items-center justify-between text-[10px] gap-1 min-w-0">
                                                                {status_badge}
                                                            </div>
                                                        </div>
                                                    }
                                                })
                                                .collect_view()}
                                        </div>
                                    </div>

                                    <div class="relative flex w-full">
                                        <div class="w-16 shrink-0 border-r border-slate-200 bg-slate-50 select-none text-[11px] text-slate-400 font-medium sticky left-0 z-10">
                                            {(FIRST_HOUR..=LAST_HOUR)
                                                .map(|hour| {
                                                    let time_str = format!("{:02}:00", hour);
                                                    let half_str = format!("{:02}:30", hour);
                                                    view! {
                                                        <div class="timeline-hour-slot border-b border-slate-200/60 pr-2 pt-2 text-right relative">
                                                            <span>{time_str}</span>
                                                            <span class="absolute right-2 top-[40px] text-[9px] text-slate-300 font-normal">
                                                                {half_str}
                                                            </span>
                                                        </div>
                                                    }
                                                })
                                                .collect_view()}
                                        </div>

                                        <div class="flex-1 relative bg-white grid divide-x divide-slate-200" style=grid_style>
                                            <div
                                                class=format!(
                                                    "time-indicator-line absolute left-0 right-0 z-20 border-t-2 border-red-500 pointer-events-none flex items-center {}",
                                                    if is_within_schedule { "" } else { "hidden" }
                                                )
                                                style=format!("top: {}px;", time_line_top)
                                            >
                                                <span class="bg-red-500 text-white text-[10px] font-bold px-1.5 py-0.5 rounded-r shadow-sm -mt-2.5 flex items-center gap-1">
                                                    <span class="w-1.5 h-1.5 rounded-full bg-white animate-ping"></span>
                                                    <span>{time_label}</span>
                                                </span>
                                            </div>

                                            {printers
                                                .get()
                                                .into_iter()
                                                .map(|printer| {
                                                    let printer_id = printer.id;
                                                    let printer_entries = move || {
                                                        let day = current_date.get();
                                                        entries.get()
                                                            .into_iter()
                                                            .filter(|entry| {
                                                                entry.printer_id == printer_id
                                                                    && entry.date == day
                                                                    && entry.state() != EntryState::Cancelled
                                                            })
                                                            .collect::<Vec<_>>()
                                                    };

                                                    view! {
                                                        <div class="relative h-full select-none min-h-[880px] min-w-0">
                                                            {(FIRST_HOUR..=LAST_HOUR)
                                                                .map(|hour| {
                                                                    let hour_f = hour as f64;
                                                                    let is_drag_over = move || {
                                                                        drag_over_slot.get() == Some((printer_id, hour_f))
                                                                    };

                                                                    view! {
                                                                        <div
                                                                            class=move || {
                                                                                format!(
                                                                                    "timeline-hour-slot border-b border-slate-100 w-full relative transition-colors {}",
                                                                                    if is_drag_over() { "slot-drag-target" } else { "" },
                                                                                )
                                                                            }
                                                                            on:dragover=move |ev| {
                                                                                ev.prevent_default();
                                                                                drag_over_slot.set(Some((printer_id, hour_f)));
                                                                            }
                                                                            on:dragleave=move |_| {
                                                                                if drag_over_slot.get() == Some((printer_id, hour_f)) {
                                                                                    drag_over_slot.set(None);
                                                                                }
                                                                            }
                                                                            on:drop=move |ev| {
                                                                                ev.prevent_default();
                                                                                drag_over_slot.set(None);
                                                                                if let Some(entry_id) = dragged_job_id.get() {
                                                                                    dragged_job_id.set(None);
                                                                                    let start = format_date_time(current_date.get(), hour * 60);
                                                                                    move_entry(entry_id, printer_id, start);
                                                                                }
                                                                            }
                                                                        >
                                                                            <div class="absolute top-[40px] left-0 right-0 border-b border-dashed border-slate-100"></div>
                                                                        </div>
                                                                    }
                                                                })
                                                                .collect_view()}

                                                            {move || {
                                                                printer_entries()
                                                                    .into_iter()
                                                                    .map(|entry| {
                                                                        view! {
                                                                            <EntryCard
                                                                                entry=entry
                                                                                first_hour=START_HOUR
                                                                                last_hour=END_HOUR
                                                                                slot_height=SLOT_HEIGHT
                                                                                on_select=move |selected| selected_entry.set(Some(selected))
                                                                                on_drag_start=move |id| dragged_job_id.set(Some(id))
                                                                                on_confirm=move |id| run_action(id, "confirm", String::new())
                                                                            />
                                                                        }
                                                                    })
                                                                    .collect_view()
                                                            }}
                                                        </div>
                                                    }
                                                })
                                                .collect_view()}
                                        </div>
                                    </div>
                                </div>
                            </div>
                        }
                            .into_any()
                    }
                }}
            </div>

            {move || {
                selected_entry.get().map(|entry| {
                    view! {
                        <EntryDetailModal
                            entry=entry
                            printers=printers.get_untracked()
                            on_close=move || selected_entry.set(None)
                            on_action=run_action
                            on_move=move_entry
                        />
                    }
                })
            }}

            {move || {
                outside_hours_move.get().map(|(entry_id, printer_id, start)| {
                    view! {
                        <OutsideHoursModal
                            start=start.clone()
                            on_reject=move || outside_hours_move.set(None)
                            on_accept=move || {
                                outside_hours_move.set(None);
                                send_move(entry_id, printer_id, start.clone(), true);
                            }
                        />
                    }
                })
            }}

            {move || {
                selected_printer_for_status.get().map(|printer| {
                    view! {
                        <PrinterStatusModal
                            printer=printer
                            on_close=move || selected_printer_for_status.set(None)
                            on_save=move |printer_id, new_status| {
                                selected_printer_for_status.set(None);
                                spawn_local(async move {
                                    match send_printer_status(printer_id, &new_status).await {
                                        Ok(()) => show_toast("Estado de impresora actualizado", ToastKind::Success),
                                        Err(err) => show_toast(&err, ToastKind::Error),
                                    }
                                    sync_api_data();
                                });
                            }
                            on_delete=move |printer_id| {
                                selected_printer_for_status.set(None);
                                spawn_local(async move {
                                    match send_delete_printer(printer_id).await {
                                        Ok(()) => show_toast("Impresora eliminada", ToastKind::Success),
                                        Err(err) => show_toast(&err, ToastKind::Error),
                                    }
                                    sync_api_data();
                                });
                            }
                        />
                    }
                })
            }}

            {move || {
                show_new_printer_modal.get().then(|| {
                    view! {
                        <NewPrinterModal
                            on_close=move || show_new_printer_modal.set(false)
                            on_create=move |name, cap| {
                                show_new_printer_modal.set(false);
                                spawn_local(async move {
                                    match send_create_printer(&name, cap).await {
                                        Ok(()) => show_toast(&format!("Impresora '{name}' agregada"), ToastKind::Success),
                                        Err(err) => show_toast(&err, ToastKind::Error),
                                    }
                                    sync_api_data();
                                });
                            }
                        />
                    }
                })
            }}

            <ToastContainer toasts=toasts.into() />
        </div>
    }
}
