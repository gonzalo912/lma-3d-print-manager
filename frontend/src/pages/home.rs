use leptos::prelude::*;

use super::{FORM_HASH, STATUS_HASH};

#[component]
pub fn Home() -> impl IntoView {
    view! {
        <section class="hero">
            <div class="hero-inner">
                <div class="hero-text">
                    <span class="eyebrow">"Impresión 3D en la facultad"</span>
                    <h1>"¿Tenés una idea? " <span class="accent">"La imprimimos."</span></h1>
                    <p class="lead">
                        "El laboratorio imprime piezas para estudiantes, docentes e investigadores "
                        "de FIUBA: prototipos, repuestos, maquetas y piezas para tus trabajos "
                        "prácticos o proyectos. Subí tu modelo y nosotros nos encargamos del resto."
                    </p>
                    <div class="hero-actions">
                        <a class="button button-large" href=FORM_HASH>"Solicitar impresión"</a>
                        <a class="button button-light button-outline button-large" href=STATUS_HASH>
                            "Consultar estado de mi solicitud"
                        </a>
                    </div>
                </div>
                <PrinterIllustration />
            </div>
        </section>

        <section class="steps">
            <h2>"¿Cómo funciona?"</h2>
            <div class="steps-grid">
                <article class="step">
                    <span class="step-number">"1"</span>
                    <h3>"Mandá tu modelo"</h3>
                    <p>"Completá el formulario con tus datos, contanos qué necesitás y subí el archivo STL."</p>
                </article>
                <article class="step">
                    <span class="step-number">"2"</span>
                    <h3>"Lo imprimimos"</h3>
                    <p>"El laboratorio revisa el modelo, lo prepara y lo imprime. Te escribimos si hace falta algún ajuste."</p>
                </article>
                <article class="step">
                    <span class="step-number">"3"</span>
                    <h3>"Retirás tu pieza"</h3>
                    <p>"Cuando esté lista te avisamos por email para que la pases a buscar por el laboratorio."</p>
                </article>
            </div>
        </section>

        <section class="cta-band">
            <h2>"¿Listo para imprimir?"</h2>
            <a class="button button-light button-large" href=FORM_HASH>"Solicitar impresión"</a>
        </section>
    }
}

/// Dibujo de una impresora armando una pieza capa por capa (la animación está en el CSS).
#[component]
fn PrinterIllustration() -> impl IntoView {
    let layers = (0..10)
        .map(|index| {
            let height = f64::from(index) / 9.0;
            let width = 70.0 + 40.0 * (height * std::f64::consts::PI).sin() + 20.0 * height;
            let y = 246.0 - 14.0 * f64::from(index);
            let class = if index % 2 == 0 {
                "layer"
            } else {
                "layer layer-alt"
            };
            view! { <rect class=class x=160.0 - width / 2.0 y=y width=width height="12" rx="4" /> }
        })
        .collect_view();

    view! {
        <svg class="printer" viewBox="0 0 320 300" role="img" aria-label="Impresora 3D imprimiendo una pieza">
            <defs>
                <clipPath id="printed">
                    <rect class="printed-area" x="0" y="120" width="320" height="140" />
                </clipPath>
            </defs>
            <circle class="backdrop" cx="160" cy="150" r="148" />
            <rect class="frame" x="30" y="30" width="12" height="244" rx="4" />
            <rect class="frame" x="278" y="30" width="12" height="244" rx="4" />
            <rect class="frame" x="30" y="24" width="260" height="14" rx="5" />
            <rect class="bed" x="56" y="260" width="208" height="12" rx="4" />
            <g class="piece" clip-path="url(#printed)">{layers}</g>
            <g class="gantry">
                <rect class="frame" x="36" y="94" width="248" height="8" rx="4" />
                <g class="carriage">
                    <rect class="head" x="140" y="84" width="40" height="28" rx="6" />
                    <path class="nozzle" d="M152 112 h16 l-5 10 h-6 z" />
                </g>
            </g>
        </svg>
    }
}
