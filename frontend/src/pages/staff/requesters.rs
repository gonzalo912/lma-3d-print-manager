use leptos::prelude::*;

use super::requests::{RequestCards, SearchBox};
use crate::api::PrintRequest;
use crate::format;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Requester {
    names: Vec<String>,
    email: String,
    request_count: usize,
}

impl Requester {
    fn matches(&self, query: &str) -> bool {
        format::matches_search(&self.email, query)
            || self
                .names
                .iter()
                .any(|name| format::matches_search(name, query))
    }

    fn other_names(&self) -> Option<String> {
        (self.names.len() > 1).then(|| format!("También como: {}", self.names[1..].join(", ")))
    }
}

/// Recibe las solicitudes de la más nueva a la más vieja, así el primer nombre de cada
/// solicitante es el último que usó.
fn group_by_requester(requests: &[PrintRequest]) -> Vec<Requester> {
    let mut requesters: Vec<Requester> = Vec::new();
    for request in requests {
        let email = request.email.to_lowercase();
        match requesters
            .iter_mut()
            .find(|requester| requester.email == email)
        {
            Some(requester) => {
                requester.request_count += 1;
                let name = request.name.to_lowercase();
                if !requester
                    .names
                    .iter()
                    .any(|known| known.to_lowercase() == name)
                {
                    requester.names.push(request.name.clone());
                }
            }
            None => requesters.push(Requester {
                names: vec![request.name.clone()],
                email,
                request_count: 1,
            }),
        }
    }
    requesters.sort_by_key(|requester| requester.names[0].to_lowercase());
    requesters
}

fn request_count_label(count: usize) -> String {
    format!(
        "{} {}",
        count,
        if count == 1 {
            "solicitud"
        } else {
            "solicitudes"
        }
    )
}

#[component]
pub(super) fn RequesterList(
    print_requests: RwSignal<Option<Vec<PrintRequest>>>,
    on_change: Callback<()>,
) -> impl IntoView {
    let query = RwSignal::new(String::new());
    let selected = RwSignal::new(None::<String>);

    let matching = Memo::new(move |_| {
        let query = query.get();
        print_requests
            .with(|list| group_by_requester(list.as_deref().unwrap_or_default()))
            .into_iter()
            .filter(|requester| requester.matches(&query))
            .collect::<Vec<_>>()
    });
    let selected_requests = Memo::new(move |_| {
        let Some(email) = selected.get() else {
            return Vec::new();
        };
        print_requests
            .get()
            .unwrap_or_default()
            .into_iter()
            .filter(|request| request.email.to_lowercase() == email)
            .collect::<Vec<_>>()
    });

    view! {
        <div class="requester-layout">
            <aside class="card requester-picker">
                <SearchBox id="requester-search" label="Buscar solicitante" placeholder="Nombre o email" value=query />
                {move || matching.with(Vec::is_empty).then(|| view! {
                    <p class="empty">"Ningún solicitante coincide con la búsqueda."</p>
                })}
                <div class="requester-options">
                    <For
                        each=move || matching.get()
                        key=|requester| requester.clone()
                        children=move |requester| {
                            let email = requester.email.clone();
                            let is_selected = {
                                let email = email.clone();
                                move || selected.with(|selected| selected.as_deref() == Some(email.as_str()))
                            };
                            let other_names = requester.other_names();
                            view! {
                                <button
                                    type="button"
                                    class="requester-option"
                                    class:selected=is_selected
                                    on:click=move |_| selected.set(Some(email.clone()))
                                >
                                    <span class="requester-info">
                                        <span class="requester-name">{requester.names[0].clone()}</span>
                                        <span class="requester-email">{requester.email}</span>
                                        {other_names.map(|names| view! { <span class="requester-aliases">{names}</span> })}
                                    </span>
                                    <span class="requester-count">{request_count_label(requester.request_count)}</span>
                                </button>
                            }
                        }
                    />
                </div>
            </aside>
            <section class="requester-requests">
                {move || selected.with(Option::is_none).then(|| view! {
                    <p class="empty">"Elegí un solicitante para ver todas sus solicitudes."</p>
                })}
                <RequestCards requests=selected_requests on_change=on_change />
            </section>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::staff::requests::tests::request_with_status;

    fn request_from(id: i64, name: &str, email: &str) -> PrintRequest {
        PrintRequest {
            name: name.to_string(),
            email: email.to_string(),
            ..request_with_status(id, None)
        }
    }

    #[test]
    fn test_group_by_requester_groups_by_email_and_keeps_every_name() {
        let requests = [
            request_from(4, "Micaela Aldrey", "daldrey@fi.uba.ar"),
            request_from(3, "daiana aldrey", "DAldrey@fi.uba.ar"),
            request_from(2, "Ana Pérez", "ana@fi.uba.ar"),
            request_from(1, "Daiana Aldrey", "daldrey@fi.uba.ar"),
        ];

        assert_eq!(
            group_by_requester(&requests),
            vec![
                Requester {
                    names: vec!["Ana Pérez".to_string()],
                    email: "ana@fi.uba.ar".to_string(),
                    request_count: 1,
                },
                Requester {
                    names: vec!["Micaela Aldrey".to_string(), "daiana aldrey".to_string()],
                    email: "daldrey@fi.uba.ar".to_string(),
                    request_count: 3,
                },
            ]
        );
    }

    #[test]
    fn test_requester_matches_any_name_or_email() {
        let requester = Requester {
            names: vec!["Micaela Aldrey".to_string(), "Daiana Aldrey".to_string()],
            email: "daldrey@fi.uba.ar".to_string(),
            request_count: 2,
        };

        assert!(requester.matches("micaela"));
        assert!(requester.matches("daiana"));
        assert!(requester.matches("DALDREY@"));
        assert!(!requester.matches("tomas"));
        assert_eq!(
            requester.other_names().as_deref(),
            Some("También como: Daiana Aldrey")
        );
    }

    #[test]
    fn test_request_count_label() {
        assert_eq!(request_count_label(1), "1 solicitud");
        assert_eq!(request_count_label(3), "3 solicitudes");
    }
}
