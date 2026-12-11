use std::collections::HashMap;

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::use_params_map;

use crate::api::audit::{
    delete_transcript, finalized_audio_url, get_analysis, get_finalized_audio,
    list_transcripts_for_book, Analysis, FinalizedAudio, LibraryState, TranscriptSummary,
};
use crate::api::jobs::{
    await_job, await_job_with, create_job, get_job, CreateJob, ExtractionSource, JobStatus,
    Narration, UncastPolicy, UpdateReport,
};
use crate::api::library::{get_book, get_library_link, set_book_tags, set_library_link, Book};
use crate::api::library_ebooks::{list_library_ebooks, LibraryEbook};
use crate::api::narration::{list_dicts, list_engines, list_voices, Dict, Engine, Voice};
use crate::api::speakers::{get_attribution, Attribution};
use crate::api::uploads::upload_file;
use crate::components::{
    Alert, AnalysisBadge, Badge, ErrorBanner, FinalizedBadge, Glyph, Icon, IconSize, LibraryBadge,
    NewChaptersBadge, ProgressBar, Tone,
};

/// The one next step a generated audiobook's row offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowAction {
    Narrate,
    Finalize,
    Send,
    Replace,
}

impl RowAction {
    fn button_label(self) -> &'static str {
        match self {
            Self::Narrate => "Narrate new chapters",
            Self::Finalize => "Finalize",
            Self::Send => "Send to library",
            Self::Replace => "Replace in library",
        }
    }

    /// What the progress bar says while the job runs.
    fn job_label(self) -> &'static str {
        match self {
            Self::Narrate => "Narrating new chapters",
            Self::Finalize => "Finalizing",
            Self::Send | Self::Replace => "Sending to the library",
        }
    }

    /// The confirm shown first, as on the audit page; `None` runs at once.
    fn confirm_message(self, first_finalize: bool, in_library: bool) -> Option<&'static str> {
        match self {
            Self::Narrate | Self::Send => None,
            Self::Finalize if first_finalize => Some(
                "Finalize this audiobook? Each segment's audio is deleted afterwards, \
                 so segments can no longer be played, analyzed, or regenerated.",
            ),
            Self::Finalize if in_library => Some(
                "Finalize the changes to this audiobook? \
                 The new chapters' segment audio is deleted afterwards. \
                 The copy in your library is replaced.",
            ),
            Self::Finalize => Some(
                "Finalize the changes to this audiobook? \
                 The new chapters' segment audio is deleted afterwards.",
            ),
            Self::Replace => Some(
                "Replace the version in your library with this one? \
                 The other version's audio comes back to this computer.",
            ),
        }
    }
}

/// Runs one `update_book` job and returns its report, or the message (and
/// tone) to show instead.
///
/// The server attaches the report just after marking the job succeeded, so
/// a `Succeeded` job without one is re-fetched a few times before it counts
/// as missing.
async fn run_update_job(
    book: String,
    source: ExtractionSource,
    dry_run: bool,
) -> Result<UpdateReport, (Tone, String)> {
    const REPORT_RETRIES: usize = 10;
    const REPORT_RETRY_MS: u64 = 200;
    let job = create_job(&CreateJob::UpdateBook {
        book,
        source,
        dry_run,
    })
    .await
    .map_err(|e| (Tone::Danger, format!("Failed to start: {e}")))?;
    let mut finished = await_job(&job.id)
        .await
        .map_err(|e| (Tone::Danger, format!("Failed to check job status: {e}")))?;
    match finished.status.clone() {
        JobStatus::Succeeded => {
            for _ in 0..REPORT_RETRIES {
                if finished.report.is_some() {
                    break;
                }
                gloo_timers::future::sleep(std::time::Duration::from_millis(REPORT_RETRY_MS)).await;
                finished = get_job(&job.id)
                    .await
                    .map_err(|e| (Tone::Danger, format!("Failed to check job status: {e}")))?;
            }
            finished.report.ok_or((
                Tone::Danger,
                "The server did not report what the update would do.".to_owned(),
            ))
        }
        JobStatus::Failed { reason } => Err((Tone::Danger, reason)),
        JobStatus::Cancelled => Err((Tone::Info, "Cancelled.".to_owned())),
        JobStatus::Queued | JobStatus::Running { .. } => {
            unreachable!("await_job only returns once the job leaves Queued/Running")
        }
    }
}

/// A book's pipeline hub: extract (always done, since you can only be here
/// for an already-extracted book) -> attribute speakers (optional) -> cast
/// & generate audiobook -> hands off to the transcript's own audit page
/// (`/transcripts/:id`) for analyze/review/finalize, which already has
/// those actions built in.
#[component]
pub fn BookDetail() -> impl IntoView {
    let params = use_params_map();
    let book = RwSignal::new(None::<Book>);
    let attribution = RwSignal::new(None::<Attribution>);
    let transcripts = RwSignal::new(Vec::<TranscriptSummary>::new());
    // Per-transcript analysis/finalized-audio status, keyed by transcript
    // id, for the "Already generated" summary — fetched alongside
    // `transcripts` itself rather than on demand, since there are usually
    // only a handful of generated transcripts per book.
    let transcript_status =
        RwSignal::new(HashMap::<String, (Option<Analysis>, Option<FinalizedAudio>)>::new());
    let deleting = RwSignal::new(None::<String>);
    let error = RwSignal::new(None::<String>);
    // The audiobook library work this book is linked to, and the library's
    // ebooks without audio to link it to (`None` while unknown, or when no
    // library is configured).
    let library_work = RwSignal::new(None::<String>);
    let library_ebooks = RwSignal::new(None::<Vec<LibraryEbook>>);
    let link_open = RwSignal::new(false);
    let link_choice = RwSignal::new(String::new());
    let link_busy = RwSignal::new(false);
    let link_error = RwSignal::new(None::<String>);

    // The book's tags, kept apart from `book` so editing them doesn't
    // re-render the whole page.
    let tags = RwSignal::new(Vec::<String>::new());
    let new_tag = RwSignal::new(String::new());
    let tags_busy = RwSignal::new(false);

    let book_id = move || params.read().get("id").unwrap_or_default();

    // Replaces the book's tags with `wanted` and shows what the server kept.
    let save_tags = move |wanted: Vec<String>| {
        let id = book_id();
        tags_busy.set(true);
        spawn_local(async move {
            match set_book_tags(&id, &wanted).await {
                Ok(saved) => {
                    tags.set(saved);
                    new_tag.set(String::new());
                }
                Err(e) => error.set(Some(format!("Failed to save tags: {e}"))),
            }
            tags_busy.set(false);
        });
    };
    let add_tag = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let tag = new_tag.get().trim().to_owned();
        if tag.is_empty() {
            return;
        }
        let mut wanted = tags.get();
        wanted.push(tag);
        save_tags(wanted);
    };

    let reload_link = move || {
        let id = book_id();
        if id.is_empty() {
            return;
        }
        spawn_local(async move {
            match get_library_link(&id).await {
                Ok(work) => library_work.set(work),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };

    let reload = move || {
        let id = book_id();
        if id.is_empty() {
            return;
        }
        spawn_local({
            let id = id.clone();
            async move {
                match get_book(&id).await {
                    Ok(b) => {
                        tags.set(b.tags.clone());
                        book.set(Some(b));
                    }
                    Err(e) => error.set(Some(e.to_string())),
                }
            }
        });
        reload_link();
        spawn_local(async move {
            match list_library_ebooks().await {
                Ok(ebooks) => library_ebooks.set(ebooks),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
        spawn_local({
            let id = id.clone();
            async move {
                match get_attribution(&id).await {
                    Ok(a) => attribution.set(a),
                    Err(e) => error.set(Some(e.to_string())),
                }
            }
        });
        spawn_local(async move {
            match list_transcripts_for_book(&id).await {
                Ok(t) => {
                    for summary in &t {
                        let transcript_id = summary.id.clone();
                        spawn_local(async move {
                            let analysis = match get_analysis(&transcript_id).await {
                                Ok(a) => a,
                                Err(e) => {
                                    error.set(Some(e.to_string()));
                                    return;
                                }
                            };
                            let finalized = match get_finalized_audio(&transcript_id).await {
                                Ok(f) => f,
                                Err(e) => {
                                    error.set(Some(e.to_string()));
                                    return;
                                }
                            };
                            transcript_status
                                .update(|m| _ = m.insert(transcript_id, (analysis, finalized)));
                        });
                    }
                    transcripts.set(t);
                }
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };
    Effect::new(move |_| {
        params.track();
        reload();
    });

    // --- Stage 2: Attribute speakers ---
    let speakers_pending = RwSignal::new(false);
    let speakers_status = RwSignal::new(None::<String>);
    let run_extract_speakers = move |_| {
        let id = book_id();
        speakers_pending.set(true);
        speakers_status.set(Some("Running…".to_string()));
        spawn_local(async move {
            let job = match create_job(&CreateJob::ExtractSpeakers { book: id }).await {
                Ok(job) => job,
                Err(e) => {
                    speakers_pending.set(false);
                    speakers_status.set(Some(format!("Failed to start: {e}")));
                    return;
                }
            };
            let outcome = await_job(&job.id).await;
            speakers_pending.set(false);
            match outcome {
                Ok(finished) => match finished.status {
                    JobStatus::Succeeded => {
                        speakers_status.set(None);
                        reload();
                    }
                    JobStatus::Failed { reason } => {
                        speakers_status.set(Some(format!("Failed: {reason}")));
                    }
                    JobStatus::Cancelled => speakers_status.set(Some("Cancelled.".to_string())),
                    JobStatus::Queued | JobStatus::Running { .. } => {
                        unreachable!("await_job only returns once the job leaves Queued/Running")
                    }
                },
                Err(e) => speakers_status.set(Some(format!("Failed to check job status: {e}"))),
            }
        });
    };

    // --- Stage 3: Cast & generate audiobook ---
    let engines = RwSignal::new(Vec::<Engine>::new());
    let engine = RwSignal::new(String::new());
    let voices = RwSignal::new(Vec::<Voice>::new());
    let narrator_voice = RwSignal::new(String::new());
    let available_dicts = RwSignal::new(Vec::<Dict>::new());
    let selected_dicts = RwSignal::new(Vec::<String>::new());
    // "narrator_only" | "cast_use_narrator" | "cast_reject"
    let narration_mode = RwSignal::new("narrator_only".to_string());
    let generate_pending = RwSignal::new(false);
    let generate_status = RwSignal::new(None::<String>);
    // (completed, total) for the render progress bar; (0, 0) while the
    // worker preflights and segments, which renders as indeterminate.
    let generate_progress = RwSignal::new((0_u32, 0_u32));

    spawn_local(async move {
        match list_engines().await {
            Ok(e) => {
                if engine.get_untracked().is_empty() {
                    if let Some(first) = e.first() {
                        engine.set(first.id.clone());
                    }
                }
                engines.set(e);
            }
            Err(e) => error.set(Some(e.to_string())),
        }
    });
    spawn_local(async move {
        match list_dicts().await {
            Ok(d) => available_dicts.set(d),
            Err(e) => error.set(Some(e.to_string())),
        }
    });
    Effect::new(move |_| {
        let selected_engine = engine.get();
        if selected_engine.is_empty() {
            return;
        }
        spawn_local(async move {
            match list_voices(&selected_engine).await {
                Ok(v) => voices.set(v),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    });

    let run_generate = move |_| {
        let id = book_id();
        let dict_ids = selected_dicts.get();
        let narration = match narration_mode.get().as_str() {
            "cast_use_narrator" => Narration::Cast {
                uncast: UncastPolicy::UseNarrator,
            },
            "cast_reject" => Narration::Cast {
                uncast: UncastPolicy::Reject,
            },
            _ => Narration::NarratorOnly,
        };
        let req = CreateJob::GenerateAudiobook {
            book: id,
            engine: engine.get(),
            narrator_voice: narrator_voice.get(),
            dicts: dict_ids,
            narration,
        };
        generate_pending.set(true);
        generate_status.set(Some("Starting…".to_string()));
        spawn_local(async move {
            let job = match create_job(&req).await {
                Ok(job) => job,
                Err(e) => {
                    generate_pending.set(false);
                    generate_status.set(Some(format!("Failed to start: {e}")));
                    return;
                }
            };
            let outcome = await_job_with(&job.id, |status| {
                let message = match status {
                    JobStatus::Queued => "Queued…",
                    // `total == 0` is `Progress::default()`, set the moment
                    // the job starts — the worker is still preflighting and
                    // segmenting, so there's no real count to show yet. The
                    // bar renders that as indeterminate; the count itself
                    // lives on the bar, not in this message.
                    JobStatus::Running { total: 0, .. } => "Preparing…",
                    JobStatus::Running { completed, total } => {
                        generate_progress.set((*completed, *total));
                        "Rendering segments…"
                    }
                    _ => return,
                };
                generate_status.set(Some(message.to_string()));
            })
            .await;
            generate_pending.set(false);
            generate_progress.set((0, 0));
            match outcome {
                Ok(finished) => match finished.status {
                    JobStatus::Succeeded => {
                        generate_status.set(None);
                        reload();
                    }
                    JobStatus::Failed { reason } => {
                        generate_status.set(Some(format!("Failed: {reason}")));
                    }
                    JobStatus::Cancelled => generate_status.set(Some("Cancelled.".to_string())),
                    JobStatus::Queued | JobStatus::Running { .. } => {
                        unreachable!("await_job only returns once the job leaves Queued/Running")
                    }
                },
                Err(e) => generate_status.set(Some(format!("Failed to check job status: {e}"))),
            }
        });
    };

    let delete_transcript_click = move |transcript_id: String| {
        deleting.set(Some(transcript_id.clone()));
        spawn_local(async move {
            match delete_transcript(&transcript_id).await {
                Ok(()) => {
                    deleting.set(None);
                    reload();
                }
                Err(e) => {
                    deleting.set(None);
                    error.set(Some(e.to_string()));
                }
            }
        });
    };

    // --- Update the book from a newer copy of the story ---
    let update_open = RwSignal::new(false);
    // "ao3" | "epub"
    let update_kind = RwSignal::new("ao3".to_string());
    let update_source = RwSignal::new(None::<ExtractionSource>);
    let update_busy = RwSignal::new(None::<&'static str>);
    let update_preview = RwSignal::new(None::<UpdateReport>);
    let update_message = RwSignal::new(None::<(Tone, String)>);

    // Dry-runs the update against an uploaded source, to show what it would do.
    let preview_update = move |source: ExtractionSource| {
        update_busy.set(Some("Checking…"));
        spawn_local(async move {
            match run_update_job(book_id(), source, true).await {
                Ok(report) => update_preview.set(Some(report)),
                Err((tone, message)) => update_message.set(Some((tone, message))),
            }
            update_busy.set(None);
        });
    };

    let on_pick_update_file = move |ev: leptos::ev::Event| {
        let input = event_target::<web_sys::HtmlInputElement>(&ev);
        let Some(file) = input.files().and_then(|files| files.item(0)) else {
            return;
        };
        update_preview.set(None);
        update_message.set(None);
        update_source.set(None);
        update_busy.set(Some("Uploading…"));
        let kind = update_kind.get_untracked();
        spawn_local(async move {
            match upload_file(&file, &kind).await {
                Ok(path) => {
                    let source = if kind == "epub" {
                        ExtractionSource::Epub { path }
                    } else {
                        ExtractionSource::Ao3 { path }
                    };
                    update_source.set(Some(source.clone()));
                    preview_update(source);
                }
                Err(e) => {
                    update_busy.set(None);
                    update_message.set(Some((Tone::Danger, format!("Upload failed: {e}"))));
                }
            }
        });
    };

    let apply_update = move |_| {
        let Some(source) = update_source.get_untracked() else {
            return;
        };
        update_busy.set(Some("Updating…"));
        spawn_local(async move {
            match run_update_job(book_id(), source, false).await {
                Ok(report) => {
                    update_preview.set(None);
                    update_source.set(None);
                    update_open.set(false);
                    update_message.set(Some((
                        Tone::Success,
                        format!("Updated. {}", report.summary()),
                    )));
                    reload();
                }
                Err((tone, message)) => update_message.set(Some((tone, message))),
            }
            update_busy.set(None);
        });
    };

    // --- Link the book to its work in the audiobook library ---
    let save_link = move |_| {
        let work = link_choice.get_untracked();
        if work.is_empty() {
            return;
        }
        link_busy.set(true);
        link_error.set(None);
        spawn_local(async move {
            match set_library_link(&book_id(), &work).await {
                Ok(_) => {
                    link_open.set(false);
                    reload_link();
                }
                Err(e) => link_error.set(Some(e.to_string())),
            }
            link_busy.set(false);
        });
    };

    // --- Row actions: narrate new chapters, finalize, send to the library ---
    // The transcript a row action is running for, and what it's doing
    // ("Narrating new chapters", "Finalizing", "Sending to the library").
    let row_job = RwSignal::new(None::<(String, &'static str)>);
    let row_progress = RwSignal::new((0_u32, 0_u32));
    let row_message = RwSignal::new(None::<(Tone, String)>);

    let run_row_job = move |transcript_id: String, label: &'static str, request: CreateJob| {
        let is_publish = matches!(request, CreateJob::PublishAudiobook { .. });
        row_job.set(Some((transcript_id, label)));
        row_progress.set((0, 0));
        row_message.set(None);
        spawn_local(async move {
            let job = match create_job(&request).await {
                Ok(job) => job,
                Err(e) => {
                    row_job.set(None);
                    row_message.set(Some((Tone::Danger, format!("Failed to start: {e}"))));
                    return;
                }
            };
            let outcome = await_job_with(&job.id, |status| {
                if let JobStatus::Running { completed, total } = status {
                    if *total != 0 {
                        row_progress.set((*completed, *total));
                    }
                }
            })
            .await;
            row_job.set(None);
            row_progress.set((0, 0));
            match outcome {
                Ok(finished) => match finished.status {
                    JobStatus::Succeeded => reload(),
                    JobStatus::Failed { reason } => {
                        let hint = if is_publish && reason.contains("series") {
                            " Choose a series on the audiobook's page."
                        } else {
                            ""
                        };
                        row_message.set(Some((Tone::Danger, format!("Failed: {reason}{hint}"))));
                    }
                    JobStatus::Cancelled => {
                        row_message.set(Some((Tone::Info, "Cancelled.".to_owned())));
                    }
                    JobStatus::Queued | JobStatus::Running { .. } => {
                        unreachable!(
                            "await_job_with only returns once the job leaves Queued/Running"
                        )
                    }
                },
                Err(e) => row_message.set(Some((
                    Tone::Danger,
                    format!("Failed to check job status: {e}"),
                ))),
            }
        });
    };

    // Confirms where the audit page does, then starts the row's job.
    let run_row_action =
        move |transcript_id: String, action: RowAction, first_finalize: bool, in_library: bool| {
            if let Some(message) = action.confirm_message(first_finalize, in_library) {
                if !window().confirm_with_message(message).unwrap_or(false) {
                    return;
                }
            }
            let request = match action {
                RowAction::Narrate => CreateJob::ExtendTranscript {
                    transcript: transcript_id.clone(),
                },
                RowAction::Finalize => CreateJob::FinalizeAudiobook {
                    transcript: transcript_id.clone(),
                },
                RowAction::Send | RowAction::Replace => CreateJob::PublishAudiobook {
                    transcript: transcript_id.clone(),
                    series: None,
                    replace: action == RowAction::Replace,
                },
            };
            run_row_job(transcript_id, action.job_label(), request);
        };

    view! {
        {move || error.get().map(|m| view! { <ErrorBanner message=m /> })}
        {move || book.get().map(|b| {
            let chapter_count = u32::try_from(b.chapters.len()).unwrap_or(u32::MAX);
            view! {
            <div class="page-header">
                <div class="page-header-text">
                    <h1>{b.title.clone()}</h1>
                    <p>{format!("by {}", b.author)}</p>
                </div>
            </div>

            <div class="cluster">
                <span class="hint">
                    {move || if tags.with(Vec::is_empty) { "No tags" } else { "Tags" }}
                </span>
                {move || {
                    tags.get()
                        .into_iter()
                        .map(|tag| {
                            let label = format!("Remove the tag {tag}");
                            let removed = tag.clone();
                            let remove = move |_| {
                                save_tags(
                                    tags.get_untracked()
                                        .into_iter()
                                        .filter(|t| *t != removed)
                                        .collect(),
                                );
                            };
                            view! {
                                <button
                                    class="btn btn-ghost btn-sm"
                                    aria-label=label.clone()
                                    title=label
                                    disabled=move || tags_busy.get()
                                    on:click=remove
                                >
                                    {tag}
                                    <Icon glyph=Glyph::Close size=IconSize::Sm />
                                </button>
                            }
                        })
                        .collect_view()
                }}
                <form class="inline-form" on:submit=add_tag>
                    <input
                        type="text"
                        placeholder="Add a tag"
                        aria-label="Add a tag"
                        bind:value=new_tag
                    />
                    <button
                        class="btn btn-sm"
                        type="submit"
                        disabled=move || tags_busy.get() || new_tag.get().trim().is_empty()
                    >
                        "Add tag"
                    </button>
                </form>
            </div>

            <section class="panel">
                <div class="panel-header">
                    <div class="panel-title-row">
                        <span class="step-number">"1"</span>
                        <h2>"Extract"</h2>
                    </div>
                    <div class="cluster">
                        <span class="hint numeric">
                            {match b.chapters.len() {
                                1 => "1 chapter".to_owned(),
                                n => format!("{n} chapters"),
                            }}
                        </span>
                        <Badge tone=Tone::Success glyph=Glyph::Check label="Extracted" />
                        <button
                        class="btn btn-sm"
                        aria-expanded=move || update_open.get().to_string()
                        on:click=move |_| update_open.update(|o| *o = !*o)
                        disabled=move || update_busy.get().is_some()
                    >
                        {move || match update_busy.get() {
                            Some(text) => view! {
                                <Icon glyph=Glyph::Spinner size=IconSize::Sm />
                                {text}
                            }.into_any(),
                            None => view! {
                                <Icon glyph=Glyph::Refresh size=IconSize::Sm />
                                "Update from a newer copy"
                            }.into_any(),
                        }}
                        </button>
                    </div>
                </div>
                {
                    let title = b.title.clone();
                    move || library_ebooks.get().map(|ebooks| {
                        // Ebooks titled like this book first.
                        let mut ordered = ebooks.clone();
                        ordered.sort_by_key(|e| !e.title.eq_ignore_ascii_case(&title));
                        let linked = library_work.get();
                        let linked_title = linked
                            .as_ref()
                            .and_then(|w| ebooks.iter().find(|e| &e.id == w))
                            .map(|e| e.title.clone());
                        let default_choice = linked
                            .clone()
                            .filter(|w| ordered.iter().any(|e| &e.id == w))
                            .or_else(|| ordered.first().map(|e| e.id.clone()))
                            .unwrap_or_default();
                        let is_linked = linked.is_some();
                        let toggle = move |_| {
                            link_choice.set(default_choice.clone());
                            link_error.set(None);
                            link_open.update(|o| *o = !*o);
                        };
                        view! {
                            <div class="cluster">
                                <span class="hint">
                                    {if is_linked {
                                        match linked_title {
                                            Some(t) => format!("Linked to a library work — {t}"),
                                            None => "Linked to a library work".to_owned(),
                                        }
                                    } else {
                                        "Not linked to a library work. Linking puts the audiobook beside its ebook in the library.".to_owned()
                                    }}
                                </span>
                                <button
                                    class=if is_linked { "btn btn-sm btn-ghost" } else { "btn btn-sm" }
                                    aria-expanded=move || link_open.get().to_string()
                                    on:click=toggle
                                >
                                    {if is_linked { "Change" } else { "Link to library ebook" }}
                                </button>
                            </div>
                            {move || link_open.get().then(|| {
                                let options = ordered.clone();
                                view! {
                                    <div class="stacked-form">
                                        <label>
                                            "Library ebook"
                                            <select
                                                prop:value=move || link_choice.get()
                                                on:change=move |ev| link_choice.set(event_target_value(&ev))
                                                disabled=move || link_busy.get()
                                            >
                                                {options.into_iter().map(|e| {
                                                    let label = match &e.series {
                                                        Some(s) => format!("{} — {} ({s})", e.title, e.author),
                                                        None => format!("{} — {}", e.title, e.author),
                                                    };
                                                    view! { <option value=e.id.clone()>{label}</option> }
                                                }).collect_view()}
                                            </select>
                                        </label>
                                        <div class="cluster">
                                            <button
                                                class="btn"
                                                on:click=save_link
                                                disabled=move || link_busy.get()
                                            >
                                                "Save link"
                                            </button>
                                            <button
                                                class="btn btn-ghost"
                                                on:click=move |_| link_open.set(false)
                                            >
                                                "Cancel"
                                            </button>
                                        </div>
                                        {move || link_error.get().map(|m| view! {
                                            <Alert tone=Tone::Danger message=m />
                                        })}
                                    </div>
                                }
                            })}
                        }
                    })
                }
                <Show when=move || update_open.get()>
                    <div class="stacked-form">
                        <label>
                            "Source"
                            <select
                                prop:value=move || update_kind.get()
                                on:change=move |ev| {
                                    update_kind.set(event_target_value(&ev));
                                    update_source.set(None);
                                    update_preview.set(None);
                                }
                                disabled=move || update_busy.get().is_some()
                            >
                                <option value="ao3">"AO3 HTML download"</option>
                                <option value="epub">"EPUB file"</option>
                            </select>
                        </label>
                        <label>
                            "File"
                            <input
                                type="file"
                                accept=move || if update_kind.get() == "epub" {
                                    ".epub"
                                } else {
                                    ".html,.htm"
                                }
                                on:change=on_pick_update_file
                                disabled=move || update_busy.get().is_some()
                            />
                            <span class="field-hint">
                                "Upload the whole story again. Chapters that are already narrated are kept; only what comes after them is replaced."
                            </span>
                        </label>
                        {move || update_preview.get().map(|report| {
                            let changes = report.changes_anything();
                            let warn = report.transcripts_trimmed > 0 && !report.dropped.is_empty();
                            let trimmed = report.transcripts_trimmed;
                            view! {
                                <Alert
                                    tone=Tone::Info
                                    title="This update would:"
                                    message=report.summary()
                                />
                                {warn.then(|| view! {
                                    <Alert
                                        tone=Tone::Warning
                                        message=format!(
                                            "The replaced chapters are removed from {trimmed} audiobook(s) of this book. This can't be undone."
                                        )
                                    />
                                })}
                                {changes.then(|| view! {
                                    <div class="cluster">
                                        <button
                                            class="btn"
                                            on:click=apply_update
                                            disabled=move || update_busy.get().is_some()
                                        >
                                            "Apply update"
                                        </button>
                                        <button
                                            class="btn btn-ghost"
                                            on:click=move |_| {
                                                update_preview.set(None);
                                                update_source.set(None);
                                            }
                                        >
                                            "Cancel"
                                        </button>
                                    </div>
                                })}
                            }
                        })}
                    </div>
                </Show>
                {move || update_message.get().map(|(tone, message)| view! {
                    <Alert tone=tone message=message />
                })}
            </section>

            <section class="panel">
                <div class="panel-title-row">
                    <span class="step-number">"2"</span>
                    <h2>"Attribute speakers"</h2>
                </div>
                <p class="hint">
                    "Optional — only needed to cast different voices per character."
                </p>
                {move || match attribution.get() {
                    Some(a) => view! {
                        <div class="stack">
                            <div class="row-meta">
                                <Badge
                                    tone=Tone::Success
                                    glyph=Glyph::Check
                                    label="Attributed"
                                />
                                <span class="meta-sep"></span>
                                <span class="numeric">
                                    {format!("{} dialogue span(s)", a.spans.len())}
                                </span>
                            </div>
                            <p>
                                <A href="/speakers">
                                    "Review detected speakers"
                                    <Icon glyph=Glyph::ArrowRight size=IconSize::Sm />
                                </A>
                            </p>
                        </div>
                    }.into_any(),
                    None => view! {
                        <div class="stack">
                            <div><Badge tone=Tone::Neutral label="Not run yet" /></div>
                            <div>
                                <button
                                    class="btn"
                                    on:click=run_extract_speakers
                                    disabled=move || speakers_pending.get()
                                >
                                    {move || if speakers_pending.get() {
                                        view! {
                                            <Icon glyph=Glyph::Spinner size=IconSize::Sm />
                                            "Detecting speakers…"
                                        }.into_any()
                                    } else {
                                        view! { "Detect speakers" }.into_any()
                                    }}
                                </button>
                            </div>
                            {move || speakers_status.get().map(|s| view! {
                                <Alert tone=Tone::Info message=s />
                            })}
                        </div>
                    }.into_any(),
                }}
            </section>

            <section class="panel">
                <div class="panel-title-row">
                    <span class="step-number">"3"</span>
                    <h2>"Cast & generate audiobook"</h2>
                </div>
                {move || (!transcripts.get().is_empty()).then(|| view! {
                    <div>
                        <div class="label-caps">"Already generated"</div>
                        <div class="table-wrap">
                            <table>
                                <thead>
                                    <tr>
                                        <th>"Audiobook"</th>
                                        <th>"Chapters"</th>
                                        <th>"Status"</th>
                                        <th>"Library"</th>
                                        <th class="col-actions"></th>
                                    </tr>
                                </thead>
                                <tbody>
                                    {transcripts.get().into_iter().map(|t| {
                                        let href = format!("/transcripts/{}", t.id);
                                        let (analysis, finalized) = transcript_status
                                            .get()
                                            .get(&t.id)
                                            .cloned()
                                            .unwrap_or_default();
                                        let revision = t.revision;
                                        let audio_href = finalized_audio_url(&t.id);
                                        let is_deleting = {
                                            let transcript_id = t.id.clone();
                                            Signal::derive(move || {
                                                deleting.get().as_deref() == Some(transcript_id.as_str())
                                            })
                                        };
                                        // `chapters == 0` is an older server: show nothing.
                                        let missing = if t.chapters == 0 {
                                            0
                                        } else {
                                            chapter_count.saturating_sub(t.chapters)
                                        };
                                        let stale = finalized
                                            .as_ref()
                                            .is_some_and(|f| f.revision != t.revision);
                                        let library = finalized.as_ref().map(|f| f.library.clone());
                                        let in_library = library == Some(LibraryState::InLibrary);
                                        // First match wins; publishing needs a loaded `FinalizedAudio`.
                                        let action = if missing > 0 {
                                            Some(RowAction::Narrate)
                                        } else if !t.finalized || stale {
                                            Some(RowAction::Finalize)
                                        } else {
                                            finalized.as_ref().filter(|f| f.can_publish()).and_then(|f| {
                                                match f.library {
                                                    LibraryState::NotInLibrary | LibraryState::Missing => {
                                                        Some(RowAction::Send)
                                                    }
                                                    LibraryState::OtherTranscript { .. } => {
                                                        Some(RowAction::Replace)
                                                    }
                                                    LibraryState::InLibrary | LibraryState::Unknown => None,
                                                }
                                            })
                                        };
                                        let first_finalize = t.sealed_segments == 0;
                                        let has_finalized = finalized.is_some();
                                        let is_running_this = {
                                            let transcript_id = t.id.clone();
                                            move || {
                                                row_job
                                                    .get()
                                                    .is_some_and(|(id, _)| id == transcript_id)
                                            }
                                        };
                                        view! {
                                            <tr>
                                                <td>
                                                    <A href=href>
                                                        {format!("{} · revision {revision}", t.engine)}
                                                    </A>
                                                </td>
                                                <td>
                                                    <span class="numeric">
                                                        {if t.chapters > 0 {
                                                            format!("{} / {chapter_count}", t.chapters)
                                                        } else {
                                                            "—".to_owned()
                                                        }}
                                                    </span>
                                                </td>
                                                <td>
                                                    <div class="cluster">
                                                        {(missing > 0).then(|| view! {
                                                            <NewChaptersBadge count=missing />
                                                        })}
                                                        // Analysis is moot once clips are gone.
                                                        {(!t.finalized).then(|| view! {
                                                            <AnalysisBadge
                                                                analysis=analysis
                                                                current_revision=revision
                                                            />
                                                        })}
                                                        <FinalizedBadge
                                                            finalized=finalized
                                                            current_revision=revision
                                                        />
                                                    </div>
                                                </td>
                                                <td>
                                                    {library.map(|library| view! {
                                                        <LibraryBadge library=library />
                                                    })}
                                                </td>
                                                <td class="col-actions">
                                                    <div class="row-actions">
                                                        {action.map(|action| view! {
                                                            <button
                                                                class="btn btn-sm"
                                                                on:click={
                                                                    let transcript_id = t.id.clone();
                                                                    move |_| run_row_action(
                                                                        transcript_id.clone(),
                                                                        action,
                                                                        first_finalize,
                                                                        in_library,
                                                                    )
                                                                }
                                                                disabled=move || row_job.get().is_some()
                                                            >
                                                                {move || if is_running_this() {
                                                                    view! {
                                                                        <Icon glyph=Glyph::Spinner size=IconSize::Sm />
                                                                        {format!("{}…", action.job_label())}
                                                                    }.into_any()
                                                                } else {
                                                                    view! {
                                                                        {(action == RowAction::Narrate).then(|| view! {
                                                                            <Icon glyph=Glyph::Waveform size=IconSize::Sm />
                                                                        })}
                                                                        {action.button_label()}
                                                                    }.into_any()
                                                                }}
                                                            </button>
                                                        })}
                                                        {has_finalized.then(|| view! {
                                                            <a
                                                                class="btn btn-ghost btn-icon btn-sm"
                                                                href=audio_href
                                                                download=""
                                                                aria-label="Download m4b"
                                                            >
                                                                <Icon
                                                                    glyph=Glyph::Download
                                                                    size=IconSize::Sm
                                                                />
                                                            </a>
                                                        })}
                                                        <button
                                                            class="btn btn-danger btn-sm btn-icon"
                                                            aria-label="Delete this audiobook"
                                                            on:click={
                                                                let transcript_id = t.id.clone();
                                                                move |_| delete_transcript_click(transcript_id.clone())
                                                            }
                                                            disabled=move || is_deleting.get() || row_job.get().is_some()
                                                        >
                                                            {move || if is_deleting.get() {
                                                                view! { <Icon glyph=Glyph::Spinner size=IconSize::Sm /> }.into_any()
                                                            } else {
                                                                view! { <Icon glyph=Glyph::Trash size=IconSize::Sm /> }.into_any()
                                                            }}
                                                        </button>
                                                    </div>
                                                </td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>
                        <Show when=move || row_job.get().is_some()>
                            <ProgressBar
                                completed=Signal::derive(move || row_progress.get().0)
                                total=Signal::derive(move || row_progress.get().1)
                                label=row_job.get().map_or("", |(_, label)| label)
                            />
                        </Show>
                        {move || row_message.get().map(|(tone, message)| view! {
                            <Alert tone=tone message=message />
                        })}
                    </div>
                })}
                {move || attribution.get().filter(|a| !a.spans.is_empty()).map(|_| view! {
                    <p class="hint">
                        <A href="/narration">
                            "Assign voices to detected speakers"
                            <Icon glyph=Glyph::ArrowRight size=IconSize::Sm />
                        </A>
                    </p>
                })}
                <label>
                    "Engine"
                    <select on:change=move |ev| engine.set(event_target_value(&ev))>
                        {move || engines.get().into_iter().map(|e| {
                            let is_selected = e.id == engine.get();
                            view! { <option value=e.id.clone() selected=is_selected>{e.id.clone()}</option> }
                        }).collect_view()}
                    </select>
                </label>
                <label>
                    "Narrator voice"
                    <select on:change=move |ev| narrator_voice.set(event_target_value(&ev))>
                        <option value="">"Select a voice…"</option>
                        {move || voices.get().into_iter().map(|v| {
                            let is_selected = v.id == narrator_voice.get();
                            view! { <option value=v.id.clone() selected=is_selected>{v.id.clone()}</option> }
                        }).collect_view()}
                    </select>
                </label>
                <fieldset>
                    <legend>"Pronunciation dicts"</legend>
                    <Show when=move || available_dicts.get().is_empty()>
                        <p class="field-hint">
                            "None defined. Add one on the Narration page to correct how the engine says proper nouns."
                        </p>
                    </Show>
                    {move || available_dicts.get().into_iter().map(|d| {
                        let id = d.id.clone();
                        let checked = selected_dicts.get().contains(&id);
                        let on_toggle = {
                            let id = id.clone();
                            move |_| selected_dicts.update(|s| {
                                if let Some(pos) = s.iter().position(|x| x == &id) {
                                    s.remove(pos);
                                } else {
                                    s.push(id.clone());
                                }
                            })
                        };
                        view! {
                            <label class="checkbox-row">
                                <input type="checkbox" checked=checked on:change=on_toggle />
                                {d.name.clone()}
                            </label>
                        }
                    }).collect_view()}
                </fieldset>
                <label>
                    "Narration"
                    <select on:change=move |ev| narration_mode.set(event_target_value(&ev))>
                        <option value="narrator_only">"Narrator only"</option>
                        <option value="cast_use_narrator">"Cast by speaker (use narrator voice for anyone uncast)"</option>
                        <option value="cast_reject">"Cast by speaker (reject if anyone is uncast)"</option>
                    </select>
                </label>
                <Show when=move || generate_pending.get()>
                    <ProgressBar
                        completed=Signal::derive(move || generate_progress.get().0)
                        total=Signal::derive(move || generate_progress.get().1)
                        label="Rendering segments"
                    />
                </Show>
                {move || generate_status.get().map(|s| view! {
                    <Alert tone=Tone::Info message=s />
                })}
                <button
                    class="btn btn-primary"
                    on:click=run_generate
                    disabled=move || generate_pending.get()
                >
                    {move || if generate_pending.get() {
                        view! {
                            <Icon glyph=Glyph::Spinner size=IconSize::Sm />
                            "Generating…"
                        }.into_any()
                    } else {
                        view! {
                            <Icon glyph=Glyph::Waveform size=IconSize::Sm />
                            "Generate audiobook"
                        }.into_any()
                    }}
                </button>
            </section>

            <section class="panel">
                <h2>"Chapters"</h2>
                <p class="hint">
                    "Click a chapter to review its extracted text before generating audio."
                </p>
                <ol class="list">
                    {b.chapters.iter().enumerate().map(|(i, c)| {
                        let title = c.title.clone().unwrap_or_else(|| format!("Chapter {}", i + 1));
                        let body = c.body.clone();
                        let expanded = RwSignal::new(false);
                        view! {
                            <li>
                                <button
                                    class="chapter-toggle"
                                    aria-expanded=move || expanded.get().to_string()
                                    on:click=move |_| expanded.update(|e| *e = !*e)
                                >
                                    <Icon
                                        glyph=Glyph::ChevronRight
                                        size=IconSize::Sm
                                        class="icon-chevron"
                                    />
                                    {title.clone()}
                                </button>
                                <Show when=move || expanded.get()>
                                    <pre class="chapter-text">{body.clone()}</pre>
                                </Show>
                            </li>
                        }
                    }).collect_view()}
                </ol>
            </section>
        }})}
    }
}
