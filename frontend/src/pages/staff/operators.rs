//! Pestañas "Operadores" (solo el superadmin) y "Mi cuenta" de la página del laboratorio.

use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api::{self, EmailSenderMode, EmailSettings, OperatorForm, Role, StaffUser};

const MIN_PASSWORD: usize = 12;

/// Qué formulario de operador está abierto. Se abre uno solo a la vez.
#[derive(Clone, Copy, PartialEq)]
enum Editing {
    None,
    New,
    Existing(i64),
}

#[component]
pub fn OperatorsPanel() -> impl IntoView {
    // None mientras llega la primera respuesta.
    let operators = RwSignal::new(None::<Vec<StaffUser>>);
    let error = RwSignal::new(None::<String>);
    let editing = RwSignal::new(Editing::None);

    load_operators(operators, error);

    view! {
        <section class="panel-header">
            <h2>"Operadores"</h2>
            <button
                class="button button-small"
                disabled=move || editing.get() == Editing::New
                on:click=move |_| editing.set(Editing::New)
            >
                "Nuevo operador"
            </button>
        </section>
        {move || (editing.get() == Editing::New).then(|| view! {
            <OperatorEditor operator=None editing=editing operators=operators list_error=error />
        })}
        {move || error.get().map(|message| view! { <p class="message error">{message}</p> })}
        {move || match operators.get() {
            None => view! { <p class="empty">"Cargando operadores..."</p> }.into_any(),
            Some(list) if list.is_empty() => {
                view! { <p class="empty">"Todavía no hay operadores."</p> }.into_any()
            }
            Some(list) => view! {
                <div class="request-list">
                    {list
                        .into_iter()
                        .map(|operator| view! {
                            <OperatorCard
                                operator=operator
                                editing=editing
                                operators=operators
                                error=error
                            />
                        })
                        .collect_view()}
                </div>
            }
            .into_any(),
        }}
        <EmailSettingsCard />
    }
}

#[component]
fn EmailSettingsCard() -> impl IntoView {
    let settings = RwSignal::new(None::<EmailSettings>);
    let selected = RwSignal::new(EmailSenderMode::Global);
    let load_error = RwSignal::new(None::<String>);
    let save_error = RwSignal::new(None::<String>);
    let saved = RwSignal::new(false);
    let sending = RwSignal::new(false);

    spawn_local(async move {
        match api::get_email_settings().await {
            Ok(data) => {
                selected.set(data.sender_mode);
                settings.set(Some(data));
            }
            Err(message) => load_error.set(Some(message)),
        }
    });

    let on_submit = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        save_error.set(None);
        saved.set(false);
        sending.set(true);
        let mode = selected.get_untracked();

        spawn_local(async move {
            match api::update_email_settings(mode).await {
                Ok(data) => {
                    selected.set(data.sender_mode);
                    settings.set(Some(data));
                    saved.set(true);
                }
                Err(message) => save_error.set(Some(message)),
            }
            sending.set(false);
        });
    };

    view! {
        <section class="card email-settings">
            <h2>"Remitente de correos"</h2>
            <p class="params-help">
                "Elegí qué dirección aparece como remitente en los avisos de inicio y finalización. \
                 El aviso de solicitud recibida siempre se envía desde el correo del laboratorio."
            </p>
            {move || load_error.get().map(|message| view! { <p class="message error">{message}</p> })}
            {move || settings.get().map(|data| {
                let global_label = format!("Correo único del laboratorio ({})", data.global_from);
                view! {
                    <form on:submit=on_submit>
                        <div class="radio-list">
                            <label class="radio-option">
                                <input
                                    type="radio"
                                    name="email-sender-mode"
                                    checked=move || selected.get() == EmailSenderMode::Global
                                    on:change=move |_| {
                                        selected.set(EmailSenderMode::Global);
                                        saved.set(false);
                                    }
                                />
                                <span>
                                    <strong>{global_label}</strong>
                                    <small>"Todos los correos salen desde la cuenta general configurada en el servidor."</small>
                                </span>
                            </label>
                            <label class="radio-option">
                                <input
                                    type="radio"
                                    name="email-sender-mode"
                                    checked=move || selected.get() == EmailSenderMode::Operator
                                    on:change=move |_| {
                                        selected.set(EmailSenderMode::Operator);
                                        saved.set(false);
                                    }
                                />
                                <span>
                                    <strong>"Responder al operador que aprobó la solicitud"</strong>
                                    <small>"Los avisos salen desde el correo del laboratorio y dirigen las respuestas (Reply-To) al email del operador que aprobó el pedido."</small>
                                </span>
                            </label>
                        </div>
                        {move || save_error.get().map(|message| view! { <p class="message error">{message}</p> })}
                        {move || saved.get().then(|| view! {
                            <p class="message success">"Configuración de correos actualizada."</p>
                        })}
                        <div class="form-actions">
                            <button class="button" type="submit" disabled=move || sending.get()>
                                {move || if sending.get() { "Guardando..." } else { "Guardar configuración" }}
                            </button>
                        </div>
                    </form>
                }
            })}
        </section>
    }
}

/// Pide la lista otra vez. Se usa al abrir la pestaña y después de cada cambio,
/// así lo que se ve es siempre lo que quedó guardado.
fn load_operators(operators: RwSignal<Option<Vec<StaffUser>>>, error: RwSignal<Option<String>>) {
    spawn_local(async move {
        match api::list_operators().await {
            Ok(list) => {
                error.set(None);
                operators.set(Some(list));
            }
            Err(message) => error.set(Some(message)),
        }
    });
}

#[component]
fn OperatorCard(
    operator: StaffUser,
    editing: RwSignal<Editing>,
    operators: RwSignal<Option<Vec<StaffUser>>>,
    error: RwSignal<Option<String>>,
) -> impl IntoView {
    let id = operator.id;
    move || {
        if editing.get() == Editing::Existing(id) {
            view! {
                <OperatorEditor
                    operator=Some(operator.clone())
                    editing=editing
                    operators=operators
                    list_error=error
                />
            }
            .into_any()
        } else {
            view! {
                <OperatorSummary
                    operator=operator.clone()
                    editing=editing
                    operators=operators
                    error=error
                />
            }
            .into_any()
        }
    }
}

#[component]
fn OperatorSummary(
    operator: StaffUser,
    editing: RwSignal<Editing>,
    operators: RwSignal<Option<Vec<StaffUser>>>,
    error: RwSignal<Option<String>>,
) -> impl IntoView {
    let id = operator.id;
    let active = operator.active;
    let name = full_name(&operator);

    let on_toggle = move |_| {
        if active
            && !confirm(&format!(
                "¿Deshabilitar a {}? Se le van a cerrar las sesiones abiertas.",
                name
            ))
        {
            return;
        }
        spawn_local(async move {
            match api::set_operator_active(id, !active).await {
                Ok(_) => load_operators(operators, error),
                Err(message) => error.set(Some(message)),
            }
        });
    };

    view! {
        <article class="card operator-card" class:inactive=!active>
            <div class="operator-info">
                <h3>{full_name(&operator)}</h3>
                <div class="request-meta">
                    {operator.username.map(|username| format!("@{} · ", username))}
                    {operator.email}
                </div>
            </div>
            <span class="badge" class:badge-off=!active>
                {if active { "Habilitado" } else { "Deshabilitado" }}
            </span>
            <div class="operator-actions">
                <button class="link-button" on:click=move |_| editing.set(Editing::Existing(id))>
                    "Editar"
                </button>
                <button class="link-button" on:click=on_toggle>
                    {if active { "Deshabilitar" } else { "Habilitar" }}
                </button>
            </div>
        </article>
    }
}

/// Formulario de alta (`operator` en None) o de edición de un operador.
#[component]
fn OperatorEditor(
    operator: Option<StaffUser>,
    editing: RwSignal<Editing>,
    operators: RwSignal<Option<Vec<StaffUser>>>,
    list_error: RwSignal<Option<String>>,
) -> impl IntoView {
    let id = operator.as_ref().map(|operator| operator.id);
    let is_new = id.is_none();

    let username = RwSignal::new(
        operator
            .as_ref()
            .and_then(|operator| operator.username.clone())
            .unwrap_or_default(),
    );
    let email = RwSignal::new(
        operator
            .as_ref()
            .map(|o| o.email.clone())
            .unwrap_or_default(),
    );
    let first_name = RwSignal::new(
        operator
            .as_ref()
            .map(|o| o.first_name.clone())
            .unwrap_or_default(),
    );
    let last_name = RwSignal::new(
        operator
            .as_ref()
            .map(|o| o.last_name.clone())
            .unwrap_or_default(),
    );
    let password = RwSignal::new(String::new());

    let sending = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

    let on_submit = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        error.set(None);

        let form = OperatorForm {
            username: username.get_untracked(),
            email: email.get_untracked(),
            first_name: first_name.get_untracked(),
            last_name: last_name.get_untracked(),
            password: password.get_untracked(),
        };
        // En la edición la contraseña vacía significa "no cambiarla".
        if (is_new || !form.password.is_empty()) && form.password.chars().count() < MIN_PASSWORD {
            error.set(Some(format!(
                "La contraseña tiene que tener al menos {} caracteres.",
                MIN_PASSWORD
            )));
            return;
        }

        sending.set(true);
        spawn_local(async move {
            let result = match id {
                None => api::create_operator(&form).await,
                Some(id) => api::update_operator(id, &form).await,
            };
            match result {
                Ok(_) => {
                    editing.set(Editing::None);
                    load_operators(operators, list_error);
                }
                Err(message) => {
                    error.set(Some(message));
                    sending.set(false);
                }
            }
        });
    };

    view! {
        <form class="card operator-form" on:submit=on_submit>
            <h3>{if is_new { "Nuevo operador" } else { "Editar operador" }}</h3>
            <div class="row">
                <div class="field">
                    <label for="op-first-name">"Nombre"</label>
                    <input id="op-first-name" type="text" required bind:value=first_name />
                </div>
                <div class="field">
                    <label for="op-last-name">"Apellido"</label>
                    <input id="op-last-name" type="text" required bind:value=last_name />
                </div>
            </div>
            <div class="row">
                <div class="field">
                    <label for="op-username">"Usuario"</label>
                    <input
                        id="op-username"
                        type="text"
                        required
                        autocomplete="off"
                        placeholder="sin @ ni espacios"
                        bind:value=username
                    />
                </div>
                <div class="field">
                    <label for="op-email">"Email"</label>
                    <input id="op-email" type="email" required autocomplete="off" bind:value=email />
                </div>
            </div>
            <div class="field">
                <label for="op-password">
                    {if is_new { "Contraseña" } else { "Nueva contraseña" }}
                </label>
                // new-password: que el navegador no complete la contraseña del superadmin.
                <input
                    id="op-password"
                    type="password"
                    required=is_new
                    autocomplete="new-password"
                    placeholder=if is_new { "" } else { "Dejala vacía para no cambiarla" }
                    bind:value=password
                />
            </div>
            {move || error.get().map(|message| view! { <p class="message error">{message}</p> })}
            <div class="form-actions">
                <button class="button" type="submit" disabled=move || sending.get()>
                    {move || match (sending.get(), is_new) {
                        (true, _) => "Guardando...",
                        (false, true) => "Crear operador",
                        (false, false) => "Guardar cambios",
                    }}
                </button>
                <button class="link-button" type="button" on:click=move |_| editing.set(Editing::None)>
                    "Cancelar"
                </button>
            </div>
        </form>
    }
}

#[component]
pub fn AccountPanel(user: StaffUser) -> impl IntoView {
    let current = RwSignal::new(String::new());
    let new = RwSignal::new(String::new());
    let confirmation = RwSignal::new(String::new());

    let sending = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let success = RwSignal::new(false);

    let on_submit = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        error.set(None);
        success.set(false);

        if let Some(problem) =
            new_password_problem(&new.get_untracked(), &confirmation.get_untracked())
        {
            error.set(Some(problem));
            return;
        }

        sending.set(true);
        spawn_local(async move {
            match api::change_password(&current.get_untracked(), &new.get_untracked()).await {
                Ok(()) => {
                    success.set(true);
                    current.set(String::new());
                    new.set(String::new());
                    confirmation.set(String::new());
                }
                Err(message) => error.set(Some(message)),
            }
            sending.set(false);
        });
    };

    view! {
        <section class="card account">
            <h2>"Mis datos"</h2>
            <dl class="account-data">
                <dt>"Nombre"</dt>
                <dd>{full_name(&user)}</dd>
                <dt>"Usuario"</dt>
                <dd>{user.username.clone().unwrap_or_else(|| "—".to_string())}</dd>
                <dt>"Email"</dt>
                <dd>{user.email.clone()}</dd>
                <dt>"Rol"</dt>
                <dd>{role_label(user.role)}</dd>
            </dl>
        </section>

        <form class="card account" on:submit=on_submit>
            <h2>"Cambiar contraseña"</h2>
            <div class="field">
                <label for="current-password">"Contraseña actual"</label>
                <input
                    id="current-password"
                    type="password"
                    required
                    autocomplete="current-password"
                    bind:value=current
                />
            </div>
            <div class="row">
                <div class="field">
                    <label for="new-password">"Nueva contraseña"</label>
                    <input
                        id="new-password"
                        type="password"
                        required
                        autocomplete="new-password"
                        bind:value=new
                    />
                </div>
                <div class="field">
                    <label for="confirm-password">"Repetila"</label>
                    <input
                        id="confirm-password"
                        type="password"
                        required
                        autocomplete="new-password"
                        bind:value=confirmation
                    />
                </div>
            </div>
            {move || error.get().map(|message| view! { <p class="message error">{message}</p> })}
            {move || success.get().then(|| view! {
                <p class="message success">
                    "Contraseña actualizada. Se cerraron tus otras sesiones abiertas."
                </p>
            })}
            <button class="button" type="submit" disabled=move || sending.get()>
                {move || if sending.get() { "Guardando..." } else { "Cambiar contraseña" }}
            </button>
        </form>
    }
}

fn full_name(user: &StaffUser) -> String {
    format!("{} {}", user.first_name, user.last_name)
}

fn role_label(role: Role) -> &'static str {
    match role {
        Role::Solicitante => "Solicitante",
        Role::Operador => "Operador",
        Role::Superadmin => "Superadmin",
    }
}

/// El motivo por el que no se puede mandar la contraseña nueva, si hay alguno.
/// El backend vuelve a validar el largo; esto solo evita un viaje de ida y vuelta.
fn new_password_problem(new: &str, confirmation: &str) -> Option<String> {
    if new.chars().count() < MIN_PASSWORD {
        return Some(format!(
            "La contraseña nueva tiene que tener al menos {} caracteres.",
            MIN_PASSWORD
        ));
    }
    if new != confirmation {
        return Some("Las contraseñas nuevas no coinciden.".to_string());
    }
    None
}

fn confirm(message: &str) -> bool {
    web_sys::window()
        .and_then(|window| window.confirm_with_message(message).ok())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_new_password_problem() {
        assert!(new_password_problem("corta", "corta").is_some());
        assert!(new_password_problem("ocho8888", "ocho8888").is_some());
        assert_eq!(
            new_password_problem("nueva-clave-segura", "nueva-clave-segurA"),
            Some("Las contraseñas nuevas no coinciden.".to_string())
        );
        assert_eq!(
            new_password_problem("nueva-clave-segura", "nueva-clave-segura"),
            None
        );
        // Se cuentan caracteres, no bytes: "ñññññññññññ" son 11.
        assert!(new_password_problem("ñññññññññññ", "ñññññññññññ").is_some());
    }

    #[test]
    fn test_full_name_and_role_label() {
        let user = StaffUser {
            id: 1,
            username: Some("jperez".to_string()),
            email: "jperez@fi.uba.ar".to_string(),
            first_name: "Juan".to_string(),
            last_name: "Pérez".to_string(),
            role: Role::Operador,
            active: true,
        };
        assert_eq!(full_name(&user), "Juan Pérez");
        assert_eq!(role_label(user.role), "Operador");
    }
}
