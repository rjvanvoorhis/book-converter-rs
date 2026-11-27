//! The Library page's "Waiting for audio" tab: ebooks in the audiobook
//! library that have no audiobook yet, each with an action that imports it
//! as a book.
//!
//! A book imported from here is linked to its library work (the server
//! records it; `BookSummary::library_work`), so a row whose work already has
//! a book shows that book's stage and links to it instead of offering the
//! import again. Nothing is matched by title: a book added some other way
//! is not that library work as far as publishing is concerned.

use std::collections::BTreeSet;

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;

use crate::api::jobs::{await_job, JobStatus};
use crate::api::library::{list_books, BookSummary};
use crate::api::library_ebooks::{import_library_ebook, list_library_ebooks, LibraryEbook};
use crate::components::{BookStageBadge, EmptyState, ErrorBanner, Glyph, Icon, IconSize};

/// The book linked to `ebook`'s library work, if it has been imported.
fn book_for<'a>(ebook: &LibraryEbook, books: &'a [BookSummary]) -> Option<&'a BookSummary> {
    books
        .iter()
        .find(|b| b.library_work.as_deref() == Some(ebook.id.as_str()))
}

/// Imports `item` and waits for its extraction.
async fn run_import(item: &str) -> Result<(), String> {
    let job = import_library_ebook(item)
        .await
        .map_err(|e| e.to_string())?;
    let finished = await_job(&job.id).await.map_err(|e| e.to_string())?;
    match &finished.status {
        JobStatus::Succeeded => Ok(()),
        JobStatus::Failed { reason } => Err(reason.clone()),
        JobStatus::Cancelled => Err("the extraction was cancelled".to_owned()),
        JobStatus::Queued | JobStatus::Running { .. } => {
            unreachable!("await_job only returns once the job leaves Queued/Running")
        }
    }
}

/// The tab's panel. `books` is the Library page's own list, re-fetched here
/// after each import so both tabs see the new book.
#[component]
pub fn WaitingEbooks(books: RwSignal<Vec<BookSummary>>) -> impl IntoView {
    let ebooks = RwSignal::new(Vec::<LibraryEbook>::new());
    let loaded = RwSignal::new(false);
    // False once the server says it has no audiobook library configured.
    let connected = RwSignal::new(true);
    let error = RwSignal::new(None::<String>);
    let importing = RwSignal::new(BTreeSet::<String>::new());
    let query = RwSignal::new(String::new());

    spawn_local(async move {
        match list_library_ebooks().await {
            Ok(Some(list)) => ebooks.set(list),
            Ok(None) => connected.set(false),
            Err(e) => error.set(Some(format!("Failed to read the audiobook library: {e}"))),
        }
        loaded.set(true);
    });

    let import = move |ebook: LibraryEbook| {
        importing.update(|s| {
            s.insert(ebook.id.clone());
        });
        error.set(None);
        spawn_local(async move {
            match run_import(&ebook.id).await {
                Ok(()) => match list_books().await {
                    Ok(b) => books.set(b),
                    Err(e) => error.set(Some(e.to_string())),
                },
                Err(reason) => error.set(Some(format!(
                    "Failed to import \u{201c}{}\u{201d}: {reason}",
                    ebook.title
                ))),
            }
            importing.update(|s| {
                s.remove(&ebook.id);
            });
        });
    };

    let visible = move || {
        let q = query.get().trim().to_lowercase();
        ebooks
            .get()
            .into_iter()
            .filter(|e| {
                q.is_empty()
                    || e.title.to_lowercase().contains(&q)
                    || e.author.to_lowercase().contains(&q)
            })
            .collect::<Vec<_>>()
    };

    view! {
        <section class="panel">
            <h2>
                {move || {
                    let total = ebooks.with(Vec::len);
                    let shown = visible().len();
                    if shown == total {
                        format!("Waiting for audio ({total})")
                    } else {
                        format!("Waiting for audio ({shown} of {total})")
                    }
                }}
            </h2>
            <p class="hint">
                "Ebooks in your audiobook library that have no audiobook yet. Importing one extracts its text here, the same as adding the epub yourself."
            </p>
            {move || error.get().map(|m| view! { <ErrorBanner message=m /> })}

            <Show when=move || loaded.get() && !connected.get()>
                <EmptyState
                    glyph=Glyph::Book
                    title="No audiobook library connected"
                    body="Start the server with its audiobook library settings to see the ebooks waiting there."
                />
            </Show>
            <Show when=move || {
                loaded.get() && connected.get() && ebooks.with(Vec::is_empty)
                    && error.with(Option::is_none)
            }>
                <EmptyState
                    glyph=Glyph::Book
                    title="Nothing is waiting"
                    body="Every epub in your audiobook library already has an audiobook."
                />
            </Show>

            <Show when=move || !ebooks.with(Vec::is_empty)>
                <div class="filter-line">
                    <div class="cluster">
                        <input
                            type="search"
                            class="filter-search"
                            placeholder="Title or author"
                            aria-label="Filter by title or author"
                            bind:value=query
                        />
                    </div>
                </div>
                <Show when=move || visible().is_empty()>
                    <p class="hint">"No ebooks match this filter."</p>
                </Show>
                <Show when=move || !visible().is_empty()>
                    <div class="table-wrap">
                        <table>
                            <thead>
                                <tr>
                                    <th>"Ebook"</th>
                                    <th>"Series"</th>
                                    <th class="col-actions">"In Forge"</th>
                                </tr>
                            </thead>
                            <tbody>
                                {move || {
                                    let known = books.get();
                                    visible()
                                        .into_iter()
                                        .map(|ebook| {
                                            let book = book_for(&ebook, &known).cloned();
                                            let title = if ebook.title.trim().is_empty() {
                                                "Untitled".to_owned()
                                            } else {
                                                ebook.title.clone()
                                            };
                                            let busy = {
                                                let id = ebook.id.clone();
                                                Signal::derive(move || {
                                                    importing.with(|s| s.contains(&id))
                                                })
                                            };
                                            let action = match &book {
                                                Some(b) => {
                                                    view! { <BookStageBadge stage=b.stage() /> }
                                                        .into_any()
                                                }
                                                None => {
                                                    let ebook = ebook.clone();
                                                    view! {
                                                        <button
                                                            class="btn btn-sm"
                                                            disabled=move || busy.get()
                                                            on:click=move |_| import(ebook.clone())
                                                        >
                                                            {move || {
                                                                if busy.get() {
                                                                    view! {
                                                                        <Icon glyph=Glyph::Spinner size=IconSize::Sm />
                                                                        "Importing…"
                                                                    }
                                                                        .into_any()
                                                                } else {
                                                                    view! { "Import" }.into_any()
                                                                }
                                                            }}
                                                        </button>
                                                    }
                                                        .into_any()
                                                }
                                            };
                                            view! {
                                                <tr>
                                                    <td>
                                                        <div class="row-title">
                                                            {match &book {
                                                                Some(b) => {
                                                                    view! {
                                                                        <A href=format!("/books/{}", b.id)>{title}</A>
                                                                    }
                                                                        .into_any()
                                                                }
                                                                None => view! { {title} }.into_any(),
                                                            }}
                                                        </div>
                                                        <div class="row-meta">
                                                            <span>
                                                                {if ebook.author.trim().is_empty() {
                                                                    "Unknown author".to_owned()
                                                                } else {
                                                                    ebook.author.clone()
                                                                }}
                                                            </span>
                                                        </div>
                                                    </td>
                                                    <td>
                                                        {match ebook.series.clone() {
                                                            Some(series) => view! { <span>{series}</span> }.into_any(),
                                                            None => view! { <span class="hint">"—"</span> }.into_any(),
                                                        }}
                                                    </td>
                                                    <td class="col-actions">{action}</td>
                                                </tr>
                                            }
                                        })
                                        .collect_view()
                                }}
                            </tbody>
                        </table>
                    </div>
                </Show>
            </Show>
        </section>
    }
}
