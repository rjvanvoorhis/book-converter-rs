# Plan 018 — Web UI for updating a book and narrating its new chapters

Status: ready for implementation (plan 017 is implemented and verified; see
its routing log). The fields listed under "What 017 provides" were checked
against the running server on 2026-11-30.
Planned by: strong-model session, 2026-11-30.

## Context / why

Plan 017 adds the backend for appending new chapters of a still-updating
story to a finished audiobook. Nothing in the web UI reaches it. This plan
adds the three controls a user needs, in the order they use them:

1. On a book's page: **update the book from a newer copy** of the story,
   with a preview before anything changes.
2. On the same page: **narrate the new chapters** into an existing
   transcript.
3. On the transcript's audit page: analyze and fix the new segments, then
   **finalize again**, which appends to the existing m4b. The page currently
   treats a finalized transcript as read-only everywhere; it must treat only
   the segments already in the m4b that way.

### What 017 provides (verified against its plan; do not rediscover)

- `POST /jobs` accepts two new kinds:
  - `{"kind": "update_book", "book": "<id>", "source": {"type": "ao3"|"epub"|…, "path": "…"}, "dry_run": true|false}`
  - `{"kind": "extend_transcript", "transcript": "<id>"}` (answers `409` if
    the transcript already covers every chapter).
- A finished `update_book` job carries a `report` field on `GET /jobs/{id}`:

  ```json
  {"applied": false,
   "kept": 49,
   "edited":  [{"index": 1,  "title": "Chapter 1"}],
   "dropped": [{"index": 49, "title": "Notes"}],
   "added":   [{"index": 49, "title": "Chapter 49"}],
   "transcripts_trimmed": 1}
  ```

  `title` is `null` for an untitled chapter. `applied` is `false` for a dry
  run, which saves nothing. `edited` are kept chapters that differ from the
  new copy; their text and audio do **not** change. When the new copy comes
  from a different source format than the book did, `edited` lists nearly
  every chapter, so show it as a count, not a list.
- `GET /transcripts/{id}` and each item of `GET /books/{id}/transcripts`
  carry `sealed_segments` (how many leading segments are in the m4b and
  have no clip) and `chapters` (how many chapters the transcript covers).
  `finalized` is `true` only when every segment is sealed.
- After an update that drops chapters, a transcript can be `finalized:
  true` with a **stale** m4b (its revision moved). Finalizing it again cuts
  the dropped chapters out.
- Finalizing a transcript whose m4b is in the library copies the m4b back,
  appends, and takes the old copy out of the library. Afterwards
  `GET /transcripts/{id}/audio` reports `library.state: "not_in_library"`
  and the existing "Send to library" action applies.
- Regenerating a sealed segment is refused with `400`.

### Existing pieces to reuse (read them first)

- `web/src/api/uploads.rs` `upload_file(&file, kind)`: uploads one file as
  kind `"ao3"` or `"epub"` and returns the server path.
  `web/src/pages/library.rs:166-185` and `:618-637` show the file-input
  pattern (`on_pick_file`, `accept=".html,.htm"` / `accept=".epub"`).
- `web/src/api/jobs.rs` `create_job`, `await_job`, `await_job_with`.
- `web/src/pages/book_detail.rs:187-254` (`run_generate`) is the pattern
  for a job with a progress bar; `:256-270` (`deleting`) is the pattern for
  per-transcript pending state.
- `web/src/components/vocab.rs`: every status badge lives here.

## Files to touch (and nothing else)

| Path | Layer | Change |
|---|---|---|
| `web/src/api/jobs.rs` | web | two `CreateJob` variants; `Job::report`; `UpdateReport`, `ChapterRef` |
| `web/src/api/audit.rs` | web | `sealed_segments`, `chapters` on the transcript DTOs |
| `web/src/components/vocab.rs` | web | `NewChaptersBadge`; two `job_kind_label` entries |
| `web/src/components/mod.rs` | web | export `NewChaptersBadge` |
| `web/src/pages/book_detail.rs` | web | update control; "Narrate new chapters" |
| `web/src/pages/audit.rs` | web | sealed-aware segments, panels, finalize button and hints |
| `web/src/pages/styleguide.rs` | web | vocabulary row; live badge |
| `docs/ui-styleguide.md` | docs | §6 row; §11 notes for the two pages |
| `docs/architecture.md` | docs | two sentences appended to 017's Decisions entry |

**Must NOT be modified:** everything under `crates/`; `web/style.css` (no
new CSS: reuse `.stacked-form`, `.row`, `.cluster`, `.btn*`, `Alert`,
`Badge`, `ProgressBar`); `web/src/pages/{library,library_ebooks,jobs,audit_edit}.rs`;
`web/src/api/{library,uploads,mod}.rs`; `web/Cargo.toml`. No new
components beyond `NewChaptersBadge`. No new dependency. If the backend
turns out not to provide something listed under "What 017 provides", stop
and report; do not change `crates/`.

## Steps

**Read `docs/ui-styleguide.md` first** (`CLAUDE.md` requires it before any
change under `web/`). The status vocabulary (§6) and the "at most one
`.btn-primary` per page" rule matter here.

### Step 1 — API mirrors

`web/src/api/jobs.rs`:

```rust
// in CreateJob
UpdateBook { book: String, source: ExtractionSource, dry_run: bool },
ExtendTranscript { transcript: String },

/// One chapter named in an [`UpdateReport`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChapterRef {
    pub index: u32,
    #[serde(default)]
    pub title: Option<String>,
}

impl ChapterRef {
    /// The chapter's title, or "Chapter N" (1-based) if it has none.
    #[must_use]
    pub fn label(&self) -> String
}

/// What an `update_book` job found, or did.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct UpdateReport {
    pub applied: bool,
    pub kept: u32,
    pub edited: Vec<ChapterRef>,
    pub dropped: Vec<ChapterRef>,
    pub added: Vec<ChapterRef>,
    pub transcripts_trimmed: u32,
}
```

`Job` gains `#[serde(default)] pub report: Option<UpdateReport>`.

Add to `UpdateReport`:

```rust
/// Whether the update changes anything.
#[must_use]
pub fn changes_anything(&self) -> bool   // !added.is_empty() || !dropped.is_empty()

/// One sentence per thing the update does, for an alert.
#[must_use]
pub fn summary(&self) -> String
```

`summary()` joins these sentences with a space, skipping the ones that
don't apply. `names(list)` is the labels joined with ", ", showing at most
five and then "and N more":

- nothing added and nothing dropped: `"This copy has no new chapters."`
  (and nothing else).
- `added`: `"Adds {n} chapter(s): {names}."`
- `dropped`: `"Replaces {n} chapter(s) that were already narrated: {names}."`
- `edited`: `"{n} earlier chapter(s) differ in this copy; their text and audio stay as they are."`
- always last: `"Keeps the first {kept} chapter(s) unchanged."`

Use "chapter" for 1 and "chapters" otherwise, not the literal "(s)". Add
`#[cfg(test)]` unit tests in this file for `label`, `summary` (each
sentence, pluralization, the five-name cap) and `changes_anything`, if
`web/` already has `#[cfg(test)]` modules that run natively (check
`web/src/sample.rs`); if none do, skip the tests and say so in the report.

`web/src/api/audit.rs`: `Transcript` gains
`#[serde(default)] pub sealed_segments: u32`; `TranscriptSummary` gains
`#[serde(default)] pub sealed_segments: u32` and
`#[serde(default)] pub chapters: u32`.

### Step 2 — vocabulary

`web/src/components/vocab.rs`:

```rust
/// A transcript whose book has chapters it doesn't cover yet. Warning, not
/// Danger: the audio it has is correct, there is just more to narrate.
#[component]
pub fn NewChaptersBadge(count: u32) -> impl IntoView
```

`Badge` with `Tone::Warning`, `Glyph::Plus`, label `"1 new chapter"` or
`"{n} new chapters"`. Export it from `components/mod.rs`.

`job_kind_label`: add `"update_book" => "Update book"` and
`"extend_transcript" => "Narrate new chapters"`.

`web/src/pages/styleguide.rs`: add the row
`("Transcript", "book has chapters it doesn't cover", "Warning", "Plus", "N new chapters")`
to `StatusVocabulary` after the `Finalized` rows, and render
`<NewChaptersBadge count=3 />` in a new `<h3 class="sg-group">"Transcript"</h3>`
cluster placed before the "Library" group (near line 577).

### Step 3 — `book_detail.rs`: update the book from a newer copy

In panel 1 ("Extract"), under the existing `row-meta`, add a `.btn .btn-sm`
with `Glyph::Refresh`, "Update from a newer copy", that toggles a
`.stacked-form`:

- a `<select>` "Source": `ao3` → "AO3 HTML download" (default), `epub` →
  "EPUB file";
- one file `<input>` whose `accept` follows the select (`.html,.htm` or
  `.epub`);
- a `.field-hint`: "Upload the whole story again. Chapters that are
  already narrated are kept; only what comes after them is replaced."

State (all `RwSignal`s, in the component next to the existing ones):
`update_open: bool`; `update_kind: String`; `update_source:
Option<ExtractionSource>` (set once an upload finishes); `update_busy:
Option<&'static str>`; `update_preview: Option<UpdateReport>`;
`update_message: Option<(Tone, String)>`.

Flow:

1. **Pick a file.** Clear `update_preview`, `update_message`,
   `update_source`. `update_busy = "Uploading…"`. `upload_file(&file, kind)`.
   On error: `update_message = (Danger, "Upload failed: {e}")`, stop.
   Build the `ExtractionSource` (`Ao3 { path }` or `Epub { path }`), store
   it, and go straight to step 2.
2. **Preview.** `update_busy = "Checking…"`. `create_job(UpdateBook {
   book, source, dry_run: true })`, `await_job`. `Succeeded` with a
   `report`: `update_preview = report`. `Failed { reason }`:
   `update_message = (Danger, reason)`. `Cancelled`: `(Info, "Cancelled.")`.
   A start error or a poll error: `(Danger, …)`. Clear `update_busy`.
3. **Show the preview** while `update_preview` is `Some`: an `Alert`
   (`Tone::Info`, title "This update would:", message `report.summary()`).
   If `report.changes_anything()`, below it a `.cluster` with "Apply
   update" (`.btn`, not `.btn-primary`: the page's primary action is
   "Generate audiobook") and "Cancel" (`.btn .btn-ghost`). Cancel clears
   `update_preview` and `update_source`. If the report says
   `transcripts_trimmed > 0` and `dropped` is non-empty, add a second
   `Alert` (`Tone::Warning`): "The replaced chapters are removed from
   {n} audiobook(s) of this book. This can't be undone."
4. **Apply.** `update_busy = "Updating…"`; the same job with
   `dry_run: false`; `await_job`. On success: clear `update_preview` and
   `update_source`, close the form, `update_message = (Success, "Updated.
   " + report.summary())`, and `reload()`. Failures as in step 2.

While `update_busy` is `Some`, the toggle button, the select, the file
input and "Apply update" are disabled, and the toggle button shows
`Glyph::Spinner` with the busy text. `update_message` renders as an
`Alert` under the form and stays until the next file is picked.

Use `unreachable!` for the `Queued | Running` arm after `await_job`, as the
existing handlers do.

### Step 4 — `book_detail.rs`: narrate new chapters

In the "Already generated" list, per transcript row, with
`let chapter_count = u32::try_from(b.chapters.len()).unwrap_or(u32::MAX);`
taken before the list is built:

- `let missing = if t.chapters == 0 { 0 } else { chapter_count.saturating_sub(t.chapters) };`
  (`chapters == 0` means an older server; show nothing).
- When `missing > 0`: `<NewChaptersBadge count=missing />` as the first
  item in `row-meta`, and in `row-actions`, before Delete, a `.btn .btn-sm`
  with `Glyph::Waveform` "Narrate new chapters".

State: `extending: RwSignal<Option<String>>` (the transcript id),
`extend_progress: RwSignal<(u32, u32)>`,
`extend_message: RwSignal<Option<(Tone, String)>>`.

Clicking sets `extending`, clears `extend_message`, creates
`CreateJob::ExtendTranscript { transcript }` and follows it with
`await_job_with` exactly as `run_generate` does (`Running { total: 0, .. }`
leaves the bar indeterminate; otherwise set `extend_progress`). On
success: clear `extending`, `reload()`. On failure or cancel:
`extend_message = (Danger | Info, …)`. A start error (including the `409`)
goes to `extend_message` as `Danger`.

While `extending` is `Some`: every "Narrate new chapters" button and every
Delete button is disabled; the clicked row's button shows `Glyph::Spinner`
"Narrating…"; a `ProgressBar` (label "Narrating new chapters") and
`extend_message`'s `Alert` render directly under the list.

The main "Generate audiobook" form is unchanged.

### Step 5 — `audit.rs`: only sealed segments are read-only

Inside the `transcript.get().map(|t| …)` closure:

```rust
let sealed = t.sealed_segments;
let is_final = t.finalized;                 // every segment is in the m4b
let m4b_stale = move || finalized.get().is_some_and(|f| f.revision != revision);
```

- **Player bar, Analysis panel, `RegeneratePanel`**: keep `!is_final`. It
  is now also true for a transcript with new, unsealed segments, which is
  what makes these reappear.
- **Analysis hint**: when `sealed > 0`: "Scans the clips of the chapters
  not yet in the finished audiobook for dead air and noise artifacts."
  Otherwise the existing sentence.
- **Per segment**: `let editable = seg.id >= sealed;`. Replace the three
  `(!is_final).then(..)` wrappers inside the segment row (the play button,
  the `SegmentEditor`, and the edit/review buttons) with
  `editable.then(..)`. The review badge and the "Spoken as edited" badge
  still show for every segment.
- **`ChapterHeading`'s `finalized` prop**: pass
  `segs.iter().all(|s| s.id < sealed)` (computed before `segs` is moved),
  instead of `is_final`.
- **Finalize button**: `Show when=move || finalize_pending.get() || !is_final || m4b_stale()`.
- **Hint under the Finalized audio panel**, chosen reactively
  (`move ||`, since it reads `finalized`):

  | Condition | Text |
  |---|---|
  | `!is_final && sealed == 0` | the existing "Finalizing builds the m4b, then deletes each segment's audio…" |
  | `!is_final && sealed > 0` | "Finalizing adds the new chapters to the existing m4b, then deletes their segment audio. Fix any problem segments first." |
  | `is_final && m4b_stale()` | "This book was updated, and the m4b still holds chapters that were replaced. Finalizing cuts them out; nothing is re-encoded." |
  | `is_final && !m4b_stale()` | the existing "Each segment's audio was deleted when this was finalized…" |

- **Library notice**: when the finalize button is offered and
  `finalized.get().is_some_and(|f| f.library == LibraryState::InLibrary)`,
  show an `Alert` (`Tone::Info`) above the button: "This audiobook is in
  your library. Finalizing copies it back here first and takes the old
  version out of the library. Send it to the library again afterwards."
- **Confirm dialog** in `run_finalize`: keep the existing message when the
  transcript has no sealed segments. Otherwise: "Finalize the changes to
  this audiobook? The new chapters' segment audio is deleted afterwards."
  `run_finalize` runs outside the `map` closure, so read `sealed_segments`
  from `transcript.get_untracked()`.
- The publish controls are unchanged: "Send to library" is already offered
  only for a current m4b (`f.revision == revision`).

### Step 6 — docs

`docs/ui-styleguide.md`:
- §6: add the row
  `| Transcript | book has chapters it doesn't cover | Warning | \`Plus\` | *N* new chapters |`
  after the Finalized rows.
- §11: extend the `book_detail.rs` row ("an 'Update from a newer copy'
  control with a preview `Alert` before applying; `NewChaptersBadge` and a
  'Narrate new chapters' action on a transcript the book has outgrown") and
  the `audit.rs` row ("segments already in the m4b are read-only one by
  one, so a transcript with new chapters shows the player, analysis and
  regenerate panel for those only"). Add `NewChaptersBadge` to the list of
  badges `vocab.rs` implements.

`docs/architecture.md`: append to 017's Decisions entry that the web UI
previews every update with a dry run before applying it, and that the
audit page treats sealed segments, not whole transcripts, as read-only.

## Acceptance checks

```
cd web
cargo fmt
cargo build --target wasm32-unknown-unknown
cargo clippy --target wasm32-unknown-unknown    # zero warnings
trunk build
```

and, from the repo root, the full `/check` suite stays green (nothing
under `crates/` changed, so its test counts must not move).

Beyond that:

1. `git diff --stat` lists only files from the table.
   `git status --short crates/` prints nothing.
2. `grep -n 'style=' web/src/pages/book_detail.rs web/src/pages/audit.rs`
   prints nothing new, and `git diff web/style.css` is empty.
3. `grep -c 'btn-primary' web/src/pages/book_detail.rs` is unchanged (one).
4. `/styleguide` builds with the new row and badge.
5. Done by the verifier, not the implementer, against the real running
   stack (`cargo xtask`, restarted if needed; no side servers or copied
   databases):
   - A book page shows "Update from a newer copy"; picking a file shows
     the preview and changes nothing until "Apply update".
   - After applying an update that adds a chapter, the transcript row
     shows "1 new chapter" and "Narrate new chapters"; narrating shows a
     progress bar and then the badge disappears.
   - The audit page then plays and edits only the new chapter's segments,
     offers "Finalize audiobook" with the append hint, and after
     finalizing shows no player and offers "Send to library".
   - Screenshots of the book page and audit page in light and dark.

## Out of scope

- Anything under `crates/`.
- The Library page: no "has new chapters" stage, filter or badge there
  (`GET /books` doesn't carry what it would need).
- Updating from a folder or a URL (the API accepts them; the UI offers AO3
  HTML and EPUB).
- Sending to the library automatically after finalizing.
- Showing the `report` on the Jobs page.
- Persisting an update's preview or result across a reload.
- Any new CSS, component, or icon.

## Risks / notes for the implementer

- **`finalized` no longer means "has an m4b".** It means every segment is
  sealed. A transcript can be `finalized: false` with `sealed_segments > 0`
  (new chapters narrated, not yet appended) and `finalized: true` with a
  stale m4b (chapters dropped). Don't collapse these back into one flag.
- **Leptos closures and moved values.** `segs` is moved into the segment
  list; compute the `ChapterHeading` flag before that. `b` (the book) is
  owned by the outer closure in `book_detail.rs`; take `chapter_count`
  before the `move ||` that renders the transcript list.
- **The file input fires `change` only when the file changes.** Picking the
  same file twice in a row does nothing; that is acceptable.
- **Do not auto-apply.** The dry run exists so the user sees what will be
  replaced first. The apply step must be a separate click.
- **The `report` can lag `succeeded` by a moment** (verified in 017: the
  server attaches it just after marking the job succeeded). So after
  `await_job` returns `Succeeded` with `report: None`, re-fetch the job with
  `get_job` up to 10 times, 200 ms apart (use the same sleep helper
  `await_job` uses), before treating it as missing. Only then show
  `(Danger, "The server did not report what the update would do.")`; never
  panic.
- **One primary button per page.** "Apply update" and "Narrate new
  chapters" are `.btn`, not `.btn-primary`.
- If a field named under "What 017 provides" is absent from the running
  server's JSON, stop and report.

## Routing log

- **Implementer:** `plan-implementer` agent, one dispatch (~9 min, 62 tool
  uses). **Round-trips:** 0.
- **Verifier fix to the plan before dispatch:** the report lags `succeeded`
  (found while verifying 017), so the "missing report" rule became "re-poll
  `get_job` up to 10 × 200 ms first". Implemented as `run_update_job`.
- **Deviations (accepted):** `#[allow(dead_code)]` on
  `TranscriptSummary::sealed_segments` (required by the plan, unread);
  `ChapterRef::label()` uses `index + 1`, which is right: the real War Games
  dry run reported `added: [{index: 49, title: "Chapter 49"}]` against a
  51-chapter book, so indexes are 0-based; the book page's view closure
  became a block to compute `chapter_count` first.
- **Checks (verifier):** `web/` clippy for wasm32 clean; `git status
  --short crates/` unchanged from before the run; `web/style.css` and
  `web/Cargo.toml` untouched; one `btn-primary` in `book_detail.rs`; no
  `style=` in the two pages. Reviewed both page diffs: preview is a separate
  click from Apply; narrate state is cleared on every outcome; segment
  editing is gated per segment (`seg_id >= sealed`). The implementer's root
  `/check` run passed (453 tests); nothing under `crates/` changed since the
  verifier's own run for 017.
- **Not done by the verifier:** acceptance check 5's live walk-through and
  screenshots. The user chose to run the War Games update, narration and
  finalize themselves in the UI; the verifier did not apply anything.

