use std::collections::HashMap;

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::use_params_map;

use crate::api::audit::{
    finalized_audio_url, get_analysis, get_finalized_audio, get_review, get_transcript,
    set_review_status, Analysis, FinalizedAudio, Review, ReviewStatus, Segment, Transcript,
};
use crate::api::clip_audio_url;
use crate::api::jobs::{await_job_with, create_job, CreateJob, JobStatus};
use crate::components::{
    Alert, AnalysisBadge, Badge, ErrorBanner, FinalizedBadge, Glyph, Icon, IconSize, ProgressBar,
    ReviewBadge, Tone,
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
    let error = RwSignal::new(None::<String>);
    // A ready-to-play URL, not a clip id: the same sticky player serves both
    // a segment's clip and the finalized m4b.
    let now_playing = RwSignal::new(None::<String>);
    let flagged_only = RwSignal::new(false);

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
                    Ok(t) => transcript.set(Some(t)),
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
        spawn_local(async move {
            if let Err(e) = create_job(&CreateJob::AnalyzeSegments { transcript: id }).await {
                error.set(Some(e.to_string()));
            }
        });
    };

    let run_finalize = move |_| {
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

                <div class="player-bar">
                    <audio controls autoplay src=move || now_playing.get()></audio>
                </div>

                <section class="panel">
                    <div class="panel-header">
                        <h2>"Analysis"</h2>
                        <div class="cluster">
                            <AnalysisBadge analysis=analysis.get() current_revision=revision />
                            <button class="btn btn-sm" on:click=run_analysis>
                                <Icon glyph=Glyph::Waveform size=IconSize::Sm />
                                {move || {
                                    if analysis.get().is_none() {
                                        "Run analysis"
                                    } else {
                                        "Re-run analysis"
                                    }
                                }}
                            </button>
                        </div>
                    </div>
                    <p class="hint">
                        "Scans every rendered clip for dead air and noise artifacts, so you don't have to listen to all of them."
                    </p>
                </section>

                <section class="panel">
                    <div class="panel-header">
                        <h2>"Finalized audio"</h2>
                        <div class="cluster">
                            <FinalizedBadge
                                finalized=finalized.get()
                                current_revision=revision
                            />
                            // Transport only exists once there is a file.
                            {move || {
                                finalized
                                    .get()
                                    .map(|_| {
                                        let url = finalized_audio_url(&transcript_id());
                                        let for_play = url.clone();
                                        view! {
                                            <div class="btn-group">
                                                <button
                                                    class="btn btn-icon btn-sm"
                                                    aria-label="Play finalized audiobook"
                                                    on:click=move |_| {
                                                        now_playing.set(Some(for_play.clone()))
                                                    }
                                                >
                                                    <Icon glyph=Glyph::Play size=IconSize::Sm />
                                                </button>
                                                <a
                                                    class="btn btn-icon btn-sm"
                                                    href=url
                                                    download=""
                                                    aria-label="Download m4b"
                                                >
                                                    <Icon glyph=Glyph::Download size=IconSize::Sm />
                                                </a>
                                            </div>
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
                    // Finalizing is only worth offering when it would change
                    // something: no m4b yet, or one built against an older
                    // revision. Re-muxing a current file produces an
                    // identical one, so the button is hidden rather than
                    // sitting there as a no-op.
                    <Show when=move || {
                        finalize_pending.get()
                            || finalized.get().is_none_or(|f| f.revision != revision)
                    }>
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
                                } else if finalized.get().is_some() {
                                    view! { "Rebuild from current revision" }.into_any()
                                } else {
                                    view! { "Finalize audiobook" }.into_any()
                                }
                            }}
                        </button>
                    </Show>
                </section>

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
                        let findings_by_segment = findings_by_segment.clone();
                        let review_by_segment = review_by_segment.clone();
                        view! {
                            <section class="panel">
                                <h2>{format!("Chapter {chapter}")}</h2>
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
                                            view! {
                                                <Show when=show>
                                                    <li class="segment-row" class:is-flagged=has_findings>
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
                                                        <span class="segment-text">{seg.text.clone()}</span>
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
