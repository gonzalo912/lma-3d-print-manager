//! Página de guía que explica cada parámetro de impresión del formulario de solicitud.

use leptos::prelude::*;

struct Param {
    icon: &'static str,
    title: &'static str,
    text: &'static str,
    options: &'static [&'static str],
}

const PARAMS: &[Param] = &[
    Param {
        icon: "⚡",
        title: "Rápido",
        text: "Configuración rápida para prototipos y pruebas donde priorizás el tiempo de impresión.",
        options: &["0,28 mm de capa", "25% relleno rectilíneo", "2 perímetros"],
    },
    Param {
        icon: "🧱",
        title: "Sólido",
        text: "Configuración rápida para piezas completamente macizas por dentro.",
        options: &["0,20 mm de capa", "100% relleno rectilíneo", "2 perímetros"],
    },
    Param {
        icon: "🛡️",
        title: "Resistente",
        text: "Configuración rápida para esfuerzos mecánicos: la resistencia viene de paredes gruesas.",
        options: &["0,20 mm de capa", "3 perímetros", "10% relleno grilla"],
    },
    Param {
        icon: "🏺",
        title: "Modo vaso (Vase)",
        text: "Configuración rápida para piezas huecas de una sola pared espiral continua, sin tapa ni soportes.",
        options: &["0,20 mm de capa", "1 perímetro", "0% relleno", "sin soportes"],
    },
    Param {
        icon: "🧵",
        title: "Material",
        text: "El plástico con el que se imprime la pieza.",
        options: &[
            "PLA · fácil",
            "PETG · resistente",
            "ABS · técnico",
            "TPU · flexible",
        ],
    },
    Param {
        icon: "🏗️",
        title: "Soportes",
        text: "Apoyos para las partes que quedan al aire. Se retiran al terminar (no aplica en Modo vaso).",
        options: &[],
    },
    Param {
        icon: "🧭",
        title: "Orientación",
        text: "Cómo se apoya al imprimir. Cambia la resistencia y el acabado.",
        options: &[],
    },
];

#[component]
pub fn GuidePage() -> impl IntoView {
    view! {
        <main>
            <section class="intro">
                <h1>"Guía de parámetros"</h1>
                <p>
                    "¿No conocés alguno? Dejalo en blanco, cuando llenes el formulario, y marcá "
                    <strong>"\"No conozco los parámetros no completados\""</strong>
                    ": el laboratorio los define por vos."
                </p>
            </section>

            <div class="guide-grid">
                {PARAMS.iter().map(|param| view! {
                    <article class="guide-card">
                        <span class="guide-icon" aria-hidden="true">{param.icon}</span>
                        <h2>{param.title}</h2>
                        <p>{param.text}</p>
                        {(!param.options.is_empty()).then(|| view! {
                            <div class="chips">
                                {param.options.iter().map(|option| view! {
                                    <span class="chip">{*option}</span>
                                }).collect_view()}
                            </div>
                        })}
                    </article>
                }).collect_view()}
            </div>
        </main>
    }
}
