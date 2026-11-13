//! The status vocabulary, implemented once over the API DTOs.
//!
//! `docs/ui-styleguide.md` fixes the mapping from a domain condition (job
//! state, review status, analysis/finalized staleness) to a tone, glyph, and
//! label. This module is that table in code, so a page renders a condition by
//! calling into here rather than choosing a color and wording for itself —
//! which is how the same state came to look different on every screen before
//! the design system existed.
//!
//! Adding a condition means adding it here *and* to the guide's table and to
//! `/styleguide`'s `StatusVocabulary`.

use leptos::prelude::*;

use super::badge::{Badge, Tone};
use super::icon::Glyph;
use crate::api::audit::{Analysis, FinalizedAudio, ReviewStatus};
use crate::api::jobs::JobStatus;

/// Renders a badge whose glyph is conditional.
///
/// [`Badge`]'s `glyph` is `#[prop(optional)]`, so its setter takes a
/// `Glyph` rather than an `Option<Glyph>` — which keeps the common call
/// site ergonomic but means a maybe-glyph has to pick a branch here.
fn badge_maybe_glyph(tone: Tone, glyph: Option<Glyph>, label: String) -> AnyView {
    match glyph {
        Some(glyph) => view! { <Badge tone=tone glyph=glyph label=label /> }.into_any(),
        None => view! { <Badge tone=tone label=label /> }.into_any(),
    }
}

/// A job's state.
///
/// `Failed`'s reason is deliberately *not* folded into the label: a badge is
/// scanned, so the reason belongs in the meta line beside it. Callers that
/// have somewhere to put it should read it off the status themselves.
#[component]
pub fn JobBadge(status: JobStatus) -> impl IntoView {
    let (tone, glyph, label) = match status {
        JobStatus::Queued => (Tone::Neutral, Glyph::Clock, "Queued"),
        JobStatus::Running { .. } => (Tone::Info, Glyph::Spinner, "Running"),
        JobStatus::Succeeded => (Tone::Success, Glyph::Check, "Succeeded"),
        JobStatus::Failed { .. } => (Tone::Danger, Glyph::Close, "Failed"),
        JobStatus::Cancelled => (Tone::Neutral, Glyph::Close, "Cancelled"),
    };
    view! { <Badge tone=tone glyph=glyph label=label /> }
}

/// A human's review decision for one segment.
///
/// There is no badge for *unreviewed* — absence from `Review::entries` means
/// nobody has looked at the segment yet, which is not a state the domain
/// models, so callers render nothing rather than inventing one.
#[component]
pub fn ReviewBadge(status: ReviewStatus) -> impl IntoView {
    let (tone, glyph) = match status {
        ReviewStatus::Ok => (Tone::Success, Glyph::Check),
        ReviewStatus::Flagged => (Tone::Warning, Glyph::Flag),
        ReviewStatus::Fixed => (Tone::Info, Glyph::Check),
    };
    view! { <Badge tone=tone glyph=glyph label=status.label() /> }
}

/// What `AnalyzeSegments` has to say about a transcript at
/// `current_revision`.
///
/// Not having run an optional step is not a problem, so "Not analyzed" is
/// Neutral rather than Warning. A result computed against an older revision
/// is Warning rather than Danger — it is correct output from an earlier
/// revision, not a failure.
#[component]
pub fn AnalysisBadge(
    #[prop(into)] analysis: Option<Analysis>,
    current_revision: u64,
) -> impl IntoView {
    let (tone, glyph, label) = match analysis {
        None => (Tone::Neutral, None, "Not analyzed".to_string()),
        Some(a) if a.revision != current_revision => (
            Tone::Warning,
            Some(Glyph::Warning),
            format!("Analysis stale (revision {})", a.revision),
        ),
        Some(a) if a.flagged.is_empty() => (
            Tone::Success,
            Some(Glyph::Check),
            "Nothing flagged".to_string(),
        ),
        Some(a) => (
            Tone::Warning,
            Some(Glyph::Warning),
            format!("{} flagged", a.flagged.len()),
        ),
    };
    badge_maybe_glyph(tone, glyph, label)
}

/// Whether a transcript's m4b exists and is current at `current_revision`.
#[component]
pub fn FinalizedBadge(
    #[prop(into)] finalized: Option<FinalizedAudio>,
    current_revision: u64,
) -> impl IntoView {
    let (tone, glyph, label) = match finalized {
        None => (Tone::Neutral, None, "Not finalized".to_string()),
        Some(f) if f.revision != current_revision => (
            Tone::Warning,
            Some(Glyph::Warning),
            format!("Stale (revision {})", f.revision),
        ),
        Some(_) => (Tone::Success, Some(Glyph::Check), "Finalized".to_string()),
    };
    badge_maybe_glyph(tone, glyph, label)
}
