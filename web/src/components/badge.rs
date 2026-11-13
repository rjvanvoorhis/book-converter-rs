//! Badges: the one approved way to render a state.
//!
//! Before this existed, every page spelled state as bare prose — `"queued"`,
//! `"failed: {reason}"`, `"Analyzed — nothing flagged"`, `"stale (revision
//! 2)"` — so the same condition looked different on each screen and nothing
//! was scannable. A [`Badge`] fixes the vocabulary: a [`Tone`] (which decides
//! the color), an optional [`Glyph`], and a short label.
//!
//! The mapping from a domain condition to a tone is defined once, in
//! `docs/ui-styleguide.md`'s status vocabulary table, and implemented by the
//! `From`-style constructors on the API DTOs rather than re-decided per page.

use leptos::prelude::*;

use super::icon::{Glyph, Icon, IconSize};

/// The semantic color of a piece of status.
///
/// Tone is chosen by what the state *means*, never by how it should look:
///
/// - [`Tone::Neutral`] — no judgement: queued, not yet run, unreviewed.
/// - [`Tone::Info`] — in flight or informational: running, fixed.
/// - [`Tone::Success`] — the good terminal state: succeeded, nothing flagged.
/// - [`Tone::Warning`] — needs a human, but nothing is broken: findings to
///   review, a stale derived artifact, an unrendered sample.
/// - [`Tone::Danger`] — actually failed, or an irreversible action.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tone {
    #[default]
    Neutral,
    Info,
    Success,
    Warning,
    Danger,
}

impl Tone {
    /// The badge modifier class for this tone.
    #[must_use]
    pub const fn badge_class(self) -> &'static str {
        match self {
            Self::Neutral => "badge badge-neutral",
            Self::Info => "badge badge-info",
            Self::Success => "badge badge-success",
            Self::Warning => "badge badge-warning",
            Self::Danger => "badge badge-danger",
        }
    }

    /// The alert modifier class for this tone.
    #[must_use]
    pub const fn alert_class(self) -> &'static str {
        match self {
            // There is no neutral alert; a message with nothing at stake is
            // a `.hint`, not a banner.
            Self::Neutral | Self::Info => "alert alert-info",
            Self::Success => "alert alert-success",
            Self::Warning => "alert alert-warning",
            Self::Danger => "alert alert-danger",
        }
    }

    /// The glyph that conventionally accompanies this tone in an alert.
    #[must_use]
    pub const fn alert_glyph(self) -> Glyph {
        match self {
            Self::Neutral | Self::Info => Glyph::Info,
            Self::Success => Glyph::Check,
            Self::Warning => Glyph::Warning,
            Self::Danger => Glyph::Close,
        }
    }

    /// This tone's name, for the reference page.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Neutral => "Neutral",
            Self::Info => "Info",
            Self::Success => "Success",
            Self::Warning => "Warning",
            Self::Danger => "Danger",
        }
    }
}

/// A small pill showing one piece of state.
///
/// Keep the label to one or two words. A badge is scanned, not read — detail
/// (a failure reason, a revision number, a count) belongs in the `.row-meta`
/// line beside it, not inside the pill.
///
/// ```ignore
/// view! { <Badge tone=Tone::Success glyph=Glyph::Check label="Succeeded" /> }
/// ```
#[component]
pub fn Badge(
    /// Semantic color.
    tone: Tone,
    /// Short label. One or two words.
    #[prop(into)]
    label: String,
    /// Optional leading glyph. Decorative — the label carries the meaning.
    #[prop(optional)]
    glyph: Option<Glyph>,
) -> impl IntoView {
    view! {
        <span class=tone.badge_class()>
            {glyph.map(|g| view! { <Icon glyph=g size=IconSize::Sm /> })}
            {label}
        </span>
    }
}

/// A secondary, non-status qualifier on a resource — `"ordered"`, `"ipa"`,
/// `"epub"`. Always neutral; if it needs a color it is state, so it is a
/// [`Badge`] instead.
#[component]
pub fn Tag(#[prop(into)] label: String) -> impl IntoView {
    view! { <span class="tag">{label}</span> }
}
