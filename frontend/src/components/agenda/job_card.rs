//! Tarjeta de un turno de la agenda. Las sugerencias se ven punteadas y rayadas, con un
//! botón chico para confirmarlas; el resto se colorea según su estado.

use leptos::prelude::*;

use super::types::{AgendaEntry, EntryState};

#[component]
pub fn EntryCard<FSelect, FDragStart, FConfirm>(
    entry: AgendaEntry,
    /// Primera hora visible de la grilla y alto en píxeles de cada hora.
    first_hour: f64,
    last_hour: f64,
    slot_height: f64,
    on_select: FSelect,
    on_drag_start: FDragStart,
    on_confirm: FConfirm,
) -> impl IntoView
where
    FSelect: Fn(AgendaEntry) + 'static + Copy,
    FDragStart: Fn(i64) + 'static + Copy,
    FConfirm: Fn(i64) + 'static + Copy,
{
    let state = entry.state();
    // Una impresión que sigue después de la última hora visible se corta en el borde.
    let visible_end = (entry.start_hour() + entry.duration_hours()).min(last_hour + 1.0);
    let top_px = (entry.start_hour() - first_hour) * slot_height + 2.0;
    let height_px = ((visible_end - entry.start_hour()) * slot_height - 4.0).max(40.0);

    let entry_id = entry.id;
    let movable = matches!(state, EntryState::Suggested | EntryState::Confirmed);
    let times = format!("{} - {}", entry.start_time_str(), entry.end_time_str());
    let footer = match state {
        EntryState::Suggested if entry.has_gcode() => view! {
            <button
                type="button"
                class="entry-confirm"
                on:click=move |event| {
                    event.stop_propagation();
                    on_confirm(entry_id);
                }
            >
                "Confirmar"
            </button>
        }
        .into_any(),
        EntryState::Suggested => view! {
            <span class="text-[10px] font-semibold text-amber-700">"Generando G-code…"</span>
        }
        .into_any(),
        other => {
            view! { <span class="text-[10px] font-semibold">{other.label()}</span> }.into_any()
        }
    };

    view! {
        <div
            class=format!(
                "job-card absolute left-1 right-1 rounded-xl p-2 border-l-4 shadow-sm cursor-pointer z-10 flex flex-col justify-between overflow-hidden {}",
                state.card_classes(),
            )
            style=format!("top: {top_px}px; height: {height_px}px;")
            draggable=if movable { "true" } else { "false" }
            on:dragstart=move |_| on_drag_start(entry_id)
            on:click={
                let entry = entry.clone();
                move |_| on_select(entry.clone())
            }
            title=format!("{} · {} · {}", entry.code, entry.file_name, entry.gcode_label())
        >
            <div class="min-w-0">
                <div class="flex items-center justify-between gap-1 text-[11px] font-bold">
                    <span class="truncate">{entry.code.clone()}</span>
                    <span class="text-[9px] uppercase tracking-wide opacity-80 shrink-0">
                        {entry.priority_label()}
                    </span>
                </div>
                <h4 class="font-semibold text-xs truncate leading-tight">{entry.file_name.clone()}</h4>
            </div>
            <div class="text-[10px] font-medium opacity-90 flex items-center justify-between gap-1">
                <span class="truncate">{times}</span>
                {footer}
            </div>
        </div>
    }
}
