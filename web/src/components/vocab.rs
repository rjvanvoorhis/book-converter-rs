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
use super::icon::{Glyph, Icon, IconSize};
use crate::api::audit::{Analysis, FinalizedAudio, LibraryState, ReviewStatus};
use crate::api::jobs::JobStatus;
use crate::api::library::BookStage;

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
    let (tone, glyph, label) = job_status_look(&status);
    view! { <Badge tone=tone glyph=glyph label=label /> }
}

/// The tone, glyph, and label for a job state: the one mapping that
/// [`JobBadge`] and the jobs page's status filter chips both read.
#[must_use]
pub const fn job_status_look(status: &JobStatus) -> (Tone, Glyph, &'static str) {
    match status {
        JobStatus::Queued => (Tone::Neutral, Glyph::Clock, "Queued"),
        JobStatus::Running { .. } => (Tone::Info, Glyph::Spinner, "Running"),
        JobStatus::Succeeded => (Tone::Success, Glyph::Check, "Succeeded"),
        JobStatus::Failed { .. } => (Tone::Danger, Glyph::Close, "Failed"),
        JobStatus::Cancelled => (Tone::Neutral, Glyph::Close, "Cancelled"),
    }
}

/// A job kind's display name. The API's `snake_case` kinds are identifiers,
/// not words; a kind this table doesn't know yet falls back to its id with
/// spaces and a capital, so a new kind still reads acceptably.
#[must_use]
pub fn job_kind_label(kind: &str) -> String {
    let known = match kind {
        "extract_book" => "Extract book",
        "extract_speakers" => "Find speakers",
        "generate_audiobook" => "Generate audiobook",
        "generate_sample" => "Voice sample",
        "analyze_segments" => "Analyze audio",
        "regenerate_segments" => "Regenerate segments",
        "clean_segments" => "Clean segments",
        "finalize_audiobook" => "Finalize audiobook",
        "publish_audiobook" => "Send to library",
        "update_book" => "Update book",
        "extend_transcript" => "Narrate new chapters",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_owned();
    }
    let spaced = kind.replace('_', " ");
    let mut chars = spaced.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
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

/// A transcript whose book has chapters it doesn't cover yet. Warning, not
/// Danger: the audio it has is correct, there is just more to narrate.
#[component]
pub fn NewChaptersBadge(count: u32) -> impl IntoView {
    let label = if count == 1 {
        "1 new chapter".to_owned()
    } else {
        format!("{count} new chapters")
    };
    view! { <Badge tone=Tone::Warning glyph=Glyph::Plus label=label /> }
}

/// The tone, optional glyph, and label for how far a book has got: the one
/// mapping that [`BookStageBadge`] and the books page's stage filter read.
///
/// "Finalized" and "In library" deliberately reuse the Finalized and Library
/// rows' looks, so a book reads the same here as its transcript does on the
/// audit page.
#[must_use]
pub const fn book_stage_look(stage: BookStage) -> (Tone, Option<Glyph>, &'static str) {
    match stage {
        BookStage::Extracted => (Tone::Neutral, None, "Not generated"),
        BookStage::SpeakersFound => (Tone::Neutral, Some(Glyph::Users), "Speakers found"),
        BookStage::Queued => (Tone::Neutral, Some(Glyph::Clock), "Queued"),
        BookStage::Generating => (Tone::Info, Some(Glyph::Spinner), "Generating"),
        BookStage::Generated => (Tone::Info, Some(Glyph::Waveform), "Generated"),
        BookStage::StaleM4b => (Tone::Warning, Some(Glyph::Warning), "Stale m4b"),
        BookStage::Finalized => (Tone::Success, Some(Glyph::Check), "Finalized"),
        BookStage::MissingFromLibrary => {
            (Tone::Warning, Some(Glyph::Warning), "Missing from library")
        }
        BookStage::LibraryUnknown => (Tone::Neutral, Some(Glyph::Info), "Library unknown"),
        BookStage::InLibrary => (Tone::Success, Some(Glyph::Check), "In library"),
    }
}

/// How far a book has got through the pipeline.
#[component]
pub fn BookStageBadge(stage: BookStage) -> impl IntoView {
    let (tone, glyph, label) = book_stage_look(stage);
    badge_maybe_glyph(tone, glyph, label.to_owned())
}

/// Where a book's audio stands in the audiobook library, seen from one
/// transcript. `NotInLibrary` renders nothing: the "Send to library"
/// action is that state's indicator, and each state gets exactly one.
#[component]
pub fn LibraryBadge(library: LibraryState) -> impl IntoView {
    match library {
        LibraryState::NotInLibrary => ().into_any(),
        LibraryState::InLibrary => {
            badge_maybe_glyph(Tone::Success, Some(Glyph::Check), "In library".to_string())
        }
        LibraryState::Missing => badge_maybe_glyph(
            Tone::Warning,
            Some(Glyph::Warning),
            "Missing from library".to_string(),
        ),
        LibraryState::Unknown => badge_maybe_glyph(
            Tone::Neutral,
            Some(Glyph::Info),
            "Library unknown".to_string(),
        ),
        LibraryState::OtherTranscript { transcript } => view! {
            <a class=Tone::Info.badge_class() href=format!("/transcripts/{transcript}")>
                <Icon glyph=Glyph::ArrowRight size=IconSize::Sm />
                "Other version in library"
            </a>
        }
        .into_any(),
    }
}
