//! The empty state for a collection that has no rows yet.
//!
//! Previously every list just rendered a blank `<ul>`, which is
//! indistinguishable from a list that failed to load. An empty state says
//! which collection is empty and, where there is one, offers the action that
//! would fill it.

use leptos::prelude::*;

use super::icon::{Glyph, Icon, IconSize};

/// A centered "nothing here yet" block.
///
/// `title` names what is missing in the resource's own words ("No books
/// yet"), and `body` says what would create one. Keep `body` to a sentence;
/// if the explanation needs more than that, it belongs in a `.hint` on the
/// panel instead.
///
/// Pass `children` to offer the action inline:
///
/// ```ignore
/// view! {
///     <EmptyState
///         glyph=Glyph::Book
///         title="No books yet"
///         body="Add an epub or a folder of text files to extract your first book."
///     >
///         <button class="btn btn-primary">
///             <Icon glyph=Glyph::Plus size=IconSize::Sm /> "New audiobook"
///         </button>
///     </EmptyState>
/// }
/// ```
#[component]
pub fn EmptyState(
    /// The resource's own glyph — [`Glyph::Book`] for books, [`Glyph::Users`]
    /// for speakers, and so on. Decorative.
    glyph: Glyph,
    /// What is missing: "No books yet".
    #[prop(into)]
    title: String,
    /// One sentence on what would create one.
    #[prop(optional, into)]
    body: Option<String>,
    /// Optional call to action.
    #[prop(optional)]
    children: Option<Children>,
) -> impl IntoView {
    view! {
        <div class="empty">
            <Icon glyph=glyph size=IconSize::Lg />
            <div class="empty-title">{title}</div>
            {body.map(|b| view! { <p class="empty-body">{b}</p> })}
            {children.map(|c| c())}
        </div>
    }
}
