# Plan 021 — Book page: generated audiobooks as a grid with their common actions

Status: ready for implementation. Planned by: strong-model session,
2026-11-30. Web layer only.

## Context / why

On the book page, step 3's "Already generated" list shows each transcript as
a `.row`: an icon, a title link, a meta line of badges and a download icon,
and buttons far to the right. The user (screenshot, 2026-11-30): "This is
cluttered. I think it would be better in a grid and we should be able to
perform common actions (finalize, send to library, download, delete) for a
revision from the book page." Today finalize and send-to-library exist only
on the audit page (`web/src/pages/audit.rs` `run_finalize` ~170–245,
`run_publish` ~247–300).

The style guide's Panel rule (added 2026-11-30, `docs/ui-styleguide.md`
"Panel"): text first, then badges, then buttons; a badge sits next to the
button it describes. In a table that order is the column order.

### Facts the implementer must not rediscover

- `web/src/pages/book_detail.rs`:
  - `transcripts: RwSignal<Vec<TranscriptSummary>>` (fields include `id`,
    `engine`, `revision`, `finalized`, `sealed_segments`, `chapters`).
  - `transcript_status: RwSignal<HashMap<String, (Option<Analysis>,
    Option<FinalizedAudio>)>>`, filled per transcript by `reload()`.
  - `chapter_count` (the book's chapter count) and the `missing` rule
    (`if t.chapters == 0 { 0 } else { chapter_count.saturating_sub(t.chapters) }`)
    already exist in the list's closure (~line 795).
  - `extending`, `extend_progress`, `extend_message` drive "Narrate new
    chapters" (`run_extend`); `deleting` + `delete_transcript_click` drive
    Delete. The list is at ~772–901.
- `FinalizedAudio` (`web/src/api/audit.rs`): `revision`, `library:
  LibraryState` (`NotInLibrary | InLibrary | OtherTranscript { transcript }
  | Missing | Unknown`), `can_publish()` (the server advertises a `publish`
  link, i.e. a library is configured and publishing is allowed for this
  transcript).
- `components::vocab`: `AnalysisBadge`, `FinalizedBadge`,
  `NewChaptersBadge`, `LibraryBadge(library)` (renders nothing for
  `NotInLibrary`).
- `web/src/api/jobs.rs`: `CreateJob::FinalizeAudiobook { transcript }`,
  `CreateJob::PublishAudiobook { transcript, series: Option<String>,
  replace: bool }`, `create_job`, `await_job_with`.
- `finalized_audio_url(&id)` gives the m4b download URL.
- Tables: plain `<table>` inside `<div class="table-wrap">`, `th.col-actions`
  for the actions column (see `web/src/pages/jobs.rs` ~324–345). Table
  cells are control zone (sans, `--text-sm`).
- Since plan 020, finalizing a book in the library updates the library copy
  in the same job; the audit page's confirm text for that case is the model.

## Files to touch (and nothing else)

| Path | Layer | Change |
|---|---|---|
| `web/src/pages/book_detail.rs` | web | the "Already generated" list becomes a table with per-row actions |
| `docs/ui-styleguide.md` | docs | §11 `book_detail.rs` row |

**Must NOT be modified:** everything under `crates/`, `web/style.css`,
`web/Cargo.toml`, `web/src/api/**`, `web/src/components/**`, every other
page. No new CSS, component or icon. If the table needs styling that doesn't
exist, use what's there and report it; don't add CSS.

## Steps

### Step 1 — the table

Replace the `<ul class="list">` of transcripts (keep the `label-caps`
"Already generated" heading) with:

```
<div class="table-wrap">
  <table>
    <thead><tr>
      <th>"Audiobook"</th>
      <th>"Chapters"</th>
      <th>"Status"</th>
      <th>"Library"</th>
      <th class="col-actions"></th>
    </tr></thead>
    <tbody> one <tr> per transcript </tbody>
  </table>
</div>
```

Cells, per transcript `t` (with `(analysis, finalized)` from
`transcript_status` as now):

- **Audiobook:** `<A href="/transcripts/{id}">` "{engine} · revision
  {revision}".
- **Chapters:** `numeric` span, "{t.chapters} / {chapter_count}" when
  `t.chapters > 0`, else "—".
- **Status:** a `.cluster` with, in this order: `NewChaptersBadge` when
  `missing > 0`; `AnalysisBadge` when `!t.finalized` (as now);
  `FinalizedBadge` (as now).
- **Library:** `LibraryBadge` with `finalized.library` when there is a
  `FinalizedAudio`; empty otherwise.
- **Actions** (`td` with a `.cluster`, right-aligned the way `jobs.rs`'s
  actions cell is): in this order
  1. at most one **next-action** button (Step 2), `.btn .btn-sm`;
  2. **Download**: the existing `a.btn.btn-ghost.btn-icon.btn-sm` with
     `aria-label="Download m4b"`, only when there is a `FinalizedAudio`
     (moved here from the meta line);
  3. **Delete**: `.btn .btn-danger .btn-sm .btn-icon` with `Glyph::Trash`
     and `aria-label="Delete this audiobook"` (was a text button). Keep
     `delete_transcript_click` and its confirm; while deleting, show
     `Glyph::Spinner` in it.

The page's one `.btn-primary` stays the "Generate audiobook" button; no row
button is primary.

### Step 2 — the next action

Compute per row (first match wins; `stale` = `finalized.is_some_and(|f|
f.revision != t.revision)`; `library` = the `FinalizedAudio`'s
`LibraryState`):

| Condition | Button | Job |
|---|---|---|
| `missing > 0` | `Glyph::Waveform` "Narrate new chapters" | `extend_transcript` (existing `run_extend`) |
| `!t.finalized \|\| stale` | "Finalize" | `finalize_audiobook` |
| finalized, not stale, `can_publish()`, library `NotInLibrary` or `Missing` | "Send to library" | `publish_audiobook`, `replace: false` |
| finalized, not stale, `can_publish()`, library `OtherTranscript` | "Replace in library" | `publish_audiobook`, `replace: true` |
| otherwise | no button | |

`series` is always `None` here. A book in two or more series that isn't
linked to a library work fails publish preflight (`AmbiguousSeries`); its
reason is shown in the message `Alert` like any failure, and it ends with
" Choose a series on the audiobook's page." appended by this page when the
reason contains "series". (The audit page has the series picker.)

Confirms (`window().confirm_with_message`):
- Finalize, `t.sealed_segments == 0`: the audit page's first-time message
  ("Finalize this audiobook? Each segment's audio is deleted afterwards, so
  segments can no longer be played, analyzed, or regenerated.").
- Finalize, `t.sealed_segments > 0`: "Finalize the changes to this
  audiobook? The new chapters' segment audio is deleted afterwards." plus "
  The copy in your library is replaced." when library is `InLibrary`.
- Replace in library: "Replace the version in your library with this one?
  The other version's audio comes back to this computer."
- Send to library and Narrate: no confirm (as on the audit page).

### Step 3 — one row job at a time

Generalize the narrate state into one row-job state, replacing `extending`,
`extend_progress` and `extend_message`:

```rust
/// The transcript a row action is running for, and what it's doing
/// ("Narrating new chapters", "Finalizing", "Sending to the library").
let row_job = RwSignal::new(None::<(String, &'static str)>);
let row_progress = RwSignal::new((0_u32, 0_u32));
let row_message = RwSignal::new(None::<(Tone, String)>);
```

One function `run_row_job(transcript_id, label, request: CreateJob)`
creates the job and follows it with `await_job_with` exactly as `run_extend`
does now (Running with `total == 0` leaves the bar indeterminate). On
success: clear `row_job`, `reload()`. On failure/cancel/start error:
`row_message` as now. `run_extend` becomes a call to it.

While `row_job` is `Some`: every row's next-action and Delete button is
disabled; the running row's next-action button shows `Glyph::Spinner` and
the label + "…"; under the table, a `ProgressBar` labelled with the label,
then `row_message`'s `Alert` (both as the narrate progress renders now).

### Step 4 — docs

`docs/ui-styleguide.md` §11, `book_detail.rs` row: replace "`.row`
transcript rows" with "a table of generated audiobooks (Audiobook,
Chapters, Status, Library, actions) whose one next action per row —
narrate new chapters, finalize, send to / replace in library — plus
download and delete run from the book page".

## Acceptance checks

In `web/`: `cargo fmt`, `cargo build --target wasm32-unknown-unknown`,
`cargo clippy --target wasm32-unknown-unknown` (zero warnings),
`trunk build`. From the repo root the full `/check` stays green (nothing
under `crates/` changes).

1. `git diff --stat` beyond the starting state lists only the two files.
2. `grep -c 'btn-primary' web/src/pages/book_detail.rs` is unchanged (1).
   `grep -n 'style=' web/src/pages/book_detail.rs` prints nothing.
3. `grep -n 'extending\b\|extend_progress\|extend_message' web/src/pages/book_detail.rs`
   prints nothing (replaced by the row-job state).
4. Verifier only, on the real stack: War Games' book page shows one row
   with "50 / 50", a Finalized badge, no library badge, Download, Delete,
   and "Send to library" (it is finalized and not in the library).
   Screenshot in light and dark.

## Out of scope

- Any backend change; any new endpoint.
- Analyze and regenerate (they stay on the audit page).
- Choosing a series for publishing on the book page.
- Moving the list out of step 3 or restyling the Generate form.
- Panels 1 and 2.

## Risks / notes for the implementer

- **`chapter_count` and `missing` already exist**; reuse them, don't
  recompute from `book.chapters` inside each row.
- **Leptos closures:** each row's handlers need their own cloned
  `transcript_id`; follow the existing `delete_transcript_click` pattern.
- **`transcript_status` may not have a row's entry yet** (it's filled
  asynchronously). With no entry, show the Finalized/Library cells empty and
  only the Narrate/Finalize actions that don't depend on `FinalizedAudio`
  (`missing > 0` or `!t.finalized`); never offer Send to library without a
  loaded `FinalizedAudio`.
- **Do not auto-run anything** after a job finishes (no finalize-then-
  publish chaining in the UI; finalize already updates an in-library copy
  on the server).
- **The dev server hot-reloads `web/`** while you edit; transient build
  failures there are expected and are not your concern. Don't touch the
  server.

## Routing log

- **Implementer:** `plan-implementer` agent, one dispatch (~18 min, 28 tool
  uses). **Round-trips:** 0.
- **Deviations (accepted):** `//` instead of `///` on a statement; Send and
  Replace share the job label "Sending to the library"; the "series" hint is
  appended only to publish failures; `is_deleting` became a
  `Signal::derive`.
- **Verifier fix:** the actions cell used `.cluster` (wraps) inside
  `td.col-actions` (`width: 1%`), so Download and Delete stacked
  vertically; the user saw it too ("don't stack the buttons"). Switched to
  `.row-actions` (flex, no wrap). Lesson for future plans: in a
  `col-actions` cell use `.row-actions`, never `.cluster`.
- **Checks:** `web/` wasm build and clippy clean (implementer and verifier);
  `git diff` limited to the two files. Root workspace checks could not run
  at the time because plan 022 was mid-edit in `crates/`; re-run after 022.
- **Visual (verifier, real stack):** War Games row shows "50 / 50",
  Finalized, In library, Download and Delete on one line, no next action;
  light and dark screenshots checked.
