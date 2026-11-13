//! The primary navigation rail.
//!
//! One entry per top-level resource in the REST API, each with its resource
//! glyph. `/styleguide` sits below a spacer, separated from real navigation
//! because it is a development reference rather than part of the product.

use leptos::prelude::*;
use leptos_router::components::A;

use super::icon::{Glyph, Icon};

#[component]
pub fn Sidebar() -> impl IntoView {
    view! {
        <nav class="sidebar">
            <div class="sidebar-title">"Audiobook Forge"</div>
            <A href="/library">
                <Icon glyph=Glyph::Book />
                "Library"
            </A>
            <A href="/speakers">
                <Icon glyph=Glyph::Users />
                "Speakers"
            </A>
            <A href="/narration">
                <Icon glyph=Glyph::Waveform />
                "Narration"
            </A>
            <A href="/jobs">
                <Icon glyph=Glyph::Tasks />
                "Jobs"
            </A>
            <div class="sidebar-spacer"></div>
            <A href="/styleguide">
                <Icon glyph=Glyph::Info />
                "Style guide"
            </A>
        </nav>
    }
}
