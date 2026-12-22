use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::use_navigate;
use leptos_router::NavigateOptions;

use std::collections::{BTreeSet, HashMap};

use wasm_bindgen::JsValue;

use crate::api::jobs::{
    await_job, await_job_with, create_job, CreateJob, ExtractionSource, JobStatus,
};
use crate::api::library::{
    add_book_to_series, create_series, list_books, list_series, set_book_tags, BookAction,
    BookStage, BookSummary, Membership, Series,
};
use crate::api::library_ebooks::list_library_ebooks;
use crate::api::uploads::{upload_file, upload_folder};
use crate::api::ApiError;
use crate::components::{
    book_stage_look, Alert, BookStageBadge, EmptyState, ErrorBanner, FilterToggle, Glyph, Icon,
    IconSize, MenuAction, MenuButton, MenuOption, MenuSelect, ProgressBar, Tag, Tone,
};
use crate::pages::library_ebooks::WaitingEbooks;
use crate::pages::transcript_action::{TranscriptAction, QUEUED_LABEL};

/// The series filter's value for "books in no series".
const NO_SERIES: &str = "__none__";
/// The "Add to series" menu's value for "make a new series first".
const NEW_SERIES: &str = "__new__";

/// The tag filter's value for "books with no tags".
const NO_TAG: &str = "__untagged__";
/// The "Add tag" menu's value for "type a new tag first".
const NEW_TAG: &str = "__new__";

/// The books table's filters. Empty strings mean "all".
#[derive(Clone, Default)]
struct Filters {
    stage: String,
    series: String,
    source: String,
    tag: String,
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
    match f.tag.as_str() {
        "" => {}
        NO_TAG => {
            if !book.tags.is_empty() {
                return false;
            }
        }
        tag => {
            if !book.has_tag(tag) {
                return false;
            }
        }
    }
    let query = f.query.trim().to_lowercase();
    query.is_empty()
        || book.title.to_lowercase().contains(&query)
        || book.author.to_lowercase().contains(&query)
}

/// The books table's order, as the Sort menu's values. The empty string is
/// the server's own order: by title.
const SORT_AUTHOR: &str = "author";
const SORT_MOST_WORDS: &str = "words-desc";
const SORT_FEWEST_WORDS: &str = "words-asc";
const SORT_NEWEST_AUDIO: &str = "generated-desc";
const SORT_OLDEST_AUDIO: &str = "generated-asc";

/// Reorders `books` (which arrive in title order) by `sort`. Every sort is
/// stable, so ties stay in title order. A book with no recorded generation
/// date comes after every book that has one, in either direction.
fn sort_books(books: &mut [BookSummary], sort: &str) {
    use std::cmp::Reverse;
    match sort {
        SORT_AUTHOR => books.sort_by_cached_key(|b| b.author.to_lowercase()),
        SORT_MOST_WORDS => books.sort_by_key(|b| Reverse(b.words)),
        SORT_FEWEST_WORDS => books.sort_by_key(|b| b.words),
        SORT_NEWEST_AUDIO => books.sort_by_key(|b| Reverse(b.generated_ms())),
        SORT_OLDEST_AUDIO => {
            books.sort_by_key(|b| b.generated_ms().map_or((true, 0), |ms| (false, ms)));
        }
        _ => {}
    }
}

/// "Generated 12/10/2026", in the browser's locale.
fn generated_label(ms: u64) -> String {
    // Precision loss is irrelevant at millisecond-epoch magnitudes.
    #[allow(clippy::cast_precision_loss)]
    let date: String = js_sys::Date::new(&JsValue::from_f64(ms as f64))
        .to_locale_date_string("default", &JsValue::UNDEFINED)
        .into();
    format!("Generated {date}")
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
/// The shared action (labels, confirms, job request) for a book's step.
const fn transcript_action(action: BookAction) -> TranscriptAction {
    match action {
        BookAction::Finalize => TranscriptAction::Finalize,
        BookAction::Send => TranscriptAction::Send,
        BookAction::Replace => TranscriptAction::Replace,
    }
}

/// A books-table row's Action cell: the next step for the book's latest
/// transcript, or nothing. While its job runs, the button holds a spinner
/// and a progress bar sits under it.
fn action_cell(
    book: BookSummary,
    can_publish: RwSignal<bool>,
    running: RwSignal<HashMap<String, (&'static str, u32, u32)>>,
    run: impl Fn(BookSummary, String, TranscriptAction) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    move || {
        let (transcript, action) = book.next_action(can_publish.get())?;
        let action = transcript_action(action);
        let transcript = transcript.id.clone();
        let book_id = book.id.clone();
        let progress = move || running.with(|r| r.get(&book_id).copied());
        let busy = progress.clone();
        let clicked = book.clone();
        Some(view! {
            <div class="stack-tight">
                <button
                    class="btn btn-sm"
                    disabled=move || busy().is_some()
                    on:click=move |_| run(clicked.clone(), transcript.clone(), action)
                >
                    {
                        let progress = progress.clone();
                        move || match progress() {
                            Some((label, _, _)) => view! {
                                <Icon glyph=Glyph::Spinner size=IconSize::Sm />
                                {format!("{label}\u{2026}")}
                            }
                                .into_any(),
                            None => action.button_label().into_any(),
                        }
                    }
                </button>
                {move || {
                    progress()
                        .filter(|(label, _, _)| *label != QUEUED_LABEL)
                        .map(|(label, completed, total)| {
                            view! { <ProgressBar completed=completed total=total label=label /> }
                        })
                }}
            </div>
        })
    }
}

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
    let tag_filter = RwSignal::new(String::new());
    let query = RwSignal::new(String::new());
    let filters = move || Filters {
        stage: stage_filter.get(),
        series: series_filter.get(),
        source: source_filter.get(),
        tag: tag_filter.get(),
        query: query.get(),
    };
    let sort = RwSignal::new(String::new());
    let sort_options = Signal::derive(|| {
        [
            ("", "By title"),
            (SORT_AUTHOR, "By author"),
            (SORT_MOST_WORDS, "Most words"),
            (SORT_FEWEST_WORDS, "Fewest words"),
            (SORT_NEWEST_AUDIO, "Recently generated"),
            (SORT_OLDEST_AUDIO, "Earliest generated"),
        ]
        .into_iter()
        .map(|(value, label)| MenuOption {
            value: value.to_owned(),
            label: label.to_owned(),
            count: None,
        })
        .collect::<Vec<_>>()
    });
    let visible = move || {
        let f = filters();
        let mut shown = series.with(|ss| {
            books
                .get()
                .into_iter()
                .filter(|b| matches(b, ss, &f))
                .collect::<Vec<_>>()
        });
        sort_books(&mut shown, &sort.get());
        shown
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

    // Every tag any book carries, alphabetical. Two spellings that differ
    // only in case are one tag, shown as first met.
    let all_tags = move || {
        books.with(|bs| {
            let mut tags: Vec<String> = Vec::new();
            for tag in bs.iter().flat_map(|b| &b.tags) {
                if !tags.iter().any(|t| t.to_lowercase() == tag.to_lowercase()) {
                    tags.push(tag.clone());
                }
            }
            tags.sort_by_cached_key(|t| t.to_lowercase());
            tags
        })
    };
    let tag_options = Signal::derive(move || {
        let mut options = vec![MenuOption {
            value: String::new(),
            label: "All tags".to_owned(),
            count: Some(count_with(&|f| f.tag.clear())),
        }];
        let untagged = count_with(&|f| f.tag = NO_TAG.to_owned());
        if untagged > 0 {
            options.push(MenuOption {
                value: NO_TAG.to_owned(),
                label: "Untagged".to_owned(),
                count: Some(untagged),
            });
        }
        options.extend(all_tags().into_iter().map(|tag| {
            let key = tag.clone();
            MenuOption {
                count: Some(count_with(&|f| f.tag.clone_from(&key))),
                label: tag.clone(),
                value: tag,
            }
        }));
        options
    });

    // --- The Action column: finalize or publish a book's latest transcript. ---
    // Whether the server has an audiobook library configured; publishing
    // isn't offered until it answers yes.
    let can_publish = RwSignal::new(false);
    spawn_local(async move {
        if let Ok(Some(_)) = list_library_ebooks().await {
            can_publish.set(true);
        }
    });
    // Book id -> (what its job is doing, completed, total), while it runs.
    let running = RwSignal::new(HashMap::<String, (&'static str, u32, u32)>::new());
    let action_message = RwSignal::new(None::<(Tone, String)>);

    let run_action = move |book: BookSummary, transcript: String, action: TranscriptAction| {
        let first_finalize = book
            .transcripts
            .iter()
            .find(|t| t.id == transcript)
            .is_some_and(|t| t.m4b_revision.is_none());
        if !action.confirmed(first_finalize, book.holds_in_library(&transcript)) {
            return;
        }
        let label = action.job_label();
        let book_id = book.id;
        let title = book.title;
        let set_progress = {
            let book_id = book_id.clone();
            move |label: &'static str, completed: u32, total: u32| {
                running.update(|r| {
                    r.insert(book_id.clone(), (label, completed, total));
                });
            }
        };
        set_progress(label, 0, 0);
        action_message.set(None);
        spawn_local(async move {
            let outcome = match create_job(&action.request(transcript)).await {
                Ok(job) => await_job_with(&job.id, |status| match status {
                    JobStatus::Queued => set_progress(QUEUED_LABEL, 0, 0),
                    JobStatus::Running { completed, total } => {
                        set_progress(label, *completed, *total);
                    }
                    _ => {}
                })
                .await
                .map_err(|e| format!("failed to check job status: {e}")),
                Err(e) => Err(format!("failed to start: {e}")),
            };
            running.update(|r| {
                r.remove(&book_id);
            });
            let message = match outcome {
                Ok(job) => match job.status {
                    JobStatus::Succeeded => {
                        reload_books();
                        let done = if action == TranscriptAction::Finalize {
                            "finalized"
                        } else {
                            "sent to the library"
                        };
                        (Tone::Success, format!("\u{201c}{title}\u{201d} {done}."))
                    }
                    JobStatus::Failed { reason } => {
                        let hint = if reason.contains("series") {
                            " Choose a series on the book's audiobook page."
                        } else {
                            ""
                        };
                        (
                            Tone::Danger,
                            format!("\u{201c}{title}\u{201d} failed: {reason}{hint}"),
                        )
                    }
                    JobStatus::Cancelled => {
                        (Tone::Info, format!("\u{201c}{title}\u{201d}: cancelled."))
                    }
                    JobStatus::Queued | JobStatus::Running { .. } => {
                        unreachable!(
                            "await_job_with only returns once the job leaves Queued/Running"
                        )
                    }
                },
                Err(reason) => (Tone::Danger, format!("\u{201c}{title}\u{201d}: {reason}")),
            };
            action_message.set(Some(message));
        });
    };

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
    let tagging = RwSignal::new(false);
    let new_tag_open = RwSignal::new(false);
    let selection_tag = RwSignal::new(String::new());
    let clear_selection = move |_| {
        selected.set(BTreeSet::new());
        new_series_open.set(false);
        new_tag_open.set(false);
    };
    // Adds `tag` to every selected book that lacks it, one request per
    // book, stopping at the first failure.
    let apply_tag = move |tag: String| {
        let targets: Vec<(String, Vec<String>)> = selected.with_untracked(|sel| {
            books.with_untracked(|bs| {
                bs.iter()
                    .filter(|b| sel.contains(&b.id) && !b.has_tag(&tag))
                    .map(|b| {
                        let mut tags = b.tags.clone();
                        tags.push(tag.clone());
                        (b.id.clone(), tags)
                    })
                    .collect()
            })
        });
        tagging.set(true);
        notice.set(None);
        spawn_local(async move {
            let mut failure = None;
            for (id, tags) in &targets {
                if let Err(e) = set_book_tags(id, tags).await {
                    failure = Some(e);
                    break;
                }
            }
            match failure {
                None => {
                    let n = targets.len();
                    let books_word = if n == 1 { "book" } else { "books" };
                    notice.set(Some(format!(
                        "Tagged {n} {books_word} \u{201c}{tag}\u{201d}."
                    )));
                    selected.set(BTreeSet::new());
                    new_tag_open.set(false);
                    selection_tag.set(String::new());
                }
                Some(e) => error.set(Some(format!(
                    "Failed to add the tag \u{201c}{tag}\u{201d}: {e}"
                ))),
            }
            tagging.set(false);
            reload_books();
        });
    };
    let tag_actions = Signal::derive(move || {
        let sel = selected.get();
        let mut actions: Vec<MenuAction> = all_tags()
            .into_iter()
            .map(|tag| {
                let missing = books.with(|bs| {
                    bs.iter()
                        .filter(|b| sel.contains(&b.id) && !b.has_tag(&tag))
                        .count()
                });
                MenuAction {
                    hint: (missing == 0).then(|| "already tagged".to_owned()),
                    disabled: missing == 0,
                    label: tag.clone(),
                    value: tag,
                }
            })
            .collect();
        actions.push(MenuAction {
            value: NEW_TAG.to_owned(),
            label: "New tag\u{2026}".to_owned(),
            hint: None,
            disabled: false,
        });
        actions
    });
    let on_tag_pick = move |value: String| {
        if value == NEW_TAG {
            new_tag_open.set(true);
        } else {
            apply_tag(value);
        }
    };
    let add_new_tag = move |_| {
        let tag = selection_tag.get().trim().to_owned();
        if !tag.is_empty() {
            apply_tag(tag);
        }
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
                            <Show when=move || !all_tags().is_empty()>
                                <MenuSelect name="Tag" options=tag_options value=tag_filter />
                            </Show>
                            <MenuSelect name="Sort" options=sort_options value=sort />

                        </div>
                    </div>
                </Show>

                {move || notice.get().map(|m| view! { <Alert tone=Tone::Success message=m /> })}
                {move || {
                    action_message
                        .get()
                        .map(|(tone, message)| view! { <Alert tone=tone message=message /> })
                }}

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
                        <MenuButton
                            label=Signal::derive(move || {
                                if tagging.get() { "Tagging\u{2026}".to_owned() } else { "Add tag".to_owned() }
                            })
                            glyph=Glyph::Plus
                            actions=tag_actions
                            on_select=on_tag_pick
                            disabled=Signal::derive(move || tagging.get())
                        />
                        <Show when=move || new_tag_open.get()>
                            <div class="inline-form">
                                <input
                                    type="text"
                                    placeholder="New tag"
                                    aria-label="New tag"
                                    bind:value=selection_tag
                                />
                                <button
                                    class="btn btn-sm"
                                    disabled=move || {
                                        tagging.get() || selection_tag.get().trim().is_empty()
                                    }
                                    on:click=add_new_tag
                                >
                                    "Add tag"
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
                                    <th class="col-actions">"Action"</th>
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
                                            let generated = b.generated_ms().map(generated_label);
                                            let row_selected = is_selected.clone();
                                            let action_cell = action_cell(
                                                b.clone(),
                                                can_publish,
                                                running,
                                                run_action,
                                            );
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
                                                        {(!b.tags.is_empty())
                                                            .then(|| {
                                                                view! {
                                                                    <div class="row-meta">
                                                                        {b
                                                                            .tags
                                                                            .iter()
                                                                            .map(|t| view! { <Tag label=t.clone() /> })
                                                                            .collect_view()}
                                                                    </div>
                                                                }
                                                            })}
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
                                                            {generated
                                                                .map(|label| {
                                                                    view! { <span class="hint numeric">{label}</span> }
                                                                })}
                                                        </div>
                                                    </td>
                                                    <td class="col-actions">{action_cell}</td>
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
