# Plan 014 — Regenerate from the audit page, with spoken-text edits and chapter renaming

Status: ready for implementation
Planned by: strong-model session, 2026-11-20. Requires plans 005 (regenerate
segments), 009, and 010, all implemented and verified.

## Context / why

The user's workflow is generate -> analyze -> regenerate the bad segments ->
finalize. `RegenerateSegments` has been built end to end since plan 005
(`domain::regeneration`, `Start*`/`Run*`, `POST /jobs` kind
`regenerate_segments`), but the web UI has no control for it, so the loop
can't be closed without curl.

The user also wants to **edit what is said** while regenerating:
phonetically respell a one-off hard word ("Tarrlok" -> "TAR-lock"), or tidy
text a TTS engine garbles (`"but that would mean-NOOOoooooooo!!!"` ->
`"but that would mean... No!"`). And to **rename chapters**.

### Decisions made with the user (do not revisit)

1. **A text edit is a spoken-only override.** The segment keeps the author's
   original `text` for reading on the audit page, for the generated epub
   (plan 012), and for its italics (`marks`). The edit is stored beside it as
   "say this instead", which only the TTS path sees. Pronunciation dicts
   still apply on top of it.
2. **A chapter rename applies to the book**, so every transcript of the
   book, its m4b chapter markers at the next finalize, and its epub use it.

### Decided while planning

- **The override lives on `Segment`** as `spoken: Option<String>` (`None`:
  `text` is spoken). It must persist, because a later regeneration of the
  same segment (say, a voice change) has to keep saying the edited words.
  It can't be recovered from `Rendered::utterance`: that is the text *after*
  pronunciation rules, not an editable input.
- **The override and the audio change together.** `Transcript::replace_render`
  gains a `spoken` argument and sets both. There is no way to change the
  override without re-rendering, so the stored audio always matches it.
  This replaces plan 005's rule "a segment's `speaker` and `text` never
  change — only `render`": `text` and `speaker` still never change, but
  `spoken` changes with `render`.
- **An override equal to the original text is no override.** Setting
  `spoken` to the segment's own `text` (after trimming) stores `None`.
- **Chapter titles are not spoken** today; they only become m4b chapter
  markers (and epub headings). A rename re-renders nothing. It can be done
  at any time, including after finalize, but the m4b of an
  already-finalized transcript keeps the names it was written with: its
  clips are gone, so it is never re-finalized. Re-tagging an existing m4b
  is out of scope.
- **The UI batches.** Edits and plain re-renders collect into one pending
  batch per page, sent as a single `regenerate_segments` job, because
  repairs come in groups (everything analysis flagged) and one job per
  segment would flood the jobs list.
- **Chapter titles get a small endpoint of their own**
  (`GET /books/{id}/chapters`), rather than the audit page fetching the whole
  book: `GET /books/{id}` carries every chapter body, megabytes for a long
  book.

No new port, dependency edge, or external crate. New HTTP routes:
`GET /books/{id}/chapters`, `PUT /books/{id}/chapters/{index}`.

## Files to touch (and nothing else)

| Path | Layer | Change |
|---|---|---|
| `crates/domain/src/transcript.rs` | domain | `Segment.spoken`, `Segment::spoken_text`, validation, `replace_render(.., spoken)` |
| `crates/domain/src/regeneration.rs` | domain | `TargetEdit`, `SpokenEdit`, `RegenerationTarget.spoken`, new problem |
| `crates/domain/src/book.rs` | domain | `Book::rename_chapter`, `BookError::UnknownChapter` |
| `crates/domain/src/ids.rs` | domain | `impl Display for ChapterIdx`, mirroring `SegmentId`'s (added mid-run: it had none) |
| `crates/app/src/use_cases/jobs/regenerate_segments.rs` | app | speak the override; pass it to `replace_render` |
| `crates/app/src/use_cases/library.rs` | app | `RenameChapter` |
| `crates/adapter-store/src/transcript.rs`, `tests/transcript.rs` | adapter | `SegmentRow.spoken` |
| `crates/adapter-http/src/routes/jobs.rs` | adapter | `spoken` on `RegenerateSegmentRequest` |
| `crates/adapter-http/src/routes/audit.rs` | adapter | `spoken` on `SegmentDto` |
| `crates/adapter-http/src/routes/library.rs`, `src/lib.rs` | adapter | the two chapter routes |
| `crates/bin/tests/http_smoke.rs` | bin | one regenerate-with-edit call, one rename |
| `web/src/api/audit.rs`, `api/jobs.rs`, `api/library.rs` | web | DTO fields, `CreateJob::RegenerateSegments`, chapter calls |
| `web/src/pages/audit_edit.rs` (new) | web | `SegmentEditor`, `RegeneratePanel`, `ChapterHeading` |
| `web/src/pages/audit.rs`, `pages/mod.rs` | web | use them |
| `web/style.css`, `web/src/pages/styleguide.rs`, `docs/ui-styleguide.md` | web | three classes, one vocabulary row, their styleguide entries |
| `docs/architecture.md` | docs | Decisions; Domain model `Segment` line; amend plan 005's decision 7 |
| **Any file with a `Segment { … }` literal** | all | add `spoken: None`, nothing else |

The literal sweep covers, as of planning: `crates/domain/src/{analysis,
finalized_audio,m4b,publication,regeneration,review,transcript}.rs`;
`crates/app/src/use_cases/audit.rs`;
`crates/app/src/use_cases/jobs/{analyze_segments,finalize_audiobook,
generate_audiobook,publish_audiobook,regenerate_segments}.rs`;
`crates/adapter-store/src/transcript.rs`,
`crates/adapter-store/tests/{analysis,finalized_audio,review,transcript}.rs`;
`crates/adapter-media/src/plan.rs`, `crates/adapter-media/tests/finalize.rs`.
In files outside the table's named rows, the only permitted edit is adding
`spoken: None`. The compiler lists them all.

Must **not** be modified: `crates/domain/src/segmentation.rs`,
`utterances.rs`, `lexicon.rs`, `generate_audiobook.rs` beyond the literal
sweep, `adapter-extract`, `adapter-media` beyond the sweep,
`web/src/components/` (no new shared component), and every other plan file.

## Steps

### Step 1 — `domain::transcript`

`Segment` gains, after `marks`:

```rust
/// What the engine is asked to say instead of `text`, when someone edited
/// it (a respelled name, a tidied scream). `None`: `text` is spoken.
/// Pronunciation dicts apply on top of either. Never empty or blank.
pub spoken: Option<String>,
```

and

```rust
impl Segment {
    /// The text to send through pronunciation and on to the engine:
    /// [`Segment::spoken`] if set, otherwise [`Segment::text`].
    #[must_use]
    pub fn spoken_text(&self) -> &str { self.spoken.as_deref().unwrap_or(&self.text) }
}
```

- `TranscriptError::EmptySpoken(SegmentId)`
  (`#[error("segment {0}: spoken text must not be empty")]`).
- `new`/`from_stored`'s shared validation rejects `Some(s)` where
  `s.trim().is_empty()`, next to the `marks.fits` check.
- `replace_render(&mut self, id, render, spoken: Option<String>)`: after the
  existing finalized / unknown-segment / zero-duration checks, reject a blank
  `Some` with `EmptySpoken` (before mutating anything), then set both
  `render` and `spoken`; `revision += 1` as before. Doc: "`spoken` is the
  override this render was made from; pass the segment's current
  [`Segment::spoken`] to keep it."
- Update the four callers (`regenerate_segments.rs`, `publication.rs` test,
  `adapter-store/tests/{transcript,finalized_audio}.rs`) to pass `None` —
  except `regenerate_segments.rs`, Step 3.
- Doctests: `spoken_text` with and without an override; `replace_render`
  storing an override; a blank override rejected with nothing changed
  (revision unchanged).

### Step 2 — `domain::regeneration`

```rust
/// How a regeneration changes what a segment says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SpokenEdit {
    /// Keep the segment's current override (or none).
    #[default]
    Keep,
    /// Say this instead of the segment's text.
    Set(String),
    /// Drop any override: say the segment's text again.
    Clear,
}

/// What to change about one segment when re-rendering it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TargetEdit {
    /// The voice to render with; `None` keeps the recorded voice.
    pub voice: Option<VoiceId>,
    /// What to say.
    pub spoken: SpokenEdit,
}
```

- `RegenerateParams.targets: BTreeMap<SegmentId, TargetEdit>` (was
  `Option<VoiceId>`); update its doc.
- `RegenerateProblem::EmptySpokenText(SegmentId)`
  (`"segment {0}: spoken text must not be empty"`).
- `RegenerationTarget` gains `pub spoken: Option<String>` ("The override to
  render from and store; `None` speaks `text`.") and
  `pub fn spoken_text(&self) -> &str` like `Segment`'s.
- `plan_regeneration` resolves `spoken` per target: `Keep` -> the segment's
  current `spoken`; `Clear` -> `None`; `Set(s)` -> trim it; empty ->
  `EmptySpokenText` (collected with the other problems); equal to the
  segment's `text.trim()` -> `None`; otherwise `Some(trimmed)`. `Finalized`
  still short-circuits alone.
- Doctests: extend the existing one — a `Set` override resolved, a `Set`
  equal to the text resolving to `None`, `Keep` carrying an existing
  override, a blank `Set` reported.

### Step 3 — `domain::book` and `app`

`book.rs`:

```rust
/// A chapter index that isn't in the book.
#[error("no such chapter: {0}")]
UnknownChapter(ChapterIdx),
```

on `BookError`, and

```rust
/// Renames the chapter at `chapter`. `title` is trimmed; a blank or `None`
/// title leaves the chapter untitled.
///
/// # Errors
/// [`BookError::UnknownChapter`] if there is no such chapter.
pub fn rename_chapter(&mut self, chapter: ChapterIdx, title: Option<&str>) -> Result<(), BookError>;
```

(via a private `Chapter::set_title`). Doctest: rename, clear, unknown index.
`ChapterIdx` has no `Display`; add `impl fmt::Display for ChapterIdx` in
`ids.rs`, written exactly like `SegmentId`'s.

`use_cases/library.rs`: `RenameChapter<R: BookRepository>` mirroring
`RenameSeries` exactly (struct, `new`, `run(book, chapter, title:
Option<&str>) -> Result<(), RenameChapterError>`), with
`RenameChapterError { NotFound(BookId), Rename(#[from] BookError),
Repository(#[from] BookRepositoryError) }` and a doctest in the same style.

`jobs/regenerate_segments.rs`: the render closure uses
`lexicon.apply(target.spoken_text())`, and the apply step calls
`current.replace_render(segment, render, spoken)` with the target's
`spoken`. Carry `spoken` alongside the render result through the existing
plumbing however is least invasive. Map the new `RegenerateProblem` the way
the others are mapped (it surfaces through `StartRegenerateSegmentsError::Plan`;
no new variant is needed if `Plan` already wraps `Vec<RegenerateProblem>`).
Tests, next to the existing `"ROO-bee runs."` one:
- an override is spoken (the stored utterance is the override with the dict
  applied) and stored on the segment, while `text` is unchanged;
- a voice-only regeneration (`SpokenEdit::Keep`) of a segment that already
  has an override keeps it and speaks it;
- `Clear` reverts to speaking `text` and stores `None`.

### Step 4 — `adapter-store`

`SegmentRow` gains `#[serde(default)] spoken: Option<String>` ("Absent from
rows saved before spoken overrides existed."), mapped both ways.
`tests/transcript.rs`: the existing round trip gets one segment with an
override. Add a `#[cfg(test)]` test that a segment row without the key
loads with `spoken: None`, mirroring plan 010's book-row test.

### Step 5 — `adapter-http`

- `SegmentDto` gains `spoken: Option<String>`.
- `RegenerateSegmentRequest` gains `#[serde(default)] spoken: SpokenEditRequest`:
  ```rust
  #[derive(Deserialize, Default)]
  #[serde(rename_all = "snake_case")]
  pub enum SpokenEditRequest { #[default] Keep, Set(String), Clear }
  ```
  (JSON: absent or `"keep"`, `{"set": "..."}`, `"clear"`), mapped into
  `TargetEdit` in `to_regenerate_params`.
- `routes/library.rs`:
  - `GET /books/{id}/chapters` -> `200 [{"index": u32, "title": string|null}]`
    in chapter order (a plain array, like other small sub-resources if any
    exist; otherwise wrap it in the crate's collection shape with `_links`,
    matching `hal.rs` conventions — follow whichever `list_*` handlers in
    `library.rs` already do). `404` for an unknown book.
  - `PUT /books/{id}/chapters/{index}` with body `{"title": string|null}` ->
    runs `RenameChapter`, answers `200` with that chapter's `{index, title}`;
    `404` for an unknown book or chapter (`RenameChapterError::NotFound`,
    `Rename(BookError::UnknownChapter)`), `500` for a repository error.
- Register both in `lib.rs` beside `/books/{id}`.
- `crates/bin/tests/http_smoke.rs`: in the existing flow, before finalizing,
  regenerate one segment with `{"set": "..."}` and assert the transcript's
  segment reports that `spoken`; rename chapter 0 and assert
  `GET /books/{id}/chapters` returns the new title. Use the existing helpers.

### Step 6 — web: data

Read `docs/ui-styleguide.md` first.

- `api/audit.rs`: `Segment` gains `#[serde(default)] pub spoken: Option<String>`.
- `api/jobs.rs`: `CreateJob::RegenerateSegments { transcript: String,
  segments: Vec<RegenerateSegment> }` with
  `RegenerateSegment { id: u32, voice: Option<String> (skip if None),
  spoken: SpokenEdit }` and `SpokenEdit { Keep, Set(String), Clear }`
  serialized exactly as Step 5's request.
- `api/library.rs`: `ChapterTitle { index: u32, title: Option<String> }`,
  `list_chapter_titles(book) -> Vec<ChapterTitle>`,
  `rename_chapter(book, index, title: Option<&str>) -> ChapterTitle`.

### Step 7 — web: the audit page

New module `web/src/pages/audit_edit.rs` (registered in `pages/mod.rs`),
holding three components that `audit.rs` uses. Keep `audit.rs`'s own diff to
wiring.

**Pending batch state** (owned by `Audit`, passed down):
`RwSignal<BTreeMap<u32, RegenerateSegment>>`.

**`ChapterHeading { book, index, title, on_renamed }`** replaces
`<h2>{format!("Chapter {chapter}")}</h2>`. Shows the chapter's title if it
has one, else the existing `Chapter {index}` label. A ghost icon button
(`Glyph::Edit`, `aria-label="Rename chapter"`) swaps the heading for an
`.inline-form`: a text input prefilled with the title, Save (primary, sm)
and Cancel (ghost, sm). Save calls `rename_chapter` (blank -> `None`) and
then `on_renamed`, which updates `Audit`'s titles map. Errors go to the
page's existing `ErrorBanner`/`error` signal. Available on finalized
transcripts too; there, the inline form shows a one-line `Alert`
(Info): "The finished audiobook keeps the chapter names it was made with."
`Audit` loads titles with `list_chapter_titles(&t.book)` in `reload`, into
a `RwSignal<BTreeMap<u32, Option<String>>>`.

**Segment row** (not finalized only, for the editing parts):
- Under `.segment-text`, when `seg.spoken` is `Some`, a `.segment-spoken`
  line: a `Badge` per the new vocabulary row (below) followed by the
  override text.
- A ghost icon button (`Glyph::Edit`, `aria-label=format!("Edit segment {id}")`)
  in `.review-controls`, opening `SegmentEditor` below the row's text.
- A row whose id is in the batch gets `class:is-pending`.

**`SegmentEditor { seg, voices, batch, on_close }`**, a `.segment-editor`:
- a `textarea` labelled "Spoken text", prefilled with
  `seg.spoken.unwrap_or(seg.text)`;
- a `select` labelled "Voice": first option "Current voice ({render.voice})"
  (value `""`), then every voice of the transcript's engine;
- buttons: "Add to batch" (primary, sm); "Use original text" (ghost, sm,
  shown only when `seg.spoken` is `Some`) which batches `SpokenEdit::Clear`
  with the chosen voice; "Cancel" (ghost, sm).
- "Add to batch" computes the edit: textarea trimmed equal to
  `seg.spoken` (if set) or to `seg.text` (if not) -> `Keep`; else `Set(trimmed)`.
  It inserts into `batch` (replacing any earlier entry for this segment) and
  closes. A blank textarea disables "Add to batch".
- `voices` is loaded once by `Audit` via `list_voices(&t.engine)` into a
  signal; on failure the select offers only "Current voice".

**`RegeneratePanel { transcript, batch, findings, review, on_done }`**, a
`.panel` placed before the "Show only flagged segments" panel, hidden when
the transcript is finalized:
- heading "Regenerate"; meta line "{n} segment(s) queued" (or "Nothing
  queued. Edit a segment, or add the flagged ones.");
- "Add flagged" (secondary): inserts a plain `Keep`/no-voice entry for every
  segment with analysis findings or review status `Flagged` that isn't
  already in the batch;
- "Regenerate {n}" (primary, disabled when empty or a job is running) sends
  one `CreateJob::RegenerateSegments`, then follows it with the same
  `await_job_with` + `ProgressBar` pattern the finalize panel uses; on
  success clears the batch and calls `on_done` (`Audit`'s `reload`); on
  failure shows the reason in an `Alert` (Danger) and keeps the batch;
- "Clear" (ghost) empties the batch.

**Style** (`web/style.css`, tokens only, no raw values):
- `.segment-spoken`: control-zone type, `--text-muted` colour, a small top
  gap; it's a note about the reading text, not reading text itself.
- `.segment-editor`: a stacked block under the text with the panel's
  spacing tokens; its `textarea` follows the existing `textarea` rule and
  spans the row's width.
- `.segment-row.is-pending`: an info-tinted inset bar, built the way
  `.is-flagged` builds its warning one, with the info tokens. If a row is
  both, the pending bar wins (it's the more recent intent).

**Vocabulary** (`docs/ui-styleguide.md` §6 and `StatusVocabulary` in
`styleguide.rs`): one row — Segment | spoken text edited | Neutral | `Edit`
| "Spoken as edited". In §5's "Audit surfaces", one paragraph on
`.segment-spoken`, `.segment-editor`, `.is-pending`, the batch, and the
chapter rename. On `/styleguide`, render a sample segment row in each of:
plain, with a spoken override, pending, and with the editor open.

### Step 8 — docs

`docs/architecture.md`:
- Domain model, **Segment** line: add `spoken: Option<String>`.
- In the `RegenerateSegments` Decision, amend item 7 to: "A segment's
  `speaker` and `text` never change. `render` and `spoken` (a spoken-only
  text override, plan 014) change together."
- New Decision **"Edits to what is said are spoken-only overrides; chapter
  names are edited on the book."** Cover the user's two decisions, why the
  override lives on `Segment` and moves with `render`, the
  equal-to-text-is-no-override rule, that dicts still apply on top, that the
  epub and the audit page's reading text keep the author's words, the
  batching UI, the chapter-titles endpoint and why, and that a finalized
  m4b keeps its old chapter names.

## Acceptance checks

The root `/check` suite is implied. Use `CARGO_TARGET_DIR=
C:/Users/RVANVO~1/AppData/Local/Temp/claude/fe5b0da8a434009a/f9ee3fee-3b98-4216-8292-c1ef8b634c72/scratchpad/target`
if `target/debug/bin.exe` is locked. Never kill a user process.

1. `cargo test -p domain transcript`, `-p domain regeneration`,
   `-p domain book`, `-p domain --doc` pass with the new doctests.
2. `cargo test -p app regenerate_segments` and `-p app library` pass,
   including the three new regeneration tests.
3. `cargo test -p adapter-store` passes, including the missing-key row test.
4. `cargo test -p bin --test http_smoke` passes with the new calls.
5. `grep -rn "spoken" crates/domain/src/segmentation.rs crates/domain/src/utterances.rs crates/domain/src/lexicon.rs`
   finds nothing.
6. Web: `cargo fmt --check`, `cargo clippy --target wasm32-unknown-unknown`
   (zero warnings), and `trunk build --dist <scratch dir>` succeed; no
   `style=` attribute added outside `styleguide.rs`.
7. **Done by the verifier, if the user's dev stack runs the new build:**
   on an unfinalized transcript, edit one segment's spoken text, batch two
   more with "Add flagged" or plain edits, regenerate, and confirm the
   override shows, the clip plays the new words, and the reading text is
   unchanged; rename a chapter and reload. Screenshot `/styleguide`'s new
   rows in both themes. Otherwise report as not done.

## Out of scope

- Real audio analysis (`AudioProcessor`), which is plan 015. "Add flagged"
  works with whatever findings exist.
- Speaking chapter titles aloud.
- Re-tagging an already-finalized m4b's chapter names.
- Editing a segment's `text`, `speaker`, or `marks`; splitting or merging
  segments.
- Auto-setting review status after a regeneration.
- Undo of an override other than "Use original text".
- Plans 006 and 011 (not implemented). Both construct or rewrite `Segment`s
  and will need re-gating against `spoken` (011 must carry it through
  unchanged; 006's appended segments start with `None`).

## Risks / notes for the implementer

- **`spoken` and `render` must only change together.** Don't add a setter
  for `spoken` alone anywhere.
- **`plan_regeneration` normalizes; `replace_render` validates.** The use
  case passes the resolved `RegenerationTarget::spoken` straight through.
- **The literal sweep is mechanical**, as in plan 010: `spoken: None` and
  nothing else in files outside the named rows.
- **The batch is client state only.** Reloading the page drops it; that's
  acceptable.
- **`audit.rs` is 615 lines of deeply nested `view!`.** Put new UI in
  `audit_edit.rs`. If a closure fails `Fn`/`Copy` bounds inside nested
  `<Show>`s, follow `library.rs`'s `start_extraction` comment (capture only
  `RwSignal`s; call `use_navigate()` etc. inside).
- If something in this plan doesn't match the code, stop and report it.

## Routing log

- **Implementer:** the `plan-implementer` agent (cheaper model), one
  dispatch, ~38 minutes, 77 tool calls.
- **Round-trips:** 1. The agent stopped at Step 3, as instructed, because
  `ChapterIdx` had no `Display`. The verifier authorized adding one to
  `ids.rs` (mirroring `SegmentId`'s), amended the files table, and the
  agent resumed. No hand-fixes.
- **Diff audit.** Changed files match the table plus the two authorized or
  compiler-forced extras (`ids.rs`; `adapter-store/tests/queue.rs`, whose
  `RegenerateParams` literal needed `TargetEdit::default()`). `spoken` is
  assigned in exactly one non-test place, `Transcript::replace_render`,
  together with `render`. `plan_regeneration` resolves Keep/Clear/Set with
  the trim and equal-to-text rules; the run speaks `target.spoken_text()`.
  `segmentation.rs`, `utterances.rs`, `lexicon.rs` untouched (check 5).
- **Deviations (accepted):** a fourth class `.segment-main` (a wrapper so
  the editor sits under the text in the flex row), documented in the
  guide and on `/styleguide`; `RegeneratePanel` takes a `RegenState` so a
  running job's progress survives re-renders, like finalize's; extra
  `ChapterHeading` props (`finalized`, `error`); the chapters list uses
  the crate's `Collection` wrapper; `http_smoke` re-points its clip
  variable after the extra regeneration; a stale "no staged-edit workflow"
  bullet in `ui-styleguide.md` reworded.
- **Known nit, not fixed:** reopening the editor on a segment already in
  the batch prefills from the stored text, not the batched edit.
  Re-saving replaces the entry, so nothing is lost.
- **Check suite, re-run independently** (scratch `CARGO_TARGET_DIR`):
  `cargo fmt --check` clean; clippy zero warnings (upstream `esaxx-rs`
  note only); `cargo test --workspace` 332 passed, 0 failed;
  `check-deps.py` OK; web `cargo fmt --check` and wasm32 clippy clean.
- **Acceptance check 7: partly done.** `/styleguide` screenshotted
  headless (Chrome) from the user's running `trunk serve`, which had
  rebuilt with this change: the vocabulary row and the three sample rows
  (spoken override, pending, editor open) render correctly in light and
  dark. The live flow (edit, batch, regenerate, rename) was **not** run:
  the user's running `bin` predates this change and was not restarted.
