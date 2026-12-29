use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api::{self, StatsReport};
use crate::format::{duration, grams, hours, percent, period_label};

const PRESETS: [(&str, &str); 4] = [
    ("today", "Hoy"),
    ("week", "Esta semana"),
    ("month", "Este mes"),
    ("year", "Este año"),
];

const GROUPS: [(&str, &str); 4] = [
    ("day", "Día"),
    ("week", "Semana"),
    ("month", "Mes"),
    ("year", "Año"),
];

fn query(preset: Option<&str>, from: &str, to: &str, group: &str) -> String {
    let mut query = format!("group={group}");
    match preset {
        Some(name) => query.push_str(&format!("&period={name}")),
        None => {
            for (key, value) in [("from", from), ("to", to)] {
                if !value.is_empty() {
                    query.push_str(&format!("&{key}={value}"));
                }
            }
        }
    }
    query
}

fn user_type_label(user_type: &str) -> String {
    match user_type {
        "fiuba" => "FIUBA".to_string(),
        "uba" => "UBA".to_string(),
        "external" => "Externo".to_string(),
        other => other.to_string(),
    }
}

fn optional(value: Option<f64>, show: fn(f64) -> String) -> String {
    value.map_or_else(|| "—".to_string(), show)
}

#[component]
pub fn StatsPanel() -> impl IntoView {
    let preset = RwSignal::new(None::<&'static str>);
    let from = RwSignal::new(String::new());
    let to = RwSignal::new(String::new());
    let group = RwSignal::new("day");
    let report = RwSignal::new(None::<StatsReport>);
    let error = RwSignal::new(None::<String>);
    let latest_request = StoredValue::new(0u32);

    Effect::new(move |_| {
        let query = query(preset.get(), &from.get(), &to.get(), group.get());
        let request = latest_request.get_value() + 1;
        latest_request.set_value(request);
        spawn_local(async move {
            let result = api::fetch_stats(&query).await;
            if latest_request.get_value() != request {
                return;
            }
            match result {
                Ok(data) => {
                    error.set(None);
                    report.set(Some(data));
                }
                Err(message) => error.set(Some(message)),
            }
        });
    });

    let last_30_days =
        move || preset.get().is_none() && from.get().is_empty() && to.get().is_empty();
    let date_input = move |id: &'static str, label: &'static str, value: RwSignal<String>| {
        view! {
            <div class="field">
                <label for=id>{label}</label>
                <input
                    id=id
                    type="date"
                    prop:value=move || value.get()
                    on:change=move |ev| {
                        preset.set(None);
                        value.set(event_target_value(&ev));
                    }
                />
            </div>
        }
    };

    view! {
        <section class="panel-header">
            <h2>"Estadísticas"</h2>
        </section>
        <div class="card stats-filters">
            <div class="stats-presets">
                <button
                    class="stats-preset"
                    class:active=last_30_days
                    on:click=move |_| {
                        preset.set(None);
                        from.set(String::new());
                        to.set(String::new());
                    }
                >
                    "Últimos 30 días"
                </button>
                {PRESETS
                    .map(|(name, label)| view! {
                        <button
                            class="stats-preset"
                            class:active=move || preset.get() == Some(name)
                            on:click=move |_| {
                                from.set(String::new());
                                to.set(String::new());
                                preset.set(Some(name));
                            }
                        >
                            {label}
                        </button>
                    })
                    .collect_view()}
            </div>
            <div class="stats-range">
                {date_input("stats-from", "Desde", from)}
                {date_input("stats-to", "Hasta", to)}
                <div class="field">
                    <label for="stats-group">"Agrupar por"</label>
                    <select
                        id="stats-group"
                        on:change=move |ev| {
                            let value = event_target_value(&ev);
                            if let Some((name, _)) = GROUPS.iter().find(|(name, _)| *name == value) {
                                group.set(name);
                            }
                        }
                    >
                        {GROUPS
                            .map(|(name, label)| view! {
                                <option value=name selected=move || group.get() == name>{label}</option>
                            })
                            .collect_view()}
                    </select>
                </div>
            </div>
        </div>
        {move || error.get().map(|message| view! { <p class="message error">{message}</p> })}
        {move || match report.get() {
            None => view! { <p class="empty">"Cargando estadísticas..."</p> }.into_any(),
            Some(report) => view! { <StatsContent report=report /> }.into_any(),
        }}
    }
}

fn stat(label: &'static str, value: String) -> impl IntoView {
    view! {
        <div class="stat">
            <span class="stat-value">{value}</span>
            <span class="stat-label">{label}</span>
        </div>
    }
}

fn bars(title: &'static str, items: Vec<(String, i64)>) -> impl IntoView {
    let max = items
        .iter()
        .map(|(_, count)| *count)
        .max()
        .unwrap_or(0)
        .max(1);
    view! {
        <section class="card stats-section">
            <h3>{title}</h3>
            {if items.is_empty() {
                view! { <p class="empty">"Sin trabajos realizados en el período."</p> }.into_any()
            } else {
                view! {
                    <ul class="stats-bars">
                        {items
                            .into_iter()
                            .map(|(label, count)| {
                                let width = format!("width: {}%", count as f64 / max as f64 * 100.0);
                                view! {
                                    <li>
                                        <span class="stats-bar-label">{label}</span>
                                        <span class="stats-bar"><span class="stats-bar-fill" style=width></span></span>
                                        <span class="stats-bar-count">{count}</span>
                                    </li>
                                }
                            })
                            .collect_view()}
                    </ul>
                }
                .into_any()
            }}
        </section>
    }
}

#[component]
fn StatsContent(report: StatsReport) -> impl IntoView {
    let prints = report.prints;
    let requests = report.requests;
    let material = report.material;

    view! {
        <p class="stats-period">
            {format!("Del {} al {}", period_label(&report.from), period_label(&report.to))}
        </p>

        <section class="card stats-section">
            <h3>"Impresiones"</h3>
            <div class="stats-grid">
                {stat("Impresiones", prints.total.to_string())}
                {stat("Éxito", optional(prints.success_rate, percent))}
                {stat("Fallas", prints.failures.to_string())}
                {stat("Reimpresiones", prints.reprints.to_string())}
                {stat("Horas de uso", hours(prints.total_hours))}
                {stat("Horas en fallas", hours(prints.failed_hours))}
                {stat("Duración promedio", optional(prints.average_minutes, duration))}
                {stat("Espera promedio", optional(prints.average_wait_minutes, duration))}
                {stat("Desvío sobre lo planificado", optional(prints.average_deviation_minutes, duration))}
            </div>
        </section>

        <section class="card stats-section">
            <h3>"Solicitudes recibidas"</h3>
            <div class="stats-grid">
                {stat("Solicitudes", requests.received.to_string())}
                {stat("Aprobadas", requests.approved.to_string())}
                {stat("Rechazadas", requests.rejected.to_string())}
                {stat("Solicitudes canceladas", requests.requests_cancelled.to_string())}
                {stat("Piezas", requests.pieces.to_string())}
                {stat("Terminadas", requests.finished.to_string())}
                {stat("Piezas canceladas", requests.cancelled.to_string())}
                {stat("Pendientes", requests.pending.to_string())}
            </div>
        </section>

        <section class="card stats-section">
            <h3>"Impresoras"</h3>
            <div class="stats-table-wrap">
                <table class="stats-table">
                    <thead>
                        <tr>
                            <th>"Impresora"</th>
                            <th>"Impresiones"</th>
                            <th>"Fallas"</th>
                            <th>"Uso"</th>
                            <th>"Ocupación"</th>
                            <th>"Filamento"</th>
                        </tr>
                    </thead>
                    <tbody>
                        {report
                            .printers
                            .into_iter()
                            .map(|printer| {
                                let occupancy = printer.occupancy.unwrap_or(0.0).min(1.0);
                                let width = format!("width: {}%", occupancy * 100.0);
                                view! {
                                    <tr>
                                        <td>{printer.name}</td>
                                        <td>{printer.prints}</td>
                                        <td>{printer.failures}</td>
                                        <td>
                                            {format!(
                                                "{} de {}",
                                                hours(printer.used_hours),
                                                hours(printer.available_hours),
                                            )}
                                        </td>
                                        <td class="stats-occupancy">
                                            <span class="stats-bar"><span class="stats-bar-fill" style=width></span></span>
                                            {optional(printer.occupancy, percent)}
                                        </td>
                                        <td>{grams(printer.filament_grams)}</td>
                                    </tr>
                                }
                            })
                            .collect_view()}
                    </tbody>
                </table>
            </div>
        </section>

        <section class="card stats-section">
            <h3>"Material"</h3>
            <div class="stats-grid">
                {stat("Filamento usado", grams(material.filament_grams))}
                {stat("En piezas terminadas", grams(material.produced_grams))}
                {stat("En impresiones fallidas", grams(material.wasted_grams))}
            </div>
            {(material.prints_without_data > 0).then(|| view! {
                <p class="stats-note">
                    {format!(
                        "{} impresiones no tenían el dato de filamento en su G-code y no se cuentan.",
                        material.prints_without_data,
                    )}
                </p>
            })}
        </section>

        {bars(
            "Trabajos realizados por período",
            report.per_period.into_iter().map(|(label, count)| (period_label(&label), count)).collect(),
        )}
        {bars(
            "Trabajos realizados por tipo de usuario",
            report.by_user_type.into_iter().map(|(user_type, count)| (user_type_label(&user_type), count)).collect(),
        )}
        {bars("Trabajos realizados por material", report.by_material)}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_query() {
        assert_eq!(query(None, "", "", "day"), "group=day");
        assert_eq!(
            query(Some("month"), "2026-01-01", "", "week"),
            "group=week&period=month"
        );
        assert_eq!(
            query(None, "2026-01-01", "2026-01-31", "month"),
            "group=month&from=2026-01-01&to=2026-01-31"
        );
        assert_eq!(
            query(None, "", "2026-01-31", "day"),
            "group=day&to=2026-01-31"
        );
    }

    #[test]
    fn test_user_type_label() {
        assert_eq!(user_type_label("fiuba"), "FIUBA");
        assert_eq!(user_type_label("external"), "Externo");
    }
}
