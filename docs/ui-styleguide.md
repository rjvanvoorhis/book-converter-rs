# UI style guide

The visual contract for `web/`, Audiobook Forge's Leptos browser UI. Read
this before changing anything under `web/src/` or `web/style.css`.

Three artifacts, kept in step:

| Artifact | Role |
|---|---|
| This document | The rules and the reasoning behind them |
| `web/style.css` | The tokens and component classes, the single source of visual truth |
| `/styleguide` (`web/src/pages/styleguide.rs`) | Every token, icon, and component rendered live in every state |

A written guide drifts the moment someone edits CSS without reading it, so
the live page is the enforcement mechanism: it renders from the same tokens
and components the product uses, and breaks visibly when they do. **Anything
you add to `style.css` or `web/src/components/` belongs on that page too.**

---

## 1. Visual direction

**Warm literary.** This is a tool for making audiobooks out of books, and it
should feel like it belongs near one: warm paper neutrals rather than the
cool blue-grays of a generic dashboard, a serif for anything a person reads
rather than scans, and an oxblood accent that reads as cloth binding rather
than SaaS blue.

### The reading-zone / control-zone rule

Warm literary and a job table pull in opposite directions — one wants
generous spacing and a serif, the other wants density and tabular numerals.
This is the rule that resolves it, and it is the single most important
convention in this document:

| | Reading zone | Control zone |
|---|---|---|
| **What** | Prose a person actually reads | Data and controls a person scans |
| **Where** | Page titles, panel headings, extracted chapter text, segment text, empty-state titles | Tables, forms, buttons, badges, meta lines, the sidebar |
| **Font** | `--font-serif` | `--font-sans` |
| **Size** | `--text-md` body, `--text-lg`/`--text-xl` headings | `--text-base` and below |
| **Leading** | `--leading-relaxed` (1.7) | `--leading-normal` (1.5) |
| **Measure** | Capped at `--reading-max` (38rem, ~70 characters) | Full width |

When you are unsure which zone something is in, ask whether a user reads it
word by word or scans it for a value. A chapter body is read. A job status
is scanned. A panel heading is read (it labels a reading surface). A table
column header is scanned.

Prose is never set wider than `--reading-max`. A 900px line of body text is
genuinely hard to track back from, and this app shows whole chapters.

---

## 2. Tokens

Every color, size, and space in the UI comes from a custom property defined
at the top of `style.css`. Two hard rules:

1. **No raw literal outside the token block.** A component rule says
   `padding: var(--space-3)`, never `padding: 12px`. If you need a value the
   scale doesn't have, the right fix is almost always a different step, not a
   new literal.
2. **Dark mode redefines token *values* only** — never adds or removes a
   token. That is what lets a component be written once with no theme branch.

### Color

Light, with the measured contrast against the surface it is used on:

| Token | Light | Use | Contrast |
|---|---|---|---|
| `--paper` | `#faf7f2` | App background | — |
| `--surface` | `#fffcf8` | Panels, raised controls | — |
| `--sunken` | `#f1ebe1` | Inset wells: chapter text, code, file inputs | — |
| `--ink` | `#241f1a` | Primary text | 15.3:1 |
| `--ink-muted` | `#655c50` | Secondary text, meta lines, hints | 6.1:1 |
| `--ink-subtle` | `#726859` | Tertiary text, placeholders, micro labels | 5.1:1 |
| `--rule` | `#e4dcd1` | Hairline dividers (decorative) | — |
| `--rule-strong` | `#cec3b4` | Emphasized dividers (decorative) | — |
| `--border-control` | `#8f8270` | Input and button borders | 3.5:1 |
| `--accent` | `#9a3b28` | Links, active nav, primary fill | 6.5:1 |
| `--accent-fg` | `#ffffff` | Text on `--accent-solid` | 6.9:1 |
| `--accent-soft` | `#f6e7e1` | Accent-tinted backgrounds | — |
| `--success` | `#2e6b4f` | Succeeded, clean | 5.9:1 |
| `--info` | `#2f5c7a` | Running, informational | 6.7:1 |
| `--warning` | `#8a5a12` | Needs a human, stale | 5.5:1 |
| `--danger` | `#9b2c2c` | Failed, destructive | 7.0:1 |

Dark reuses every name with a lighter, desaturated value (`--ink` becomes
`#ede6db`, `--accent` becomes `#e8917a`, and so on; see `style.css`).

**Every text pair above meets WCAG AA (≥4.5:1) and every control border
meets the 3:1 non-text requirement, in both themes.** These numbers are
measured, not assumed — if you change a color, re-measure rather than
eyeballing it. Note the deliberate split between `--rule` (a decorative
hairline, intentionally faint) and `--border-control` (a real 3:1 border for
anything interactive); they are not interchangeable.

Each status color has a `-soft` partner for tinted backgrounds, and the
status color is readable on its own soft background (≥5:1 in both themes), so
badges and alerts need no separate text color.

### Type

| Token | Size | Zone | Use |
|---|---|---|---|
| `--text-xl` | 32px | Reading | Page title (serif) |
| `--text-lg` | 22px | Reading | Panel heading (serif) |
| `--text-md` | 17px | Reading | Chapter and segment text, empty-state title (serif) |
| `--text-base` | 15px | Control | UI body, buttons, inputs |
| `--text-sm` | 13px | Control | Hints, meta lines, table cells |
| `--text-xs` | 12px | Control | Table headers, badges, micro labels, ids |

Three families: `--font-serif` for reading zones, `--font-sans` for control
zones, `--font-mono` for opaque ids and code.

**All three are system stacks — the app ships no font files and makes no
network request for one.** That is deliberate and matches the icon decision
below: the UI renders identically offline, with no FOUT and no blocked first
paint. `--font-serif` leads with Iowan Old Style and Palatino and falls back
through Georgia, so every platform gets a real book face.

Two type utilities carry rules of their own:

- `.numeric` applies tabular numerals. **Any number that appears in a column
  or gets compared across rows must use it** — counts, durations, revisions,
  progress. Proportional digits make `34/120` and `7/120` fail to line up.
  Tables apply it automatically.
- `.id` is for opaque identifiers (`BookId`, `ClipRef`, `TranscriptId`). An
  id is never a row's primary label; it is mono, `--text-xs`, and subtle.

### Spacing

A 4px scale. **These seven values are the only legal gaps.** The UI
previously used nine ad-hoc rem values including `0.35rem` and `0.6rem`,
which is exactly the kind of drift the scale exists to stop.

| Token | Value | Use |
|---|---|---|
| `--space-1` | 4px | Icon-to-label, badge internals |
| `--space-2` | 8px | Controls in a row, list item gaps |
| `--space-3` | 12px | Table cells, row internals |
| `--space-4` | 16px | Between form fields |
| `--space-5` | 24px | Panel padding, gap between panels |
| `--space-6` | 32px | Page padding |
| `--space-7` | 48px | Page bottom gutter |

### Radius, elevation, motion

- Radius: `--radius-sm` 4px (tags, inline marks), `--radius-md` 8px (controls,
  alerts), `--radius-lg` 12px (panels), `--radius-full` (badges).
- Elevation: `--shadow-sm` on panels, `--shadow-md` reserved for overlays.
  Shadows are **warm-tinted** (`rgba(60, 44, 28, …)`), never neutral gray — a
  gray shadow on warm paper reads as dirt. In dark mode `--shadow-sm` becomes
  `none` and borders carry elevation instead, because a shadow on a near-black
  ground is just noise.
- Motion: `--duration-fast` (120ms) for hover and color changes,
  `--duration-base` (200ms) for layout and progress. `prefers-reduced-motion`
  is honored globally in the reset; you do not need to handle it per component.

---

## 3. Theming

The UI supports light and dark. Follow the three-state pattern exactly:

1. The **complete** light palette is defined on bare `:root`.
2. Dark **values** are redefined under
   `@media (prefers-color-scheme: dark) { :root:not([data-theme="light"]) }`.
3. The same dark values are redefined again under `:root[data-theme="dark"]`,
   and `:root[data-theme="light"]` restores light, so an explicit choice wins
   in both directions.

Never give a color its only definition inside a media query or a
`[data-theme]` block — that produces an undefined token in the other theme.

### `color-scheme` is not optional

Each theme block sets `color-scheme` (`dark` in the dark blocks, `light` in
the forced-light block, `light dark` on `:root` for the system case).

This matters because **native widgets are painted by the browser, not by our
tokens**: checkboxes, `input[type="file"]`, the `<audio>` player, select
popups, and scrollbars all follow `color-scheme`. Without it, forcing dark
while the OS prefers light leaves a row of glaring white checkboxes in an
otherwise dark form — which is exactly what happened when this was first
built.

`/styleguide` has a System/Light/Dark switch for checking both palettes
without touching OS settings. It sets `data-theme` on `<html>`; there is no
persisted user-facing theme preference yet.

---

## 4. Icons

**Never use a Unicode character as an icon.** Before this guide the UI drew
its icons with `▶ ⚠ … ▾ ▸ ↑ ↓ →` typed directly into markup. Those render in
whatever glyph the platform's text font happens to have, vary in weight and
baseline between Windows and macOS, cannot be sized or colored consistently,
and are announced as punctuation by screen readers. Em dashes, ellipses, and
`·` in *prose* are fine — this rule is about glyphs standing in for icons.

The replacement is `web/src/components/icon.rs`: a `Glyph` enum whose every
variant carries hand-authored inline SVG on a 24×24 grid, 2px stroke, round
caps and joins, `currentColor`.

```rust
view! { <Icon glyph=Glyph::Play size=IconSize::Sm /> }
```

Why vendored SVG rather than the Material Symbols font: no network request,
no FOUT, correct rendering offline, and — the decisive reason — **an icon
that doesn't exist is a compile error instead of a blank square**. A
stringly-typed `<span class="ms">play_arow</span>` fails silently in
production. Adding an icon means adding a variant, its path data, and an
`ALL` entry; the reference page then lists it automatically.

`Play` and `Pause` are solid rather than outlined (an outlined play triangle
reads as decoration, not a button); they declare `fill="currentColor"` and
`style.css`'s `.icon [fill="currentColor"]` rule drops the stroke.

### Sizing

| Size | Pixels | Pair with |
|---|---|---|
| `IconSize::Sm` | 16px | `--text-sm`/`--text-xs` text, badges, `.btn-sm` |
| `IconSize::Md` | 20px | `--text-base` — the default |
| `IconSize::Lg` | 24px | Empty states |

### Accessibility

The `label` prop is the whole decision, and it is not a style choice:

- **Decorative** — the icon sits beside its own text label. Omit `label`; the
  SVG gets `aria-hidden="true"`. This is the common case.
- **Meaningful** — the icon is a control's only content. Pass `label`, which
  becomes the accessible name. An icon-only button without one is unusable
  with a screen reader.

---

## 5. Components

Components live in two places, split by whether they encode a *convention*:

- **`web/src/components/`** — anything that encodes a visual or semantic rule
  that must not be re-decided per page: `Icon`, `Badge`, `Tag`, `Alert`,
  `ErrorBanner`, `ProgressBar`, `EmptyState`, `Sidebar`, `FilterToggle`, `MenuSelect`,
  `MenuButton`.
- **Inline markup + a class** — plain structure with no decisions in it:
  panels, rows, forms, tables. Wrapping these in components would add
  indirection without preventing any mistake.

### Sidebar

Pinned on wide screens (`position: sticky`, full viewport height, its own
scroll if the window is short), so navigation is reachable however far a page
scrolls. Below 48rem it becomes a top bar that scrolls away, so it never
covers the audit page's sticky `.player-bar`.

### Page header

```html
<div class="page-header">
  <div class="page-header-text">
    <h1>…</h1>
    <p>…</p>            <!-- optional subtitle -->
  </div>
  <div class="page-actions">…</div>
</div>
```

### Panel

`.panel` is the standard section container: `<section class="panel">` with an
`<h2>` first. Use `.panel-header` when the heading needs trailing actions, and
`.panel-title-row` with `.step-number` for the numbered pipeline steps on the
book-detail page.

A panel's status and actions sit on the heading line, right-aligned in one
`.cluster`, not stacked on lines of their own below it. Order them plain
text first (a count, in `.hint`), then the badge, then the buttons: a badge
sits next to the button it describes, never separated from it by text.

### Buttons

| Class | Use |
|---|---|
| `.btn .btn-primary` | The one affirmative action |
| `.btn` | Default/secondary |
| `.btn .btn-ghost` | Tertiary, in-row actions where a border adds noise |
| `.btn .btn-danger` | Destructive |
| `.btn-sm` | Compact (30px), for table rows and list actions |
| `.btn-icon` | Square icon-only; **requires `aria-label`** |

Rules:

- **At most one `.btn-primary` per screen or form.** Two primaries means
  neither is primary.
- **Destructive buttons are outlined until hover**, never a standing red
  block. A red block draws the eye to the one thing you least want
  mis-clicked, and `Delete` sitting beside `Rename` at equal weight (as it
  did) is worse still.
- **A control that fired a request stays disabled until it resolves**, with a
  `Glyph::Spinner` and a present-tense label (`"Generating…"`), so the same
  click cannot be sent twice.
- **Don't label what the icon already says.** If a glyph carries the action
  unambiguously on its own — play, pause, download, delete, edit, the
  reorder arrows — the control is `.btn-icon` with an `aria-label` and no
  visible text. `⬇ Play / download m4b` is three redundant statements of one
  idea; a play button and a download button say it with no words at all.
  Visible text is for actions a glyph *cannot* carry on its own
  ("Finalize audiobook", "Detect speakers", "Refresh from engine"), where
  the icon is supporting decoration and the words do the work.
- **Don't render a control for something that cannot happen.** An action
  with no effect in the current state is hidden, not shown greyed out:
  a finalized transcript's clips are gone, so the audit page renders no
  segment play buttons, review controls, analysis panel, or finalize
  button for it — only its text. Reserve `disabled` for an action that *is* available but is
  momentarily blocked — usually because its own request is in flight.

### Form controls

Every control shares one border, radius, and 36px height, so a mixed row of
inputs, selects, and buttons lines up with no per-page nudging.

- `label` is a flex column: label text, control, optional `.field-hint`.
- `.checkbox-row` for a checkbox beside its text.
- `.inline-form` for a row of controls that act together. A labelled control
  in one (`<label>"Kind" <select/></label>`) works: the label takes the
  row's share and the control keeps its 36px height, with buttons aligned to
  the control rather than the caption. (Before this rule, the row's flex
  basis landed on the control's *height* inside the column-flex label.)
- `.stacked-form` for a form revealed by a button. **This replaces the inline
  `style="flex-direction: column; align-items: stretch;"`** that was in
  `library.rs`; inline styles are not an accepted escape hatch.
- `select` carries a custom chevron as an inline SVG background (per theme) so
  it matches `Glyph::ChevronDown` rather than the platform arrow.

### Filter controls

A filter bar is **one quiet line** (`.filter-line`): no captions, no pill
borders. An earlier pass used a captioned row of bordered chips per filter,
and it took more room than the rows it filtered.

- **`FilterToggle`** (`web/src/components/filter.rs`): one option as plain
  text with its count, `aria-pressed` when selected, which underlines it in
  the accent. Group them in `.text-toggles`. Start with "All"; clicking the
  pressed toggle clears it. A status toggle takes that status's `Tone` and
  glyph from the vocabulary (`job_status_look`), so it reads in the same
  colors as the badges in the table.
- **`MenuSelect`**: a borderless text trigger showing the current choice,
  opening a small menu the app draws (surface, `--rule-strong` border,
  `--shadow-md`, a check on the current item, counts on the right). It closes
  on a pick, an outside click, or Escape. Use it instead of a native
  `<select>` in filter bars: the OS draws a select's open menu outside the
  design system.
- Counts apply the *other* filters, so each says how many rows choosing it
  would show.
- The bulk action sits at the line's right end, `btn-danger btn-sm`.
- A free-text filter is an `input[type="search"].filter-search` in the
  right-hand cluster.
- A sort is a `MenuSelect` at the right end of the cluster, with no counts.
  Its first option is the list's default order.
- A filter with only one possible choice (e.g. Source when every book is an
  epub) is not rendered.

### Selection

A table whose rows take a bulk action other than delete gets a leading
`.col-select` checkbox column, the way a photo app selects pictures to "Add
to album". The header checkbox selects every row *shown* (indeterminate when
some are), selected rows get `tr.is-selected`, and each checkbox's
`aria-label` names its row. Selection survives filter changes, so you can
narrow, select, narrow differently, and select more.

While anything is selected, a sticky `.selection-bar` sits above the table:
`.selection-count`, the actions, and a ghost "Clear selection". Actions that
choose a target open a **`MenuButton`** (`web/src/components/filter.rs`),
`MenuSelect`'s sibling for actions rather than values: picking an item runs
it and closes the menu. An item that would do nothing (a series every
selected book is already in) is shown disabled with the reason as its hint,
since its absence would read as a missing series. Report the outcome with a
success `Alert` and clear the selection.

### Segmented toggle

`.segmented` picks one of a few mutually exclusive *values* — Respelling vs.
IPA, for instance — and is
**not** a `Tabs` substitute: tabs switch between sibling *views* of one
resource, a segmented control decides which of its mutually exclusive values
applies right now. `aria-pressed` on each button is required and reflects
which option is current; clicking a button sets the value, it never toggles
independently of the other button.

### Dict entries editor

`DictEntriesEditor` (`web/src/components/dict_editor.rs`) replaced the
pronunciation dict form's old freetext `term=value` textarea with a `.dict-grid`
of separate term/pronunciation inputs, plus the segmented kind toggle above
and — in IPA mode — a clickable palette of IPA symbols so a user never has to
type `ˈɹʌst` through OS-level special-character entry.

Two rules worth stating because getting them wrong is the easy mistake:

- **Each row is keyed by a stable `id`, never by its content or its index.**
  `DictEntries` holds `Vec<DictEntryRow>`, and each row's `term`/`value` are
  their *own* nested `RwSignal`. A `<For>` keyed on row content, or an
  index-mapped re-render, destroys and recreates the row's `<input>` on every
  keystroke — which drops focus and the cursor after one character. Typing
  writes straight into the row's own signal and never re-renders the row.
- **The palette only ever offers symbols the server's `is_ipa_char` already
  accepts.** It inserts at the focused pronunciation input's cursor (tracked
  through the click via `document().active_element()`, kept intact by the
  palette button's own `mousedown` calling `prevent_default()`); with nothing
  relevant focused it appends to the last row instead. Plain ASCII letters are
  still typed normally — the palette exists only for what a keyboard doesn't
  have.

Switching Respelling/IPA does not convert existing values — there is no
transformation between a respelling and an IPA transcription, so the toggle
only changes which column label and which validation path apply going
forward.

### Badges and tags

A book's own tags (free-text labels the user adds) are drawn as `Tag`s
wherever they are only shown. Where one can be removed it is a ghost button
instead: a `Tag` is not a control.

A **badge** is state, toned by meaning. A **tag** is a neutral qualifier
(`ordered`, `epub`, `ipa`). If a tag needs a color it is state, so it is a
badge.

Keep a badge label to one or two words — a badge is scanned, not read. Detail
(a failure reason, a revision, a count) goes in the `.row-meta` line beside
it, not inside the pill.

### Alerts

An **alert** appears because something happened and disappears when the
condition does. Distinguish it from its neighbors:

| Pattern | Means |
|---|---|
| `.hint` | Standing explanatory copy, always present |
| `Badge` | The state of a row or resource |
| `Alert` | A message about the page or the last action |

`.hint` was previously doing all three jobs — 15 uses covering help text, live
job status, staleness warnings, and "not run yet", all in the same gray.
Fixing that was most of the point of this round.

`ErrorBanner` uses `role="alert"` (interrupts, for failures); `Alert` uses
`role="status"` (polite).

### Progress

`<ProgressBar completed=… total=… label=… />`. Jobs report
`{completed, total}` over `GET /jobs/{id}`.

**`total == 0` renders as an indeterminate bar, not "0/0".** That is
`Progress::default()`, set the instant a job starts while the worker is still
preflighting and segmenting — showing "0/0" reads as stalled when the job is
in fact working.

### Tables

A control zone. Uppercase `--text-xs` headers, tabular numerals, compact
padding. `.col-numeric` right-aligns a column of pure numbers;
`.col-actions` holds trailing buttons. **Wrap every table in `.table-wrap`**
so a wide table scrolls itself rather than the page.

### Lists

One resource per row: `.row` with an optional leading `Icon`, `.row-main`
(holding `.row-title` and `.row-meta`), and `.row-actions`.

Separate meta items with an empty `<span class="meta-sep">`, which supplies
the separator via CSS — do not type a literal `·` into markup, for the same
reason icons aren't Unicode.

### Empty states

A collection with no rows says so, via `EmptyState`. A blank `<ul>` is
indistinguishable from a list that failed to load, which is what every list
in this app used to render.

Give the resource's own glyph, a title naming what is missing ("No books
yet"), one sentence on what would create one, and — where there is one — the
action itself as a child.

### Tabs

For switching between sibling views of one resource (Books/Series/Waiting for
audio, the last being books the audiobook library holds but this app does
not yet). Navigation
between *different* resources belongs in the sidebar.

### Audit surfaces

`.player-bar` is sticky at the top of the audit page. `.segment-row` holds a
play button, `.segment-text` (a reading zone — serif, relaxed, measure-capped),
findings, and review controls. Add `.is-flagged` to a segment carrying
analysis findings; it gets a warning tint and a 3px inset bar, so flagged
segments are findable while scrolling a long chapter.

A segment's text is the author's words and is never edited. What the engine
says instead is a spoken-only override, shown as a `.segment-spoken` line
under the text: a neutral "Spoken as edited" badge and the override. The edit
control (`Glyph::Edit`, in `.review-controls`) opens a `.segment-editor`, a
stacked block under the text with the spoken text, a voice choice, and "Add
to batch". Queued segments (the batch, held on the page and sent as one
regenerate job from the Regenerate panel) get `.is-pending`, an info-tinted
inset bar built like `.is-flagged`'s; when a row is both, pending wins. A
chapter's heading has a ghost icon button that swaps it for an inline rename
form; a finalized transcript's form says the finished audiobook keeps its old
chapter names. The editing parts are not rendered for a finalized transcript.
`.segment-main` is the plain wrapper holding the text and what hangs beneath
it.

`.chapter-toggle` is the disclosure button for extracted chapter text. It
must carry `aria-expanded`, and its chevron takes `class="icon-chevron"` so
CSS rotates it on expand — one `Glyph::ChevronRight` that turns, rather than
swapping between two glyphs.

---

## 6. Status vocabulary

The fixed mapping from a domain condition to a tone, glyph, and label.
**Decided here once so the same condition never looks different on two
screens.** Add a row before inventing a status.

| Concept | Condition | Tone | Glyph | Label |
|---|---|---|---|---|
| Job | `Queued` | Neutral | `Clock` | Queued |
| Job | `Running` | Info | `Spinner` | Running + progress bar |
| Job | `Succeeded` | Success | `Check` | Succeeded |
| Job | `Failed` | Danger | `Close` | Failed (reason in meta) |
| Job | `Cancelled` | Neutral | `Close` | Cancelled |
| Review | `Ok` | Success | `Check` | Ok |
| Review | `Flagged` | Warning | `Flag` | Flagged |
| Review | `Fixed` | Info | `Check` | Fixed |
| Review | absent | — | — | no badge (unreviewed) |
| Analysis | none | Neutral | — | Not analyzed |
| Analysis | no findings | Success | `Check` | Nothing flagged |
| Analysis | findings | Warning | `Warning` | *N* flagged |
| Analysis | revision moved | Warning | `Warning` | Stale |
| Finalized | current | Success | `Check` | Finalized |
| Finalized | revision moved | Warning | `Warning` | Stale |
| Finalized | absent | Neutral | — | Not finalized |
| Transcript | book has chapters it doesn't cover | Warning | `Plus` | *N* new chapters |
| Library | this transcript in library | Success | `Check` | In library |
| Library | another transcript of the book in library | Info | `ArrowRight` | Other version in library (a link) + Replace action |
| Library | nothing of the book in library | — | — | no badge (Send to library action) |
| Library | recorded here, but the library has no such audio | Warning | `Warning` | Missing from library + Send to library action |
| Library | recorded here, and the library can't be asked | Neutral | `Info` | Library unknown |
| Book | extracted only | Neutral | — | Not generated |
| Book | speakers detected, nothing generated | Neutral | `Users` | Speakers found |
| Book | a job to narrate it is waiting its turn | Neutral | `Clock` | Queued |
| Book | a job to narrate it is running | Info | `Spinner` | Generating |
| Book | a transcript, no m4b | Info | `Waveform` | Generated |
| Book | only m4bs older than their transcript | Warning | `Warning` | Stale m4b |
| Book | a transcript with a current m4b | Success | `Check` | Finalized |
| Book | recorded in the library, but the library has no such audio | Warning | `Warning` | Missing from library |
| Book | recorded in the library, and the library can't be asked | Neutral | `Info` | Library unknown |
| Book | its audio is in the library | Success | `Check` | In library |
| Segment | spoken text edited | Neutral | `Edit` | Spoken as edited |
| Voice sample | rendered | — | `Play` | icon-only button |
| Voice sample | not rendered | Warning | `Warning` | icon-only button |

"In library" is shown only when the audiobook library itself confirms it.

A **Book** row summarizes a whole book by its *latest* transcript (the one
generated last; `BookSummary::latest`, `BookSummary::stage`), one badge per
book: an older transcript in the library does not make a book with a newer,
unfinalized one read "In library". Earlier transcripts are acted on from the
book page. "Queued" and "Generating" come first: while a job to generate the
book, or narrate its new chapters, is unfinished, they replace whatever its
latest transcript would read. "Finalized" and "In library" reuse the transcript-level looks so
a book reads the same on the Library page as on its audit page. A book with
more than one transcript says "*N* versions" in the meta beside the badge.

The Library page's **Action** column offers that latest transcript's one
next step (`BookSummary::next_action`), with the same labels and confirms as
the book page's row actions (`pages/transcript_action.rs`): "Finalize" while
its m4b is missing or stale; then, with a library configured, "Send to
library" (nothing confirmed in the library, or its own copy missing) or
"Replace in library" (another transcript is). Nothing for a book already in
the library or whose library can't be asked. While the job runs the button
holds a spinner and a `ProgressBar` sits under it; while the job waits behind
other jobs on the server's worker the button reads "Queued…" with no bar (the
book page's row actions do the same). The outcome is an `Alert` above the
table.

The Library concept has no "not in library" badge: the "Send to library"
action is that state's indicator, and each library state has exactly one.
"Other version in library" is the one badge that is a link (`a.badge-info`);
it goes to the audit page of the transcript that is in the library.

Note the two deliberate absences. An unreviewed segment gets **no badge** —
absence from `Review::entries` means "nobody has looked at this yet", and
only explicit decisions are persisted, so rendering a badge would invent a
state the domain does not have. A book with no analysis gets a neutral "Not
analyzed", not a warning: not having run an optional step is not a problem.

`Tone` lives in `web/src/components/badge.rs` and is chosen by what a state
*means*, never by how it should look:

- **Neutral** — no judgement: queued, not yet run, unreviewed.
- **Info** — in flight or informational: running, fixed.
- **Success** — the good terminal state.
- **Warning** — needs a human, but nothing is broken: findings to review, a
  stale derived artifact, an unrendered sample.
- **Danger** — actually failed, or an irreversible action.

Staleness is always **Warning, never Danger**. A stale m4b is not broken —
it is correct output from an earlier revision, and the user may not care.

---

## 7. Content and voice

- **Sentence case** for everything: headings, buttons, labels, badges. Not
  Title Case, not ALL CAPS (the only uppercase is `.label-caps` and table
  headers, applied by CSS rather than typed).
- **Buttons are verbs**: "Generate audiobook", "Add alias", "Start
  extraction". A pending button switches to the present participle:
  "Generating…".
- **Errors say what failed and what to do**, and name the thing: "Failed to
  reach the TTS engine at http://localhost:8000" beats "Request failed".
  Surface the server's reason rather than replacing it.
- **Don't surface domain jargon the user hasn't met.** "Attribution" and
  "casting" appear in this codebase's domain model; the UI says "detected
  speakers" and "assign voices". Likewise job kinds are API identifiers
  (`extract_book`); the UI shows `job_kind_label`'s names (Extract book, Find
  speakers, Generate audiobook, Voice sample, Analyze audio, Regenerate
  segments, Clean segments, Finalize audiobook, Send to library).
- Use the ellipsis character `…` in prose and pending labels (it is text, not
  an icon). Use an em dash `—` for parenthetical breaks.

---

## 8. Accessibility checklist

Non-negotiable, and all of it is already in place — keep it that way:

- **Focus.** One global `:focus-visible` ring (2px `--accent`, 2px offset),
  keyboard-only. Never remove an outline without replacing it. The UI had no
  focus styling at all before this round.
- **Contrast.** Text ≥4.5:1, control borders and meaningful non-text ≥3:1, in
  both themes. Measure when you change a color.
- **Icon-only controls carry `aria-label`.** Decorative icons are
  `aria-hidden`; `Icon` handles both, driven by its `label` prop.
- **Color is never the only signal.** Every badge pairs its tone with a label,
  and usually a glyph.
- **Disclosure buttons carry `aria-expanded`.**
- **Progress bars carry `role="progressbar"` plus value attributes** (omitted
  when indeterminate). `ProgressBar` handles this.
- **`prefers-reduced-motion`** is honored globally.
- Hit targets are 36px (30px for `.btn-sm` in dense rows).

---

## 9. Anti-patterns

Each of these was real in this codebase before this round:

| Don't | Do |
|---|---|
| `style="flex-direction: column"` inline | `.stacked-form`, or `.stack`/`.cluster`/`.spread` |
| `▶ ⚠ ▾ ↑` as icons | `<Icon glyph=… />` |
| `"running (3/10)"` as text | `Badge` + `ProgressBar` |
| `.hint` for live status | `Alert` for events, `Badge` for row state |
| A literal `·` between meta items | `<span class="meta-sep">` |
| `padding: 0.35rem` | A `--space-*` step |
| `#eee`, `#666`, `#20232a` | A token |
| An empty `<ul>` when there is nothing | `EmptyState` |
| A class with no CSS rule (`.speaker-row` was one) | Define it, or delete the usage |
| Two `.btn-primary` on one screen | One affirmative action |
| A solid red delete button | `.btn-danger`, outlined until hover |
| An icon followed by text restating it (`⬇ Play / download m4b`) | `.btn-icon` + `aria-label` |
| A button greyed out because it would do nothing | Don't render it at all |

---

## 10. Extending the system

**A new token.** Add it to `:root` *and* to both dark blocks. Add a swatch to
`/styleguide`'s `Palette`. If it's a text or border color, measure its
contrast first.

**A new icon.** Add a `Glyph` variant, its path data in `Glyph::paths`, and an
entry in `Glyph::ALL` — the reference page picks it up from `ALL`
automatically. Match the existing geometry: 24×24, 2px stroke, round caps,
`currentColor`, outlined unless it's a transport control.

**A new component.** Ask first whether it encodes a convention. If yes, build
it in `web/src/components/` and export it; if it's plain structure, add a
class to `style.css` instead. Either way add it to `/styleguide` with every
state it supports, and document the rule here if there is one to state.

**A new status.** Add a row to the vocabulary table in §6 *and* to
`StatusVocabulary` in `styleguide.rs` before using it in a page.

---

## 11. Migration status

**Complete.** Every page uses the token layer, the icon set, and the shared
components; no page spells a status as bare prose or draws an icon with a
Unicode character any more.

What the migration changed, page by page:

| Page | Now uses |
|---|---|
| `library.rs` | `.page-header` with the primary action; `.stacked-form` (the inline `style=` is gone); `EmptyState` for both tabs; spinner-on-pending extraction button. Books tab: a selectable table (title, author, source `Tag`, chapter and word counts; series links; `BookStageBadge` of the latest transcript; an Action column with Finalize / Send to library / Replace in library for that transcript), a filter line (stage toggles, title/author search, Series, Source, Tag and Sort `MenuSelect`s; a book's tags as `Tag`s on a second meta line; the sort orders by title, author, word count, or when the newest audiobook was generated, and a dated book says "Generated <date>" under its badge), and a `.selection-bar` whose `MenuButton` adds the selection to a series or a new one, and a second `MenuButton` that adds a tag (an existing one or a new one) to every selected book. "Waiting for audio" tab (`library_ebooks.rs`): the audiobook library's ebooks with no audiobook, as a table with a title/author search; a row not yet imported has an "Import" `.btn-sm` (spinner and "Importing…" while its request runs), and an imported one (a book whose `library_work` is that ebook's id) links to its book and shows that book's `BookStageBadge` in place of the action. `EmptyState` both for "nothing is waiting" and for a server with no audiobook library |
| `book_detail.rs` | `.panel-title-row` + `.step-number` for the three pipeline steps; `Badge`/`AnalysisBadge`/`FinalizedBadge` on each transcript; `ProgressBar` for generation; a table of generated audiobooks (Audiobook, Chapters, Status, Library, actions) whose one next action per row � narrate new chapters, finalize, send to / replace in library � plus download and delete run from the book page; `Icon` chevron with `aria-expanded` on chapters; an "Update from a newer copy" control with a preview `Alert` before applying; a library-work link line under the Extract panel's heading (hint text, then a "Link to library ebook" / "Change" button opening a `.stacked-form` picker; absent when no library is configured); the book's tags under the page header, each a ghost button that removes it (the tag, then `Glyph::Close`; its accessible name says "Remove the tag ..."), with an "Add a tag" inline form; `NewChaptersBadge` and a "Narrate new chapters" action on a transcript the book has outgrown |
| `jobs.rs` | `JobBadge` + a dedicated progress column; a Book column linking the job's book by title ("—" for a voice sample, or a job saved before this was recorded); failure reason in a meta line beside the badge, not inside it; `.table-wrap`, `.col-actions`; `EmptyState` |
| `audit.rs` | `Icon` play buttons; `AnalysisBadge`/`FinalizedBadge` in panel headers; `Badge` per finding; `ReviewBadge` + icon review controls; `.is-flagged` rows; `ProgressBar` for finalize; `LibraryBadge` and the "Send to library" / "Replace" action in the Finalized audio panel header (series picker in the body only when the book is in several series); download only, no whole-file playback; Finalize is withheld while the book has un-narrated chapters (a Warning `Alert` links to the book page), and reads "Finalize and update library" when the audio is in the library; segments already in the m4b are read-only one by one, so a transcript with new chapters shows the player, analysis and regenerate panel for those only |
| `speakers.rs` | `.row` header per speaker; `Icon` buttons for rename/alias/merge; `EmptyState` |
| `narration.rs` | `sample_button`'s `Glyph` instead of `▶ ⚠ …`; `Tag` for dict kind; `.row` markup; `EmptyState` on all three lists; `.player-bar` for the sample player; `DictEntriesEditor`'s term/pronunciation grid and segmented Respelling/IPA toggle replacing the old `term=value` textarea and IPA checkbox |
| `series_detail.rs` | `Icon` reorder arrows with `aria-label`; `.row` markup resolving book ids to titles; `Tag` for ordered/unordered; `EmptyState` |

`sample.rs`'s `sample_button_label` is gone, replaced by `sample_button`,
which returns a `SampleButton { glyph, label, pending }` — the glyph for the
icon, the label as the icon-only button's accessible name, and the flag that
disables it mid-generation.

The status vocabulary in §6 is implemented once in
`web/src/components/vocab.rs` (`JobBadge`, `ReviewBadge`, `AnalysisBadge`,
`FinalizedBadge`, `LibraryBadge`, `NewChaptersBadge`) over the API DTOs, so a page renders a condition by calling
into it rather than choosing a tone and wording for itself.

### Verified

Built with `trunk` and screenshotted headlessly against the **real** running
`bin` server (library, book detail, jobs, audit, narration, speakers) plus
`/styleguide` in both themes. `series_detail.rs` is the one page not shot
against real data — the running instance has no series — so it is verified by
compilation and pattern-equivalence with the other list pages, not visually.

Three real bugs were caught that way and fixed, all of them systemic rather
than per-page:

- A `Badge` inside a column flex container (`.stack`, `.stack-tight`,
  `.findings`) stretched to the container's full width, because
  `align-items` defaults to `stretch`. Badges now `align-self: flex-start`
  in those contexts.
- `.inline-form input` gave checkboxes the same `flex: 1 1 12rem` as text
  inputs, starving the adjacent label and wrapping a short phrase onto three
  lines. Checkboxes and radios are excluded, and `.checkbox-row` no longer
  shrinks.
- `.stacked-form`'s `align-items: stretch` made its submit button full-bleed.
  Buttons in it now `align-self: flex-start`.

### Still open

Nothing from this round. Two things remain genuinely out of scope because the
backend features don't exist:

- `CleanSegments` isn't built, so the audit screen's only staged edit is
  regeneration with a spoken-text edit (the batch, above); see open question
  #7 in `docs/architecture.md`.
- There is no persisted user-facing theme preference; `/styleguide`'s
  System/Light/Dark switch is a development aid that sets `data-theme` on
  `<html>` and is not stored.
