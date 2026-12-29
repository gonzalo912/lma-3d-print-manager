use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use web_sys::File;

use super::{BackLink, GUIDE_HASH, STATUS_HASH};
use crate::api::{self, PrintParamsForm};
use crate::format;
use crate::params::{ChoiceOptions, MATERIAL_OPTIONS, QUALITY_OPTIONS, SUPPORT_OPTIONS};

/// Los mismos límites que valida el backend (stl_file.rs y model_constants.rs).
const MAX_STL_MB: u32 = 50;
const MAX_COPIES_PER_FILE: u32 = 20;

#[derive(Clone)]
struct ChosenFile {
    file: File,
    copies: u32,
}

#[component]
pub fn RequestPage() -> impl IntoView {
    view! {
        <main>
            <BackLink />
            <section class="intro">
                <h1>"Solicitud de impresión 3D"</h1>
                <p>
                    "Completá tus datos, contanos qué pieza necesitás y adjuntá el modelo en "
                    "formato STL u OBJ. El laboratorio te va a contactar por email."
                </p>
            </section>

            <NewRequestForm />

            <aside class="notice">
                <svg class="notice-icon" viewBox="0 0 48 48" width="44" height="44" aria-hidden="true">
                    <circle cx="24" cy="24" r="21" fill="none" stroke="currentColor" stroke-width="3" />
                    <circle cx="24" cy="24" r="15" fill="none" stroke="currentColor" stroke-width="1.5" opacity="0.5" />
                    <circle cx="24" cy="24" r="10" fill="none" stroke="currentColor" stroke-width="1.5" opacity="0.5" />
                    <circle cx="24" cy="24" r="5" fill="currentColor" />
                </svg>
                <div>
                    <h2>"Sin costo monetario"</h2>
                    <p>
                        "La impresión es gratuita. A cambio, por cada metro de filamento que se use "
                        "en tu pieza, te pedimos que traigas "
                        <strong>"un metro de filamento"</strong>
                        " cuando la vayas a retirar. Así el laboratorio puede seguir imprimiendo para todos."
                    </p>
                </div>
            </aside>
        </main>
    }
}

#[component]
fn NewRequestForm() -> impl IntoView {
    let name = RwSignal::new(String::new());
    let email = RwSignal::new(String::new());
    let description = RwSignal::new(String::new());
    let stl_input = NodeRef::<html::Input>::new();
    let chosen = RwSignal::new_local(Vec::<ChosenFile>::new());

    let material = RwSignal::new(String::new());
    let supports = RwSignal::new(String::new());
    let orientation = RwSignal::new(String::new());
    let quality = RwSignal::new(String::new());
    let params_unknown = RwSignal::new(false);

    // El modo vaso espiral no admite soportes: limpiamos la selección si estaba marcada.
    Effect::new(move || {
        if quality.get() == "vase" && !supports.get_untracked().is_empty() {
            supports.set(String::new());
        }
    });

    let upload_status = RwSignal::new(None::<String>);
    let sending = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let success = RwSignal::new(None::<String>);

    let on_submit = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();

        error.set(None);
        success.set(None);

        let files: Vec<(File, u32)> = chosen
            .get_untracked()
            .into_iter()
            .map(|item| (item.file, item.copies))
            .collect();
        if files.is_empty() {
            error.set(Some("Agregá al menos un modelo 3D.".to_string()));
            return;
        }

        sending.set(true);

        let parameters = PrintParamsForm {
            material: material.get_untracked(),
            supports: supports.get_untracked(),
            orientation: orientation.get_untracked(),
            quality: quality.get_untracked(),
            params_unknown: params_unknown.get_untracked(),
        };

        spawn_local(async move {
            // 1. Inicializar la solicitud y obtener su ID
            let created = match api::init_print_request(
                &name.get_untracked(),
                &email.get_untracked(),
                &description.get_untracked(),
                &parameters,
            )
            .await
            {
                Ok(req) => req,
                Err(message) => {
                    error.set(Some(format!("No se envió la solicitud: {}", message)));
                    sending.set(false);
                    return;
                }
            };

            // 2. Subir todos los STL en trozos de 64 KB asociados a `created.id`
            let total_pieces: u32 = files.iter().map(|(_, copies)| *copies).sum();

            for (idx, (file, copies)) in files.iter().enumerate() {
                let file_name = file.name();
                let res = api::upload_file_chunked(created.id, *copies, file, |done, total| {
                    let percent = if total > 0 {
                        (done as u64 * 100) / total as u64
                    } else {
                        100
                    };
                    upload_status.set(Some(format!(
                        "Subiendo {} ({}/{}) — progreso {}%...",
                        file_name,
                        idx + 1,
                        files.len(),
                        percent
                    )));
                })
                .await;

                if let Err(msg) = res {
                    error.set(Some(format!("Error subiendo {}: {}", file_name, msg)));
                    upload_status.set(None);
                    sending.set(false);
                    return;
                }
            }

            upload_status.set(None);
            if let Err(message) = api::confirm_request_received(created.id).await {
                error.set(Some(format!(
                    "Los archivos se subieron, pero no se pudo confirmar la solicitud {}: {}",
                    created.ticket, message
                )));
                sending.set(false);
                return;
            }

            success.set(Some(format!(
                "Solicitud {} creada: {} {} y {} {} para imprimir.",
                created.ticket,
                files.len(),
                if files.len() == 1 {
                    "archivo"
                } else {
                    "archivos"
                },
                total_pieces,
                if total_pieces == 1 { "pieza" } else { "piezas" },
            )));

            name.set(String::new());
            email.set(String::new());
            description.set(String::new());
            material.set(String::new());
            supports.set(String::new());
            orientation.set(String::new());
            quality.set(String::new());
            params_unknown.set(false);
            chosen.set(Vec::new());
            sending.set(false);
        });
    };

    let on_file_change = move |_| {
        let Some(input) = stl_input.get_untracked() else {
            return;
        };
        if let Some(list) = input.files() {
            chosen.update(|list_chosen| {
                for index in 0..list.length() {
                    if let Some(file) = list.get(index) {
                        list_chosen.push(ChosenFile { file, copies: 1 });
                    }
                }
            });
        }
        input.set_value("");
    };

    let button_label = move || {
        upload_status.get().unwrap_or_else(|| {
            if sending.get() {
                "Enviando...".to_string()
            } else {
                "Enviar solicitud".to_string()
            }
        })
    };

    view! {
        <form class="card" on:submit=on_submit>
            <div class="row">
                <div class="field">
                    <label for="name">"Nombre y apellido"</label>
                    <input id="name" type="text" required bind:value=name />
                </div>
                <div class="field">
                    <label for="email">"Email"</label>
                    <input id="email" type="email" required placeholder="usuario@fi.uba.ar" bind:value=email />
                </div>
            </div>

            <div class="field">
                <label for="description">"Descripción de la pieza"</label>
                <textarea
                    id="description"
                    rows="4"
                    required
                    placeholder="Para qué es, color preferido, dimensiones o encastres..."
                    bind:value=description
                ></textarea>
            </div>

            <fieldset class="params">
                <legend>"Parámetros de impresión"</legend>
                <p class="params-help">
                    "Elegí la configuración rápida y los datos que conozcas. Si no sabés alguno, dejalo en blanco y marcá la opción del final."
                </p>

                <div class="row">
                    <div class="field">
                        <label for="quality">"Configuración rápida"</label>
                        <select id="quality" bind:value=quality>
                            <ChoiceOptions options=QUALITY_OPTIONS value=quality />
                        </select>
                    </div>
                    <div class="field">
                        <label for="material">"Material"</label>
                        <select id="material" bind:value=material>
                            <ChoiceOptions options=MATERIAL_OPTIONS value=material />
                        </select>
                    </div>
                </div>

                <div class="row">
                    <div class="field">
                        <label for="supports">"Soportes"</label>
                        <select id="supports" bind:value=supports disabled=move || quality.get() == "vase">
                            <ChoiceOptions options=SUPPORT_OPTIONS value=supports />
                        </select>
                    </div>
                    <div class="field">
                        <label for="orientation">"Orientación de la pieza"</label>
                        <input id="orientation" type="text" placeholder="Ej.: cara plana hacia abajo" bind:value=orientation />
                    </div>
                </div>

                {move || (quality.get() == "vase").then(|| view! {
                    <p class="params-help">"El modo vaso (Vase) imprime una pared espiral continua, sin relleno ni soportes."</p>
                })}

                <label class="checkbox">
                    <input type="checkbox" bind:checked=params_unknown />
                    "No conozco los parámetros no completados (los define el laboratorio)"
                </label>

                <a class="guide-link" href=GUIDE_HASH target="_blank" rel="noopener noreferrer">
                    <span class="guide-link-icon" aria-hidden="true">"📖"</span>
                    <span>
                        <strong>"Consultar guía de parámetros"</strong>
                        <small>"Qué es cada uno y qué valores elegir (se abre en otra pestaña)"</small>
                    </span>
                    <span class="guide-link-arrow" aria-hidden="true">"→"</span>
                </a>
            </fieldset>

            <div class="field">
                <label for="stl">"Modelos 3D"</label>
                <div class="dropzone">
                    <input
                        id="stl"
                        type="file"
                        accept=".stl,.obj"
                        multiple
                        node_ref=stl_input
                        on:change=on_file_change
                    />
                    <span class="dropzone-title">"Elegí o arrastrá tus archivos .stl u .obj"</span>
                    <span class="dropzone-hint">
                        {format!(
                            "Podés subir varios (uno por parte). Hasta {} MB cada uno.",
                            MAX_STL_MB
                        )}
                    </span>
                </div>
                <ChosenFileList chosen=chosen />
            </div>

            {move || error.get().map(|message| view! { <p class="message error">{message}</p> })}
            {move || success.get().map(|message| view! {
                <p class="message success" role="status">
                    {message}
                    " Guardá el número de ticket: con ese número y tu email podés "
                    <a href=STATUS_HASH>"consultar el estado de tu solicitud"</a>
                    "."
                </p>
            })}

            <button class="button" type="submit" disabled=move || sending.get()>
                {button_label}
            </button>
        </form>
    }
}

#[component]
fn ChosenFileList(chosen: RwSignal<Vec<ChosenFile>, LocalStorage>) -> impl IntoView {
    let change_copies = move |index: usize, delta: i32| {
        chosen.update(|list_chosen| {
            if let Some(item) = list_chosen.get_mut(index) {
                let copies = item.copies as i32 + delta;
                item.copies = copies.clamp(1, MAX_COPIES_PER_FILE as i32) as u32;
            }
        });
    };
    let remove = move |index: usize| {
        chosen.update(|list_chosen| {
            if index < list_chosen.len() {
                list_chosen.remove(index);
            }
        });
    };

    move || {
        let items = chosen.get();
        if items.is_empty() {
            return None;
        }
        let pieces: u32 = items.iter().map(|item| item.copies).sum();
        let summary = format!(
            "{} {} · {} {} para imprimir",
            items.len(),
            if items.len() == 1 {
                "archivo"
            } else {
                "archivos"
            },
            pieces,
            if pieces == 1 { "pieza" } else { "piezas" },
        );
        let rows = items
            .into_iter()
            .enumerate()
            .map(|(index, item)| {
                let name = item.file.name();
                view! {
                    <li class="chosen-file">
                        <span class="chosen-name">
                            <strong>{name.clone()}</strong>
                            <small>{format::megabytes(item.file.size() as i64)}</small>
                        </span>
                        <span class="copies" role="group" aria-label=format!("Copias de {}", name)>
                            <button
                                type="button"
                                aria-label="Una copia menos"
                                disabled={item.copies <= 1}
                                on:click=move |_| change_copies(index, -1)
                            >
                                "−"
                            </button>
                            <output>{item.copies}</output>
                            <button
                                type="button"
                                aria-label="Una copia más"
                                disabled={item.copies >= MAX_COPIES_PER_FILE}
                                on:click=move |_| change_copies(index, 1)
                            >
                                "+"
                            </button>
                            <small>"copias"</small>
                        </span>
                        <button type="button" class="link-button" on:click=move |_| remove(index)>
                            "Quitar"
                        </button>
                    </li>
                }
            })
            .collect_view();
        Some(view! {
            <ul class="chosen-files">{rows}</ul>
            <p class="chosen-summary">{summary}</p>
        })
    }
}
