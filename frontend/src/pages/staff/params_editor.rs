use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api::{self, PrintParamsForm};
use crate::params::{ChoiceOptions, MATERIAL_OPTIONS, QUALITY_OPTIONS, SUPPORT_OPTIONS};

#[derive(Clone, Copy)]
enum ParamKind {
    Choice(&'static [(&'static str, &'static str)]),
    Text {
        placeholder: &'static str,
    },
}

struct ParamDef {
    key: &'static str,
    label: &'static str,
    kind: ParamKind,
}

pub const PARAMETER_COUNT: usize = 4;

const PARAMS: [ParamDef; PARAMETER_COUNT] = [
    ParamDef {
        key: "quality",
        label: "Configuración rápida",
        kind: ParamKind::Choice(QUALITY_OPTIONS),
    },
    ParamDef {
        key: "material",
        label: "Material",
        kind: ParamKind::Choice(MATERIAL_OPTIONS),
    },
    ParamDef {
        key: "supports",
        label: "Soportes",
        kind: ParamKind::Choice(SUPPORT_OPTIONS),
    },
    ParamDef {
        key: "orientation",
        label: "Orientación",
        kind: ParamKind::Text {
            placeholder: "Ej.: cara plana hacia abajo",
        },
    },
];

fn raw_value(parameters: &api::PrintParams, key: &str) -> String {
    match key {
        "quality" => parameters.quality.clone(),
        "material" => parameters.material.clone(),
        "supports" => parameters
            .supports
            .map(|yes| if yes { "si" } else { "no" }.to_string()),
        "orientation" => parameters.orientation.clone(),
        _ => None,
    }
    .unwrap_or_default()
}

fn display_value(def: &ParamDef, raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    match def.kind {
        ParamKind::Choice(options) => options
            .iter()
            .find(|(option, _)| *option == raw)
            .map_or(raw.to_string(), |(_, label)| label.to_string()),
        ParamKind::Text { .. } => raw.to_string(),
    }
}

pub fn filled_count(parameters: &api::PrintParams) -> usize {
    PARAMS
        .iter()
        .filter(|def| !raw_value(parameters, def.key).is_empty())
        .count()
}

fn params_form(values: &[(&str, String)]) -> PrintParamsForm {
    let mut form = PrintParamsForm::default();
    for (key, value) in values {
        let field = match *key {
            "quality" => &mut form.quality,
            "material" => &mut form.material,
            "supports" => &mut form.supports,
            "orientation" => &mut form.orientation,
            _ => continue,
        };
        *field = value.clone();
    }
    form
}

/// Los parámetros de una solicitud: a la izquierda, en gris, lo que pidió el solicitante
/// (no se modifica); a la derecha, el ajuste del laboratorio. "Editar" abre un campo al
/// lado de cada uno y "Guardar" guarda todos juntos, pisando el ajuste anterior.
#[component]
pub fn ParamsEditor(
    print_request_id: i64,
    requested: api::PrintParams,
    updated: RwSignal<api::PrintParams>,
    locked: bool,
    /// Se llama después de guardar: si el cambio afecta al slicer, el backend vuelve a
    /// generar los G-code y la lista tiene que recargarse para mostrarlo.
    on_saved: Callback<()>,
) -> impl IntoView {
    let editing = RwSignal::new(false);
    let saving = RwSignal::new(false);
    let saved = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let drafts: [RwSignal<String>; PARAMETER_COUNT] =
        std::array::from_fn(|_| RwSignal::new(String::new()));
    let quality_draft = drafts[0];
    let supports_draft = drafts[2];

    Effect::new(move || {
        if editing.get() && quality_draft.get() == "vase" && !supports_draft.get_untracked().is_empty() {
            supports_draft.set(String::new());
        }
    });

    let show_updated = move || editing.get() || updated.with(|updated| filled_count(updated) > 0);

    let start_edit = move |_| {
        updated.with_untracked(|updated| {
            for (def, draft) in PARAMS.iter().zip(drafts) {
                draft.set(raw_value(updated, def.key));
            }
        });
        saved.set(false);
        error.set(None);
        editing.set(true);
    };
    let cancel = move |_| {
        editing.set(false);
        error.set(None);
    };
    let save = move |_| {
        let values: Vec<(&str, String)> = PARAMS
            .iter()
            .zip(drafts)
            .map(|(def, draft)| (def.key, draft.get_untracked()))
            .collect();
        let form = params_form(&values);
        saving.set(true);
        error.set(None);
        spawn_local(async move {
            match api::update_parameters(print_request_id, &form).await {
                Ok(new_values) => {
                    updated.set(new_values);
                    editing.set(false);
                    saved.set(true);
                    on_saved.run(());
                }
                Err(message) => {
                    error.set(Some(format!("No se guardaron los cambios: {}", message)))
                }
            }
            saving.set(false);
        });
    };

    let rows = PARAMS
        .iter()
        .zip(drafts)
        .map(|(def, draft)| {
            let id = format!("param-{}-{}", print_request_id, def.key);
            let requested_text = display_value(def, &raw_value(&requested, def.key));
            let input_id = id.clone();
            let updated_cell = move || {
                if !show_updated() {
                    return None;
                }
                if !editing.get() {
                    let text = updated.with(|updated| display_value(def, &raw_value(updated, def.key)));
                    let empty = text.is_empty();
                    return Some(view! {
                        <div class="param-value param-updated" class:param-empty=empty>{text}</div>
                    }
                    .into_any());
                }
                let id = input_id.clone();
                let is_supports = def.key == "supports";
                Some(match def.kind {
                    ParamKind::Choice(options) => view! {
                        <select
                            id=id
                            class="param-input"
                            disabled=move || is_supports && quality_draft.get() == "vase"
                            on:change=move |ev| draft.set(event_target_value(&ev))
                        >
                            <ChoiceOptions options=options value=draft />
                        </select>
                    }
                    .into_any(),
                    ParamKind::Text { placeholder } => view! {
                        <input
                            id=id
                            class="param-input"
                            type="text"
                            maxlength="200"
                            placeholder=placeholder
                            prop:value=move || draft.get()
                            on:input=move |ev| draft.set(event_target_value(&ev))
                        />
                    }
                    .into_any(),
                })
            };
            view! {
                <label class="param-label" for=id>{def.label}</label>
                <div class="param-value param-requested" title="Lo que pidió el solicitante (no se modifica)">
                    {requested_text}
                </div>
                {updated_cell}
            }
        })
        .collect_view();

    view! {
        <div class="params-box">
            <div class="params-toolbar">
                {locked.then(|| view! {
                    <small class="params-locked">"No se puede editar: una pieza ya se está imprimiendo."</small>
                })}
                {move || (saved.get() && !editing.get()).then(|| view! {
                    <small class="params-saved">"Cambios guardados"</small>
                })}
                {move || (!editing.get()).then(|| view! {
                    <button class="params-edit" type="button" disabled=locked on:click=start_edit>
                        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                            stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                            <path d="M12 20h9"></path>
                            <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"></path>
                        </svg>
                        "Editar"
                    </button>
                })}
            </div>

            <div class="params-grid" class:with-updated=show_updated>
                <span class="params-heading">"Parámetro"</span>
                <span class="params-heading">"Lo que pidió el solicitante"</span>
                {move || show_updated().then(|| view! {
                    <span class="params-heading params-heading-updated">"Ajuste del laboratorio"</span>
                })}
                {rows}
            </div>

            {move || error.get().map(|message| view! { <p class="message error">{message}</p> })}

            {move || editing.get().then(|| view! {
                <div class="params-actions">
                    <button class="params-cancel" type="button" on:click=cancel>"Cancelar"</button>
                    <button class="params-save" type="button" disabled=move || saving.get() on:click=save>
                        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                            stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                            <path d="M20 6 9 17l-5-5"></path>
                        </svg>
                        {move || if saving.get() { "Guardando..." } else { "Guardar" }}
                    </button>
                </div>
            })}

            <p class="params-note">
                "Al imprimir se usa el ajuste del laboratorio; si un parámetro no tiene ajuste, se usa el del solicitante."
            </p>
        </div>
    }
}
