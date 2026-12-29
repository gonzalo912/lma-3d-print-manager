use leptos::prelude::*;

use super::icons::{CircleCheckIcon, CircleExclamationIcon};
use super::types::{ToastKind, ToastNotification};

#[component]
pub fn ToastContainer(toasts: Signal<Vec<ToastNotification>>) -> impl IntoView {
    view! {
        <div class="fixed top-20 right-5 z-50 space-y-2 pointer-events-none">
            {move || {
                toasts
                    .get()
                    .into_iter()
                    .map(|toast| {
                        let bg_color = match toast.kind {
                            ToastKind::Success => "bg-emerald-600",
                            ToastKind::Error => "bg-rose-600",
                        };
                        let icon_view = match toast.kind {
                            ToastKind::Success => view! { <CircleCheckIcon /> }.into_any(),
                            ToastKind::Error => view! { <CircleExclamationIcon /> }.into_any(),
                        };
                        view! {
                            <div class=format!(
                                "{} text-white text-xs font-semibold px-4 py-2.5 rounded-xl shadow-lg border border-white/10 flex items-center gap-2 toast-anim pointer-events-auto",
                                bg_color,
                            )>
                                {icon_view}
                                <span>{toast.message}</span>
                            </div>
                        }
                    })
                    .collect_view()
            }}
        </div>
    }
}
