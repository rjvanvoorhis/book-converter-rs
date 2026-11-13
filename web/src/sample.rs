//! Shared behavior for playing a voice's sample clip, used by both the
//! narration page's voice list and the book-detail page's narrator picker.

use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api::jobs::{await_job, create_job, CreateJob, JobStatus};
use crate::api::narration::Voice;
use crate::api::voice_sample_audio_url;
use crate::components::Glyph;

/// Plays `voice`'s sample if one has already been rendered (per
/// `Voice::has_sample`); otherwise queues a `generate_sample` job, waits
/// for it, and plays the result.
///
/// Samples are durably stored server-side once rendered — `RunGenerateSample`
/// is itself idempotent — but a page's own in-memory `Voice` list can still
/// be stale right after a generation it just triggered (its `_links` won't
/// show the new `sample` link until re-fetched), which would otherwise make
/// every subsequent click re-queue a job. `on_generated` is called once
/// generation succeeds so the caller can refresh its voice list (e.g.
/// re-running `list_voices`) and avoid that.
///
/// `pending` is set to `voice`'s id for the duration of generation (so a
/// caller can grey out/relabel just that voice's button) and cleared
/// afterward; `now_playing` receives the sample's playable URL once
/// available, for the page's own `<audio src=...>` element.
pub fn play_voice_sample(
    engine: String,
    voice: Voice,
    now_playing: RwSignal<Option<String>>,
    pending: RwSignal<Option<String>>,
    error: RwSignal<Option<String>>,
    on_generated: impl Fn() + 'static,
) {
    if engine.is_empty() {
        return;
    }
    if voice.has_sample() {
        now_playing.set(Some(voice_sample_audio_url(&engine, &voice.id)));
        return;
    }
    pending.set(Some(voice.id.clone()));
    spawn_local(async move {
        let job = match create_job(&CreateJob::GenerateSample {
            engine: engine.clone(),
            voice: voice.id.clone(),
        })
        .await
        {
            Ok(job) => job,
            Err(e) => {
                pending.set(None);
                error.set(Some(e.to_string()));
                return;
            }
        };
        let outcome = await_job(&job.id).await;
        pending.set(None);
        match outcome {
            Ok(finished) => match finished.status {
                JobStatus::Succeeded => {
                    now_playing.set(Some(voice_sample_audio_url(&engine, &voice.id)));
                    on_generated();
                }
                JobStatus::Failed { reason } => {
                    error.set(Some(format!("Sample generation failed: {reason}")));
                }
                JobStatus::Cancelled => {
                    error.set(Some("Sample generation was cancelled.".to_string()));
                }
                JobStatus::Queued | JobStatus::Running { .. } => {
                    unreachable!("await_job only returns once the job leaves Queued/Running")
                }
            },
            Err(e) => error.set(Some(format!("Failed to check job status: {e}"))),
        }
    });
}

/// How a voice's sample button should render.
///
/// Shared so the narration page's voice list and the book-detail page's
/// narrator picker show identical states. The button is icon-only, so
/// `label` is its accessible name rather than visible text — see the icon
/// accessibility rule in `docs/ui-styleguide.md`.
pub struct SampleButton {
    /// Which icon to draw.
    pub glyph: Glyph,
    /// The button's `aria-label`.
    pub label: &'static str,
    /// Whether generation is in flight for this voice, so the button is
    /// disabled and cannot queue the same job twice.
    pub pending: bool,
}

/// What [`SampleButton`] to show for `voice`, given which voice id (if any)
/// is currently generating.
#[must_use]
pub fn sample_button(voice: &Voice, pending: Option<&str>) -> SampleButton {
    if pending == Some(voice.id.as_str()) {
        SampleButton {
            glyph: Glyph::Spinner,
            label: "Generating sample…",
            pending: true,
        }
    } else if voice.has_sample() {
        SampleButton {
            glyph: Glyph::Play,
            label: "Play sample",
            pending: false,
        }
    } else {
        // Not an error — just a sample that has to be rendered before it
        // can be heard, which is Warning per the status vocabulary.
        SampleButton {
            glyph: Glyph::Warning,
            label: "Generate sample",
            pending: false,
        }
    }
}
