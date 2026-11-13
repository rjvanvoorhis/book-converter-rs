use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::use_navigate;
use leptos_router::NavigateOptions;

use crate::api::jobs::{await_job, create_job, CreateJob, ExtractionSource, JobStatus};
use crate::api::library::{create_series, list_books, list_series, Book, Membership, Series};
use crate::api::uploads::{upload_epub, upload_folder};
use crate::components::{Alert, EmptyState, ErrorBanner, Glyph, Icon, IconSize, Tag, Tone};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Books,
    Series,
}

#[component]
pub fn Library() -> impl IntoView {
    let tab = RwSignal::new(Tab::Books);
    let books = RwSignal::new(Vec::<Book>::new());
    let series = RwSignal::new(Vec::<Series>::new());
    let error = RwSignal::new(None::<String>);
    // Distinguishes "the first fetch hasn't resolved" from "there really is
    // nothing", so the empty state doesn't flash on every page load.
    let loaded = RwSignal::new(false);

    let reload_books = move || {
        spawn_local(async move {
            match list_books().await {
                Ok(b) => books.set(b),
                Err(e) => error.set(Some(e.to_string())),
            }
            loaded.set(true);
        });
    };
    let reload_series = move || {
        spawn_local(async move {
            match list_series().await {
                Ok(s) => series.set(s),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };
    reload_books();
    reload_series();

    let new_series_name = RwSignal::new(String::new());
    let new_series_ordered = RwSignal::new(false);
    let create = move |_| {
        let name = new_series_name.get();
        if name.is_empty() {
            return;
        }
        spawn_local(async move {
            match create_series(&name, new_series_ordered.get()).await {
                Ok(_) => {
                    new_series_name.set(String::new());
                    reload_series();
                }
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };

    // --- "+ New audiobook": upload a source and kick off ExtractBook. ---
    let new_book_open = RwSignal::new(false);
    let source_type = RwSignal::new("epub".to_string());
    // The server-side path an upload resolved to (epub/folder) or the
    // typed URL — never a path the user typed themselves.
    let path = RwSignal::new(String::new());
    let status = RwSignal::new(None::<String>);
    let extracting = RwSignal::new(false);

    let on_pick_epub = move |ev: leptos::ev::Event| {
        let input = event_target::<web_sys::HtmlInputElement>(&ev);
        let Some(files) = input.files() else {
            return;
        };
        let Some(file) = files.item(0) else {
            return;
        };
        path.set(String::new());
        status.set(Some(format!("Uploading {}…", file.name())));
        spawn_local(async move {
            match upload_epub(&file).await {
                Ok(p) => {
                    path.set(p);
                    status.set(Some(format!("Ready: {}", file.name())));
                }
                Err(e) => status.set(Some(format!("Upload failed: {e}"))),
            }
        });
    };

    let on_pick_folder = move |ev: leptos::ev::Event| {
        let input = event_target::<web_sys::HtmlInputElement>(&ev);
        let Some(files) = input.files() else {
            return;
        };
        if files.length() == 0 {
            return;
        }
        let count = files.length();
        path.set(String::new());
        status.set(Some(format!("Uploading {count} files…")));
        spawn_local(async move {
            match upload_folder(&files).await {
                Ok(p) => {
                    path.set(p);
                    status.set(Some(format!("Ready: {count} files")));
                }
                Err(e) => status.set(Some(format!("Upload failed: {e}"))),
            }
        });
    };

    // `webkitdirectory`/`directory` are non-standard boolean attributes the
    // `view!` macro's `attr:` namespace fails to parse (its colon-prefixed
    // grammar seems to require a dash somewhere in the local name), so
    // they're set imperatively on this `node_ref` once it mounts instead.
    let folder_input: NodeRef<leptos::html::Input> = NodeRef::new();
    Effect::new(move |_| {
        if let Some(el) = folder_input.get() {
            let _ = el.set_attribute("webkitdirectory", "true");
            let _ = el.set_attribute("directory", "true");
        }
    });

    let on_source_type_change = move |ev: leptos::ev::Event| {
        source_type.set(event_target_value(&ev));
        path.set(String::new());
        status.set(None);
    };

    let start_extraction = move |_| {
        let source = match source_type.get().as_str() {
            "folder" => ExtractionSource::Folder { path: path.get() },
            "url" => ExtractionSource::Url { path: path.get() },
            _ => ExtractionSource::Epub { path: path.get() },
        };
        // Called fresh on every invocation (rather than captured once from
        // outside) so this whole closure's captures stay `Copy` (every
        // other capture is a plain `RwSignal`) — otherwise a captured,
        // non-`Copy` `navigate` handle would make this closure only
        // `Clone`, and moving it (even via a clone) into the `<button
        // on:click>` nested inside two reactive `<Show>` layers below
        // fails to typecheck as the `Fn` those layers require.
        let navigate = use_navigate();
        extracting.set(true);
        status.set(Some("Starting extraction…".to_string()));
        spawn_local(async move {
            let job = match create_job(&CreateJob::ExtractBook { source }).await {
                Ok(job) => job,
                Err(e) => {
                    extracting.set(false);
                    status.set(Some(format!("Failed to start: {e}")));
                    return;
                }
            };
            status.set(Some("Extracting…".to_string()));
            match await_job(&job.id).await {
                Ok(finished) => match finished.status {
                    JobStatus::Succeeded => {
                        if let Some(link) = finished.result_link() {
                            navigate(&link.href, NavigateOptions::default());
                        } else {
                            extracting.set(false);
                            status.set(Some("Extraction succeeded, but produced no book link — this shouldn't happen.".to_string()));
                        }
                    }
                    JobStatus::Failed { reason } => {
                        extracting.set(false);
                        status.set(Some(format!("Extraction failed: {reason}")));
                    }
                    JobStatus::Cancelled => {
                        extracting.set(false);
                        status.set(Some("Extraction was cancelled.".to_string()));
                    }
                    JobStatus::Queued | JobStatus::Running { .. } => {
                        unreachable!("await_job only returns once the job leaves Queued/Running")
                    }
                },
                Err(e) => {
                    extracting.set(false);
                    status.set(Some(format!("Failed to check job status: {e}")));
                }
            }
        });
    };

    view! {
        <div class="page-header">
            <div class="page-header-text">
                <h1>"Library"</h1>
                <p>"Every book you've extracted, and the series they belong to."</p>
            </div>
            <div class="page-actions">
                <Show when=move || tab.get() == Tab::Books>
                    <button
                        class="btn btn-primary"
                        on:click=move |_| new_book_open.update(|open| *open = !*open)
                    >
                        <Icon glyph=Glyph::Plus size=IconSize::Sm />
                        "New audiobook"
                    </button>
                </Show>
            </div>
        </div>
        {move || error.get().map(|m| view! { <ErrorBanner message=m /> })}

        <nav class="tabs">
            <button
                class:active=move || tab.get() == Tab::Books
                on:click=move |_| tab.set(Tab::Books)
            >
                "Books"
            </button>
            <button
                class:active=move || tab.get() == Tab::Series
                on:click=move |_| tab.set(Tab::Series)
            >
                "Series"
            </button>
        </nav>

        <Show when=move || tab.get() == Tab::Books>
            <section class="panel">
                <h2>"Books"</h2>

                <Show when=move || new_book_open.get()>
                    <div class="stacked-form">
                        <label>
                            "Source type"
                            <select on:change=on_source_type_change>
                                <option value="epub">"epub"</option>
                                <option value="folder">"folder of text files"</option>
                                <option value="url">"url"</option>
                            </select>
                        </label>
                        {move || match source_type.get().as_str() {
                            "folder" => {
                                view! {
                                    <label>
                                        "Folder"
                                        <input
                                            type="file"
                                            multiple=true
                                            node_ref=folder_input
                                            on:change=on_pick_folder
                                        />
                                    </label>
                                }
                                    .into_any()
                            }
                            "url" => {
                                view! {
                                    <label>"URL" <input type="text" bind:value=path /></label>
                                }
                                    .into_any()
                            }
                            _ => {
                                view! {
                                    <label>
                                        "EPUB file"
                                        <input type="file" accept=".epub" on:change=on_pick_epub />
                                    </label>
                                }
                                    .into_any()
                            }
                        }}
                        {move || {
                            status
                                .get()
                                .map(|s| view! { <Alert tone=Tone::Info message=s /> })
                        }}
                        <button
                            class="btn btn-primary"
                            on:click=start_extraction
                            disabled=move || extracting.get()
                        >
                            {move || {
                                if extracting.get() {
                                    view! {
                                        <Icon glyph=Glyph::Spinner size=IconSize::Sm />
                                        "Extracting…"
                                    }
                                        .into_any()
                                } else {
                                    view! { "Start extraction" }.into_any()
                                }
                            }}
                        </button>
                    </div>
                </Show>

                <Show when=move || books.get().is_empty() && loaded.get()>
                    <EmptyState
                        glyph=Glyph::Book
                        title="No books yet"
                        body="Add an epub or a folder of text files to extract your first book."
                    >
                        <button
                            class="btn btn-primary"
                            on:click=move |_| new_book_open.set(true)
                        >
                            <Icon glyph=Glyph::Plus size=IconSize::Sm />
                            "New audiobook"
                        </button>
                    </EmptyState>
                </Show>
                <ul class="list">
                    {move || {
                        books
                            .get()
                            .into_iter()
                            .map(|b| {
                                let href = format!("/books/{}", b.id);
                                view! {
                                    <li>
                                        <div class="row">
                                            <Icon glyph=Glyph::Book />
                                            <div class="row-main">
                                                <div class="row-title">
                                                    <A href=href>{b.title.clone()}</A>
                                                </div>
                                                <div class="row-meta">
                                                    <span>{b.author.clone()}</span>
                                                    <span class="meta-sep"></span>
                                                    <Tag label=b.source.clone() />
                                                </div>
                                            </div>
                                        </div>
                                    </li>
                                }
                            })
                            .collect_view()
                    }}
                </ul>
            </section>
        </Show>

        <Show when=move || tab.get() == Tab::Series>
            <section class="panel">
                <h2>"Series"</h2>
                <div class="inline-form">
                    <input type="text" placeholder="Series name" bind:value=new_series_name />
                    <label class="checkbox-row">
                        <input type="checkbox" bind:checked=new_series_ordered />
                        "ordered"
                    </label>
                    <button class="btn btn-primary" on:click=create>
                        <Icon glyph=Glyph::Plus size=IconSize::Sm />
                        "Create series"
                    </button>
                </div>

                <Show when=move || series.get().is_empty() && loaded.get()>
                    <EmptyState
                        glyph=Glyph::Book
                        title="No series yet"
                        body="Group related books into a series to keep their reading order."
                    />
                </Show>
                <ul class="list">
                    {move || {
                        series
                            .get()
                            .into_iter()
                            .map(|s| {
                                let href = format!("/series/{}", s.id);
                                let count = s.members.books().len();
                                let ordered = matches!(s.members, Membership::Ordered { .. });
                                view! {
                                    <li>
                                        <div class="row">
                                            <Icon glyph=Glyph::Book />
                                            <div class="row-main">
                                                <div class="row-title">
                                                    <A href=href>{s.name.clone()}</A>
                                                </div>
                                                <div class="row-meta">
                                                    <span class="numeric">
                                                        {format!("{count} book(s)")}
                                                    </span>
                                                    <span class="meta-sep"></span>
                                                    <Tag label=if ordered {
                                                        "ordered"
                                                    } else {
                                                        "unordered"
                                                    } />
                                                </div>
                                            </div>
                                        </div>
                                    </li>
                                }
                            })
                            .collect_view()
                    }}
                </ul>
            </section>
        </Show>
    }
}
