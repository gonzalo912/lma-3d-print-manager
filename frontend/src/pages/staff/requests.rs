use std::time::Duration;

use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;

use super::params_editor::{PARAMETER_COUNT, ParamsEditor, filled_count};
use super::requesters::RequesterList;
use crate::api::{self, Piece, PrintFile, PrintRequest, SlicingStatus};
use crate::format;

/// Cada cuánto se vuelve a pedir la lista mientras haya algún G-code generándose.
const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// El mensaje del slicer puede ser toda la ayuda de PrusaSlicer: se muestra solo el principio.
const MAX_SLICING_ERROR_CHARS: usize = 200;

#[component]
pub fn RequestList() -> impl IntoView {
    let print_requests = RwSignal::new(None::<Vec<PrintRequest>>);
    let error = RwSignal::new(None::<String>);
    let next_reload = StoredValue::new(None::<TimeoutHandle>);
    let is_empty = Memo::new(move |_| print_requests.with(|list| list.as_ref().map(Vec::is_empty)));

    load_requests(print_requests, error, next_reload);
    let reload = Callback::new(move |_: ()| load_requests(print_requests, error, next_reload));

    on_cleanup(move || {
        if let Some(handle) = next_reload.try_update_value(Option::take).flatten() {
            handle.clear();
        }
    });

    let view_mode = RwSignal::new(RequestView::ByRequest);
    let filter = RequestFilter::new();
    let subtab = move |target: RequestView, label: &'static str| {
        view! {
            <button
                type="button"
                role="tab"
                class="subtab"
                class:active=move || view_mode.get() == target
                aria-selected=move || (view_mode.get() == target).to_string()
                on:click=move |_| view_mode.set(target)
            >
                {label}
            </button>
        }
    };

    view! {
        {move || error.get().map(|message| view! { <p class="message error">{message}</p> })}
        <div class="requests-toolbar">
            <div class="subtabs" role="tablist" aria-label="Ver solicitudes">
                {subtab(RequestView::ByRequest, "Por solicitud")}
                {subtab(RequestView::ByRequester, "Por solicitante")}
            </div>
            {move || (view_mode.get() == RequestView::ByRequest).then(|| view! { <RequestFilterBar filter=filter /> })}
        </div>
        {move || match is_empty.get() {
            None => view! { <p class="empty">"Cargando solicitudes..."</p> }.into_any(),
            Some(true) => view! { <p class="empty">"Todavía no hay solicitudes."</p> }.into_any(),
            Some(false) => match view_mode.get() {
                RequestView::ByRequest => {
                    view! { <RequestSearch print_requests=print_requests filter=filter on_change=reload /> }.into_any()
                }
                RequestView::ByRequester => {
                    view! { <RequesterList print_requests=print_requests on_change=reload /> }.into_any()
                }
            },
        }}
    }
}

#[derive(Clone, Copy, PartialEq)]
enum RequestView {
    ByRequest,
    ByRequester,
}

#[component]
fn RequestSearch(
    print_requests: RwSignal<Option<Vec<PrintRequest>>>,
    filter: RequestFilter,
    on_change: Callback<()>,
) -> impl IntoView {
    let query = RwSignal::new(String::new());
    let matching = Memo::new(move |_| {
        let query = query.get();
        print_requests
            .get()
            .unwrap_or_default()
            .into_iter()
            .filter(|request| {
                format::matches_search(&request.ticket, &query) && filter.matches(request)
            })
            .collect::<Vec<_>>()
    });
    let result_count = move || {
        let total = print_requests.with(|list| list.as_ref().map_or(0, Vec::len));
        let filtering = !query.with(|query| query.trim().is_empty()) || filter.is_set();
        filtering.then(|| format!("{} de {} solicitudes", matching.with(Vec::len), total))
    };

    view! {
        <SearchBox id="request-search" label="Buscar por ticket" placeholder="N° de ticket (ej. 00042)" value=query />
        {move || result_count().map(|text| view! { <p class="search-count">{text}</p> })}
        {move || matching.with(Vec::is_empty).then(|| view! {
            <p class="empty">"Ninguna solicitud coincide con la búsqueda."</p>
        })}
        <RequestCards requests=matching on_change=on_change />
    }
}

#[component]
pub(super) fn SearchBox(
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    value: RwSignal<String>,
) -> impl IntoView {
    view! {
        <div class="search">
            <label for=id>{label}</label>
            <input id=id type="text" autocomplete="off" placeholder=placeholder bind:value=value />
        </div>
    }
}

const STATUS_FILTERS: [(&str, &str); 6] = [
    ("pendiente", "Pendientes"),
    ("aprobada", "Aprobadas"),
    ("en_ejecucion", "En ejecución"),
    ("finalizada", "Finalizadas"),
    ("rechazada", "Rechazadas"),
    ("cancelada", "Canceladas"),
];

#[derive(Clone, Copy)]
struct RequestFilter {
    status: RwSignal<String>,
    from: RwSignal<String>,
    to: RwSignal<String>,
}

impl RequestFilter {
    fn new() -> Self {
        Self {
            status: RwSignal::new(String::new()),
            from: RwSignal::new(String::new()),
            to: RwSignal::new(String::new()),
        }
    }

    fn matches(&self, request: &PrintRequest) -> bool {
        let status_matches = self
            .status
            .with(|status| status.is_empty() || *status == request.status);
        status_matches
            && self.from.with(|from| {
                self.to
                    .with(|to| format::in_date_range(&request.created_at, from, to))
            })
    }

    fn is_set(&self) -> bool {
        [self.status, self.from, self.to]
            .iter()
            .any(|value| !value.with(String::is_empty))
    }

    fn clear(&self) {
        self.status.set(String::new());
        self.from.set(String::new());
        self.to.set(String::new());
    }
}

#[component]
fn RequestFilterBar(filter: RequestFilter) -> impl IntoView {
    view! {
        <div class="filter-bar">
            <div class="filter-field">
                <label for="status-filter">"Estado"</label>
                <select id="status-filter" bind:value=filter.status>
                    <option value="">"Todas"</option>
                    {STATUS_FILTERS
                        .iter()
                        .map(|(value, label)| view! { <option value=*value>{*label}</option> })
                        .collect_view()}
                </select>
            </div>
            <div class="filter-field">
                <label for="date-from">"Desde"</label>
                <input id="date-from" type="date" bind:value=filter.from />
            </div>
            <div class="filter-field">
                <label for="date-to">"Hasta"</label>
                <input id="date-to" type="date" bind:value=filter.to />
            </div>
            <button type="button" class="link-button" disabled=move || !filter.is_set() on:click=move |_| filter.clear()>
                "Limpiar"
            </button>
        </div>
    }
}

#[component]
pub(super) fn RequestCards(
    requests: Memo<Vec<PrintRequest>>,
    on_change: Callback<()>,
) -> impl IntoView {
    view! {
        <div class="request-list">
            <For
                each=move || requests.get()
                // La clave incluye todo lo que puede cambiar: si cambia, la tarjeta se redibuja.
                key=|request| request_key(request)
                children=move |request| view! { <RequestCard request=request on_change=on_change /> }
            />
        </div>
    }
}

/// Pide la lista al backend y, si queda algún G-code generándose, programa la próxima
/// recarga con un `set_timeout`. Cada recarga programa como mucho una siguiente, y recién
/// cuando terminó la anterior, así que nunca hay dos temporizadores ni dos pedidos a la vez.
fn load_requests(
    print_requests: RwSignal<Option<Vec<PrintRequest>>>,
    error: RwSignal<Option<String>>,
    next_reload: StoredValue<Option<TimeoutHandle>>,
) {
    spawn_local(async move {
        match api::list_print_requests().await {
            Ok(list) => {
                error.set(None);
                print_requests.set(Some(list));
            }
            Err(message) => error.set(Some(message)),
        }

        // Si la lista se dejó de mostrar mientras se esperaba la respuesta, la señal ya no
        // existe y no se programa nada. Si el pedido falló, se decide con la lista anterior,
        // así un error de red pasajero no corta la actualización.
        let Some(pending) = print_requests
            .try_with_untracked(|list| list.as_deref().is_some_and(has_pending_slicing))
        else {
            return;
        };
        if let Some(old) = next_reload.try_update_value(Option::take).flatten() {
            old.clear();
        }
        if pending {
            let handle = set_timeout_with_handle(
                move || load_requests(print_requests, error, next_reload),
                POLL_INTERVAL,
            );
            next_reload.try_set_value(handle.ok());
        }
    });
}

fn has_pending_slicing(print_requests: &[PrintRequest]) -> bool {
    print_requests.iter().any(|request| {
        request
            .files
            .iter()
            .any(|file| file.slicing_status == SlicingStatus::Pending)
    })
}

fn request_key(request: &PrintRequest) -> String {
    let files: Vec<String> = request
        .files
        .iter()
        .map(|file| {
            format!(
                "{:?}/{}/{:?}",
                file.slicing_status, file.operator_gcode, file.estimated_minutes
            )
        })
        .collect();
    let pieces: Vec<&str> = request
        .pieces
        .iter()
        .map(|piece| piece.status.as_str())
        .collect();
    format!(
        "{}|{}|{}|{}",
        request.id,
        request.status,
        files.join(","),
        pieces.join(",")
    )
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum CloseAction {
    Reject,
    Cancel { has_printed_pieces: bool },
}

impl CloseAction {
    fn for_request(request: &PrintRequest) -> Option<Self> {
        match request.status.as_str() {
            "pendiente" => Some(Self::Reject),
            "aprobada" | "en_ejecucion" => Some(Self::Cancel {
                has_printed_pieces: request
                    .pieces
                    .iter()
                    .any(|piece| piece.status == "finalizada"),
            }),
            _ => None,
        }
    }

    fn api_action(self) -> &'static str {
        match self {
            Self::Reject => "reject",
            Self::Cancel { .. } => "cancel",
        }
    }

    fn button_label(self) -> &'static str {
        match self {
            Self::Reject => "Rechazar",
            Self::Cancel { .. } => "Cancelar solicitud",
        }
    }

    fn reason_label(self) -> &'static str {
        match self {
            Self::Reject => "Motivo del rechazo (se le envía al solicitante por mail)",
            Self::Cancel { .. } => "Motivo de la cancelación (se le envía al solicitante por mail)",
        }
    }

    fn confirm_label(self) -> &'static str {
        match self {
            Self::Reject => "Confirmar rechazo",
            Self::Cancel { .. } => "Confirmar cancelación",
        }
    }

    fn error_label(self) -> &'static str {
        match self {
            Self::Reject => "No se pudo rechazar",
            Self::Cancel { .. } => "No se pudo cancelar",
        }
    }

    fn warning(self) -> Option<&'static str> {
        match self {
            Self::Reject => None,
            Self::Cancel {
                has_printed_pieces: false,
            } => Some(
                "Se van a cancelar todas sus piezas. No se van a imprimir y no se puede volver atrás.",
            ),
            Self::Cancel {
                has_printed_pieces: true,
            } => Some(
                "Se van a cancelar las piezas que todavía no se imprimieron y no se puede volver \
                 atrás. Las piezas ya impresas van a quedar listas para retirar.",
            ),
        }
    }
}

#[component]
fn CloseRequest(
    request_id: i64,
    action: CloseAction,
    working: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    on_change: Callback<()>,
    children: Children,
) -> impl IntoView {
    let asking_reason = RwSignal::new(false);
    let reason = RwSignal::new(String::new());
    let reason_id = format!("close-reason-{}", request_id);
    let on_confirm = move |_| {
        working.set(true);
        error.set(None);
        spawn_local(async move {
            match api::close_request(request_id, action.api_action(), &reason.get_untracked()).await
            {
                Ok(()) => on_change.run(()),
                Err(message) => error.set(Some(format!("{}: {}", action.error_label(), message))),
            }
            working.set(false);
        });
    };

    view! {
        <div class="request-actions">
            {children()}
            <button
                class="button button-danger"
                class:button-small=action != CloseAction::Reject
                type="button"
                disabled=move || working.get() || asking_reason.get()
                on:click=move |_| asking_reason.set(true)
            >
                {action.button_label()}
            </button>
            {(action == CloseAction::Reject).then(|| view! {
                <small>"Al aprobarla, sus piezas aparecen como sugerencias en la agenda."</small>
            })}
        </div>
        {move || asking_reason.get().then(|| view! {
            <div class="reason-form">
                {action.warning().map(|warning| view! {
                    <p class="message error" role="alert">
                        <strong>"¿Seguro que querés cancelar esta solicitud? "</strong>
                        {warning}
                    </p>
                })}
                <label for=reason_id.clone()>{action.reason_label()}</label>
                <textarea id=reason_id.clone() rows="3" maxlength="500" bind:value=reason></textarea>
                <div class="request-actions">
                    <button
                        class="button button-danger"
                        type="button"
                        disabled=move || working.get() || reason.with(|text| text.trim().is_empty())
                        on:click=on_confirm
                    >
                        {move || if working.get() { "Enviando..." } else { action.confirm_label() }}
                    </button>
                    <button type="button" class="link-button" on:click=move |_| asking_reason.set(false)>
                        "Volver"
                    </button>
                </div>
            </div>
        })}
    }
}

#[component]
fn RequestCard(request: PrintRequest, on_change: Callback<()>) -> impl IntoView {
    let mailto = format!("mailto:{}", request.email);
    let error = RwSignal::new(None::<String>);
    let working = RwSignal::new(false);
    let request_id = request.id;
    let (status_label, status_class) = format::request_status_label(&request.status);
    let estimate = request
        .estimated_minutes()
        .filter(|minutes| *minutes > 0)
        .map(|minutes| {
            format!(
                " · Tiempo estimado de impresión: {}",
                format::duration(minutes as f64)
            )
        });

    let on_approve = move |_| {
        working.set(true);
        error.set(None);
        spawn_local(async move {
            match api::approve_request(request_id).await {
                Ok(()) => on_change.run(()),
                Err(message) => error.set(Some(format!("No se pudo aprobar: {}", message))),
            }
            working.set(false);
        });
    };

    let close_action = CloseAction::for_request(&request);

    let files = if request.files.is_empty() {
        view! { <div class="file-status file-none">"Sin modelos 3D"</div> }.into_any()
    } else {
        request
            .files
            .iter()
            .map(|file| {
                let pieces: Vec<Piece> = request.pieces_of(file.file_number).cloned().collect();
                view! {
                    <FileStatus
                        print_request_id=request.id
                        file=file.clone()
                        pieces=pieces
                        on_change=on_change
                        error=error
                    />
                }
            })
            .collect_view()
            .into_any()
    };
    let files_summary = format!(
        "{} {} · {} {}",
        request.files.len(),
        if request.files.len() == 1 {
            "archivo"
        } else {
            "archivos"
        },
        request.pieces.len(),
        if request.pieces.len() == 1 {
            "pieza"
        } else {
            "piezas"
        },
    );
    let requested = request.parameters.clone();
    let requested_count = filled_count(&requested);
    let updated = RwSignal::new(request.updated.clone());
    let params_summary = move || {
        let updated_count = updated.with(filled_count);
        let mut summary = format!(
            "{} de {} indicados por el solicitante",
            requested_count, PARAMETER_COUNT
        );
        if updated_count > 0 {
            summary.push_str(&format!(
                " · {} ajustados por el laboratorio",
                updated_count
            ));
        }
        summary
    };
    let locked = request
        .pieces
        .iter()
        .any(|piece| matches!(piece.status.as_str(), "en_ejecucion" | "finalizada"));

    view! {
        <article class="card request-card">
            <div class="request-head">
                <h3>{format!("{} · {}", request.ticket, request.name)}</h3>
                <span class=format!("request-status {}", status_class)>{status_label}</span>
            </div>
            <div class="request-meta">
                <a href=mailto>{request.email}</a>
                " · "
                {format::utc_to_utc_minus_3(&request.created_at)}
                {estimate}
            </div>
            <p class="request-description">{request.description}</p>
            {close_action.map(|action| view! {
                <CloseRequest
                    request_id=request_id
                    action=action
                    working=working
                    error=error
                    on_change=on_change
                >
                    {(action == CloseAction::Reject).then(|| view! {
                        <button class="button" type="button" disabled=move || working.get() on:click=on_approve>
                            {move || if working.get() { "Aprobando..." } else { "Aprobar solicitud" }}
                        </button>
                    })}
                </CloseRequest>
            })}
            {request.rejection_reason.map(|reason| view! {
                <p class="rejection-reason"><strong>"Motivo del rechazo: "</strong>{reason}</p>
            })}
            {move || error.get().map(|message| view! { <p class="message error">{message}</p> })}
            <details class="request-section">
                <summary>
                    <span class="section-title">"Archivos"</span>
                    <small>{files_summary}</small>
                </summary>
                <div class="request-files">{files}</div>
            </details>
            <details class="request-section">
                <summary>
                    <span class="section-title">"Parámetros de impresión"</span>
                    <small>{params_summary}</small>
                </summary>
                <ParamsEditor
                    print_request_id=request.id
                    requested=requested
                    updated=updated
                    locked=locked
                    on_saved=on_change
                />
            </details>
        </article>
    }
}

#[component]
fn FileStatus(
    print_request_id: i64,
    file: PrintFile,
    pieces: Vec<Piece>,
    on_change: Callback<()>,
    error: RwSignal<Option<String>>,
) -> impl IntoView {
    let transfer_notice = use_context::<RwSignal<Option<String>>>();
    let file_number = file.file_number;

    // Señales separadas para G-code y STL
    let gcode_busy = RwSignal::new(false);
    let gcode_progress = RwSignal::new(None::<String>);
    let stl_downloading = RwSignal::new(false);
    let stl_progress = RwSignal::new(None::<String>);

    let gcode_input = NodeRef::<html::Input>::new();

    let on_gcode_chosen = move |_| {
        let Some(input) = gcode_input.get_untracked() else {
            return;
        };
        let Some(chosen) = input.files().and_then(|files| files.get(0)) else {
            return;
        };
        input.set_value("");
        gcode_busy.set(true);
        error.set(None);

        spawn_local(async move {
            let file_name = chosen.name();
            match api::upload_gcode(print_request_id, file_number, &chosen).await {
                Ok(()) => {
                    if let Some(notice) = transfer_notice {
                        notice.set(Some(format!("G-code subido: {}", file_name)));
                    }
                    on_change.run(());
                }
                Err(message) => error.set(Some(format!("No se pudo subir el G-code: {}", message))),
            }
            gcode_busy.set(false);
        });
    };

    let download_gcode = move |_| {
        gcode_busy.set(true);
        error.set(None);
        gcode_progress.set(Some("Iniciando descarga...".to_string()));

        spawn_local(async move {
            let res = api::download_file_chunked(
                print_request_id,
                file_number,
                "gcode",
                |done, total| {
                    gcode_progress.set(Some(format!("Descargando ({}/{})...", done, total)));
                },
            )
            .await;

            match res {
                Ok(file_name) => {
                    if let Some(notice) = transfer_notice {
                        notice.set(Some(format!("Descarga finalizada: {}", file_name)));
                    }
                }
                Err(msg) => error.set(Some(format!("Error al descargar G-code: {}", msg))),
            }
            gcode_progress.set(None);
            gcode_busy.set(false);
        });
    };

    let download_stl = move |_| {
        stl_downloading.set(true);
        error.set(None);
        stl_progress.set(Some("Iniciando descarga...".to_string()));

        spawn_local(async move {
            let res =
                api::download_file_chunked(print_request_id, file_number, "stl", |done, total| {
                    let percent = if total > 0 {
                        (done as u64 * 100) / total as u64
                    } else {
                        100
                    };
                    stl_progress.set(Some(format!("Descargando ({}%)...", percent)));
                })
                .await;

            match res {
                Ok(file_name) => {
                    if let Some(notice) = transfer_notice {
                        notice.set(Some(format!("Descarga finalizada: {}", file_name)));
                    }
                }
                Err(msg) => error.set(Some(format!("Error al descargar STL: {}", msg))),
            }
            stl_progress.set(None);
            stl_downloading.set(false);
        });
    };

    let estimate = file
        .estimated_minutes
        .map(|minutes| format!(" · {}", format::duration(minutes as f64)))
        .unwrap_or_default();

    let gcode = if file.operator_gcode {
        view! {
            <div class="file-status file-done">
                <span class="file-name">{format!("G-code del operador{}", estimate)}</span>
                <button
                    type="button"
                    class="download"
                    disabled=move || gcode_busy.get()
                    on:click=download_gcode
                >
                    {move || gcode_progress.get().unwrap_or_else(|| "Descargar G-code".to_string())}
                </button>
            </div>
        }
        .into_any()
    } else {
        match file.slicing_status {
            SlicingStatus::Pending => view! {
                <div class="file-status file-pending">
                    <span>"Generando G-code automático…"</span>
                </div>
            }
            .into_any(),
            SlicingStatus::Done => view! {
                <div class="file-status file-auto">
                    <span class="file-name">{format!("G-code automático{}", estimate)}</span>
                    <span>"Se puede imprimir con este o reemplazarlo por el del operador."</span>
                    <button
                        type="button"
                        class="download"
                        disabled=move || gcode_busy.get()
                        on:click=download_gcode
                    >
                        {move || gcode_progress.get().unwrap_or_else(|| "Descargar".to_string())}
                    </button>
                </div>
            }
            .into_any(),
            SlicingStatus::Error => {
                let message = file
                    .slicing_error
                    .map(|message| format::shorten(&message, MAX_SLICING_ERROR_CHARS));
                view! {
                    <div class="file-status file-error">
                        <span class="file-name">"No se pudo generar el G-code automático"</span>
                        {message.map(|message| view! { <pre class="slicing-error">{message}</pre> })}
                    </div>
                }
                    .into_any()
            }
        }
    };

    let copies = pieces.len();
    view! {
        <section class="request-file">
            <div class="piece-codes">
                {pieces
                    .into_iter()
                    .map(|piece| {
                        let label = piece_status_label(&piece.status);
                        view! {
                            <span class=format!("piece-code piece-{}", piece.status) title=label>
                                {piece.code}
                            </span>
                        }
                    })
                    .collect_view()}
                {(copies > 1).then(|| view! { <small>{format!("{} copias", copies)}</small> })}
            </div>
            <div class="file-boxes">
                {gcode}
                <label class="upload-gcode" class:busy=move || gcode_busy.get()>
                    <input
                        type="file"
                        accept=".gcode,.gco"
                        node_ref=gcode_input
                        on:change=on_gcode_chosen
                        disabled=move || gcode_busy.get()
                    />
                    {move || {
                        if gcode_busy.get() {
                            gcode_progress.get().unwrap_or_else(|| "Procesando G-code…".to_string())
                        } else {
                            "Reemplazar G-code".to_string()
                        }
                    }}
                </label>

                <div class="file-status file-stl">
                    <span class="file-name">{file.file_name}</span>
                    <span>{format::megabytes(file.size_bytes)}</span>
                    <button
                        type="button"
                        class="download download-stl"
                        disabled=move || stl_downloading.get()
                        on:click=download_stl
                    >
                        {move || stl_progress.get().unwrap_or_else(|| "Descargar Modelo".to_string())}
                    </button>
                </div>
            </div>
        </section>
    }
}

fn piece_status_label(status: &str) -> &'static str {
    match status {
        "pendiente" => "Pendiente",
        "programada" => "Programada",
        "en_ejecucion" => "Imprimiéndose",
        "finalizada" => "Impresa",
        "cancelada" => "Cancelada",
        _ => "Estado desconocido",
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::pages::staff) fn request_with_status(
        id: i64,
        status: Option<SlicingStatus>,
    ) -> PrintRequest {
        PrintRequest {
            id,
            ticket: format!("LMA-2026-10-{:05}", id),
            name: "Ana".to_string(),
            email: "ana@fi.uba.ar".to_string(),
            description: "Engranaje".to_string(),
            created_at: "2026-10-25 03:08:19".to_string(),
            status: "pendiente".to_string(),
            rejection_reason: None,
            files: status
                .map(|slicing_status| PrintFile {
                    file_number: 1,
                    file_name: "pieza.stl".to_string(),
                    size_bytes: 10,
                    slicing_status,
                    slicing_error: None,
                    operator_gcode: false,
                    estimated_minutes: None,
                })
                .into_iter()
                .collect(),
            pieces: Vec::new(),
            parameters: api::PrintParams::default(),
            updated: api::PrintParams::default(),
        }
    }

    #[test]
    fn test_close_action_depends_on_the_request() {
        let mut request = request_with_status(1, None);
        let mut action = |status: &str| {
            request.status = status.to_string();
            CloseAction::for_request(&request)
        };
        let cancel = Some(CloseAction::Cancel {
            has_printed_pieces: false,
        });
        assert_eq!(action("pendiente"), Some(CloseAction::Reject));
        assert_eq!(action("aprobada"), cancel);
        assert_eq!(action("en_ejecucion"), cancel);
        for closed in ["finalizada", "rechazada", "cancelada"] {
            assert_eq!(action(closed), None);
        }

        request.status = "en_ejecucion".to_string();
        request.pieces = vec![Piece {
            code: "LMA-2026-10-00001-01".to_string(),
            file_number: 1,
            status: "finalizada".to_string(),
        }];
        let action = CloseAction::for_request(&request).unwrap();
        assert!(action.warning().unwrap().contains("listas para retirar"));
    }

    #[test]
    fn test_has_pending_slicing() {
        let done = request_with_status(1, Some(SlicingStatus::Done));
        let without_file = request_with_status(2, None);
        let pending = request_with_status(3, Some(SlicingStatus::Pending));

        assert!(!has_pending_slicing(&[]));
        assert!(!has_pending_slicing(&[done.clone(), without_file.clone()]));
        assert!(has_pending_slicing(&[done, without_file, pending]));
    }
}
