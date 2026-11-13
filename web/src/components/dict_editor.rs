//! The pronunciation dict entry editor: a grid of term/pronunciation row
//! pairs, a Respelling-vs-IPA segmented toggle, and — for IPA — a clickable
//! palette of IPA symbols.
//!
//! Replaces the old freetext `term=value` textarea on the narration page.
//! Server-side validation (`Term`/`Respelling`/`Ipa::parse`) is the source of
//! truth; this editor does no client-side validation of its own, per
//! `docs/ui-styleguide.md`'s out-of-scope note — a 400 surfaces through the
//! page's `ErrorBanner` as it always has.
//!
//! **Row model.** [`DictEntries`] holds a `Vec<DictEntryRow>` keyed by a
//! stable `id`, where each row's `term`/`value` are their own nested
//! [`RwSignal`]. This is load-bearing: a `<For>` keyed on row *content*, or an
//! index-mapped re-render, would destroy and recreate each `<input>` on every
//! keystroke (since the row's identity would change), dropping focus and the
//! cursor after one character. Typing instead writes straight into the row's
//! own signal and never re-renders the row itself.

use std::collections::BTreeMap;

use leptos::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Event, EventInit, HtmlInputElement};

use super::icon::{Glyph, Icon, IconSize};

/// One editable dict entry. `id` is a stable key for `<For>` (never reused
/// within one editor's lifetime, even after the row is removed); `term`/
/// `value` are nested signals so typing updates the field without
/// re-rendering the row — see the module docs.
#[derive(Clone)]
pub struct DictEntryRow {
    pub id: usize,
    pub term: RwSignal<String>,
    pub value: RwSignal<String>,
}

impl DictEntryRow {
    fn empty(id: usize) -> Self {
        Self {
            id,
            term: RwSignal::new(String::new()),
            value: RwSignal::new(String::new()),
        }
    }
}

/// The rows of one dict form, plus the id counter that keeps every row's `id`
/// unique for the lifetime of the editor. Pages own one of these per dict
/// form (narration.rs owns exactly one, reused across create/edit).
#[derive(Clone, Default)]
pub struct DictEntries {
    rows: RwSignal<Vec<DictEntryRow>>,
    next_id: RwSignal<usize>,
}

impl DictEntries {
    /// A fresh editor with one empty row.
    #[must_use]
    pub fn new() -> Self {
        Self {
            rows: RwSignal::new(vec![DictEntryRow::empty(0)]),
            next_id: RwSignal::new(1),
        }
    }

    fn mint_id(&self) -> usize {
        let id = self.next_id.get_untracked();
        self.next_id.set(id + 1);
        id
    }

    /// Replaces every row with one row per entry in `entries`, in the map's
    /// own (lexicographic-by-term) order. Used to pre-fill the form when
    /// editing an existing dict.
    pub fn set_from(&self, entries: &BTreeMap<String, String>) {
        let rows: Vec<DictEntryRow> = entries
            .iter()
            .map(|(term, value)| {
                let row = DictEntryRow::empty(self.mint_id());
                row.term.set(term.clone());
                row.value.set(value.clone());
                row
            })
            .collect();
        self.rows.set(rows);
    }

    /// Resets to a single empty row.
    pub fn clear(&self) {
        let id = self.mint_id();
        self.rows.set(vec![DictEntryRow::empty(id)]);
    }

    /// Trimmed, both-fields-non-empty rows, in row order; a duplicate term
    /// has its last occurrence win, same as inserting into a `BTreeMap` in
    /// row order would.
    #[must_use]
    pub fn to_entries(&self) -> BTreeMap<String, String> {
        self.rows
            .get()
            .into_iter()
            .filter_map(|row| {
                let term = row.term.get().trim().to_string();
                let value = row.value.get().trim().to_string();
                (!term.is_empty() && !value.is_empty()).then_some((term, value))
            })
            .collect()
    }

    /// Appends one empty row.
    pub fn add_row(&self) {
        let row = DictEntryRow::empty(self.mint_id());
        self.rows.update(|rows| rows.push(row));
    }

    /// Removes the row with the given `id`, if present. Removing the last
    /// row leaves an empty grid — "Add entry" brings one back.
    pub fn remove_row(&self, id: usize) {
        self.rows.update(|rows| rows.retain(|row| row.id != id));
    }
}

/// One palette key: the symbol it inserts and a label naming the sound, used
/// as both the hover `title` and the button's accessible name.
pub struct IpaKey {
    pub symbol: &'static str,
    pub label: &'static str,
}

/// A named group of [`IpaKey`]s, rendered as one row of the palette.
pub struct IpaGroup {
    pub name: &'static str,
    pub keys: &'static [IpaKey],
}

/// The IPA symbol palette. Every symbol here passes
/// `domain::pronunciation::is_ipa_char` (widened alongside this feature to
/// accept `æ`/`ð`/`ŋ`/`ø`/`œ`/`ç`) — do not add a symbol outside what the
/// server accepts. Plain ASCII letters (p b t d k g f v s z m n l w j h …)
/// are typed normally; this palette only carries what a keyboard doesn't
/// have.
pub const IPA_GROUPS: &[IpaGroup] = &[
    IpaGroup {
        name: "Stress & length",
        keys: &[
            IpaKey {
                symbol: "ˈ",
                label: "primary stress (before the syllable)",
            },
            IpaKey {
                symbol: "ˌ",
                label: "secondary stress",
            },
            IpaKey {
                symbol: "ː",
                label: "long vowel",
            },
            IpaKey {
                symbol: ".",
                label: "syllable break",
            },
            IpaKey {
                symbol: "‿",
                label: "linking",
            },
        ],
    },
    IpaGroup {
        name: "Vowels",
        keys: &[
            IpaKey {
                symbol: "i",
                label: "'ee' in see",
            },
            IpaKey {
                symbol: "ɪ",
                label: "'i' in sit",
            },
            IpaKey {
                symbol: "ɛ",
                label: "'e' in bed",
            },
            IpaKey {
                symbol: "æ",
                label: "'a' in cat",
            },
            IpaKey {
                symbol: "ə",
                label: "'a' in about (schwa)",
            },
            IpaKey {
                symbol: "ɜ",
                label: "'ur' in nurse (RP)",
            },
            IpaKey {
                symbol: "ɝ",
                label: "'ur' in nurse (US)",
            },
            IpaKey {
                symbol: "ɚ",
                label: "'er' in letter (US)",
            },
            IpaKey {
                symbol: "ʌ",
                label: "'u' in strut",
            },
            IpaKey {
                symbol: "ɑ",
                label: "'a' in father",
            },
            IpaKey {
                symbol: "ɒ",
                label: "'o' in lot (RP)",
            },
            IpaKey {
                symbol: "ɔ",
                label: "'aw' in thought",
            },
            IpaKey {
                symbol: "ʊ",
                label: "'oo' in foot",
            },
            IpaKey {
                symbol: "u",
                label: "'oo' in goose",
            },
        ],
    },
    IpaGroup {
        name: "Diphthongs",
        keys: &[
            IpaKey {
                symbol: "eɪ",
                label: "'ay' in face",
            },
            IpaKey {
                symbol: "aɪ",
                label: "'i' in price",
            },
            IpaKey {
                symbol: "ɔɪ",
                label: "'oy' in choice",
            },
            IpaKey {
                symbol: "aʊ",
                label: "'ow' in mouth",
            },
            IpaKey {
                symbol: "oʊ",
                label: "'o' in goat (US)",
            },
            IpaKey {
                symbol: "əʊ",
                label: "'o' in goat (RP)",
            },
            IpaKey {
                symbol: "ɪə",
                label: "'ear' in near (RP)",
            },
            IpaKey {
                symbol: "eə",
                label: "'air' in square (RP)",
            },
            IpaKey {
                symbol: "ʊə",
                label: "'ure' in cure (RP)",
            },
        ],
    },
    IpaGroup {
        name: "Consonants",
        keys: &[
            IpaKey {
                symbol: "θ",
                label: "'th' in thin",
            },
            IpaKey {
                symbol: "ð",
                label: "'th' in this",
            },
            IpaKey {
                symbol: "ʃ",
                label: "'sh' in ship",
            },
            IpaKey {
                symbol: "ʒ",
                label: "'s' in vision",
            },
            IpaKey {
                symbol: "tʃ",
                label: "'ch' in church",
            },
            IpaKey {
                symbol: "dʒ",
                label: "'j' in judge",
            },
            IpaKey {
                symbol: "ŋ",
                label: "'ng' in sing",
            },
            IpaKey {
                symbol: "ɹ",
                label: "'r' in red",
            },
            IpaKey {
                symbol: "ɾ",
                label: "flapped 't' in butter (US)",
            },
            IpaKey {
                symbol: "ʔ",
                label: "glottal stop",
            },
            IpaKey {
                symbol: "ɫ",
                label: "dark 'l' in full",
            },
            IpaKey {
                symbol: "ʍ",
                label: "'wh' in which (some dialects)",
            },
        ],
    },
];

/// Inserts `symbol` into whichever pronunciation input was last focused
/// (detected via `document().active_element()`, which survives the palette
/// button's own `mousedown` because that handler calls
/// `prevent_default()`), splicing it at the current selection and leaving
/// the caret just after it. If nothing relevant is focused, appends `symbol`
/// to the last row's value instead, adding a row first if the grid is empty.
///
/// `selection_start`/`selection_end`/`set_selection_range` all count UTF-16
/// code units, not the `String`'s own byte or `char` indices, so the splice
/// works over `encode_utf16()` units rather than `str` slicing.
fn insert_symbol(symbol: &str, entries: &DictEntries) {
    let focused_ipa_input = document().active_element().and_then(|el| {
        el.dyn_into::<HtmlInputElement>()
            .ok()
            .filter(|input| input.class_list().contains("ipa-input"))
    });

    if let Some(input) = focused_ipa_input {
        let units: Vec<u16> = input.value().encode_utf16().collect();
        let symbol_units: Vec<u16> = symbol.encode_utf16().collect();
        let start = input.selection_start().ok().flatten().unwrap_or(0) as usize;
        let end = input.selection_end().ok().flatten().unwrap_or(start as u32) as usize;
        let start = start.min(units.len());
        let end = end.min(units.len()).max(start);

        let mut spliced = Vec::with_capacity(units.len() + symbol_units.len());
        spliced.extend_from_slice(&units[..start]);
        spliced.extend_from_slice(&symbol_units);
        spliced.extend_from_slice(&units[end..]);
        input.set_value(&String::from_utf16_lossy(&spliced));

        // `set_value` doesn't fire an `input` event on its own, so `bind:value`
        // never sees the change — dispatch one ourselves, bubbling (Leptos
        // delegates listeners at a shared ancestor, so a non-bubbling event
        // never reaches it).
        let init = EventInit::new();
        init.set_bubbles(true);
        if let Ok(event) = Event::new_with_event_init_dict("input", &init) {
            let _ = input.dispatch_event(&event);
        }

        #[allow(clippy::cast_possible_truncation)]
        let caret = start as u32 + symbol_units.len() as u32;
        let _ = input.set_selection_range(caret, caret);
        return;
    }

    if entries.rows.get_untracked().is_empty() {
        entries.add_row();
    }
    if let Some(last) = entries.rows.get_untracked().last() {
        last.value.update(|v| v.push_str(symbol));
    }
}

/// The dict entry editor: kind toggle, the term/pronunciation grid, and (in
/// IPA mode) the symbol palette. `entries` holds the rows; `is_ipa` is the
/// shared toggle state the page also uses to pick `DictContent::Ipa` vs.
/// `DictContent::Respelling` on save.
#[component]
pub fn DictEntriesEditor(entries: DictEntries, is_ipa: RwSignal<bool>) -> impl IntoView {
    let rows_entries = entries.clone();
    let add_entries = entries.clone();
    let palette_entries = entries.clone();

    view! {
        <div class="segmented" role="group" aria-label="Dictionary kind">
            <button
                type="button"
                aria-pressed=move || (!is_ipa.get()).to_string()
                on:click=move |_| is_ipa.set(false)
            >
                "Respelling"
            </button>
            <button
                type="button"
                aria-pressed=move || is_ipa.get().to_string()
                on:click=move |_| is_ipa.set(true)
            >
                "IPA"
            </button>
        </div>

        <div class="dict-grid">
            <span class="label-caps">"Term"</span>
            <span class="label-caps">
                {move || if is_ipa.get() { "IPA" } else { "Respelling" }}
            </span>
            <span></span>
            <For
                each=move || rows_entries.rows.get()
                key=|row| row.id
                children=move |row| {
                    let id = row.id;
                    let remove_entries = rows_entries.clone();
                    view! {
                        <input type="text" placeholder="Term" bind:value=row.term />
                        <input
                            type="text"
                            class=("ipa-input", move || is_ipa.get())
                            placeholder=move || if is_ipa.get() { "ˈruːbi" } else { "ROO-by" }
                            bind:value=row.value
                        />
                        <button
                            type="button"
                            class="btn btn-ghost btn-icon btn-sm"
                            aria-label="Remove entry"
                            on:click=move |_| remove_entries.remove_row(id)
                        >
                            <Icon glyph=Glyph::Trash size=IconSize::Sm />
                        </button>
                    }
                }
            />
        </div>

        <button type="button" class="btn btn-sm" on:click=move |_| add_entries.add_row()>
            <Icon glyph=Glyph::Plus size=IconSize::Sm />
            "Add entry"
        </button>

        <Show when=move || is_ipa.get()>
            <div class="ipa-palette">
                {IPA_GROUPS
                    .iter()
                    .map(|group| {
                        let group_entries = palette_entries.clone();
                        view! {
                            <div class="ipa-palette-group">
                                <span class="label-caps">{group.name}</span>
                                {group
                                    .keys
                                    .iter()
                                    .map(|key| {
                                        let key_entries = group_entries.clone();
                                        let symbol = key.symbol;
                                        view! {
                                            <button
                                                type="button"
                                                class="ipa-key"
                                                title=key.label
                                                aria-label=key.label
                                                on:mousedown=|ev| ev.prevent_default()
                                                on:click=move |_| insert_symbol(symbol, &key_entries)
                                            >
                                                {symbol}
                                            </button>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        }
                    })
                    .collect_view()}
                <p class="hint">
                    "Plain letters (p b t d k g f v s z m n l w j h…) are typed normally — this "
                    "palette only carries what a keyboard doesn't have."
                </p>
            </div>
        </Show>
    }
}
