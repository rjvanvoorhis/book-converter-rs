# Plan 003 — pronunciation dict editor: key/value grid, kind toggle, IPA symbol palette

Status: ready for implementation
Planned by: strong-model session, 2026-11-13.

## Context / why

The narration page's pronunciation-dict form (`web/src/pages/narration.rs`)
currently edits entries as a freetext `<textarea>` of `term=value` lines
(`parse_entries`/`entries_to_text`, lines 14–32), with an "IPA" checkbox.
The user wants: a grid of separate term/pronunciation input pairs, a proper
Respelling-vs-IPA toggle, and — when IPA is selected — a clickable palette
of IPA symbols so nobody has to type `ˈɹʌst` with OS-level special-character
gymnastics.

Facts the implementer must not re-derive:

- **API contract** (`web/src/api/narration.rs:10`): `DictContent` is
  `{ type: "respelling" | "ipa", entries: BTreeMap<String, String> }`;
  `create_dict(name, content)` / `replace_dict(id, name, content)` /
  `delete_dict(id)` already exist and don't change. A dict is **either**
  respelling **or** IPA, never mixed (`domain::pronunciation::DictContent`).
- **Server-side validation** is the source of truth: `Term::parse` requires
  the first and last chars alphanumeric; `Respelling::parse` non-empty, no
  control chars; `Ipa::parse` strips an optional `/…/` or `[…]` wrapper and
  then requires every char to pass `is_ipa_char`
  (`crates/domain/src/pronunciation.rs:135-166`). A 400's detail already
  surfaces through the page's `ErrorBanner`. The UI does NOT need to
  re-implement validation.
- **`is_ipa_char` currently REJECTS three core English phonemes**: `æ`
  (U+00E6), `ð` (U+00F0), and `ŋ` (U+014B) sit in Latin-1
  Supplement/Latin Extended-A, outside the accepted ranges (ASCII letters;
  the explicit set `. ‿ | ‖ space β θ χ`; U+0250–02FF; U+0300–036F;
  U+1D00–1DBF). "cat", "this", and "sing" are untranscribable. Any IPA
  palette must not offer symbols the server rejects, so the **domain
  validator is widened first** (step 1) — a pure acceptance widening, no
  behavior change for previously-valid input.
- **Leptos focus-loss pitfall** (the one implementation detail that sinks a
  naive grid): a `<For>` keyed on row *content*, or an index-mapped
  re-render, destroys and recreates the `<input>` on every keystroke, so
  focus and cursor are lost after one character. The row model below
  (stable `id` key + per-field nested `RwSignal<String>` bound with
  `bind:value`) is the known-correct shape: typing writes the inner signal
  and never re-renders the row. Do not "simplify" it to
  `RwSignal<Vec<(String, String)>>`.
- **`web/` rules**: `docs/ui-styleguide.md` is the visual contract — tokens
  only (no raw colors/sizes outside `style.css`'s token block), spacing
  from the 7-step scale, no Unicode-as-icon, every new component rendered
  on `/styleguide`, icon-only buttons carry `aria-label`, at most one
  `.btn-primary` per form. The palette's symbol buttons show IPA
  *characters as content* — that is text, not an icon glyph, so it does
  not violate the no-Unicode-icons rule (which is about glyphs standing in
  for icons).
- `web/Cargo.toml` already has `web-sys` with `HtmlInputElement` (which
  gates `selection_start`/`set_selection_range`/`set_value`). Calling
  `document().active_element()` and dispatching an `input` event need the
  `Document`, `Element`, `Event`, and `EventTarget` features — cargo's
  feature unification with leptos's own web-sys likely already enables
  them, but list them explicitly anyway (harmless if redundant).
- `web/` is a standalone package, NOT a workspace member: build it with
  `cd web && trunk build` (or `cargo check` inside `web/`), not from the
  root. The root `/check` suite covers the domain change only.

## Files to touch (and nothing else)

| File | Layer |
|---|---|
| `crates/domain/src/pronunciation.rs` | domain (step 1 only — widen `is_ipa_char` + doctest) |
| `web/src/components/dict_editor.rs` | web UI (new component module) |
| `web/src/components/mod.rs` | web UI (export it; mirror how existing components are exported) |
| `web/src/pages/narration.rs` | web UI (swap the textarea form for the editor) |
| `web/src/pages/styleguide.rs` | web UI (render the new components) |
| `web/style.css` | web UI (new classes, tokens only) |
| `web/Cargo.toml` | web UI (web-sys features only) |
| `docs/ui-styleguide.md` | docs (step 7) |

Do **NOT** modify: anything else in `crates/` (no `app`, no adapters, no
`bin` — the HTTP API and DTOs are unchanged), `web/src/api/` (the DTOs
already fit), any other page, `web/index.html`, `xtask/`, `scripts/`.
No new crate dependencies anywhere; the only `Cargo.toml` change allowed is
adding web-sys *features* in `web/`.

## Steps

### 1. `crates/domain/src/pronunciation.rs` — widen `is_ipa_char` (domain layer, test-first)

Add the standard IPA letters that live outside the contiguous Unicode
blocks to the explicit-set arm:

```rust
|| matches!(
    c,
    '.' | '‿' | '|' | '‖' | ' ' | 'β' | 'θ' | 'χ'
        // Standard IPA letters that predate the IPA Extensions block and
        // live in Latin-1 Supplement / Latin Extended-A instead: without
        // these, core English phonemes ("cat" æ, "this" ð, "sing" ŋ) and
        // common loanword vowels (ø, œ) or ç are unrepresentable.
        | 'æ' | 'ð' | 'ŋ' | 'ø' | 'œ' | 'ç'
)
```

Extend `Ipa`'s doctest with a line proving the fix (e.g.
`Ipa::parse("kæt")?`, `Ipa::parse("ˈsɪŋɪŋ")?`) — write the failing doctest
first, then the widening, per the domain-modeling discipline. Update the
`is_ipa_char` doc comment to mention the explicit Latin-letter additions.
Touch nothing else in the file.

### 2. `web/src/components/dict_editor.rs` — the editor component (new)

One module, three public items:

```rust
/// One editable dict entry. `id` is a stable key for `<For>` (never reused
/// within one editor's lifetime); `term`/`value` are nested signals so
/// typing updates the field without re-rendering the row (re-rendering an
/// input mid-keystroke destroys focus).
#[derive(Clone)]
pub struct DictEntryRow {
    pub id: usize,
    pub term: RwSignal<String>,
    pub value: RwSignal<String>,
}

/// The rows plus the id counter. Pages own one of these per dict form.
#[derive(Clone, Default)]
pub struct DictEntries { /* rows: RwSignal<Vec<DictEntryRow>>, next_id: … */ }

impl DictEntries {
    pub fn new() -> Self;                     // one empty row to start
    pub fn set_from(&self, entries: &BTreeMap<String, String>); // for edit_dict
    pub fn clear(&self);                      // back to one empty row
    /// Trimmed, both-fields-non-empty rows, in row order; duplicate terms:
    /// last wins (BTreeMap insert order).
    pub fn to_entries(&self) -> BTreeMap<String, String>;
    pub fn add_row(&self);
    pub fn remove_row(&self, id: usize);
}

#[component]
pub fn DictEntriesEditor(entries: DictEntries, is_ipa: RwSignal<bool>) -> impl IntoView
```

(The exact field privacy/helper split is the implementer's call; the
*behavioral* contract above is not. `next_id` can be a `RwSignal<usize>` or
`Arc<AtomicUsize>` — either is fine in CSR.)

The component renders, top to bottom:

1. **Kind toggle** — a segmented control, not a checkbox:

```html
<div class="segmented" role="group" aria-label="Dictionary kind">
  <button type="button" aria-pressed=… on:click=…>"Respelling"</button>
  <button type="button" aria-pressed=… on:click=…>"IPA"</button>
</div>
```

   `aria-pressed` reflects `is_ipa`; clicking sets it. Switching kinds does
   NOT transform existing values (there is no conversion between
   respellings and IPA; the user edits them).

2. **The grid** — a `.dict-grid` with a header row (two
   `.label-caps` column labels: "Term", dynamic "Respelling"/"IPA"
   depending on the toggle, plus an empty cell over the actions column),
   then one row per `DictEntryRow` via
   `<For each=… key=|row| row.id children=…>`:
   - term: `<input type="text" placeholder="Term" bind:value=row.term />`
   - value: `<input type="text" class=("ipa-input", move || is_ipa.get())
     placeholder=… bind:value=row.value />` — placeholder "ROO-by" for
     respelling, "ˈruːbi" for IPA (reactive).
   - remove: `.btn .btn-ghost .btn-icon .btn-sm` with
     `Glyph::Trash`/`aria-label="Remove entry"`, calling
     `entries.remove_row(row.id)`. Removing the last row leaves an empty
     grid (that's fine; "Add entry" brings one back).
   - Below the grid: an "Add entry" button (`.btn .btn-sm`, `Glyph::Plus`
     if the glyph exists — check `icon.rs`; if there is no `Plus` variant,
     add one per the styleguide's §10 recipe: variant, path data
     [`M12 5v14 M5 12h14`], `ALL` entry).

3. **The IPA palette**, inside `<Show when=move || is_ipa.get()>`: groups
   rendered from a `const` table (see below), each group a
   `.ipa-palette-group` with a `.label-caps` heading and a wrapped row of
   `.ipa-key` buttons. Each button:

```rust
<button
    type="button"
    class="ipa-key"
    title=entry.label            // e.g. "ʃ — 'sh' in ship"
    aria-label=entry.label
    on:mousedown=|e| e.prevent_default()   // keep the input focused
    on:click=move |_| insert_symbol(entry.symbol, &entries)
>
    {entry.symbol}
</button>
```

   **Insertion behavior** (`insert_symbol`): because `mousedown` was
   prevented, the previously-focused element is still
   `document().active_element()`. If that element dyn-casts to
   `web_sys::HtmlInputElement` *and* its `class_list` contains
   `ipa-input`: splice `symbol` into its value at
   `selection_start()..selection_end()`, write it back with `set_value`,
   dispatch a bubbling `input` event (`web_sys::Event::new("input")` →
   `dispatch_event`) so `bind:value` syncs the row's signal, then
   `set_selection_range(pos + symbol.len_utf16_units, same)` — note the
   selection APIs count **UTF-16 code units**, so compute the caret as
   `start + symbol.encode_utf16().count() as u32`, not `symbol.len()`.
   Otherwise (nothing relevant focused): append `symbol` to the **last**
   row's `value` signal, adding a row first if the grid is empty.

   The symbol table (every character below passes the step-1
   `is_ipa_char`; do not add symbols outside it):

```rust
pub struct IpaKey { pub symbol: &'static str, pub label: &'static str }
pub struct IpaGroup { pub name: &'static str, pub keys: &'static [IpaKey] }

pub const IPA_GROUPS: &[IpaGroup] = &[
    IpaGroup { name: "Stress & length", keys: &[
        IpaKey { symbol: "ˈ", label: "primary stress (before the syllable)" },
        IpaKey { symbol: "ˌ", label: "secondary stress" },
        IpaKey { symbol: "ː", label: "long vowel" },
        IpaKey { symbol: ".", label: "syllable break" },
        IpaKey { symbol: "‿", label: "linking" },
    ]},
    IpaGroup { name: "Vowels", keys: &[
        IpaKey { symbol: "i", label: "'ee' in see" },
        IpaKey { symbol: "ɪ", label: "'i' in sit" },
        IpaKey { symbol: "ɛ", label: "'e' in bed" },
        IpaKey { symbol: "æ", label: "'a' in cat" },
        IpaKey { symbol: "ə", label: "'a' in about (schwa)" },
        IpaKey { symbol: "ɜ", label: "'ur' in nurse (RP)" },
        IpaKey { symbol: "ɝ", label: "'ur' in nurse (US)" },
        IpaKey { symbol: "ɚ", label: "'er' in letter (US)" },
        IpaKey { symbol: "ʌ", label: "'u' in strut" },
        IpaKey { symbol: "ɑ", label: "'a' in father" },
        IpaKey { symbol: "ɒ", label: "'o' in lot (RP)" },
        IpaKey { symbol: "ɔ", label: "'aw' in thought" },
        IpaKey { symbol: "ʊ", label: "'oo' in foot" },
        IpaKey { symbol: "u", label: "'oo' in goose" },
    ]},
    IpaGroup { name: "Diphthongs", keys: &[
        IpaKey { symbol: "eɪ", label: "'ay' in face" },
        IpaKey { symbol: "aɪ", label: "'i' in price" },
        IpaKey { symbol: "ɔɪ", label: "'oy' in choice" },
        IpaKey { symbol: "aʊ", label: "'ow' in mouth" },
        IpaKey { symbol: "oʊ", label: "'o' in goat (US)" },
        IpaKey { symbol: "əʊ", label: "'o' in goat (RP)" },
        IpaKey { symbol: "ɪə", label: "'ear' in near (RP)" },
        IpaKey { symbol: "eə", label: "'air' in square (RP)" },
        IpaKey { symbol: "ʊə", label: "'ure' in cure (RP)" },
    ]},
    IpaGroup { name: "Consonants", keys: &[
        IpaKey { symbol: "θ", label: "'th' in thin" },
        IpaKey { symbol: "ð", label: "'th' in this" },
        IpaKey { symbol: "ʃ", label: "'sh' in ship" },
        IpaKey { symbol: "ʒ", label: "'s' in vision" },
        IpaKey { symbol: "tʃ", label: "'ch' in church" },
        IpaKey { symbol: "dʒ", label: "'j' in judge" },
        IpaKey { symbol: "ŋ", label: "'ng' in sing" },
        IpaKey { symbol: "ɹ", label: "'r' in red" },
        IpaKey { symbol: "ɾ", label: "flapped 't' in butter (US)" },
        IpaKey { symbol: "ʔ", label: "glottal stop" },
        IpaKey { symbol: "ɫ", label: "dark 'l' in full" },
        IpaKey { symbol: "ʍ", label: "'wh' in which (some dialects)" },
    ]},
];
```

   Plain ASCII letters (p b t d k g f v s z m n l w j h …) are typed
   normally — the palette only carries what a keyboard doesn't have. Add a
   one-line `.hint` under the palette saying exactly that.

### 3. `web/src/components/mod.rs`

Export the new module's public items the same way the existing components
are exported.

### 4. `web/src/pages/narration.rs` — swap the form

- Delete `parse_entries` and `entries_to_text` (nothing else uses them).
- Replace `dict_entries_text: RwSignal<String>` with
  `dict_entries: DictEntries` (and keep `dict_is_ipa`).
- `edit_dict`: `dict_entries.set_from(entries)` (match on `d.content` to
  get the map — both arms carry the same `BTreeMap<String, String>`).
- `save_dict`: `let entries = dict_entries.to_entries();` — unchanged
  otherwise; on success call `dict_entries.clear()` instead of clearing the
  text signal. Keep the existing "empty name → return" guard and add no
  new ones: saving an empty entry set stays allowed, exactly as the
  textarea allowed it (the server accepts an empty dict).
- In the view: replace the `<label class="checkbox-row">…` checkbox and the
  `<textarea>` with `<DictEntriesEditor entries=dict_entries
  is_ipa=dict_is_ipa />`. The name input and the primary save button stay
  as they are.

### 5. `web/style.css` — classes (tokens only)

Add, near the existing form styles:

```css
/* Dict entries grid */
.dict-grid { display: grid; grid-template-columns: 1fr 1fr auto; gap: var(--space-2); align-items: center; }
.dict-grid .label-caps { … } /* only if the existing .label-caps needs no change — likely reuse as-is */

/* Segmented two-option toggle */
.segmented { display: inline-flex; border: 1px solid var(--border-control); border-radius: var(--radius-md); overflow: hidden; }
.segmented button { border: none; background: var(--surface); color: var(--ink-muted); padding: 0 var(--space-3); height: 36px; font-size: var(--text-base); cursor: pointer; }
.segmented button + button { border-left: 1px solid var(--border-control); }
.segmented button[aria-pressed="true"] { background: var(--accent); color: var(--accent-fg); }

/* IPA palette */
.ipa-palette { display: flex; flex-direction: column; gap: var(--space-3); padding: var(--space-3); background: var(--sunken); border-radius: var(--radius-md); }
.ipa-palette-group { display: flex; flex-wrap: wrap; gap: var(--space-1); align-items: center; }
.ipa-key { min-width: 36px; height: 36px; padding: 0 var(--space-2); border: 1px solid var(--border-control); border-radius: var(--radius-sm); background: var(--surface); font-family: var(--font-serif); font-size: var(--text-md); cursor: pointer; }
.ipa-key:hover { background: var(--accent-soft); }
```

Exact selectors/structure are the implementer's to adjust while keeping the
rules: no raw colors, spacing from the scale, 36px hit targets,
`--font-serif` for the IPA glyphs (book face renders IPA better than the
sans), hover states use `--duration-fast` if animated. Both themes come
free via tokens — no dark-mode branches.

### 6. `web/src/pages/styleguide.rs` — render every new state

Add a "Dict editor" section to the components area showing:
- the segmented toggle (both states),
- a live `DictEntriesEditor` with its own local `DictEntries`/`is_ipa`
  signals seeded with a sample row, so both modes and the palette are
  exercisable on `/styleguide` (this is the live-enforcement rule from the
  styleguide's intro — a static screenshot of it is not enough).

### 7. `docs/ui-styleguide.md`

- §5 Components: add a short "Dict entries editor" entry (what it is, the
  focus-keyed-row rule, the palette-only-carries-non-ASCII rule) and a
  "Segmented toggle" entry (two-option value choice; **not** tabs — tabs
  switch sibling views, a segmented control picks a value; `aria-pressed`
  required).
- §11 migration table: update the `narration.rs` row to mention the grid
  editor replacing the `term=value` textarea.

## Acceptance checks

Root workspace (`/check` as always — the domain widening is covered by it):

1. `cargo test -p domain` — the extended `Ipa` doctest passes
   (`kæt`, `ˈsɪŋɪŋ` accepted).

Web (its own toolchain, from `web/`):

2. `cd web && cargo check` — compiles.
3. `cd web && trunk build` — builds to `web/dist/` without warnings from our
   code.
4. Manual behavior list for the verifier (requires `cargo xtask` with the
   stack up; the implementer states these were exercised, the verifier
   re-checks visually):
   - Create a respelling dict from two grid rows; it appears in the list
     with the right entry count; edit it — the grid pre-fills; save keeps
     the entries (round-trips through the API).
   - Toggle IPA: column header changes, palette appears; clicking `ʃ`
     inserts at the cursor of the focused pronunciation input (type
     `ɪp` , place cursor between the letters, click a symbol — it lands at
     the cursor, and the cursor ends up after it); with nothing focused it
     appends to the last row.
   - Saving an IPA dict containing palette symbols including `æ`/`ð`/`ŋ`
     succeeds (this is what step 1 unblocks).
   - A term failing server validation (e.g. `-foo`) surfaces the server's
     reason in the `ErrorBanner`, and the form keeps its state.
   - `/styleguide` shows the new section in light and dark with no raw-color
     regressions.

## Out of scope

- Client-side validation mirroring `Term`/`Ipa` rules (server 400s already
  surface; live per-field validation is a later nicety).
- Converting entries between respelling and IPA when toggling kinds.
- Any change to the dicts API, `adapter-http`, or `app`/`adapter` crates.
- A full-IPA chart (clicks/implosives/tones) — the palette is the practical
  English-plus-common set; extending it is a data edit later.
- Reordering entries (the API stores a `BTreeMap`; order is lexicographic
  by term regardless).
- A cancel-edit button or other form-flow changes beyond the swap.
- Persisting the styleguide theme switch or any theming work.

## Risks / notes for the implementer

- **Focus loss is the failure mode to watch.** If typing in a term input
  drops focus after one character, the `<For>` key or the binding is wrong
  — fix the keying (stable `id`, nested signals), do not work around it
  with `autofocus` hacks.
- **UTF-16 vs UTF-8**: `selection_start`/`set_selection_range` are UTF-16
  code-unit positions; `String` indices are bytes. Convert via
  `encode_utf16().count()` when splicing and when computing the new caret.
  All palette symbols are BMP (1 UTF-16 unit per char), but diphthong keys
  insert two chars — compute, don't hardcode `1`.
- The `input` event dispatched after `set_value` must be a *bubbling*
  event if Leptos delegates listeners (`web_sys::Event::new` defaults to
  non-bubbling — use `EventInit` with `bubbles: true` via
  `Event::new_with_event_init_dict` if the signal doesn't update). Test
  this specific path early; it's the only genuinely fiddly DOM interop in
  the feature.
- If `Glyph::Plus` doesn't exist, add it per styleguide §10 (variant +
  path + `ALL`); don't substitute a Unicode `+`.
- `leptos::prelude::document()` is the way to reach the document; `web_sys`
  types come via the explicit features added in `web/Cargo.toml` (adding a
  feature that unification already enabled is harmless).
- `trunk build` needs the pinned trunk from CLAUDE.md
  (`cargo install trunk --locked --version 0.21.14`) if not installed.
- Keep the one-`.btn-primary` rule: the save button is the form's primary;
  "Add entry" and palette keys are not `.btn-primary`.

## Routing log

- **Implementer:** Sonnet, via the `plan-implementer` agent type.
- **Round-trips:** 0 — the initial run was accepted as-is.
- **Verification:** all files re-read against plan steps; nothing outside
  the authorized list changed except `web/src/components/icon.rs` (the
  `Plus` glyph), which the plan's step 2 text explicitly authorized but the
  planner's files-to-touch table forgot to list — a planner omission, and
  an agent report omission (it didn't mention touching icon.rs either);
  the addition itself follows styleguide §10 exactly (variant + name +
  path + `ALL`). Root `/check` suite re-run independently: fmt, clippy
  pedantic, 41 domain doctests (incl. the widened `Ipa` cases), dep
  direction OK. `web/`: `trunk build` clean.
- **Live browser verification** (the part the agent genuinely couldn't do):
  Playwright over Edge against the real stack (pocket-tts-adapter + `bin`
  + `trunk serve`) — **20/20 checks passed**, including the two
  known-fiddly behaviors the plan specced: palette click inserts at the
  live text cursor with the caret landing after the symbol (`sp` →
  cursor-mid → `sʃp`, caret 2), and multi-char diphthong keys counting
  UTF-16 units (`sʃpeɪ`, caret 5); plus focus retention across multi-char
  typing (the stable-id row keying works), unfocused-click fallback
  appending to the last row, respelling and IPA dicts round-tripping
  through create/edit/save against the live API (`kæt`/`ˈsɪŋɪŋ` — the
  step-1 domain widening proven end to end), server 400s surfacing in the
  `ErrorBanner` with form state kept, and `/styleguide` shots in both
  themes (segmented toggle, grid, palette all token-correct in dark).
- **Notable implementer judgment calls, all verified correct:** used the
  real `--accent-solid` token (the planner's CSS sketch said `--accent`,
  which is the link color, not the button fill — the agent matched
  `.btn-primary`'s actual token); exported only the two items pages need
  (avoiding an unused-import warning the plan's literal wording would have
  caused); added the `EventInit` web-sys feature the plan's list missed;
  exercised the `æ/ð/ŋ` round-trip and the 400-surfacing check through the
  real HTTP API itself rather than leaving all behavior checks to the
  verifier.
- **Verdict:** the cleanest round of the three plans so far — zero
  follow-ups. The pattern that paid: the plan pre-chewed the two genuinely
  hard implementation details (Leptos focus-keyed rows, UTF-16 caret math)
  instead of leaving them as "build a grid editor", and the cheap model
  executed them exactly.