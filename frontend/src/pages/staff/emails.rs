use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api::{self, EmailNotification};
use crate::format;

#[component]
pub fn EmailsPanel() -> impl IntoView {
    let notifications = RwSignal::new(None::<Vec<EmailNotification>>);
    let error = RwSignal::new(None::<String>);
    let loading = RwSignal::new(false);

    let reload = move || {
        loading.set(true);
        spawn_local(async move {
            match api::list_notifications().await {
                Ok(list) => {
                    error.set(None);
                    notifications.set(Some(list));
                }
                Err(message) => error.set(Some(message)),
            }
            loading.set(false);
        });
    };

    reload();

    view! {
        <section class="panel-header">
            <h2>"Correos"</h2>
            <button
                class="button button-small"
                disabled=move || loading.get()
                on:click=move |_| reload()
            >
                {move || if loading.get() { "Actualizando..." } else { "Actualizar" }}
            </button>
        </section>
        <p class="params-help">
            "Historial de avisos generados automáticamente al recibir solicitudes, iniciar impresiones y finalizarlas."
        </p>
        {move || error.get().map(|message| view! { <p class="message error">{message}</p> })}
        {move || match notifications.get() {
            None => view! { <p class="empty">"Cargando correos..."</p> }.into_any(),
            Some(list) if list.is_empty() => {
                view! { <p class="empty">"Todavía no se generó ningún correo."</p> }.into_any()
            }
            Some(list) => view! {
                <div class="request-list">
                    {list
                        .into_iter()
                        .map(|item| view! { <EmailCard item=item /> })
                        .collect_view()}
                </div>
            }
            .into_any(),
        }}
    }
}

#[component]
fn EmailCard(item: EmailNotification) -> impl IntoView {
    let (kind_label, kind_class) = match item.kind.as_str() {
        "recibida" => ("Solicitud recibida".to_string(), "email-kind-recibida"),
        "aprobada" => ("Solicitud aprobada".to_string(), "email-kind-aprobada"),
        "rechazada" => ("Solicitud rechazada".to_string(), "email-kind-rechazada"),
        "cancelada" => ("Trabajo cancelado".to_string(), "email-kind-cancelada"),
        "inicio" => ("Inicio de impresión".to_string(), "email-kind-inicio"),
        "listo" => ("Impresión lista".to_string(), "email-kind-listo"),
        other => (other.to_string(), "email-kind-recibida"),
    };
    let is_sent = item.sent_at.is_some();
    let timestamp = item
        .sent_at
        .as_deref()
        .map(|ts| format!("Enviado: {}", format::utc_to_utc_minus_3(ts)))
        .unwrap_or_else(|| {
            format!(
                "En cola desde: {}",
                format::utc_to_utc_minus_3(&item.created_at)
            )
        });
    let from_text = match item.reply_to.as_deref() {
        Some(reply) => format!("{} (responde a {})", item.from, reply),
        None if item.is_operator_sender => format!("{} (operador)", item.from),
        None => item.from,
    };

    view! {
        <article class="card email-card">
            <div class="request-head">
                <div class="email-badges">
                    <span class=format!("email-kind {}", kind_class)>{kind_label}</span>
                    <span class="piece-code">{item.ticket}</span>
                    <span class="request-meta">{item.requester}</span>
                </div>
                <span
                    class="request-status"
                    class:status-done=is_sent
                    class:status-pending=!is_sent
                >
                    {if is_sent { "Enviado" } else { "Pendiente" }}
                </span>
            </div>
            <dl class="email-headers">
                <dt>"De"</dt>
                <dd>{from_text}</dd>
                <dt>"Para"</dt>
                <dd>{item.to}</dd>
                <dt>"Asunto"</dt>
                <dd><strong>{item.subject}</strong></dd>
            </dl>
            <pre class="email-body">{item.body}</pre>
            <p class="request-meta email-time">{timestamp}</p>
        </article>
    }
}
