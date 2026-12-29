use leptos::prelude::*;
use leptos::task::spawn_local;

use super::BackLink;
use crate::api::{self, RequestProgress};
use crate::format;

#[component]
pub fn RequestStatusPage() -> impl IntoView {
    let ticket = RwSignal::new(String::new());
    let email = RwSignal::new(String::new());
    let searching = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let progress = RwSignal::new(None::<RequestProgress>);

    let on_submit = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        searching.set(true);
        error.set(None);
        progress.set(None);
        spawn_local(async move {
            match api::request_progress(&ticket.get_untracked(), &email.get_untracked()).await {
                Ok(found) => progress.set(Some(found)),
                Err(message) => error.set(Some(message)),
            }
            searching.set(false);
        });
    };

    view! {
        <main>
            <BackLink />
            <section class="intro">
                <h1>"Consultar estado de mi solicitud"</h1>
                <p>
                    "Ingresá el número de ticket y el email que usaste al hacer la solicitud. "
                    "El ticket está en los mails que te mandamos."
                </p>
            </section>

            <aside class="notice mail-reminder">
                <svg
                    class="notice-icon"
                    viewBox="0 0 24 24"
                    width="36"
                    height="36"
                    fill="none"
                    stroke="currentColor"
                    stroke-width="1.6"
                    stroke-linecap="round"
                    stroke-linejoin="round"
                    aria-hidden="true"
                >
                    <rect x="3" y="5" width="18" height="14" rx="2" />
                    <path d="m3 7 9 6 9-6" />
                </svg>
                <p>
                    "Recordá que te van a ir llegando mails con la información a medida que el "
                    "proceso de impresión avance."
                </p>
            </aside>

            <form class="card" on:submit=on_submit>
                <div class="row">
                    <div class="field">
                        <label for="ticket">"Número de ticket"</label>
                        <input id="ticket" type="text" required placeholder="LMA-2026-11-00042" bind:value=ticket />
                    </div>
                    <div class="field">
                        <label for="status-email">"Email"</label>
                        <input
                            id="status-email"
                            type="email"
                            required
                            placeholder="usuario@fi.uba.ar"
                            bind:value=email
                        />
                    </div>
                </div>
                {move || error.get().map(|message| view! {
                    <p class="message error" role="alert">{message}</p>
                })}
                <button class="button" type="submit" disabled=move || searching.get()>
                    {move || if searching.get() { "Consultando..." } else { "Consultar estado" }}
                </button>
            </form>

            <div aria-live="polite">
                {move || progress.get().map(|progress| view! { <ProgressCard progress=progress /> })}
            </div>
        </main>
    }
}

#[component]
fn ProgressCard(progress: RequestProgress) -> impl IntoView {
    let (status_label, status_class) = format::request_status_label(&progress.status);
    let details = match progress.status.as_str() {
        "pendiente" => view! {
            <p>"El laboratorio está evaluando tu solicitud."</p>
            <p>"Te va a llegar un mail cuando la acepten o la rechacen."</p>
        }
        .into_any(),
        "aprobada" => view! {
            <p>"Tu solicitud ya fue aprobada."</p>
            <p>"Próximamente va a comenzar a imprimirse."</p>
        }
        .into_any(),
        "en_ejecucion" => view! {
            <p class="progress-title">"¡Ya se está imprimiendo!"</p>
            <p>
                <strong>
                    {format!(
                        "{} de {} {}",
                        progress.printed,
                        progress.pieces,
                        if progress.pieces == 1 { "pieza impresa" } else { "piezas impresas" },
                    )}
                </strong>
            </p>
            <progress max=progress.pieces value=progress.printed aria-label="Piezas impresas"></progress>
            {progress.ready_date.map(|date| view! {
                <p>
                    <strong>"Fecha estimada en que va a estar lista: "</strong>
                    {format!("alrededor del {}", date)}
                </p>
                <p class="request-meta">
                    "Es una fecha aproximada y puede cambiar según la agenda del laboratorio."
                </p>
            })}
            <p>"Te va a llegar un mail cuando estén listas para retirar."</p>
        }
        .into_any(),
        "finalizada" => view! {
            <p>"Tu pedido está listo para retirar."</p>
            <p>
                "Podés pasar a buscarlo por el Laboratorio de Manufactura Aditiva, "
                <strong>"Av. Paseo Colón 850, CABA"</strong>
                "."
            </p>
        }
        .into_any(),
        "rechazada" => view! { <p>"Tu solicitud no fue aprobada por el laboratorio."</p> }.into_any(),
        "cancelada" => view! {
            <p>"Tu trabajo fue cancelado por el laboratorio y no se va a imprimir."</p>
        }
        .into_any(),
        _ => ().into_any(),
    };

    view! {
        <section class="card progress-card">
            <div class="request-head">
                <h2>{progress.ticket}</h2>
                <span class=format!("request-status {}", status_class)>{status_label}</span>
            </div>
            <p class="request-meta">
                {format!("Solicitada el {}", format::local_date(&progress.created_at))}
            </p>
            {details}
            {progress.rejection_reason.map(|reason| view! {
                <p class="progress-note"><strong>"Motivo: "</strong>{reason}</p>
            })}
            {(!progress.cancelled_text.is_empty()).then(|| view! {
                <p class="progress-note">{progress.cancelled_text}</p>
            })}
        </section>
    }
}
