//! Íconos SVG locales para el módulo de agenda (reemplazan la dependencia externa de Font Awesome).

use leptos::prelude::*;

#[component]
pub fn XmarkIcon(#[prop(default = "")] class: &'static str) -> impl IntoView {
    view! {
        <svg class=format!("w-[1em] h-[1em] inline-block shrink-0 {class}") viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M18 6 6 18M6 6l12 12" />
        </svg>
    }
}

#[component]
pub fn SlidersIcon(#[prop(default = "")] class: &'static str) -> impl IntoView {
    view! {
        <svg class=format!("w-[1em] h-[1em] inline-block shrink-0 {class}") viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <line x1="4" x2="4" y1="21" y2="14" />
            <line x1="4" x2="4" y1="10" y2="3" />
            <line x1="12" x2="12" y1="21" y2="12" />
            <line x1="12" x2="12" y1="8" y2="3" />
            <line x1="20" x2="20" y1="21" y2="16" />
            <line x1="20" x2="20" y1="12" y2="3" />
            <line x1="2" x2="6" y1="14" y2="14" />
            <line x1="10" x2="14" y1="8" y2="8" />
            <line x1="18" x2="22" y1="16" y2="16" />
        </svg>
    }
}

#[component]
pub fn TrashCanIcon(#[prop(default = "")] class: &'static str) -> impl IntoView {
    view! {
        <svg class=format!("w-[1em] h-[1em] inline-block shrink-0 {class}") viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M3 6h18" />
            <path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" />
            <path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6" />
            <line x1="10" x2="10" y1="11" y2="17" />
            <line x1="14" x2="14" y1="11" y2="17" />
        </svg>
    }
}

#[component]
pub fn PrintIcon(#[prop(default = "")] class: &'static str) -> impl IntoView {
    view! {
        <svg class=format!("w-[1em] h-[1em] inline-block shrink-0 {class}") viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <polyline points="6 9 6 2 18 2 18 9" />
            <path d="M6 18H4a2 2 0 0 1-2-2v-5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2h-2" />
            <rect width="12" height="8" x="6" y="14" />
        </svg>
    }
}

#[component]
pub fn CircleCheckIcon(#[prop(default = "")] class: &'static str) -> impl IntoView {
    view! {
        <svg class=format!("w-[1em] h-[1em] inline-block shrink-0 {class}") viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <circle cx="12" cy="12" r="10" />
            <path d="m9 12 2 2 4-4" />
        </svg>
    }
}

#[component]
pub fn CircleExclamationIcon(#[prop(default = "")] class: &'static str) -> impl IntoView {
    view! {
        <svg class=format!("w-[1em] h-[1em] inline-block shrink-0 {class}") viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <circle cx="12" cy="12" r="10" />
            <line x1="12" x2="12" y1="8" y2="12" />
            <line x1="12" x2="12.01" y1="16" y2="16" />
        </svg>
    }
}

#[component]
pub fn ChevronLeftIcon(#[prop(default = "")] class: &'static str) -> impl IntoView {
    view! {
        <svg class=format!("w-[1em] h-[1em] inline-block shrink-0 {class}") viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="m15 18-6-6 6-6" />
        </svg>
    }
}

#[component]
pub fn ChevronRightIcon(#[prop(default = "")] class: &'static str) -> impl IntoView {
    view! {
        <svg class=format!("w-[1em] h-[1em] inline-block shrink-0 {class}") viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="m9 18 6-6-6-6" />
        </svg>
    }
}

#[component]
pub fn RotateIcon(#[prop(into)] spinning: Signal<bool>) -> impl IntoView {
    view! {
        <svg
            class=move || {
                format!(
                    "w-[1em] h-[1em] inline-block shrink-0 text-slate-500 {}",
                    if spinning.get() { "animate-spin" } else { "" },
                )
            }
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2.2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
        >
            <path d="M21 12a9 9 0 1 1-2.64-6.36" />
            <polyline points="21 3 21 9 15 9" />
        </svg>
    }
}

#[component]
pub fn PlusIcon(#[prop(default = "")] class: &'static str) -> impl IntoView {
    view! {
        <svg class=format!("w-[1em] h-[1em] inline-block shrink-0 {class}") viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M12 5v14M5 12h14" />
        </svg>
    }
}

#[component]
pub fn GearIcon(#[prop(default = "")] class: &'static str) -> impl IntoView {
    view! {
        <svg class=format!("w-[1em] h-[1em] inline-block shrink-0 {class}") viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <circle cx="12" cy="12" r="3" />
            <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.09a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.09a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z" />
        </svg>
    }
}

#[component]
pub fn CalendarWeekIcon(#[prop(default = "")] class: &'static str) -> impl IntoView {
    view! {
        <svg class=format!("w-[1em] h-[1em] inline-block shrink-0 {class}") viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect width="18" height="18" x="3" y="4" rx="2" ry="2" />
            <line x1="16" x2="16" y1="2" y2="6" />
            <line x1="8" x2="8" y1="2" y2="6" />
            <line x1="3" x2="21" y1="10" y2="10" />
            <path d="M8 14h.01M12 14h.01M16 14h.01M8 18h.01M12 18h.01M16 18h.01" />
        </svg>
    }
}
