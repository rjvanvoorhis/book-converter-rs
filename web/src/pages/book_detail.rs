use std::collections::HashMap;

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::use_params_map;

use crate::api::audit::{
    delete_transcript, finalized_audio_url, get_analysis, get_finalized_audio,
    list_transcripts_for_book, Analysis, FinalizedAudio, TranscriptSummary,
};
use crate::api::jobs::{
    await_job, await_job_with, create_job, CreateJob, JobStatus, Narration, UncastPolicy,
};
use crate::api::library::{get_book, Book};
use crate::api::narration::{list_dicts, list_engines, list_voices, Dict, Engine, Voice};
use crate::api::speakers::{get_attribution, Attribution};
use crate::components::{
    Alert, AnalysisBadge, Badge, ErrorBanner, FinalizedBadge, Glyph, Icon, IconSize, ProgressBar,
    Tone,
};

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

    let book_id = move || params.read().get("id").unwrap_or_default();

    let reload = move || {
        let id = book_id();
        if id.is_empty() {
            return;
        }
        spawn_local({
            let id = id.clone();
            async move {
                match get_book(&id).await {
                    Ok(b) => book.set(Some(b)),
                    Err(e) => error.set(Some(e.to_string())),
                }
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

    view! {
        {move || error.get().map(|m| view! { <ErrorBanner message=m /> })}
        {move || book.get().map(|b| view! {
            <div class="page-header">
                <div class="page-header-text">
                    <h1>{b.title.clone()}</h1>
                    <p>{format!("by {}", b.author)}</p>
                </div>
            </div>

            <section class="panel">
                <div class="panel-title-row">
                    <span class="step-number">"1"</span>
                    <h2>"Extract"</h2>
                </div>
                <div class="row-meta">
                    <Badge tone=Tone::Success glyph=Glyph::Check label="Extracted" />
                    <span class="meta-sep"></span>
                    <span class="numeric">{format!("{} chapter(s)", b.chapters.len())}</span>
                </div>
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
                        <ul class="list">
                            {transcripts.get().into_iter().map(|t| {
                                let href = format!("/transcripts/{}", t.id);
                                let (analysis, finalized) = transcript_status
                                    .get()
                                    .get(&t.id)
                                    .cloned()
                                    .unwrap_or_default();
                                let revision = t.revision;
                                let has_finalized = finalized.is_some();
                                let audio_href = finalized_audio_url(&t.id);
                                let is_deleting = {
                                    let transcript_id = t.id.clone();
                                    move || deleting.get().as_deref() == Some(transcript_id.as_str())
                                };
                                let is_deleting_label = {
                                    let transcript_id = t.id.clone();
                                    move || deleting.get().as_deref() == Some(transcript_id.as_str())
                                };
                                view! {
                                    <li>
                                        <div class="row">
                                            <Icon glyph=Glyph::Waveform />
                                            <div class="row-main">
                                                <div class="row-title">
                                                    <A href=href>
                                                        {format!("{} — revision {revision}", t.engine)}
                                                    </A>
                                                </div>
                                                <div class="row-meta">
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
                                                </div>
                                            </div>
                                            <div class="row-actions">
                                                <button
                                                    class="btn btn-danger btn-sm"
                                                    on:click={
                                                        let transcript_id = t.id.clone();
                                                        move |_| delete_transcript_click(transcript_id.clone())
                                                    }
                                                    disabled=is_deleting
                                                >
                                                    {move || if is_deleting_label() {
                                                        view! { "Deleting…" }.into_any()
                                                    } else {
                                                        view! {
                                                            <Icon glyph=Glyph::Trash size=IconSize::Sm />
                                                            "Delete"
                                                        }.into_any()
                                                    }}
                                                </button>
                                            </div>
                                        </div>
                                    </li>
                                }
                            }).collect_view()}
                        </ul>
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
        })}
    }
}
