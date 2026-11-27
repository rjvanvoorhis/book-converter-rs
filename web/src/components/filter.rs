//! Quiet filter controls: `FilterToggle` (one option shown as plain text),
//! `MenuSelect` (a borderless trigger opening a small app-drawn menu), and
//! `MenuButton` (a button opening a menu of actions rather than values).
//!
//! They exist so a filter bar stays one quiet line instead of a stack of
//! bordered controls, and so no open menu is drawn by the OS outside the
//! design system the way a native `<select>`'s is.

use leptos::ev::KeyboardEvent;
use leptos::prelude::*;

use super::badge::Tone;
use super::icon::{Glyph, Icon, IconSize};

const fn toggle_class(tone: Tone) -> &'static str {
    match tone {
        Tone::Neutral => "text-toggle",
        Tone::Info => "text-toggle tone-info",
        Tone::Success => "text-toggle tone-success",
        Tone::Warning => "text-toggle tone-warning",
        Tone::Danger => "text-toggle tone-danger",
    }
}

/// One filter option as plain text with its count: `aria-pressed` when
/// selected, which underlines it in the accent. `tone` tints the glyph the
/// way the matching status badge is tinted.
#[component]
pub fn FilterToggle(
    #[prop(into)] label: String,
    #[prop(into)] count: Signal<usize>,
    #[prop(into)] pressed: Signal<bool>,
    #[prop(optional)] glyph: Option<Glyph>,
    #[prop(optional)] tone: Tone,
    #[prop(into)] on_click: Callback<()>,
) -> impl IntoView {
    view! {
        <button
            type="button"
            class=toggle_class(tone)
            aria-pressed=move || if pressed.get() { "true" } else { "false" }
            on:click=move |_| on_click.run(())
        >
            {glyph.map(|g| view! { <Icon glyph=g size=IconSize::Sm /> })}
            <span>{label}</span>
            <span class="filter-count">{move || count.get()}</span>
        </button>
    }
}

/// One choice in a [`MenuSelect`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuOption {
    /// The value written to the select's signal.
    pub value: String,
    /// What the user reads.
    pub label: String,
    /// How many items this choice would show, if worth saying.
    pub count: Option<usize>,
}

/// A borderless text trigger showing the current choice; clicking it opens a
/// small menu of `options`. Picking one sets `value` and closes the menu, as
/// does clicking outside it or pressing Escape.
#[component]
pub fn MenuSelect(
    /// The accessible name of the trigger, e.g. "Kind".
    #[prop(into)]
    name: String,
    #[prop(into)] options: Signal<Vec<MenuOption>>,
    value: RwSignal<String>,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let current = move || {
        options.with(|opts| {
            opts.iter()
                .find(|o| o.value == value.get())
                .or_else(|| opts.first())
                .map(|o| o.label.clone())
                .unwrap_or_default()
        })
    };
    let on_keydown = move |ev: KeyboardEvent| {
        if ev.key() == "Escape" {
            open.set(false);
        }
    };

    view! {
        <div class="menu-wrap" on:keydown=on_keydown>
            <button
                type="button"
                class="menu-trigger"
                aria-haspopup="menu"
                aria-expanded=move || if open.get() { "true" } else { "false" }
                aria-label=move || format!("{name}: {}", current())
                on:click=move |_| open.update(|o| *o = !*o)
            >
                <span>{current}</span>
                <Icon glyph=Glyph::ChevronDown size=IconSize::Sm />
            </button>
            <Show when=move || open.get()>
                // Catches the click that closes the menu from anywhere else.
                <div class="menu-backdrop" on:click=move |_| open.set(false)></div>
                <div class="menu" role="menu">
                    {move || {
                        options
                            .get()
                            .into_iter()
                            .map(|opt| {
                                let selected = opt.value == value.get_untracked();
                                let pick = opt.value.clone();
                                view! {
                                    <button
                                        type="button"
                                        class="menu-item"
                                        role="menuitemradio"
                                        aria-checked=if selected { "true" } else { "false" }
                                        on:click=move |_| {
                                            value.set(pick.clone());
                                            open.set(false);
                                        }
                                    >
                                        <span class="menu-check">
                                            {selected
                                                .then(|| view! { <Icon glyph=Glyph::Check size=IconSize::Sm /> })}
                                        </span>
                                        <span class="menu-label">{opt.label}</span>
                                        {opt.count.map(|n| view! { <span class="filter-count">{n}</span> })}
                                    </button>
                                }
                            })
                            .collect_view()
                    }}
                </div>
            </Show>
        </div>
    }
}

/// One action in a [`MenuButton`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuAction {
    /// Passed to the button's `on_select` when picked.
    pub value: String,
    /// What the user reads.
    pub label: String,
    /// A short qualifier on the right, e.g. a count or "ordered".
    pub hint: Option<String>,
    /// Shown but not pickable, e.g. a series every selected book is already in.
    pub disabled: bool,
}

/// A button that opens a small app-drawn menu of actions — "Add to series",
/// the way a photo app's "Add to album" works. Unlike [`MenuSelect`] it holds
/// no value: picking an item runs `on_select` with that item's value and
/// closes the menu. Closes on an outside click or Escape too.
#[component]
pub fn MenuButton(
    /// The button's visible label.
    #[prop(into)]
    label: Signal<String>,
    #[prop(optional)] glyph: Option<Glyph>,
    #[prop(into)] actions: Signal<Vec<MenuAction>>,
    #[prop(into)] on_select: Callback<String>,
    /// Disables the trigger, e.g. while a picked action's requests run.
    #[prop(into, optional)]
    disabled: Signal<bool>,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let on_keydown = move |ev: KeyboardEvent| {
        if ev.key() == "Escape" {
            open.set(false);
        }
    };

    view! {
        <div class="menu-wrap" on:keydown=on_keydown>
            <button
                type="button"
                class="btn btn-sm"
                aria-haspopup="menu"
                aria-expanded=move || if open.get() { "true" } else { "false" }
                disabled=move || disabled.get()
                on:click=move |_| open.update(|o| *o = !*o)
            >
                {glyph.map(|g| view! { <Icon glyph=g size=IconSize::Sm /> })}
                <span>{move || label.get()}</span>
                <Icon glyph=Glyph::ChevronDown size=IconSize::Sm />
            </button>
            <Show when=move || open.get()>
                <div class="menu-backdrop" on:click=move |_| open.set(false)></div>
                <div class="menu menu-start" role="menu">
                    {move || {
                        actions
                            .get()
                            .into_iter()
                            .map(|action| {
                                let pick = action.value.clone();
                                view! {
                                    <button
                                        type="button"
                                        class="menu-item"
                                        role="menuitem"
                                        disabled=action.disabled
                                        on:click=move |_| {
                                            open.set(false);
                                            on_select.run(pick.clone());
                                        }
                                    >
                                        <span class="menu-label">{action.label}</span>
                                        {action
                                            .hint
                                            .map(|h| view! { <span class="filter-count">{h}</span> })}
                                    </button>
                                }
                            })
                            .collect_view()
                    }}
                </div>
            </Show>
        </div>
    }
}
