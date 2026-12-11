use std::collections::{BTreeMap, HashMap};

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::use_params_map;

use super::audit_edit::{ChapterHeading, RegenState, RegeneratePanel, SegmentEditor};
use crate::api::audit::{
    finalized_audio_url, get_analysis, get_finalized_audio, get_review, get_transcript,
    set_review_status, Analysis, FinalizedAudio, LibraryState, Review, ReviewStatus, Segment,
    Transcript,
};
use crate::api::clip_audio_url;
use crate::api::jobs::{await_job_with, create_job, CreateJob, JobStatus};
use crate::api::library::{list_chapter_titles, list_series, Series};
use crate::api::narration::list_voices;
use crate::components::{
    Alert, AnalysisBadge, Badge, ErrorBanner, FinalizedBadge, Glyph, Icon, IconSize, LibraryBadge,
    ProgressBar, ReviewBadge, Tone,
};

#[component]
pub fn Audit() -> impl IntoView {
    let params = use_params_map();
    let transcript = RwSignal::new(None::<Transcript>);
    let analysis = RwSignal::new(None::<Analysis>);
    let review = RwSignal::new(None::<Review>);
    let finalized = RwSignal::new(None::<FinalizedAudio>);
    let finalize_pending = RwSignal::new(false);
    let finalize_status = RwSignal::new(None::<String>);
    // (completed, total) for the finalize job's progress bar; (0, 0) while
    // the worker is still preflighting, which renders as indeterminate.
    let finalize_progress = RwSignal::new((0_u32, 0_u32));
    // The same three for the analysis job.
    let analysis_pending = RwSignal::new(false);
    let analysis_status = RwSignal::new(None::<String>);
    let analysis_progress = RwSignal::new((0_u32, 0_u32));
    // Series that contain this transcript's book; a choice is needed only
    // when there are two or more.
    let book_series = RwSignal::new(Vec::<Series>::new());
    // How many chapters the transcript's book has now (0 until loaded).
    let book_chapters = RwSignal::new(0_usize);
    let publish_series = RwSignal::new(String::new()); // chosen series id; "" = none yet
    let publish_pending = RwSignal::new(false);
    let publish_status = RwSignal::new(None::<(Tone, String)>);
    let error = RwSignal::new(None::<String>);
    // A ready-to-play URL for a segment's clip. Whole-file playback of the
    // finalized m4b is gone; it can only be downloaded.
    let now_playing = RwSignal::new(None::<String>);
    let flagged_only = RwSignal::new(false);
    // Segments queued for regeneration, chapter titles by index, and the
    // voices of the transcript's engine (for the segment editor).
    let batch = RwSignal::new(BTreeMap::new());
    let regen = RegenState::new();
    let titles = RwSignal::new(BTreeMap::<u32, Option<String>>::new());
    let voices = RwSignal::new(Vec::<String>::new());

    let transcript_id = move || params.get().get("id").unwrap_or_default();

    let reload = move || {
        let id = transcript_id();
        if id.is_empty() {
            return;
        }
        spawn_local({
            let id = id.clone();
            async move {
                match get_transcript(&id).await {
                    Ok(t) => {
                        let book = t.book.clone();
                        let engine = t.engine.clone();
                        transcript.set(Some(t));
                        match list_chapter_titles(&book).await {
                            Ok(list) => {
                                book_chapters.set(list.len());
                                titles.set(list.into_iter().map(|c| (c.index, c.title)).collect())
                            }
                            Err(e) => error.set(Some(e.to_string())),
                        }
                        // Without voices the editor only offers the current one.
                        voices.set(
                            list_voices(&engine)
                                .await
                                .map(|all| all.into_iter().map(|v| v.id).collect())
                                .unwrap_or_default(),
                        );
                        match list_series().await {
                            Ok(all) => book_series.set(
                                all.into_iter()
                                    .filter(|s| s.members.books().contains(&book))
                                    .collect(),
                            ),
                            Err(e) => error.set(Some(e.to_string())),
                        }
                    }
                    Err(e) => error.set(Some(e.to_string())),
                }
            }
        });
        spawn_local({
            let id = id.clone();
            async move {
                match get_analysis(&id).await {
                    Ok(a) => analysis.set(a),
                    Err(e) => error.set(Some(e.to_string())),
                }
            }
        });
        spawn_local({
            let id = id.clone();
            async move {
                match get_review(&id).await {
                    Ok(r) => review.set(r),
                    Err(e) => error.set(Some(e.to_string())),
                }
            }
        });
        spawn_local(async move {
            match get_finalized_audio(&id).await {
                Ok(f) => finalized.set(f),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };
    Effect::new(move |_| {
        params.track();
        reload();
    });

    let run_analysis = move |_| {
        let id = transcript_id();
        analysis_pending.set(true);
        analysis_status.set(Some("Starting…".to_string()));
        spawn_local(async move {
            let job = match create_job(&CreateJob::AnalyzeSegments { transcript: id }).await {
                Ok(job) => job,
                Err(e) => {
                    analysis_pending.set(false);
                    analysis_status.set(Some(format!("Failed to start: {e}")));
                    return;
                }
            };
            let outcome = await_job_with(&job.id, |status| match status {
                JobStatus::Queued => analysis_status.set(Some("Queued…".to_string())),
                JobStatus::Running { completed, total } => {
                    analysis_progress.set((*completed, *total));
                    analysis_status.set(Some("Analyzing…".to_string()));
                }
                _ => (),
            })
            .await;
            analysis_pending.set(false);
            analysis_progress.set((0, 0));
            match outcome {
                Ok(finished) => match finished.status {
                    JobStatus::Succeeded => {
                        analysis_status.set(None);
                        reload();
                    }
                    JobStatus::Failed { reason } => {
                        analysis_status.set(Some(format!("Failed: {reason}")));
                    }
                    JobStatus::Cancelled => analysis_status.set(Some("Cancelled.".to_string())),
                    JobStatus::Queued | JobStatus::Running { .. } => {
                        unreachable!(
                            "await_job_with only returns once the job leaves Queued/Running"
                        )
                    }
                },
                Err(e) => analysis_status.set(Some(format!("Failed to check job status: {e}"))),
            }
        });
    };

    let run_finalize = move |_| {
        // Finalizing deletes the segments' audio; there is no undo.
        let appending = transcript
            .get_untracked()
            .is_some_and(|t| t.sealed_segments > 0);
        let in_library = finalized
            .get_untracked()
            .is_some_and(|f| f.library == LibraryState::InLibrary);
        let message = if appending && in_library {
            "Finalize the changes to this audiobook? \
             The new chapters' segment audio is deleted afterwards. \
             The copy in your library is replaced."
        } else if appending {
            "Finalize the changes to this audiobook? \
             The new chapters' segment audio is deleted afterwards."
        } else {
            "Finalize this audiobook? Each segment's audio is deleted afterwards, \
             so segments can no longer be played, analyzed, or regenerated."
        };
        let confirmed = window().confirm_with_message(message).unwrap_or(false);
        if !confirmed {
            return;
        }
        let id = transcript_id();
        finalize_pending.set(true);
        finalize_status.set(Some("Starting…".to_string()));
        spawn_local(async move {
            let job = match create_job(&CreateJob::FinalizeAudiobook { transcript: id }).await {
                Ok(job) => job,
                Err(e) => {
                    finalize_pending.set(false);
                    finalize_status.set(Some(format!("Failed to start: {e}")));
                    return;
                }
            };
            let outcome = await_job_with(&job.id, |status| {
                match status {
                    JobStatus::Queued => {
                        finalize_status.set(Some("Queued…".to_string()));
                    }
                    JobStatus::Running { completed, total } => {
                        // The bar carries the count now; the message only
                        // names the phase.
                        finalize_progress.set((*completed, *total));
                        finalize_status.set(Some("Finalizing…".to_string()));
                    }
                    _ => (),
                }
            })
            .await;
            finalize_pending.set(false);
            finalize_progress.set((0, 0));
            match outcome {
                Ok(finished) => match finished.status {
                    JobStatus::Succeeded => {
                        finalize_status.set(None);
                        reload();
                    }
                    JobStatus::Failed { reason } => {
                        finalize_status.set(Some(format!("Failed: {reason}")));
                    }
                    JobStatus::Cancelled => finalize_status.set(Some("Cancelled.".to_string())),
                    JobStatus::Queued | JobStatus::Running { .. } => {
                        unreachable!(
                            "await_job_with only returns once the job leaves Queued/Running"
                        )
                    }
                },
                Err(e) => finalize_status.set(Some(format!("Failed to check job status: {e}"))),
            }
        });
    };

    let run_publish = move |replace: bool| {
        let id = transcript_id();
        let series = (book_series.with(Vec::len) >= 2).then(|| publish_series.get());
        publish_pending.set(true);
        publish_status.set(Some((Tone::Info, "Starting…".to_string())));
        spawn_local(async move {
            let job = match create_job(&CreateJob::PublishAudiobook {
                transcript: id,
                series,
                replace,
            })
            .await
            {
                Ok(job) => job,
                Err(e) => {
                    publish_pending.set(false);
                    publish_status.set(Some((Tone::Danger, format!("Failed to start: {e}"))));
                    return;
                }
            };
            let outcome = await_job_with(&job.id, |status| match status {
                JobStatus::Queued => publish_status.set(Some((Tone::Info, "Queued…".to_string()))),
                JobStatus::Running { .. } => {
                    publish_status.set(Some((Tone::Info, "Copying to the library…".to_string())));
                }
                _ => (),
            })
            .await;
            publish_pending.set(false);
            match outcome {
                Ok(finished) => match finished.status {
                    JobStatus::Succeeded => {
                        publish_status.set(None);
                        reload();
                    }
                    JobStatus::Failed { reason } => {
                        publish_status.set(Some((Tone::Danger, format!("Failed: {reason}"))));
                    }
                    JobStatus::Cancelled => {
                        publish_status.set(Some((Tone::Info, "Cancelled.".to_string())));
                    }
                    JobStatus::Queued | JobStatus::Running { .. } => unreachable!(
                        "await_job_with only returns once the job leaves Queued/Running"
                    ),
                },
                Err(e) => publish_status.set(Some((
                    Tone::Danger,
                    format!("Failed to check job status: {e}"),
                ))),
            }
        });
    };

    let set_status = move |segment_id: u32, status: ReviewStatus| {
        let id = transcript_id();
        spawn_local(async move {
            match set_review_status(&id, segment_id, status, None).await {
                Ok(_) => reload(),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };

    view! {
        {move || error.get().map(|m| view! { <ErrorBanner message=m /> })}
        {move || transcript.get().map(|t| {
            let findings_by_segment: HashMap<u32, Vec<String>> = analysis
                .get()
                .map(|a| a.flagged)
                .unwrap_or_default()
                .into_iter()
                .map(|sa| {
                    let labels = sa.findings.iter().map(|f| {
                        // Seconds, not raw milliseconds: this is a timestamp a
                        // person scrubs to, not a duration they compute with.
                        format!(
                            "{} {:.1}s–{:.1}s",
                            f.kind,
                            f.start_ms as f64 / 1000.0,
                            f.end_ms as f64 / 1000.0,
                        )
                    }).collect();
                    (sa.segment, labels)
                })
                .collect();
            let review_by_segment: HashMap<u32, ReviewStatus> = review
                .get()
                .map(|r| r.entries)
                .unwrap_or_default()
                .into_iter()
                .map(|e| (e.segment, e.status))
                .collect();

            let mut chapters: Vec<u32> = t.segments.iter().map(|s| s.chapter).collect();
            chapters.dedup();

            let revision = t.revision;
            let sealed = t.sealed_segments;
            // How many chapters of its book the transcript covers: the one
            // after its last segment's.
            let t_chapters = t
                .segments
                .last()
                .map_or(0, |s| usize::try_from(s.chapter).unwrap_or(usize::MAX).saturating_add(1));
            let book_href_base = format!("/books/{}", t.book);
            // Every segment is in the m4b. Not the same as "has an m4b":
            // new chapters can be narrated after a finalize.
            let is_final = t.finalized;
            let m4b_stale = move || finalized.get().is_some_and(|f| f.revision != revision);
            // Chapters the book has that this transcript doesn't narrate yet
            // (none while the transcript has no segments).
            let unnarrated = move || {
                if t_chapters == 0 {
                    0
                } else {
                    book_chapters.get().saturating_sub(t_chapters)
                }
            };
            // Finalizing is withheld until they are narrated, but a finalize
            // that is already running still shows.
            let finalize_offered = move || {
                finalize_pending.get() || (unnarrated() == 0 && (!is_final || m4b_stale()))
            };
            view! {
                <div class="page-header">
                    <div class="page-header-text">
                        <h1>"Audit"</h1>
                        <div class="row-meta">
                            <A href=format!("/books/{}", t.book)>"Back to book"</A>
                            <span class="meta-sep"></span>
                            <span class="numeric">{format!("revision {revision}")}</span>
                            <span class="meta-sep"></span>
                            <span class="id">{t.id.clone()}</span>
                        </div>
                    </div>
                </div>

                {(!is_final).then(|| view! {
                    <div class="player-bar">
                        <audio controls autoplay src=move || now_playing.get()></audio>
                    </div>
                })}

                // Analysis scans clips, and a finalized transcript has none.
                {(!is_final).then(|| view! {
                <section class="panel">
                    <div class="panel-header">
                        <h2>"Analysis"</h2>
                        <div class="cluster">
                            <AnalysisBadge analysis=analysis.get() current_revision=revision />
                            <button
                                class="btn btn-sm"
                                on:click=run_analysis
                                disabled=move || analysis_pending.get()
                            >
                                {move || {
                                    if analysis_pending.get() {
                                        view! {
                                            <Icon glyph=Glyph::Spinner size=IconSize::Sm />
                                            "Analyzing…"
                                        }
                                            .into_any()
                                    } else if analysis.get().is_none() {
                                        view! {
                                            <Icon glyph=Glyph::Waveform size=IconSize::Sm />
                                            "Run analysis"
                                        }
                                            .into_any()
                                    } else {
                                        view! {
                                            <Icon glyph=Glyph::Waveform size=IconSize::Sm />
                                            "Re-run analysis"
                                        }
                                            .into_any()
                                    }
                                }}
                            </button>
                        </div>
                    </div>
                    <Show when=move || analysis_pending.get()>
                        <ProgressBar
                            completed=Signal::derive(move || analysis_progress.get().0)
                            total=Signal::derive(move || analysis_progress.get().1)
                            label="Analyzing segments"
                        />
                    </Show>
                    {move || {
                        analysis_status
                            .get()
                            .map(|s| view! { <Alert tone=Tone::Info message=s /> })
                    }}
                    <p class="hint">
                        {if sealed > 0 {
                            "Scans the clips of the chapters not yet in the finished audiobook for dead air and noise artifacts."
                        } else {
                            "Scans every rendered clip for dead air and noise artifacts, so you don't have to listen to all of them."
                        }}
                    </p>
                </section>
                })}

                <section class="panel">
                    <div class="panel-header">
                        <h2>"Finalized audio"</h2>
                        <div class="cluster">
                            <FinalizedBadge
                                finalized=finalized.get()
                                current_revision=revision
                            />
                            {move || {
                                finalized.get().map(|f| {
                                    // Offered only for a current m4b and a configured library.
                                    let offered = (f.can_publish() && f.revision == revision)
                                        || publish_pending.get();
                                    let needs_series = move || {
                                        book_series.with(Vec::len) >= 2
                                            && publish_series.with(String::is_empty)
                                    };
                                    let action = move |replace: bool| {
                                        let (label, busy, glyph, title) = if replace {
                                            (
                                                "Replace",
                                                "Replacing…",
                                                Glyph::Refresh,
                                                "Puts this version in the library and moves the other one back here.",
                                            )
                                        } else {
                                            (
                                                "Send to library",
                                                "Sending…",
                                                Glyph::Upload,
                                                "Moves the m4b into your audiobook library.",
                                            )
                                        };
                                        view! {
                                            <button
                                                class="btn btn-sm"
                                                title=title
                                                on:click=move |_| run_publish(replace)
                                                disabled=move || publish_pending.get() || needs_series()
                                            >
                                                {move || {
                                                    if publish_pending.get() {
                                                        view! {
                                                            <Icon glyph=Glyph::Spinner size=IconSize::Sm />
                                                            {busy}
                                                        }
                                                            .into_any()
                                                    } else {
                                                        view! {
                                                            <Icon glyph=glyph size=IconSize::Sm />
                                                            {label}
                                                        }
                                                            .into_any()
                                                    }
                                                }}
                                            </button>
                                        }
                                    };
                                    let library = match f.library.clone() {
                                        LibraryState::InLibrary => {
                                            view! { <LibraryBadge library=LibraryState::InLibrary /> }
                                                .into_any()
                                        }
                                        LibraryState::NotInLibrary => {
                                            offered.then(|| action(false)).into_any()
                                        }
                                        LibraryState::Missing => view! {
                                            <LibraryBadge library=LibraryState::Missing />
                                            {offered.then(|| action(false))}
                                        }
                                        .into_any(),
                                        LibraryState::Unknown => {
                                            view! { <LibraryBadge library=LibraryState::Unknown /> }
                                                .into_any()
                                        }
                                        other @ LibraryState::OtherTranscript { .. } => view! {
                                            <LibraryBadge library=other />
                                            {offered.then(|| action(true))}
                                        }
                                        .into_any(),
                                    };
                                    view! {
                                        {library}
                                        <a
                                            class="btn btn-icon btn-sm"
                                            href=finalized_audio_url(&transcript_id())
                                            download=""
                                            aria-label="Download m4b"
                                        >
                                            <Icon glyph=Glyph::Download size=IconSize::Sm />
                                        </a>
                                    }
                                })
                            }}
                        </div>
                    </div>
                    <Show when=move || finalize_pending.get()>
                        <ProgressBar
                            completed=Signal::derive(move || finalize_progress.get().0)
                            total=Signal::derive(move || finalize_progress.get().1)
                            label="Finalizing audiobook"
                        />
                    </Show>
                    {move || {
                        finalize_status
                            .get()
                            .map(|s| view! { <Alert tone=Tone::Info message=s /> })
                    }}
                    {move || {
                        let missing = unnarrated();
                        (missing > 0).then(|| {
                            let noun = if missing == 1 { "chapter" } else { "chapters" };
                            let book_href = book_href_base.clone();
                            view! {
                                <Alert
                                    tone=Tone::Warning
                                    title="New chapters to narrate"
                                    message=format!(
                                        "This book has {missing} new {noun} this audiobook doesn't cover yet. Narrate them on the book page before finalizing."
                                    )
                                />
                                <p>
                                    <A href=book_href>
                                        "Go to the book page"
                                        <Icon glyph=Glyph::ArrowRight size=IconSize::Sm />
                                    </A>
                                </p>
                            }
                        })
                    }}
                    {move || {
                        if unnarrated() > 0 {
                            return None;
                        }
                        let text = if !is_final && sealed == 0 {
                            "Finalizing builds the m4b, then deletes each segment's audio to save space. Fix any problem segments first — afterwards this book can't be edited."
                        } else if !is_final {
                            "Finalizing adds the new chapters to the existing m4b, then deletes their segment audio. Fix any problem segments first."
                        } else if m4b_stale() {
                            "This book was updated, and the m4b still holds chapters that were replaced. Finalizing cuts them out; nothing is re-encoded."
                        } else {
                            "Each segment's audio was deleted when this was finalized, so segments can no longer be played, analyzed, or regenerated. The text stays readable."
                        };
                        Some(view! { <p class="hint">{text}</p> })
                    }}
                    // The library notice and the button exist only while there
                    // is something to finalize: unsealed segments, or an m4b
                    // that still holds replaced chapters. An m4b made before
                    // finalizing deleted clips still gets the button:
                    // finalizing it is what releases its clips.
                    {move || {
                        let offered = unnarrated() == 0 && (!is_final || m4b_stale());
                        let in_library = finalized
                            .get()
                            .is_some_and(|f| f.library == LibraryState::InLibrary);
                        (offered && in_library)
                            .then(|| {
                                view! {
                                    <Alert
                                        tone=Tone::Info
                                        message="This audiobook is in your library. Finalizing updates the copy there."
                                    />
                                }
                            })
                    }}
                    <Show when=finalize_offered>
                        <button
                            class="btn btn-primary"
                            on:click=run_finalize
                            disabled=move || finalize_pending.get()
                        >
                            {move || {
                                if finalize_pending.get() {
                                    view! {
                                        <Icon glyph=Glyph::Spinner size=IconSize::Sm />
                                        "Finalizing…"
                                    }
                                        .into_any()
                                } else if finalized
                                    .get()
                                    .is_some_and(|f| f.library == LibraryState::InLibrary)
                                {
                                    view! { "Finalize and update library" }.into_any()
                                } else {
                                    view! { "Finalize audiobook" }.into_any()
                                }
                            }}
                        </button>
                    </Show>
                    {move || {
                        let needed = book_series.with(Vec::len) >= 2
                            && finalized
                                .get()
                                .is_some_and(|f| {
                                    !matches!(
                                        f.library,
                                        LibraryState::InLibrary | LibraryState::Unknown
                                    ) && f.can_publish() && f.revision == revision
                                });
                        needed
                            .then(|| {
                                view! {
                                    <label>
                                        "Series folder"
                                        <select
                                            prop:value=move || publish_series.get()
                                            on:change=move |ev| {
                                                publish_series.set(event_target_value(&ev))
                                            }
                                            disabled=move || publish_pending.get()
                                        >
                                            <option value="">"Choose a series…"</option>
                                            {book_series
                                                .get()
                                                .into_iter()
                                                .map(|s| {
                                                    view! {
                                                        <option value=s.id.clone()>{s.name.clone()}</option>
                                                    }
                                                })
                                                .collect_view()}
                                        </select>
                                        <span class="field-hint">
                                            "This book is in several series — pick the one its library folder goes under."
                                        </span>
                                    </label>
                                }
                            })
                    }}
                    <Show when=move || publish_pending.get()>
                        <ProgressBar
                            completed=Signal::derive(|| 0)
                            total=Signal::derive(|| 0)
                            label="Sending to library"
                        />
                    </Show>
                    {move || {
                        publish_status
                            .get()
                            .map(|(tone, message)| view! { <Alert tone=tone message=message /> })
                    }}
                </section>

                {(!is_final).then(|| view! {
                    <RegeneratePanel
                        transcript=t.id.clone()
                        batch=batch
                        analysis=analysis
                        review=review
                        state=regen
                        on_done=Callback::new(move |()| reload())
                    />
                })}

                <section class="panel">
                    <label class="checkbox-row">
                        <input type="checkbox" bind:checked=flagged_only />
                        "Show only flagged segments"
                    </label>
                </section>

                {chapters
                    .into_iter()
                    .map(|chapter| {
                        let segs: Vec<Segment> = t
                            .segments
                            .iter()
                            .filter(|s| s.chapter == chapter)
                            .cloned()
                            .collect();
                        let all_sealed = segs.iter().all(|s| s.id < sealed);
                        let findings_by_segment = findings_by_segment.clone();
                        let review_by_segment = review_by_segment.clone();
                        view! {
                            <section class="panel">
                                <ChapterHeading
                                    book=t.book.clone()
                                    index=chapter
                                    title=Signal::derive(move || {
                                        titles.with(|m| m.get(&chapter).cloned().flatten())
                                    })
                                    finalized=all_sealed
                                    error=error
                                    on_renamed=Callback::new(move |(index, title)| {
                                        titles.update(|m| {
                                            m.insert(index, title);
                                        });
                                    })
                                />
                                <ul class="segment-list">
                                    {segs
                                        .into_iter()
                                        .map(|seg| {
                                            let findings = findings_by_segment
                                                .get(&seg.id)
                                                .cloned()
                                                .unwrap_or_default();
                                            let status = review_by_segment.get(&seg.id).copied();
                                            let has_findings = !findings.is_empty();
                                            let show = move || !flagged_only.get() || has_findings;
                                            let clip = seg.render.clip.clone();
                                            let seg_id = seg.id;
                                            // A sealed segment is in the m4b and its clip is gone.
                                            let editable = seg_id >= sealed;
                                            let editing = RwSignal::new(false);
                                            let spoken = seg.spoken.clone();
                                            let editor_seg = StoredValue::new(seg.clone());
                                            view! {
                                                <Show when=show>
                                                    <li
                                                        class="segment-row"
                                                        class:is-flagged=has_findings
                                                        class:is-pending=move || batch.with(|b| b.contains_key(&seg_id))
                                                    >
                                                        {editable.then(|| view! {
                                                        <button
                                                            class="btn btn-icon btn-sm"
                                                            aria-label=format!("Play segment {seg_id}")
                                                            on:click={
                                                                let clip = clip.clone();
                                                                move |_| now_playing.set(Some(clip_audio_url(&clip)))
                                                            }
                                                        >
                                                            <Icon glyph=Glyph::Play size=IconSize::Sm />
                                                        </button>
                                                        })}
                                                        <div class="segment-main">
                                                            <span class="segment-text">{seg.text.clone()}</span>
                                                            {spoken.clone().map(|text| view! {
                                                                <div class="segment-spoken">
                                                                    <Badge
                                                                        tone=Tone::Neutral
                                                                        glyph=Glyph::Edit
                                                                        label="Spoken as edited"
                                                                    />
                                                                    <span>{text}</span>
                                                                </div>
                                                            })}
                                                            {editable.then(|| view! {
                                                                {move || editing.get().then(|| view! {
                                                                    <SegmentEditor
                                                                        seg=editor_seg.get_value()
                                                                        voices=voices
                                                                        batch=batch
                                                                        on_close=Callback::new(move |()| editing.set(false))
                                                                    />
                                                                })}
                                                            })}
                                                        </div>
                                                        {has_findings
                                                            .then(|| {
                                                                view! {
                                                                    <span class="findings">
                                                                        {findings
                                                                            .iter()
                                                                            .map(|f| {
                                                                                view! {
                                                                                    <Badge
                                                                                        tone=Tone::Warning
                                                                                        glyph=Glyph::Warning
                                                                                        label=f.clone()
                                                                                    />
                                                                                }
                                                                            })
                                                                            .collect_view()}
                                                                    </span>
                                                                }
                                                            })}
                                                        <span class="review-controls">
                                                            {status
                                                                .map(|s| view! { <ReviewBadge status=s /> })}
                                                            {editable.then(|| view! {
                                                            <button
                                                                class="btn btn-ghost btn-icon btn-sm"
                                                                aria-label=format!("Edit segment {seg_id}")
                                                                on:click=move |_| editing.update(|e| *e = !*e)
                                                            >
                                                                <Icon glyph=Glyph::Edit size=IconSize::Sm />
                                                            </button>
                                                            <button
                                                                class="btn btn-ghost btn-icon btn-sm"
                                                                aria-label="Mark ok"
                                                                on:click=move |_| set_status(seg_id, ReviewStatus::Ok)
                                                            >
                                                                <Icon glyph=Glyph::Check size=IconSize::Sm />
                                                            </button>
                                                            <button
                                                                class="btn btn-ghost btn-icon btn-sm"
                                                                aria-label="Mark flagged"
                                                                on:click=move |_| {
                                                                    set_status(seg_id, ReviewStatus::Flagged)
                                                                }
                                                            >
                                                                <Icon glyph=Glyph::Flag size=IconSize::Sm />
                                                            </button>
                                                            <button
                                                                class="btn btn-ghost btn-sm"
                                                                on:click=move |_| set_status(seg_id, ReviewStatus::Fixed)
                                                            >
                                                                "Fixed"
                                                            </button>
                                                            })}
                                                        </span>
                                                    </li>
                                                </Show>
                                            }
                                        })
                                        .collect_view()}
                                </ul>
                            </section>
                        }
                    })
                    .collect_view()}
            }
        })}
    }
}
