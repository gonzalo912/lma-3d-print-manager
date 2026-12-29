//! Opciones de los parámetros de impresión, compartidas por el formulario del solicitante
//! y el editor del laboratorio.

use leptos::prelude::*;

/// Valores de las listas de parámetros (valor que espera el backend, texto a mostrar).
/// Son los mismos que acepta print_request.rs.
pub const MATERIAL_OPTIONS: &[(&str, &str)] = &[
    ("PLA", "PLA"),
    ("PETG", "PETG"),
    ("ABS", "ABS"),
    ("TPU", "TPU"),
];
pub const QUALITY_OPTIONS: &[(&str, &str)] = &[
    ("rapido", "Rápido (0,28 mm · 25%)"),
    ("solido", "Sólido (0,20 mm · 100%)"),
    ("resistente", "Resistente (3 paredes · 10%)"),
    ("vase", "Modo vaso (Vase)"),
];
pub const SUPPORT_OPTIONS: &[(&str, &str)] = &[("si", "Sí"), ("no", "No")];

#[component]
pub fn ChoiceOptions(
    options: &'static [(&'static str, &'static str)],
    value: RwSignal<String>,
) -> impl IntoView {
    view! {
        <option value="" selected=move || value.get().is_empty()>"Elegir..."</option>
        {options
            .iter()
            .map(|(option, label)| view! {
                <option value=*option selected=move || value.get() == *option>{*label}</option>
            })
            .collect_view()}
    }
}
