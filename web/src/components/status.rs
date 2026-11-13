//! Alerts: a message about the page or about the last thing the user did.
//!
//! Distinct from both [`Badge`](super::badge::Badge) (the state of a *thing*
//! in a list) and `.hint` (static explanatory copy that is always there). An
//! alert appears because something happened, and it goes away when the
//! condition does.

use leptos::prelude::*;

use super::badge::Tone;
use super::icon::{Icon, IconSize};

/// A banner message, toned by severity.
///
/// Pass `title` only when the message is long enough to need a summary line;
/// most alerts in this app are a single sentence and read better without one.
///
/// ```ignore
/// view! { <Alert tone=Tone::Danger message=err.to_string() /> }
/// view! {
///     <Alert
///         tone=Tone::Warning
///         title="Finalized audio is stale"
///         message="A segment changed after this m4b was built. Finalize again to pick it up."
///     />
/// }
/// ```
#[component]
pub fn Alert(
    /// Severity, which picks both the color and the leading glyph.
    tone: Tone,
    /// The message body.
    #[prop(into)]
    message: String,
    /// Optional bold summary line above the body.
    #[prop(optional, into)]
    title: Option<String>,
) -> impl IntoView {
    view! {
        <div class=tone.alert_class() role="status">
            <Icon glyph=tone.alert_glyph() size=IconSize::Sm />
            <div class="alert-body">
                {title.map(|t| view! { <div class="alert-title">{t}</div> })}
                <div>{message}</div>
            </div>
        </div>
    }
}

/// A failed request or action.
///
/// Thin wrapper over [`Alert`] with [`Tone::Danger`], kept because every page
/// renders exactly this for its `error` signal and the shorter call site is
/// worth it. `role="alert"` (rather than `Alert`'s `role="status"`) so a
/// screen reader interrupts to announce a failure.
#[component]
pub fn ErrorBanner(
    /// The error text, usually `e.to_string()`.
    #[prop(into)]
    message: String,
) -> impl IntoView {
    view! {
        <div class="alert alert-danger" role="alert">
            <Icon glyph=Tone::Danger.alert_glyph() size=IconSize::Sm />
            <div class="alert-body">{message}</div>
        </div>
    }
}
