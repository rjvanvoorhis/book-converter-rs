use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::use_navigate;
use leptos_router::NavigateOptions;

use std::collections::BTreeSet;

use crate::api::jobs::{await_job, create_job, CreateJob, ExtractionSource, JobStatus};
use crate::api::library::{
    add_book_to_series, create_series, list_books, list_series, BookStage, BookSummary, Membership,
    Series,
};
use crate::api::uploads::{upload_file, upload_folder};
use crate::api::ApiError;
use crate::components::{
    book_stage_look, Alert, BookStageBadge, EmptyState, ErrorBanner, FilterToggle, Glyph, Icon,
    IconSize, MenuAction, MenuButton, MenuOption, MenuSelect, Tag, Tone,
};
use crate::pages::library_ebooks::WaitingEbooks;

/// The series filter's value for "books in no series".
const NO_SERIES: &str = "__none__";
/// The "Add to series" menu's value for "make a new series first".
const NEW_SERIES: &str = "__new__";

/// The books table's filters. Empty strings mean "all".
#[derive(Clone, Default)]
struct Filters {
    stage: String,
    series: String,
    source: String,
    query: String,
}

/// Whether `book` passes every filter.
fn matches(book: &BookSummary, all_series: &[Series], f: &Filters) -> bool {
    if !f.stage.is_empty() && book.stage().key() != f.stage {
        return false;
    }
    if !f.source.is_empty() && book.source != f.source {
        return false;
    }
    let in_series = |s: &Series| s.members.books().contains(&book.id);
    match f.series.as_str() {
        "" => {}
        NO_SERIES => {
            if all_series.iter().any(in_series) {
                return false;
            }
        }
        id => {
            if !all_series.iter().any(|s| s.id == id && in_series(s)) {
                return false;
            }
        }
    }
    let query = f.query.trim().to_lowercase();
    query.is_empty()
        || book.title.to_lowercase().contains(&query)
        || book.author.to_lowercase().contains(&query)
}

/// "84k words", rounded to what a glance needs.
fn words_label(words: usize) -> String {
    // Precision loss is irrelevant at word-count magnitudes.
    #[allow(clippy::cast_precision_loss)]
    let millions = words as f64 / 1_000_000.0;
    match words {
        0..=999 => format!("{words} words"),
        1_000..=999_999 => format!("{}k words", (words + 500) / 1_000),
        _ => format!("{millions:.1}M words"),
    }
}

fn chapters_label(chapters: usize) -> String {
    if chapters == 1 {
        "1 chapter".to_owned()
    } else {
        format!("{chapters} chapters")
    }
}

/// Selects `value`, or clears the filter if it was already selected.
fn toggle(filter: RwSignal<String>, value: &str) {
    if filter.get_untracked() == value {
        filter.set(String::new());
    } else {
        filter.set(value.to_owned());
    }
}

/// Adds `books` to `series` one by one, stopping at the first failure.
async fn add_books(series: &str, books: &[String]) -> Result<(), ApiError> {
    for book in books {
        add_book_to_series(series, book).await?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Books,
    Series,
    /// The audiobook library's ebooks that have no audiobook yet.
    Waiting,
}

#[component]
pub fn Library() -> impl IntoView {
    let tab = RwSignal::new(Tab::Books);
    let books = RwSignal::new(Vec::<BookSummary>::new());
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

    let on_pick_file = move |ev: leptos::ev::Event| {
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
            match upload_file(&file, &source_type.get_untracked()).await {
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
            "ao3" => ExtractionSource::Ao3 { path: path.get() },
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

    // --- Filters. ---
    let stage_filter = RwSignal::new(String::new());
    let series_filter = RwSignal::new(String::new());
    let source_filter = RwSignal::new(String::new());
    let query = RwSignal::new(String::new());
    let filters = move || Filters {
        stage: stage_filter.get(),
        series: series_filter.get(),
        source: source_filter.get(),
        query: query.get(),
    };
    let visible = move || {
        let f = filters();
        series.with(|ss| {
            books
                .get()
                .into_iter()
                .filter(|b| matches(b, ss, &f))
                .collect::<Vec<_>>()
        })
    };
    // An option's count applies the *other* filters, so it says how many
    // rows choosing it would show.
    let count_with = move |adjust: &dyn Fn(&mut Filters)| {
        let mut f = filters();
        adjust(&mut f);
        series.with(|ss| books.with(|bs| bs.iter().filter(|b| matches(b, ss, &f)).count()))
    };
    // Stages present, in pipeline order.
    let stages = move || {
        books.with(|bs| {
            BookStage::ALL
                .into_iter()
                .filter(|stage| bs.iter().any(|b| b.stage() == *stage))
                .collect::<Vec<_>>()
        })
    };
    let series_options = Signal::derive(move || {
        let mut options = vec![MenuOption {
            value: String::new(),
            label: "All series".to_owned(),
            count: Some(count_with(&|f| f.series.clear())),
        }];
        let unseries = count_with(&|f| f.series = NO_SERIES.to_owned());
        if unseries > 0 {
            options.push(MenuOption {
                value: NO_SERIES.to_owned(),
                label: "Not in a series".to_owned(),
                count: Some(unseries),
            });
        }
        options.extend(series.get().into_iter().map(|s| {
            let id = s.id.clone();
            MenuOption {
                count: Some(count_with(&|f| f.series.clone_from(&id))),
                value: s.id,
                label: s.name,
            }
        }));
        options
    });
    // Sources present, most common first.
    let sources = move || {
        books.with(|bs| {
            let mut totals: Vec<(String, usize)> = Vec::new();
            for book in bs {
                match totals.iter_mut().find(|(s, _)| *s == book.source) {
                    Some((_, n)) => *n += 1,
                    None => totals.push((book.source.clone(), 1)),
                }
            }
            totals.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            totals.into_iter().map(|(s, _)| s).collect::<Vec<_>>()
        })
    };
    let source_options = Signal::derive(move || {
        let mut options = vec![MenuOption {
            value: String::new(),
            label: "All sources".to_owned(),
            count: Some(count_with(&|f| f.source.clear())),
        }];
        options.extend(sources().into_iter().map(|source| {
            let key = source.clone();
            MenuOption {
                count: Some(count_with(&|f| f.source.clone_from(&key))),
                label: source.clone(),
                value: source,
            }
        }));
        options
    });

    // --- Selection, and adding the selection to a series. ---
    let selected = RwSignal::new(BTreeSet::<String>::new());
    let adding = RwSignal::new(false);
    let notice = RwSignal::new(None::<String>);
    let new_series_open = RwSignal::new(false);
    let selection_series_name = RwSignal::new(String::new());
    let selection_series_ordered = RwSignal::new(true);

    let toggle_selected = move |id: String| {
        notice.set(None);
        selected.update(|s| {
            if !s.remove(&id) {
                s.insert(id);
            }
        });
    };
    let all_visible_selected = move || {
        let ids = visible();
        !ids.is_empty() && selected.with(|s| ids.iter().all(|b| s.contains(&b.id)))
    };
    let some_visible_selected =
        move || selected.with(|s| visible().iter().any(|b| s.contains(&b.id)));
    let toggle_all_visible = move |_| {
        notice.set(None);
        let ids: Vec<String> = visible().into_iter().map(|b| b.id).collect();
        if all_visible_selected() {
            selected.update(|s| {
                ids.iter().for_each(|id| {
                    s.remove(id);
                })
            });
        } else {
            selected.update(|s| s.extend(ids));
        }
    };
    let clear_selection = move |_| {
        selected.set(BTreeSet::new());
        new_series_open.set(false);
    };
    // The selected books not yet in `series`, in the library's own order —
    // that is the order they're appended to an ordered series.
    let to_add = move |series_id: &str| {
        let members: Vec<String> = series.with_untracked(|ss| {
            ss.iter()
                .find(|s| s.id == series_id)
                .map(|s| s.members.books().to_vec())
                .unwrap_or_default()
        });
        selected.with_untracked(|sel| {
            books.with_untracked(|bs| {
                bs.iter()
                    .filter(|b| sel.contains(&b.id) && !members.contains(&b.id))
                    .map(|b| b.id.clone())
                    .collect::<Vec<_>>()
            })
        })
    };
    // Runs once the target series exists: adds, reloads, reports.
    let finish_add = move |series_id: String, series_name: String| {
        let ids = to_add(&series_id);
        adding.set(true);
        notice.set(None);
        spawn_local(async move {
            match add_books(&series_id, &ids).await {
                Ok(()) => {
                    let n = ids.len();
                    let books_word = if n == 1 { "book" } else { "books" };
                    notice.set(Some(format!(
                        "Added {n} {books_word} to \u{201c}{series_name}\u{201d}."
                    )));
                    selected.set(BTreeSet::new());
                    new_series_open.set(false);
                    selection_series_name.set(String::new());
                }
                Err(e) => error.set(Some(format!(
                    "Failed to add to \u{201c}{series_name}\u{201d}: {e}"
                ))),
            }
            adding.set(false);
            reload_series();
        });
    };
    let add_actions = Signal::derive(move || {
        let sel = selected.get();
        let mut actions: Vec<MenuAction> = series
            .get()
            .into_iter()
            .map(|s| {
                let missing = sel
                    .iter()
                    .filter(|id| !s.members.books().contains(id))
                    .count();
                MenuAction {
                    hint: Some(if missing == 0 {
                        "already in".to_owned()
                    } else {
                        let n = s.members.books().len();
                        if n == 1 {
                            "1 book".to_owned()
                        } else {
                            format!("{n} books")
                        }
                    }),
                    disabled: missing == 0,
                    value: s.id,
                    label: s.name,
                }
            })
            .collect();
        actions.push(MenuAction {
            value: NEW_SERIES.to_owned(),
            label: "New series\u{2026}".to_owned(),
            hint: None,
            disabled: false,
        });
        actions
    });
    let on_add_pick = move |value: String| {
        if value == NEW_SERIES {
            new_series_open.set(true);
            return;
        }
        let name = series.with_untracked(|ss| {
            ss.iter()
                .find(|s| s.id == value)
                .map(|s| s.name.clone())
                .unwrap_or_default()
        });
        finish_add(value, name);
    };
    let create_and_add = move |_| {
        let name = selection_series_name.get().trim().to_owned();
        if name.is_empty() {
            return;
        }
        adding.set(true);
        spawn_local(async move {
            match create_series(&name, selection_series_ordered.get_untracked()).await {
                Ok(created) => {
                    series.update(|ss| ss.push(created.clone()));
                    finish_add(created.id, created.name);
                }
                Err(e) => {
                    adding.set(false);
                    error.set(Some(format!(
                        "Failed to create series \u{201c}{name}\u{201d}: {e}"
                    )));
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
            <button
                class:active=move || tab.get() == Tab::Waiting
                on:click=move |_| tab.set(Tab::Waiting)
            >
                "Waiting for audio"
            </button>
        </nav>

        <Show when=move || tab.get() == Tab::Waiting>
            <WaitingEbooks books=books />
        </Show>

        <Show when=move || tab.get() == Tab::Books>
            <section class="panel">
                <h2>
                    {move || {
                        let total = books.with(Vec::len);
                        let shown = visible().len();
                        if shown == total {
                            format!("Books ({total})")
                        } else {
                            format!("Books ({shown} of {total})")
                        }
                    }}
                </h2>

                <Show when=move || new_book_open.get()>
                    <div class="stacked-form">
                        <label>
                            "Source type"
                            <select on:change=on_source_type_change>
                                <option value="epub">"epub"</option>
                                <option value="ao3">"AO3 HTML download"</option>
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
                            "ao3" => {
                                view! {
                                    <label>
                                        "AO3 HTML file"
                                        <input
                                            type="file"
                                            accept=".html,.htm"
                                            on:change=on_pick_file
                                        />
                                    </label>
                                }
                                    .into_any()
                            }
                            _ => {
                                view! {
                                    <label>
                                        "EPUB file"
                                        <input type="file" accept=".epub" on:change=on_pick_file />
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
                        body="Add an epub, an AO3 HTML download, or a folder of text files to extract your first book."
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
                <Show when=move || !books.with(Vec::is_empty)>
                    <div class="filter-line">
                        <div class="text-toggles" role="group" aria-label="Stage">
                            <FilterToggle
                                label="All"
                                count=Signal::derive(move || count_with(&|f| f.stage.clear()))
                                pressed=Signal::derive(move || stage_filter.get().is_empty())
                                on_click=move || stage_filter.set(String::new())
                            />
                            {move || {
                                stages()
                                    .into_iter()
                                    .map(|stage| {
                                        let key = stage.key();
                                        let (tone, glyph, label) = book_stage_look(stage);
                                        let count = Signal::derive(move || {
                                            count_with(&|f| f.stage = key.to_owned())
                                        });
                                        let pressed = Signal::derive(move || stage_filter.get() == key);
                                        let click = move || toggle(stage_filter, key);
                                        match glyph {
                                            Some(g) => view! {
                                                <FilterToggle label=label glyph=g tone=tone count=count pressed=pressed on_click=click />
                                            }
                                                .into_any(),
                                            None => view! {
                                                <FilterToggle label=label tone=tone count=count pressed=pressed on_click=click />
                                            }
                                                .into_any(),
                                        }
                                    })
                                    .collect_view()
                            }}
                        </div>
                        <div class="cluster">
                            <input
                                type="search"
                                class="filter-search"
                                placeholder="Title or author"
                                aria-label="Filter by title or author"
                                bind:value=query
                            />
                            <Show when=move || series.with(|s| !s.is_empty())>
                                <MenuSelect name="Series" options=series_options value=series_filter />
                            </Show>
                            // Only worth a control when there is a choice to make.
                            <Show when=move || { sources().len() > 1 }>
                                <MenuSelect name="Source" options=source_options value=source_filter />
                            </Show>
                        </div>
                    </div>
                </Show>

                {move || notice.get().map(|m| view! { <Alert tone=Tone::Success message=m /> })}

                <Show when=move || selected.with(|s| !s.is_empty())>
                    <div class="selection-bar" role="region" aria-label="Selected books">
                        <span class="selection-count">
                            {move || format!("{} selected", selected.with(BTreeSet::len))}
                        </span>
                        <MenuButton
                            label=Signal::derive(move || {
                                if adding.get() { "Adding\u{2026}".to_owned() } else { "Add to series".to_owned() }
                            })
                            glyph=Glyph::Plus
                            actions=add_actions
                            on_select=on_add_pick
                            disabled=Signal::derive(move || adding.get())
                        />
                        <Show when=move || new_series_open.get()>
                            <div class="inline-form">
                                <input
                                    type="text"
                                    placeholder="New series name"
                                    aria-label="New series name"
                                    bind:value=selection_series_name
                                />
                                <label class="checkbox-row">
                                    <input type="checkbox" bind:checked=selection_series_ordered />
                                    "ordered"
                                </label>
                                <button
                                    class="btn btn-sm"
                                    disabled=move || {
                                        adding.get() || selection_series_name.get().trim().is_empty()
                                    }
                                    on:click=create_and_add
                                >
                                    "Create and add"
                                </button>
                            </div>
                        </Show>
                        <button class="btn btn-ghost btn-sm" on:click=clear_selection>
                            "Clear selection"
                        </button>
                    </div>
                </Show>

                <Show when=move || !books.with(Vec::is_empty) && visible().is_empty()>
                    <p class="hint">"No books match these filters."</p>
                </Show>
                <Show when=move || !visible().is_empty()>
                    <div class="table-wrap">
                        <table>
                            <thead>
                                <tr>
                                    <th class="col-select">
                                        <input
                                            type="checkbox"
                                            aria-label="Select every book shown"
                                            prop:checked=all_visible_selected
                                            prop:indeterminate=move || {
                                                some_visible_selected() && !all_visible_selected()
                                            }
                                            on:change=toggle_all_visible
                                        />
                                    </th>
                                    <th>"Book"</th>
                                    <th>"Series"</th>
                                    <th>"Status"</th>
                                </tr>
                            </thead>
                            <tbody>
                                {move || {
                                    visible()
                                        .into_iter()
                                        .map(|b| {
                                            let href = format!("/books/{}", b.id);
                                            let id = b.id.clone();
                                            let is_selected = {
                                                let id = id.clone();
                                                move || selected.with(|s| s.contains(&id))
                                            };
                                            let in_series: Vec<Series> = series.with(|ss| {
                                                ss.iter()
                                                    .filter(|s| s.members.books().contains(&b.id))
                                                    .cloned()
                                                    .collect()
                                            });
                                            let versions = b.transcripts.len();
                                            let stage = b.stage();
                                            let row_selected = is_selected.clone();
                                            view! {
                                                <tr class:is-selected=row_selected>
                                                    <td class="col-select">
                                                        <input
                                                            type="checkbox"
                                                            aria-label=format!("Select {}", b.title)
                                                            prop:checked=is_selected
                                                            on:change=move |_| toggle_selected(id.clone())
                                                        />
                                                    </td>
                                                    <td>
                                                        <div class="row-title">
                                                            <A href=href>{b.title.clone()}</A>
                                                        </div>
                                                        <div class="row-meta">
                                                            <span>{b.author.clone()}</span>
                                                            <span class="meta-sep"></span>
                                                            <Tag label=b.source.clone() />
                                                            <span class="meta-sep"></span>
                                                            <span class="numeric">{chapters_label(b.chapters)}</span>
                                                            <span class="meta-sep"></span>
                                                            <span class="numeric">{words_label(b.words)}</span>
                                                        </div>
                                                    </td>
                                                    <td>
                                                        {if in_series.is_empty() {
                                                            view! { <span class="hint">"—"</span> }.into_any()
                                                        } else {
                                                            view! {
                                                                <div class="stack-tight">
                                                                    {in_series
                                                                        .into_iter()
                                                                        .map(|s| {
                                                                            view! {
                                                                                <A href=format!("/series/{}", s.id)>
                                                                                    {s.name}
                                                                                </A>
                                                                            }
                                                                        })
                                                                        .collect_view()}
                                                                </div>
                                                            }
                                                                .into_any()
                                                        }}
                                                    </td>
                                                    <td>
                                                        <div class="stack-tight">
                                                            <BookStageBadge stage=stage />
                                                            {(versions > 1)
                                                                .then(|| {
                                                                    view! {
                                                                        <span class="hint numeric">
                                                                            {format!("{versions} versions")}
                                                                        </span>
                                                                    }
                                                                })}
                                                        </div>
                                                    </td>
                                                </tr>
                                            }
                                        })
                                        .collect_view()
                                }}
                            </tbody>
                        </table>
                    </div>
                </Show>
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
