use leptos::prelude::*;

use super::icons::{PrintIcon, SlidersIcon, TrashCanIcon, XmarkIcon};
use super::types::{AgendaEntry, EntryState, Printer};
use crate::calendar::{CalendarDate, format_time, parse_date_time};

/// Detalle de un turno, con las acciones que corresponden a su estado:
/// sugerido → confirmar · confirmado → iniciar · imprimiendo → finalizó bien / falló.
/// Mientras no empezó se puede mover a otra impresora u horario, o cancelar la pieza.
#[component]
pub fn EntryDetailModal<FClose, FAction, FMove>(
    entry: AgendaEntry,
    printers: Vec<Printer>,
    on_close: FClose,
    on_action: FAction,
    on_move: FMove,
) -> impl IntoView
where
    FClose: Fn() + 'static + Copy,
    FAction: Fn(i64, &'static str, String) + Send + 'static + Copy,
    FMove: Fn(i64, i64, String) + 'static + Copy,
{
    let entry_id = entry.id;
    let state = entry.state();
    let notes = RwSignal::new(String::new());
    let cancelling = RwSignal::new(false);
    let move_printer = RwSignal::new(entry.printer_id);
    let move_date = RwSignal::new(entry.date.day_first());
    let invalid_date = RwSignal::new(false);
    let move_time = RwSignal::new(entry.start_time_str());
    let printer_name = printers
        .iter()
        .find(|p| p.id == entry.printer_id)
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "Sin asignar".to_string());
    let schedule = format!(
        "{} · {} - {} ({})",
        entry.date.short_label(),
        entry.start_time_str(),
        entry.end_time_str(),
        entry.duration_str()
    );
    let gcode_status = match entry.gcode_source.as_str() {
        "operador" => (
            "Se imprime con el G-code del operador",
            "bg-emerald-100 text-emerald-800 border-emerald-200",
        ),
        "auto" => (
            "Se imprime con el G-code automático",
            "bg-sky-100 text-sky-800 border-sky-200",
        ),
        _ => (
            "Todavía se está generando el G-code",
            "bg-amber-100 text-amber-800 border-amber-200",
        ),
    };

    let button = |label: &'static str,
                  action: &'static str,
                  classes: &'static str,
                  enabled: bool| {
        view! {
            <button
                type="button"
                disabled=!enabled
                on:click=move |_| on_action(entry_id, action, notes.get_untracked())
                class=format!("px-3.5 py-2 rounded-lg text-xs font-semibold transition disabled:opacity-40 disabled:cursor-not-allowed {classes}")
            >
                {label}
            </button>
        }
    };
    let cancel_button = move || {
        view! {
            <button
                type="button"
                on:click=move |_| cancelling.set(true)
                class=format!("px-3.5 py-2 rounded-lg text-xs font-semibold transition {DANGER}")
            >
                "Cancelar pieza"
            </button>
        }
    };
    const PRIMARY: &str = "bg-fiuba-blue hover:bg-fiuba-celeb text-white shadow-sm";
    const DANGER: &str = "bg-red-50 hover:bg-red-100 text-red-600 border border-red-200";
    let actions = match state {
        EntryState::Suggested => view! {
            {cancel_button()}
            {button("Confirmar", "confirm", PRIMARY, entry.has_gcode())}
        }
        .into_any(),
        EntryState::Confirmed => view! {
            {cancel_button()}
            {button("Iniciar impresión", "start", PRIMARY, true)}
        }
        .into_any(),
        EntryState::Printing => view! {
            {button("Falló", "fail", DANGER, true)}
            {button("Finalizó bien", "finish", PRIMARY, true)}
        }
        .into_any(),
        _ => view! { <span class="text-xs text-slate-500">"Este intento ya terminó."</span> }
            .into_any(),
    };
    let movable = matches!(state, EntryState::Suggested | EntryState::Confirmed);

    view! {
        <div class="fixed inset-0 bg-slate-900/60 backdrop-blur-sm z-50 flex items-center justify-center p-4">
            <div
                class="bg-white rounded-2xl max-w-lg w-full shadow-2xl overflow-hidden border border-slate-100"
                on:click=move |e| e.stop_propagation()
            >
                <div class="bg-slate-900 text-white p-5 flex items-start justify-between">
                    <div>
                        <div class="flex items-center gap-2 mb-1.5">
                            <span class="px-2.5 py-0.5 rounded text-[10px] font-extrabold uppercase tracking-wider bg-fiuba-blue text-white">
                                {entry.code.clone()}
                            </span>
                            <span class="px-2 py-0.5 rounded text-[10px] font-bold uppercase tracking-wider border border-white/30">
                                {state.label()}
                            </span>
                        </div>
                        <h3 class="text-xl font-bold text-white">{entry.file_name.clone()}</h3>
                    </div>
                    <button on:click=move |_| on_close() class="text-slate-400 hover:text-white transition p-1">
                        <XmarkIcon class="text-xl" />
                    </button>
                </div>

                <div class="p-6 space-y-4 text-sm">
                    <div class="grid grid-cols-2 gap-4 bg-slate-50 p-4 rounded-xl border border-slate-200">
                        <div>
                            <span class="text-xs text-slate-400 block font-medium">"Solicitante"</span>
                            <span class="font-semibold text-slate-800">{entry.requester.clone()}</span>
                            <span class="text-[10px] text-slate-500 block">{entry.priority_label()}</span>
                        </div>
                        <div>
                            <span class="text-xs text-slate-400 block font-medium">"Email de contacto"</span>
                            <span class="font-semibold text-slate-800 truncate block">{entry.email.clone()}</span>
                        </div>
                        <div>
                            <span class="text-xs text-slate-400 block font-medium">"Impresora"</span>
                            <span class="font-semibold text-fiuba-blue">{printer_name}</span>
                        </div>
                        <div>
                            <span class="text-xs text-slate-400 block font-medium">"Horario"</span>
                            <span class="font-semibold text-slate-800">{schedule}</span>
                        </div>
                    </div>

                    <span class=format!("inline-flex px-2.5 py-1 text-[11px] font-bold rounded-md border {}", gcode_status.1)>
                        {gcode_status.0}
                    </span>
                    {(state == EntryState::Confirmed).then(|| view! {
                        <p class="text-xs text-slate-500">
                            {format!(
                                "Arranca sola a las {}. Si la ponés antes, tocá Iniciar impresión.",
                                entry.start_time_str()
                            )}
                        </p>
                    })}
                    {(entry.gcode_source == "auto" && state == EntryState::Suggested).then(|| view! {
                        <p class="text-xs text-slate-500">
                            "Si preferís usar tu propio G-code, subilo desde la pestaña Solicitudes antes de confirmar."
                        </p>
                    })}

                    {(state == EntryState::Printing).then(|| view! {
                        <div class="space-y-1">
                            <label for="entry-notes" class="block text-xs font-bold text-slate-600 uppercase">"Notas (opcional)"</label>
                            <textarea
                                id="entry-notes"
                                rows="2"
                                maxlength="500"
                                placeholder="Por ejemplo, por qué falló"
                                class="w-full px-3 py-2 border border-slate-300 rounded-lg text-xs"
                                bind:value=notes
                            ></textarea>
                        </div>
                    })}

                    {move || cancelling.get().then(|| view! {
                        <div
                            class="space-y-2 p-4 rounded-xl bg-red-50 border border-red-200"
                            role="alertdialog"
                            aria-labelledby="cancel-piece-title"
                        >
                            <h4 id="cancel-piece-title" class="font-bold text-red-800">
                                "¿Seguro que querés cancelar esta pieza?"
                            </h4>
                            <p class="text-xs text-red-800">
                                "No se va a imprimir y, una vez cancelada, no se puede volver atrás. "
                                <strong>"Cancelar no es reprogramar: "</strong>
                                "si querés cambiar el horario o la impresora, usá \"Mover turno\"."
                            </p>
                            <label for="cancel-reason" class="block text-xs font-bold text-slate-600">
                                "Motivo (se le envía al solicitante por mail)"
                            </label>
                            <textarea
                                id="cancel-reason"
                                rows="2"
                                maxlength="500"
                                class="w-full px-3 py-2 border border-slate-300 rounded-lg text-xs"
                                bind:value=notes
                            ></textarea>
                            <div class="flex justify-end gap-2">
                                <button
                                    type="button"
                                    on:click=move |_| cancelling.set(false)
                                    class="px-3.5 py-2 rounded-lg text-xs font-semibold transition bg-slate-200 hover:bg-slate-300 text-slate-700"
                                >
                                    "Volver"
                                </button>
                                <button
                                    type="button"
                                    disabled=move || notes.with(|text| text.trim().is_empty())
                                    on:click=move |_| on_action(entry_id, "cancel", notes.get_untracked())
                                    class="px-3.5 py-2 rounded-lg text-xs font-semibold transition bg-red-700 hover:bg-red-800 text-white disabled:opacity-40 disabled:cursor-not-allowed"
                                >
                                    "Confirmar cancelación"
                                </button>
                            </div>
                        </div>
                    })}

                    {movable.then(|| view! {
                        <div class="space-y-1">
                            <label class="block text-xs font-bold text-slate-600 uppercase">"Mover turno"</label>
                            <div class="flex flex-wrap gap-2">
                                <select
                                    class="flex-1 min-w-[8rem] px-3 py-2 border border-slate-300 rounded-lg text-xs bg-white"
                                    on:change=move |ev| {
                                        if let Ok(value) = event_target_value(&ev).parse::<i64>() {
                                            move_printer.set(value);
                                        }
                                    }
                                >
                                    {printers
                                        .iter()
                                        .map(|p| view! {
                                            <option value=p.id selected=p.id == move_printer.get_untracked()>
                                                {p.name.clone()}
                                            </option>
                                        })
                                        .collect_view()}
                                </select>
                                <input
                                    type="text"
                                    maxlength="10"
                                    placeholder="dd/mm/aaaa"
                                    title="Fecha: día/mes/año"
                                    aria-label="Fecha (día/mes/año)"
                                    style="width: 8rem"
                                    bind:value=move_date
                                />
                                <input type="time" step="300" class="px-2 py-2 border border-slate-300 rounded-lg text-xs" bind:value=move_time />
                                <button
                                    type="button"
                                    on:click=move |_| {
                                        let date = CalendarDate::parse_day_first(&move_date.get());
                                        invalid_date.set(date.is_none());
                                        if let Some(date) = date {
                                            on_move(
                                                entry_id,
                                                move_printer.get(),
                                                format!("{}T{}", date.iso(), move_time.get()),
                                            );
                                        }
                                    }
                                    class="px-3 py-2 bg-slate-800 hover:bg-slate-900 text-white text-xs font-semibold rounded-lg transition"
                                >
                                    "Mover"
                                </button>
                            </div>
                            {move || invalid_date.get().then(|| view! {
                                <p class="message error">
                                    "Ingresá una fecha válida como día/mes/año, por ejemplo 02/12/2026."
                                </p>
                            })}
                        </div>
                    })}
                </div>

                <div class="bg-slate-50 px-6 py-4 border-t border-slate-200 flex items-center justify-between gap-2">
                    <button
                        on:click=move |_| on_close()
                        class="px-4 py-2 bg-slate-200 hover:bg-slate-300 text-slate-700 rounded-lg text-xs font-semibold transition"
                    >
                        "Cerrar"
                    </button>
                    <div class="flex items-center gap-2" class:hidden=move || cancelling.get()>{actions}</div>
                </div>
            </div>
        </div>
    }
}

/// Se muestra cuando el operador mueve un turno a una hora en la que no hay nadie en el
/// laboratorio para ponerlo a imprimir. Aceptar lo mueve igual; Rechazar lo deja como estaba.
#[component]
pub fn OutsideHoursModal<FReject, FAccept>(
    /// Inicio pedido, "AAAA-MM-DDTHH:MM".
    start: String,
    on_reject: FReject,
    on_accept: FAccept,
) -> impl IntoView
where
    FReject: Fn() + 'static + Copy,
    FAccept: Fn() + 'static + Clone,
{
    let when = parse_date_time(&start).map_or(start, |(date, minutes)| {
        format!("{} a las {}", date.day_first(), format_time(minutes))
    });
    view! {
        <div class="fixed inset-0 bg-slate-900/60 backdrop-blur-sm z-[60] flex items-center justify-center p-4">
            <div
                class="bg-white rounded-2xl max-w-md w-full shadow-2xl overflow-hidden border border-slate-100"
                role="alertdialog"
                aria-labelledby="outside-hours-title"
                on:click=move |e| e.stop_propagation()
            >
                <div class="p-6 space-y-2">
                    <h3 id="outside-hours-title" class="text-lg font-bold text-slate-900">
                        "Comienzo de impresión fuera de horario laboral"
                    </h3>
                    <p class="text-sm text-slate-600">
                        {format!(
                            "El turno arrancaría el {when}, fuera del horario del laboratorio. \
                             ¿Querés moverlo igual?"
                        )}
                    </p>
                </div>
                <div class="bg-slate-50 px-6 py-4 border-t border-slate-200 flex justify-end gap-2">
                    <button
                        type="button"
                        on:click=move |_| on_reject()
                        class="px-4 py-2 bg-red-50 hover:bg-red-100 text-red-600 border border-red-200 rounded-lg text-xs font-semibold transition"
                    >
                        "Rechazar"
                    </button>
                    <button
                        type="button"
                        on:click=move |_| on_accept()
                        class="px-4 py-2 bg-fiuba-blue hover:bg-fiuba-celeb text-white shadow-sm rounded-lg text-xs font-semibold transition"
                    >
                        "Aceptar"
                    </button>
                </div>
            </div>
        </div>
    }
}

#[component]
pub fn PrinterStatusModal<FClose, FSave, FDelete>(
    printer: Printer,
    on_close: FClose,
    on_save: FSave,
    on_delete: FDelete,
) -> impl IntoView
where
    FClose: Fn() + 'static + Copy,
    FSave: Fn(i64, String) + 'static + Copy,
    FDelete: Fn(i64) + 'static + Copy,
{
    let selected_status = RwSignal::new(printer.status.to_lowercase());
    let printer_id = printer.id;

    view! {
        <div class="fixed inset-0 bg-slate-900/60 backdrop-blur-sm z-50 flex items-center justify-center p-4">
            <div
                class="bg-white rounded-2xl max-w-md w-full shadow-2xl overflow-hidden border border-slate-100"
                on:click=move |e| e.stop_propagation()
            >
                <div class="bg-slate-900 text-white p-5 flex items-center justify-between">
                    <div class="flex items-center space-x-3">
                        <div class="w-9 h-9 rounded-xl bg-fiuba-blue flex items-center justify-center shadow-inner">
                            <SlidersIcon class="text-white" />
                        </div>
                        <div>
                            <h3 class="text-lg font-bold text-white">{printer.name.clone()}</h3>
                            <p class="text-xs text-slate-400">"Actualizar Estado"</p>
                        </div>
                    </div>
                    <button
                        on:click=move |_| on_close()
                        class="text-slate-400 hover:text-white transition"
                    >
                        <XmarkIcon class="text-xl" />
                    </button>
                </div>

                <div class="p-6 space-y-4">
                    <div>
                        <label class="block text-xs font-bold text-slate-700 uppercase mb-2">
                            "Seleccionar Nuevo Estado"
                        </label>
                        <div class="space-y-2">
                            <label class="flex items-center p-3 rounded-xl border border-slate-200 hover:bg-slate-50 cursor-pointer transition">
                                <input
                                    type="radio"
                                    name="printer-status-opt"
                                    value="available"
                                    checked=move || selected_status.get() == "available"
                                    on:change=move |_| selected_status.set("available".to_string())
                                    class="text-emerald-600 focus:ring-emerald-500"
                                />
                                <span class="ml-3 flex items-center gap-2 text-sm font-semibold text-slate-800">
                                    <span class="w-2.5 h-2.5 rounded-full bg-emerald-500"></span>
                                    "Disponible (Available)"
                                </span>
                            </label>

                            <label class="flex items-center p-3 rounded-xl border border-slate-200 hover:bg-slate-50 cursor-pointer transition">
                                <input
                                    type="radio"
                                    name="printer-status-opt"
                                    value="maintenance"
                                    checked=move || selected_status.get() == "maintenance"
                                    on:change=move |_| selected_status.set("maintenance".to_string())
                                    class="text-amber-600 focus:ring-amber-500"
                                />
                                <span class="ml-3 flex items-center gap-2 text-sm font-semibold text-slate-800">
                                    <span class="w-2.5 h-2.5 rounded-full bg-amber-500"></span>
                                    "Mantenimiento (Maintenance)"
                                </span>
                            </label>

                            <label class="flex items-center p-3 rounded-xl border border-slate-200 hover:bg-slate-50 cursor-pointer transition">
                                <input
                                    type="radio"
                                    name="printer-status-opt"
                                    value="offline"
                                    checked=move || selected_status.get() == "offline"
                                    on:change=move |_| selected_status.set("offline".to_string())
                                    class="text-slate-600 focus:ring-slate-500"
                                />
                                <span class="ml-3 flex items-center gap-2 text-sm font-semibold text-slate-800">
                                    <span class="w-2.5 h-2.5 rounded-full bg-slate-400"></span>
                                    "Offline / Apagada"
                                </span>
                            </label>
                        </div>
                    </div>

                </div>

                <div class="bg-slate-50 px-6 py-4 border-t border-slate-200 flex items-center justify-between">
                    <button
                        type="button"
                        on:click=move |_| on_delete(printer_id)
                        class="px-3 py-2 bg-rose-50 hover:bg-rose-100 text-rose-700 border border-rose-200 rounded-lg text-xs font-semibold transition flex items-center gap-1.5"
                        title="Eliminar esta impresora del sistema"
                    >
                        <TrashCanIcon />
                        <span>"Eliminar Impresora"</span>
                    </button>

                    <div class="flex items-center space-x-2">
                        <button
                            type="button"
                            on:click=move |_| on_close()
                            class="px-4 py-2 bg-slate-200 hover:bg-slate-300 text-slate-700 rounded-lg text-xs font-semibold transition"
                        >
                            "Cancelar"
                        </button>
                        <button
                            type="button"
                            on:click=move |_| on_save(printer_id, selected_status.get())
                            class="px-4 py-2 bg-fiuba-blue hover:bg-fiuba-celeb text-white rounded-lg text-xs font-semibold transition shadow-sm"
                        >
                            "Guardar Cambios"
                        </button>
                    </div>
                </div>
            </div>
        </div>
    }
}

#[component]
pub fn NewPrinterModal<FClose, FCreate>(on_close: FClose, on_create: FCreate) -> impl IntoView
where
    FClose: Fn() + 'static + Copy,
    FCreate: Fn(String, Option<i64>) + 'static + Copy,
{
    let name_val = RwSignal::new(String::new());
    let cap_val = RwSignal::new(String::new());

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let name = name_val.get().trim().to_string();
        if !name.is_empty() {
            let cap = cap_val.get().trim().parse::<i64>().ok();
            on_create(name, cap);
        }
    };

    view! {
        <div class="fixed inset-0 bg-slate-900/60 backdrop-blur-sm z-50 flex items-center justify-center p-4">
            <div
                class="bg-white rounded-2xl max-w-md w-full shadow-2xl overflow-hidden border border-slate-100"
                on:click=move |e| e.stop_propagation()
            >
                <div class="bg-slate-900 text-white p-5 flex items-center justify-between">
                    <h3 class="text-lg font-bold text-white flex items-center gap-2">
                        <PrintIcon class="text-fiuba-blue" />
                        "Registrar Nueva Impresora"
                    </h3>
                    <button
                        on:click=move |_| on_close()
                        class="text-slate-400 hover:text-white transition"
                    >
                        <XmarkIcon class="text-xl" />
                    </button>
                </div>

                <form on:submit=on_submit class="p-6 space-y-4">
                    <div>
                        <label class="block text-xs font-bold text-slate-700 uppercase mb-1">
                            "Nombre / Modelo de Impresora"
                        </label>
                        <input
                            type="text"
                            required
                            placeholder="Ej: Ender 3 S1 — 05"
                            bind:value=name_val
                            class="w-full px-3 py-2 border border-slate-300 rounded-lg text-sm focus:outline-none focus:ring-2 focus:ring-fiuba-blue"
                        />
                    </div>

                    <div>
                        <label class="block text-xs font-bold text-slate-700 uppercase mb-1">
                            "Capacidad Máxima (mm³)"
                        </label>
                        <input
                            type="number"
                            placeholder="Ej: 220220250"
                            bind:value=cap_val
                            class="w-full px-3 py-2 border border-slate-300 rounded-lg text-sm focus:outline-none focus:ring-2 focus:ring-fiuba-blue"
                        />
                    </div>

                    <div class="flex justify-end space-x-2 pt-2">
                        <button
                            type="button"
                            on:click=move |_| on_close()
                            class="px-4 py-2 bg-slate-200 hover:bg-slate-300 text-slate-700 rounded-lg text-xs font-semibold transition"
                        >
                            "Cancelar"
                        </button>
                        <button
                            type="submit"
                            class="px-4 py-2 bg-fiuba-blue hover:bg-fiuba-celeb text-white rounded-lg text-xs font-semibold transition shadow-sm"
                        >
                            "Crear Impresora"
                        </button>
                    </div>
                </form>
            </div>
        </div>
    }
}
