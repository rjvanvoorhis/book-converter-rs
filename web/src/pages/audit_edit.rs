//! The audit page's editing surfaces: renaming a chapter, editing what one
//! segment says, and sending a batch of segments to be regenerated.
//!
//! Kept out of `audit.rs` so that page's nested `view!` only has wiring added
//! to it. See `docs/ui-styleguide.md` (Audit surfaces) for the classes.

use std::collections::{BTreeMap, BTreeSet};

use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api::audit::{Analysis, Review, ReviewStatus, Segment};
use crate::api::jobs::{
    await_job_with, create_job, CreateJob, JobStatus, RegenerateSegment, SpokenEdit,
};
use crate::api::library::rename_chapter;
use crate::components::{Alert, Glyph, Icon, IconSize, ProgressBar, Tone};

/// The segments waiting to be regenerated, by segment id. Client state only:
/// reloading the page drops it.
pub type Batch = RwSignal<BTreeMap<u32, RegenerateSegment>>;

/// State of the regenerate job, owned by the page so that it survives the
/// page re-rendering its transcript (for instance after a review click).
#[derive(Clone, Copy)]
pub struct RegenState {
    pending: RwSignal<bool>,
    progress: RwSignal<(u32, u32)>,
    failure: RwSignal<Option<String>>,
}

impl RegenState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            pending: RwSignal::new(false),
            progress: RwSignal::new((0, 0)),
            failure: RwSignal::new(None),
        }
    }
}

impl Default for RegenState {
    fn default() -> Self {
        Self::new()
    }
}

/// A chapter's heading, with a control to rename it in place.
#[component]
pub fn ChapterHeading(
    /// The book the chapter belongs to.
    book: String,
    /// The chapter's index.
    index: u32,
    /// The chapter's current title, if it has one.
    #[prop(into)]
    title: Signal<Option<String>>,
    /// Whether the transcript is finalized (its m4b keeps its old names).
    finalized: bool,
    /// The page's error banner.
    error: RwSignal<Option<String>>,
    /// Called with the chapter's index and new title after a rename.
    on_renamed: Callback<(u32, Option<String>)>,
) -> impl IntoView {
    let editing = RwSignal::new(false);
    let draft = RwSignal::new(String::new());
    let pending = RwSignal::new(false);
    let book = StoredValue::new(book);

    let start = move |_| {
        draft.set(title.get_untracked().unwrap_or_default());
        editing.set(true);
    };
    let save = move || {
        let trimmed = draft.get_untracked().trim().to_owned();
        pending.set(true);
        spawn_local(async move {
            let new_title = (!trimmed.is_empty()).then_some(trimmed.as_str());
            match rename_chapter(&book.get_value(), index, new_title).await {
                Ok(renamed) => {
                    on_renamed.run((renamed.index, renamed.title));
                    editing.set(false);
                }
                Err(e) => error.set(Some(e.to_string())),
            }
            pending.set(false);
        });
    };

    move || {
        if editing.get() {
            view! {
                <form
                    class="inline-form"
                    on:submit=move |ev| {
                        ev.prevent_default();
                        save();
                    }
                >
                    <label>
                        "Chapter title"
                        <input
                            type="text"
                            prop:value=move || draft.get()
                            on:input=move |ev| draft.set(event_target_value(&ev))
                        />
                    </label>
                    <button
                        type="submit"
                        class="btn btn-primary btn-sm"
                        disabled=move || pending.get()
                    >
                        "Save"
                    </button>
                    <button
                        type="button"
                        class="btn btn-ghost btn-sm"
                        on:click=move |_| editing.set(false)
                    >
                        "Cancel"
                    </button>
                </form>
                {finalized.then(|| view! {
                    <Alert
                        tone=Tone::Info
                        message="The finished audiobook keeps the chapter names it was made with."
                    />
                })}
            }
            .into_any()
        } else {
            view! {
                <div class="panel-header">
                    <h2>
                        {move || title.get().unwrap_or_else(|| format!("Chapter {index}"))}
                    </h2>
                    <button
                        class="btn btn-ghost btn-icon btn-sm"
                        aria-label="Rename chapter"
                        on:click=start
                    >
                        <Icon glyph=Glyph::Edit size=IconSize::Sm />
                    </button>
                </div>
            }
            .into_any()
        }
    }
}

/// Edits what one segment says, and queues it in the batch.
#[component]
pub fn SegmentEditor(
    /// The segment being edited.
    seg: Segment,
    /// Every voice of the transcript's engine.
    #[prop(into)]
    voices: Signal<Vec<String>>,
    /// The pending batch.
    batch: Batch,
    /// Called when the editor should close.
    on_close: Callback<()>,
) -> impl IntoView {
    let baseline = seg.spoken.clone().unwrap_or_else(|| seg.text.clone());
    let has_override = seg.spoken.is_some();
    let text = RwSignal::new(baseline.clone());
    let voice = RwSignal::new(String::new());
    let id = seg.id;
    let current_voice = seg.render.voice.clone();

    let queue = move |spoken: SpokenEdit| {
        let chosen = voice.get_untracked();
        batch.update(|b| {
            b.insert(
                id,
                RegenerateSegment {
                    id,
                    voice: (!chosen.is_empty()).then_some(chosen),
                    spoken,
                },
            );
        });
        on_close.run(());
    };
    let add = {
        let baseline = baseline.clone();
        move |_| {
            let trimmed = text.get_untracked().trim().to_owned();
            if trimmed.is_empty() {
                return;
            }
            if trimmed == baseline.trim() {
                queue(SpokenEdit::Keep);
            } else {
                queue(SpokenEdit::Set(trimmed));
            }
        }
    };

    view! {
        <div class="segment-editor">
            <label>
                "Spoken text"
                <textarea
                    prop:value=move || text.get()
                    on:input=move |ev| text.set(event_target_value(&ev))
                ></textarea>
            </label>
            <label>
                "Voice"
                <select
                    prop:value=move || voice.get()
                    on:change=move |ev| voice.set(event_target_value(&ev))
                >
                    <option value="">{format!("Current voice ({current_voice})")}</option>
                    {move || {
                        voices
                            .get()
                            .into_iter()
                            .map(|v| view! { <option value=v.clone()>{v.clone()}</option> })
                            .collect_view()
                    }}
                </select>
            </label>
            <div class="inline-form">
                <button
                    class="btn btn-primary btn-sm"
                    on:click=add
                    disabled=move || text.with(|t| t.trim().is_empty())
                >
                    "Add to batch"
                </button>
                {has_override.then(|| view! {
                    <button
                        class="btn btn-ghost btn-sm"
                        on:click=move |_| queue(SpokenEdit::Clear)
                    >
                        "Use original text"
                    </button>
                })}
                <button class="btn btn-ghost btn-sm" on:click=move |_| on_close.run(())>
                    "Cancel"
                </button>
            </div>
        </div>
    }
}

/// The batch of segments to regenerate, and the control that sends it.
#[component]
pub fn RegeneratePanel(
    /// The transcript being repaired.
    transcript: String,
    /// The pending batch.
    batch: Batch,
    /// The transcript's analysis, if run: its flagged segments can be added.
    analysis: RwSignal<Option<Analysis>>,
    /// The human review, if any: segments marked flagged can be added.
    review: RwSignal<Option<Review>>,
    /// The job's state.
    state: RegenState,
    /// Called after a successful run, to reload the page.
    on_done: Callback<()>,
) -> impl IntoView {
    let transcript = StoredValue::new(transcript);
    let count = move || batch.with(BTreeMap::len);

    let add_flagged = move |_| {
        let mut ids = BTreeSet::new();
        analysis.with(|a| {
            if let Some(a) = a {
                ids.extend(a.flagged.iter().map(|f| f.segment));
            }
        });
        review.with(|r| {
            if let Some(r) = r {
                ids.extend(
                    r.entries
                        .iter()
                        .filter(|e| e.status == ReviewStatus::Flagged)
                        .map(|e| e.segment),
                );
            }
        });
        batch.update(|b| {
            for id in ids {
                b.entry(id).or_insert(RegenerateSegment {
                    id,
                    voice: None,
                    spoken: SpokenEdit::Keep,
                });
            }
        });
    };

    let run = move |_| {
        let segments: Vec<RegenerateSegment> = batch.get_untracked().into_values().collect();
        if segments.is_empty() {
            return;
        }
        state.pending.set(true);
        state.failure.set(None);
        state.progress.set((0, 0));
        let transcript = transcript.get_value();
        spawn_local(async move {
            let job = match create_job(&CreateJob::RegenerateSegments {
                transcript,
                segments,
            })
            .await
            {
                Ok(job) => job,
                Err(e) => {
                    state.pending.set(false);
                    state.failure.set(Some(format!("Failed to start: {e}")));
                    return;
                }
            };
            let outcome = await_job_with(&job.id, |status| {
                if let JobStatus::Running { completed, total } = status {
                    state.progress.set((*completed, *total));
                }
            })
            .await;
            state.pending.set(false);
            state.progress.set((0, 0));
            match outcome {
                Ok(finished) => match finished.status {
                    JobStatus::Succeeded => {
                        batch.set(BTreeMap::new());
                        on_done.run(());
                    }
                    JobStatus::Failed { reason } => {
                        state.failure.set(Some(format!("Failed: {reason}")));
                    }
                    JobStatus::Cancelled => state.failure.set(Some("Cancelled.".to_string())),
                    JobStatus::Queued | JobStatus::Running { .. } => unreachable!(
                        "await_job_with only returns once the job leaves Queued/Running"
                    ),
                },
                Err(e) => state
                    .failure
                    .set(Some(format!("Failed to check job status: {e}"))),
            }
        });
    };

    view! {
        <section class="panel">
            <div class="panel-header">
                <h2>"Regenerate"</h2>
                <div class="cluster">
                    <button
                        class="btn btn-sm"
                        on:click=add_flagged
                        disabled=move || state.pending.get()
                    >
                        "Add flagged"
                    </button>
                    <button
                        class="btn btn-ghost btn-sm"
                        on:click=move |_| batch.set(BTreeMap::new())
                        disabled=move || state.pending.get() || count() == 0
                    >
                        "Clear"
                    </button>
                    <button
                        class="btn btn-primary btn-sm"
                        on:click=run
                        disabled=move || state.pending.get() || count() == 0
                    >
                        {move || {
                            if state.pending.get() {
                                view! {
                                    <Icon glyph=Glyph::Spinner size=IconSize::Sm />
                                    "Regenerating…"
                                }
                                    .into_any()
                            } else {
                                view! { {format!("Regenerate {}", count())} }.into_any()
                            }
                        }}
                    </button>
                </div>
            </div>
            <p class="row-meta">
                {move || match count() {
                    0 => "Nothing queued. Edit a segment, or add the flagged ones.".to_string(),
                    1 => "1 segment queued".to_string(),
                    n => format!("{n} segments queued"),
                }}
            </p>
            <Show when=move || state.pending.get()>
                <ProgressBar
                    completed=Signal::derive(move || state.progress.get().0)
                    total=Signal::derive(move || state.progress.get().1)
                    label="Regenerating segments"
                />
            </Show>
            {move || {
                state
                    .failure
                    .get()
                    .map(|m| view! { <Alert tone=Tone::Danger message=m /> })
            }}
        </section>
    }
}
