//! Vista semanal de ocupación de impresoras de Lunes a Viernes.

use leptos::prelude::*;

use super::icons::CalendarWeekIcon;
use super::types::{AgendaEntry, EntryState, Printer};
use crate::calendar::CalendarDate;

#[component]
pub fn WeekView(
    current_date: Signal<CalendarDate>,
    printers: Signal<Vec<Printer>>,
    entries: Signal<Vec<AgendaEntry>>,
) -> impl IntoView {
    let week_monday = move || current_date.get().monday_of_week();

    view! {
        <div class="overflow-x-auto p-4 bg-slate-50 rounded-xl">
            <div class="min-w-[900px] bg-white rounded-xl border border-slate-200 p-4 space-y-4 shadow-sm">
                <div class="flex items-center justify-between pb-3 border-b border-slate-200">
                    <h3 class="font-bold text-slate-800 text-sm flex items-center gap-2">
                        <CalendarWeekIcon class="text-fiuba-blue" />
                        "Resumen Semanal de Ocupación por Impresora (Lunes a Viernes)"
                    </h3>
                    <span class="text-xs text-slate-500">
                        {move || {
                            let mon = week_monday();
                            let fri = mon.add_days(4);
                            format!("Semana del {} al {} de {}", mon.day, fri.day, mon.month_name())
                        }}
                    </span>
                </div>

                <div class="grid grid-cols-5 gap-3">
                    {(0..5)
                        .map(|offset| {
                            let day_date = move || week_monday().add_days(offset);
                            let is_today = move || day_date() == current_date.get();

                            view! {
                                <div class=move || {
                                    format!(
                                        "rounded-xl p-3 border space-y-2 {}",
                                        if is_today() {
                                            "border-fiuba-blue ring-2 ring-fiuba-blue/20 bg-blue-50/20"
                                        } else {
                                            "bg-slate-50 border-slate-200"
                                        },
                                    )
                                }>
                                    <div class="flex items-center justify-between pb-2 border-b border-slate-200">
                                        <span class=move || {
                                            format!(
                                                "text-xs font-bold {}",
                                                if is_today() { "text-fiuba-blue" } else { "text-slate-700" },
                                            )
                                        }>
                                            {move || day_date().short_label()}
                                        </span>
                                        {move || {
                                            if is_today() {
                                                view! {
                                                    <span class="px-1.5 py-0.5 bg-fiuba-blue text-white rounded text-[9px] font-extrabold">
                                                        "HOY"
                                                    </span>
                                                }
                                                    .into_any()
                                            } else {
                                                view! { <span></span> }.into_any()
                                            }
                                        }}
                                    </div>

                                    <div class="space-y-1.5 text-xs">
                                        {move || {
                                            let day = day_date();
                                            let day_entries: Vec<AgendaEntry> = entries
                                                .get()
                                                .into_iter()
                                                .filter(|entry| entry.date == day && entry.state() != EntryState::Cancelled)
                                                .collect();
                                            if day_entries.is_empty() {
                                                return view! {
                                                    <div class="p-2 bg-white/70 rounded-lg border border-dashed border-slate-200 text-slate-400 text-[11px] text-center">
                                                        "Sin turnos"
                                                    </div>
                                                }
                                                    .into_any();
                                            }
                                            day_entries
                                                .into_iter()
                                                .map(|entry| {
                                                    let printer_name = printers
                                                        .get()
                                                        .iter()
                                                        .find(|p| p.id == entry.printer_id)
                                                        .map(|p| p.name.clone())
                                                        .unwrap_or_else(|| "Impresora".to_string());
                                                    let state = entry.state();
                                                    view! {
                                                        <div class=format!("p-2 rounded-lg border-l-4 {}", state.card_classes())>
                                                            <span class="text-[10px] font-bold">{entry.code.clone()}</span>
                                                            <p class="font-medium truncate">{entry.file_name.clone()}</p>
                                                            <span class="text-[10px] opacity-80">
                                                                {format!("{} · {} · {}", entry.start_time_str(), printer_name, state.label())}
                                                            </span>
                                                        </div>
                                                    }
                                                })
                                                .collect_view()
                                                .into_any()
                                        }}
                                    </div>
                                </div>
                            }
                        })
                        .collect_view()}
                </div>
            </div>
        </div>
    }
}
