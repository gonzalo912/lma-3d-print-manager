mod api;
mod calendar;
mod components;
mod format;
mod json;
mod pages;
mod params;

use leptos::prelude::*;
use leptos::task::spawn_local;

use api::StaffUser;
use pages::{
    GuidePage, Home, Page, RequestPage, RequestStatusPage, STAFF_HASH, StaffPage, current_page,
};

const MAPS_URL: &str = "https://www.google.com/maps/search/?api=1&query=Facultad+de+Ingenier%C3%ADa+UBA+Av.+Paseo+Col%C3%B3n+850+Buenos+Aires";

fn main() {
    leptos::mount::mount_to_body(App);
}

#[component]
fn App() -> impl IntoView {
    let page = RwSignal::new(current_page());
    // Vive en App y no en la página del laboratorio para que la sesión siga abierta
    // si se va al inicio y se vuelve. Al recargar se recupera con la cookie de sesión.
    let session = RwSignal::new(None::<StaffUser>);
    let checking_session = RwSignal::new(true);

    spawn_local(async move {
        session.set(api::current_user().await);
        checking_session.set(false);
    });

    let _ = window_event_listener(leptos::ev::hashchange, move |_| {
        page.set(current_page());
        window().scroll_to_with_x_and_y(0.0, 0.0);
    });
    let transfer_notice = RwSignal::new(None::<String>);
    provide_context(transfer_notice);
    view! {
        <header class="topbar">
            <div class="topbar-inner">
                <div class="lab">
                    <a class="lab-name" href="#">"Laboratorio de Manufactura Aditiva"</a>
                    <a
                        class="location"
                        href=MAPS_URL
                        target="_blank"
                        rel="noopener noreferrer"
                        title="Ver en el mapa"
                    >
                        <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true">
                            <path
                                fill="currentColor"
                                d="M12 2a7 7 0 0 0-7 7c0 5.25 7 13 7 13s7-7.75 7-13a7 7 0 0 0-7-7zm0 9.5A2.5 2.5 0 1 1 12 6.5a2.5 2.5 0 0 1 0 5z"
                            />
                        </svg>
                        "Av. Paseo Colón 850, CABA"
                    </a>
                </div>
                <img class="logo" src="/logo-fiuba.png" alt="FIUBA - Facultad de Ingeniería, UBA" />
            </div>
        </header>

        {move || match page.get() {
            Page::Home => view! { <Home /> }.into_any(),
            Page::Form => view! { <RequestPage /> }.into_any(),
            Page::Staff => view! {
                <StaffPage session=session checking_session=checking_session />
            }
            .into_any(),
            Page::Guide => view! { <GuidePage /> }.into_any(),
            Page::Status => view! { <RequestStatusPage /> }.into_any(),
        }}
        {move || transfer_notice.get().map(|msg| view! {
            <div class="toast-notice" role="status">
                <span>{msg}</span>
                <button type="button" on:click=move |_| transfer_notice.set(None)>"×"</button>
            </div>
            })}

        <footer>
            "Facultad de Ingeniería · Universidad de Buenos Aires"
            <a class="staff-link" href=STAFF_HASH>"Acceso del laboratorio"</a>
        </footer>
    }
}
