//! The UI's entire icon set, vendored as inline SVG.
//!
//! Every icon the app may draw is a [`Glyph`] variant, so an icon that
//! doesn't exist is a compile error rather than a blank square at runtime.
//! No web font, no CDN, no network request, no flash of unstyled glyphs —
//! the same offline-first bias the rest of this project applies to its
//! adapters.
//!
//! Icons are hand-authored on a 24x24 grid in the Material Symbols idiom:
//! 2px stroke, round caps and joins, `currentColor`, outline style. The two
//! transport controls ([`Glyph::Play`], [`Glyph::Pause`]) are solid instead,
//! because an outlined play triangle reads as a decoration rather than a
//! button; they opt out of the stroke by declaring `fill="currentColor"`,
//! which `style.css`'s `.icon [fill="currentColor"]` rule picks up.
//!
//! See `docs/ui-styleguide.md` for which glyph means what — the mapping from
//! job state, review status, and staleness to a glyph is fixed there, not
//! chosen per page.

use leptos::prelude::*;

/// Every icon available to the UI.
///
/// Adding one means adding a variant plus its path data in [`Glyph::paths`]
/// and its entry in [`Glyph::ALL`], which keeps `/styleguide` honest: the
/// reference page renders `ALL`, so a new glyph shows up there automatically.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Glyph {
    // -- Transport ---------------------------------------------------------
    /// Play a clip or voice sample. Solid.
    Play,
    /// Pause playback. Solid.
    Pause,

    // -- State -------------------------------------------------------------
    /// Needs attention: a stale derived artifact, an unrendered sample, a
    /// warning alert. Never used for a hard failure — that's [`Glyph::Close`].
    Warning,
    /// Work in flight. Spins on its own via `.icon-spin`.
    Spinner,
    /// Succeeded, or a review marked `Ok`/`Fixed`.
    Check,
    /// Failed, cancelled, or dismiss.
    Close,
    /// Queued — waiting, not yet running.
    Clock,
    /// A review marked `Flagged` by a human.
    Flag,
    /// Informational alert.
    Info,

    // -- Navigation --------------------------------------------------------
    /// Disclosure, collapsed. Rotates 90 degrees when expanded.
    ChevronRight,
    /// Disclosure, expanded; also the select-element arrow.
    ChevronDown,
    /// Move up in an ordered series.
    ArrowUp,
    /// Move down in an ordered series.
    ArrowDown,
    /// Go somewhere related ("Review detected speakers").
    ArrowRight,

    // -- Actions -----------------------------------------------------------
    /// Create.
    Plus,
    /// Delete, permanently.
    Trash,
    /// Edit in place.
    Edit,
    /// Re-fetch from a source of truth (voices from an engine).
    Refresh,
    /// Download or save a rendered file.
    Download,
    /// Upload a source file.
    Upload,
    /// Merge one record into another (duplicate speakers).
    Merge,

    // -- Resources (sidebar and empty states) ------------------------------
    /// Books and series.
    Book,
    /// Speakers.
    Users,
    /// Narration: engines, voices, pronunciation, casting.
    Waveform,
    /// Jobs.
    Tasks,
}

impl Glyph {
    /// Every glyph, in the order `/styleguide` lists them.
    pub const ALL: &'static [Self] = &[
        Self::Play,
        Self::Pause,
        Self::Warning,
        Self::Spinner,
        Self::Check,
        Self::Close,
        Self::Clock,
        Self::Flag,
        Self::Info,
        Self::ChevronRight,
        Self::ChevronDown,
        Self::ArrowUp,
        Self::ArrowDown,
        Self::ArrowRight,
        Self::Plus,
        Self::Trash,
        Self::Edit,
        Self::Refresh,
        Self::Download,
        Self::Upload,
        Self::Merge,
        Self::Book,
        Self::Users,
        Self::Waveform,
        Self::Tasks,
    ];

    /// This glyph's variant name, for the reference page's caption.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Play => "Play",
            Self::Pause => "Pause",
            Self::Warning => "Warning",
            Self::Spinner => "Spinner",
            Self::Check => "Check",
            Self::Close => "Close",
            Self::Clock => "Clock",
            Self::Flag => "Flag",
            Self::Info => "Info",
            Self::ChevronRight => "ChevronRight",
            Self::ChevronDown => "ChevronDown",
            Self::ArrowUp => "ArrowUp",
            Self::ArrowDown => "ArrowDown",
            Self::ArrowRight => "ArrowRight",
            Self::Plus => "Plus",
            Self::Trash => "Trash",
            Self::Edit => "Edit",
            Self::Refresh => "Refresh",
            Self::Download => "Download",
            Self::Upload => "Upload",
            Self::Merge => "Merge",
            Self::Book => "Book",
            Self::Users => "Users",
            Self::Waveform => "Waveform",
            Self::Tasks => "Tasks",
        }
    }

    /// The glyph's SVG children, for a `0 0 24 24` viewBox.
    #[must_use]
    pub const fn paths(self) -> &'static str {
        match self {
            Self::Play => r#"<path d="M8 5.5L18.5 12 8 18.5Z" fill="currentColor"/>"#,
            Self::Pause => r#"<path d="M9 5h2.5v14H9zM15.5 5H18v14h-2.5z" fill="currentColor"/>"#,
            Self::Warning => {
                r#"<path d="M12 4.5L21 19.5H3Z"/><path d="M12 10.5v3.5"/><path d="M12 17h.01"/>"#
            }
            Self::Spinner => {
                r#"<circle cx="12" cy="12" r="8.5" stroke-opacity="0.25"/><path d="M20.5 12A8.5 8.5 0 0 0 12 3.5"/>"#
            }
            Self::Check => r#"<path d="M5 12.5l4.5 4.5L19 7.5"/>"#,
            Self::Close => r#"<path d="M6 6l12 12"/><path d="M18 6L6 18"/>"#,
            Self::Clock => r#"<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3.5 2"/>"#,
            Self::Flag => r#"<path d="M6 20.5V4.5"/><path d="M6 5h11l-2 4 2 4H6"/>"#,
            Self::Info => {
                r#"<circle cx="12" cy="12" r="8.5"/><path d="M12 11v5.5"/><path d="M12 7.8h.01"/>"#
            }
            Self::ChevronRight => r#"<path d="M9.5 6l6 6-6 6"/>"#,
            Self::ChevronDown => r#"<path d="M6 9.5l6 6 6-6"/>"#,
            Self::ArrowUp => r#"<path d="M12 19.5V4.5"/><path d="M5.5 11L12 4.5l6.5 6.5"/>"#,
            Self::ArrowDown => r#"<path d="M12 4.5v15"/><path d="M5.5 13l6.5 6.5L18.5 13"/>"#,
            Self::ArrowRight => r#"<path d="M4.5 12h15"/><path d="M13 5.5l6.5 6.5L13 18.5"/>"#,
            Self::Plus => r#"<path d="M12 5v14"/><path d="M5 12h14"/>"#,
            Self::Trash => {
                r#"<path d="M4.5 7.5h15"/><path d="M9.5 7.5V5h5v2.5"/><path d="M6.5 7.5L7.5 20h9l1-12.5"/><path d="M10.5 11v5.5"/><path d="M13.5 11v5.5"/>"#
            }
            Self::Edit => {
                r#"<path d="M4.5 19.5l1-4.5L16 4.5l3.5 3.5L9 18.5Z"/><path d="M14 6.5l3.5 3.5"/>"#
            }
            Self::Refresh => {
                r#"<path d="M4 12a8 8 0 0 1 13.7-5.6"/><path d="M17.7 2v4.4h-4.4"/><path d="M20 12a8 8 0 0 1-13.7 5.6"/><path d="M6.3 22v-4.4h4.4"/>"#
            }
            Self::Download => {
                r#"<path d="M12 4v11"/><path d="M7 10.5l5 5 5-5"/><path d="M4.5 19.5h15"/>"#
            }
            Self::Upload => {
                r#"<path d="M12 16V5"/><path d="M7 9.5l5-5 5 5"/><path d="M4.5 19.5h15"/>"#
            }
            Self::Merge => {
                r#"<path d="M7 4.5v4c0 2.5 2 4.5 4.5 4.5H17"/><path d="M13.5 9.5l3.5 3.5-3.5 3.5"/><path d="M7 19.5v-5"/>"#
            }
            Self::Book => {
                r#"<path d="M12 7.5v11"/><path d="M12 7.5C10.5 6 8 5.5 4.5 5.5v11c3.5 0 6 .5 7.5 2"/><path d="M12 7.5c1.5-1.5 4-2 7.5-2v11c-3.5 0-6 .5-7.5 2"/>"#
            }
            Self::Users => {
                r#"<circle cx="9.5" cy="8" r="3.5"/><path d="M3 20c0-3.3 2.9-5.5 6.5-5.5S16 16.7 16 20"/><path d="M16 5.2a3.5 3.5 0 0 1 0 6.6"/><path d="M17.8 14.9c2 .8 3.2 2.6 3.2 5.1"/>"#
            }
            Self::Waveform => {
                r#"<path d="M4 10.5v3"/><path d="M8 7v10"/><path d="M12 4.5v15"/><path d="M16 7v10"/><path d="M20 10.5v3"/>"#
            }
            Self::Tasks => {
                r#"<path d="M4 7l2 2 3-3.5"/><path d="M4 16.5l2 2 3-3.5"/><path d="M12 7.5h8"/><path d="M12 17h8"/>"#
            }
        }
    }
}

/// How large to draw an icon.
///
/// `Sm` (16px) pairs with `--text-sm`/`--text-xs` text — badges, meta lines,
/// `.btn-sm`. `Md` (20px) is the default and pairs with `--text-base`.
/// `Lg` (24px) is for empty states and nothing else so far.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum IconSize {
    Sm,
    #[default]
    Md,
    Lg,
}

impl IconSize {
    const fn class(self) -> &'static str {
        match self {
            Self::Sm => "icon icon-sm",
            Self::Md => "icon",
            Self::Lg => "icon icon-lg",
        }
    }
}

/// Draws a [`Glyph`].
///
/// Accessibility is decided by `label`, and the choice is not optional
/// thinking: an icon that sits beside its own text label is decorative and
/// must be hidden from assistive tech (`label` omitted, the default), while
/// an icon that *is* the only content of a control carries its meaning and
/// must be named (`label` given, which is then the accessible name).
///
/// ```ignore
/// // Decorative — the button already says "Delete".
/// view! { <Icon glyph=Glyph::Trash size=IconSize::Sm /> " Delete" }
///
/// // Meaningful — an icon-only button.
/// view! {
///     <button class="btn btn-icon btn-sm" aria-label="Play clip">
///         <Icon glyph=Glyph::Play size=IconSize::Sm />
///     </button>
/// }
/// ```
#[component]
pub fn Icon(
    /// Which icon to draw.
    glyph: Glyph,
    /// Rendered size. Defaults to [`IconSize::Md`] (20px).
    #[prop(optional)]
    size: IconSize,
    /// Accessible name. Omit for a decorative icon (the common case);
    /// supply it when the icon is a control's only content.
    #[prop(optional, into)]
    label: Option<String>,
    /// Extra classes, e.g. `"icon-chevron"` for the rotating disclosure.
    #[prop(optional, into)]
    class: Option<String>,
) -> impl IntoView {
    let mut classes = String::from(size.class());
    if glyph == Glyph::Spinner {
        classes.push_str(" icon-spin");
    }
    if let Some(extra) = class {
        classes.push(' ');
        classes.push_str(&extra);
    }

    // A named icon is exposed as an image; an unnamed one is hidden outright
    // so a screen reader doesn't announce an empty graphic.
    let named = label.is_some();

    view! {
        <svg
            class=classes
            viewBox="0 0 24 24"
            role=named.then_some("img")
            aria-hidden=(!named).then_some("true")
            aria-label=label
            inner_html=glyph.paths()
        ></svg>
    }
}
