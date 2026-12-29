mod emails;
mod operators;
mod params_editor;
mod requesters;
mod requests;
mod stats;

use leptos::prelude::*;
use leptos::task::spawn_local;

use super::BackLink;
use crate::api::{self, Role, StaffUser};
use crate::components::agenda::PrinterAgenda;
use emails::EmailsPanel;
use operators::{AccountPanel, OperatorsPanel};
use requests::RequestList;
use stats::StatsPanel;

#[derive(Clone, Copy, PartialEq)]
enum StaffTab {
    Agenda,
    Requests,
    Stats,
    Emails,
    Operators,
    Account,
}

#[component]
pub fn StaffPage(
    session: RwSignal<Option<StaffUser>>,
    checking_session: RwSignal<bool>,
) -> impl IntoView {
    let wide = RwSignal::new(false);

    view! {
        <main class="staff w-full max-w-none px-4 md:px-8">
            <div
                class="staff-content"
                class:narrow=move || session.get().is_none()
                class:wide=move || session.get().is_some() && wide.get()
            >
                <BackLink />
                {move || {
                    if checking_session.get() {
                        return view! { <p class="empty">"Cargando..."</p> }.into_any();
                    }
                    match session.get() {
                        Some(user) => {
                            view! { <StaffArea user=user session=session wide=wide /> }.into_any()
                        }
                        None => view! { <LoginForm session=session /> }.into_any(),
                    }
                }}
            </div>
        </main>
    }
}

#[component]
fn StaffArea(
    user: StaffUser,
    session: RwSignal<Option<StaffUser>>,
    wide: RwSignal<bool>,
) -> impl IntoView {
    let tab = RwSignal::new(StaffTab::Agenda);
    let is_superadmin = user.role == Role::Superadmin;

    Effect::new(move |_| wide.set(tab.get() == StaffTab::Agenda));

    let on_logout = move |_| {
        spawn_local(async move {
            api::logout().await;
            session.set(None);
        });
    };

    let tab_button = move |target: StaffTab, label: &'static str| {
        view! {
            <button
                class="tab"
                class:active=move || tab.get() == target
                on:click=move |_| tab.set(target)
            >
                {label}
            </button>
        }
    };

    view! {
        <section class="intro staff-header">
            <h1>{format!("Hola, {}", user.first_name)}</h1>
            <button class="link-button" on:click=on_logout>
                "Cerrar sesión"
            </button>
        </section>
        <nav class="tabs">
            {tab_button(StaffTab::Agenda, "Agenda de impresoras")}
            {tab_button(StaffTab::Requests, "Solicitudes")}
            {tab_button(StaffTab::Stats, "Estadísticas")}
            {tab_button(StaffTab::Emails, "Correos")}
            {is_superadmin.then(|| tab_button(StaffTab::Operators, "Operadores"))}
            {tab_button(StaffTab::Account, "Mi cuenta")}
        </nav>
        {move || match tab.get() {
            StaffTab::Agenda => view! { <PrinterAgenda /> }.into_any(),
            StaffTab::Emails => view! { <EmailsPanel /> }.into_any(),
            StaffTab::Operators if is_superadmin => view! { <OperatorsPanel /> }.into_any(),
            StaffTab::Stats => view! { <StatsPanel /> }.into_any(),
            StaffTab::Account => view! { <AccountPanel user=user.clone() /> }.into_any(),
            StaffTab::Requests | StaffTab::Operators => view! { <RequestList /> }.into_any(),
        }}
    }
}

#[component]
fn LoginForm(session: RwSignal<Option<StaffUser>>) -> impl IntoView {
    let login = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let sending = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let expired = api::take_session_expired();

    let on_submit = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        error.set(None);
        sending.set(true);

        spawn_local(async move {
            match api::login(&login.get_untracked(), &password.get_untracked()).await {
                Ok(user) => session.set(Some(user)),
                Err(message) => {
                    error.set(Some(message));
                    password.set(String::new());
                }
            }
            sending.set(false);
        });
    };

    view! {
        <section class="intro">
            <h1>"Acceso del laboratorio"</h1>
            <p>"Solo para el personal del laboratorio."</p>
        </section>
        <form class="card login" on:submit=on_submit>
            {expired.then(|| view! {
                <p class="message error">"Tu sesión venció. Ingresá de nuevo."</p>
            })}
            <div class="field">
                <label for="login">"Usuario o email"</label>
                <input id="login" type="text" required autocomplete="username" bind:value=login />
            </div>
            <div class="field">
                <label for="password">"Contraseña"</label>
                <input
                    id="password"
                    type="password"
                    required
                    autocomplete="current-password"
                    bind:value=password
                />
            </div>
            {move || error.get().map(|message| view! { <p class="message error">{message}</p> })}
            <button class="button" type="submit" disabled=move || sending.get()>
                {move || if sending.get() { "Ingresando..." } else { "Ingresar" }}
            </button>
        </form>
    }
}
