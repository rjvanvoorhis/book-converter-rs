# Plan 017 — Append new chapters of an updating story to a finished audiobook (backend)

Status: ready for implementation
Planned by: strong-model session, 2026-11-30.
Supersedes `docs/plans/006-append-chapters.md`, which was never implemented
and no longer matches the code. The web UI for this is plan 018; do not
start it here. **Plan 019 (`019-library-truth.md`) is implemented first.**
After it, `LibraryPublisher` has a sixth method (`present`), `upload` waits
until the server lists the audio, and every `wiremock` Audiobookshelf that
a publish runs against needs the item-list mock 019 added to
`http_smoke.rs`. This plan's finalize step deliberately does **not** call
`present`: it acts on the recorded entry and the file, and fails clearly if
the file isn't there.

## Context / why

Some books are fan works still being written ("War Games" is 51 chapters and
counting). Finalizing a transcript deletes its clips and makes the m4b the
only copy of the audio (`docs/architecture.md`, "Finalizing ends editing"),
and publishing then moves that m4b into the audiobook library
("The audiobook library is the permanent home of a finished m4b"). So today
the only way to get a new chapter into a book is to extract it again as a
new book and regenerate all 59 hours.

This round lets the user re-import an updated copy of the story into the
existing book, narrate just what is new, and finalize again, which
**appends** to the existing m4b without re-encoding the audio already in it.

### Decisions already made with the user (do not revisit)

1. **Input is a re-import of the full updated story**, lined up against the
   book's existing chapters.
2. **An earlier chapter whose text changed is ignored but reported.** Audio
   already in the m4b is final.
3. **Appended chapters inherit the original generation's settings**: engine,
   narrator voice, pronunciation dicts, narration mode.
4. **(2026-11-30) A book whose m4b is in the library is brought home
   first.** Finalizing copies the library's m4b back to its local path
   (`LibraryPublisher::retrieve` to `FinalizedAudio::path`), appends locally,
   then takes the old copy out of the library. The user sends the finished
   book to the library again with the existing "Send to library" action.
   Nothing ever appends in place on the network share.

### Decisions made in this plan (flagged to the user in the hand-off)

5. **Kept chapters stay exactly as they are in the book** (title, text,
   marks). Only the tail is replaced. Plan 006 replaced the whole book with
   the new source's text. That would now overwrite chapter renames
   (`RenameChapter`, plan 014), leave a kept chapter's text different from
   what its audio says, and has no meaning for front matter that lines up
   with nothing in the new source. It also keeps attribution spans in kept
   chapters valid.
6. **An update can be previewed.** `update_book` takes `dry_run`; a dry run
   reports what would happen and saves nothing. Applying trims transcripts,
   which can't be undone, and the matching rule is a heuristic.
7. **A transcript's voicing is optional and inferred when absent**, instead
   of a new required argument to `Transcript::new` (66 call sites).

### Findings that shaped the design (verified 2026-11-30; do not rediscover)

- **The old source format is gone.** AO3 now offers HTML downloads only
  (`docs/architecture.md`, "AO3 HTML downloads are a source of their own").
  Of the 19 books in `forge-out/forge.db`, 17 came from epubs. Their chapter
  lists look like this (titles, read from the db):

  | Shape | Chapters |
  |---|---|
  | AO3 epub, older | `Title page, Chapter 1, …, Chapter 48, Notes, Work details` (War Games) |
  | AO3 epub, newer | `Preface, Chapter 1: …, …, Afterword` |
  | FanFicFare epub | `Title page, <book title>, Chapter 1, …` |
  | AO3 HTML | `Summary, Chapter 1: …, …` (no end matter; `Summary` is absent if the work has none) |

  Chapter titles agree across formats (`Chapter 1`, `Chapter 1: Prologue`).
  Chapter **bodies never agree across formats**: the epub bodies include
  chapter notes that the AO3 HTML extractor drops. Front matter differs in
  both title and body. So plan 006's rule ("walk from position 0 while title
  or body is equal, stop at the first mismatch") refuses War Games outright
  (`Title page` vs `Summary`), and any single retitled chapter would have
  dropped everything after it. The rule in Step 2 replaces it.
- **Every existing m4b has the layout `adapter-media`'s `mp4.rs` writes.**
  Checked on the local file and three in `Y:/fic-library` (War Games among
  them): `ftyp`, `free` (8 bytes), `mdat` (32-bit size), `moov` last; one
  `soun` track with a per-frame `stsz` and `stco`; one `text` track,
  `mdhd` timescale 1000, one `stts` entry per chapter; `udta/chpl`; every
  `elst` has `media_time` 0 (no priming offset). War Games: 5,009,598
  frames, 1,860 chunks, 51 chapters, `moov` 20 MB. Its audio track's `mdhd`
  is version 1 (more than 2^32 samples).
- Chapter starts in the text track are `floor(frame * 1024 * 1000 / rate)`
  ms (`mp4.rs`, `moov`'s `to_ms`), so a chapter's start frame is recovered
  exactly as `ceil(ms * rate / (1000 * 1024))`.
- `chpl` holds at most 255 chapters and truncates titles to 255 bytes. Read
  chapter **starts** from the text track; read no titles from the file (they
  come from the book).
- `M4bSpec::build` makes one mark per run of consecutive segments with the
  same chapter and the writer writes one file chapter per mark, so the m4b's
  chapter `k` is the transcript's `k`-th chapter run. Every book chapter
  yields at least one segment, so runs and book chapters line up `0..n`.
- War Games' existing audio is ~128 kbit/s and new parts are encoded at
  48 kbit/s. Both are AAC-LC, 24 kHz, mono, so they have the same
  `AudioFormat` and share one track. Do not treat the bitrate difference as
  an error.
- `gather_context` (`generate_audiobook.rs:91`) sets `content_hash` to the
  attribution's own hash, so an attribution never looks stale. This round
  changes a book's chapters in place, so an attribution left over from
  before an update could index the wrong bodies, and
  `segmentation::segment` slices `body[span.range]` (a panic). Hence:
  applying an update to a book that has an attribution **re-runs speaker
  detection** on the updated book before saving anything, and extending a
  cast transcript re-validates its attribution with `Attribution::new`.
- A transcript records `engine` and `dicts` but not the narrator voice or
  narration mode. All 19 stored transcripts are narrator-only, one voice.
- `Transcript`'s `finalized: bool` becomes a **sealed prefix length**: the
  first `sealed` segments are in the m4b and have no clips. Fully sealed =
  finalized. The boundary is always a chapter boundary.
- Job results (`adapter-http`'s `JobResults`, `state.rs:59`) are in-memory
  links. The update report must reach the UI, so `JobResults` gains an
  in-memory JSON report per job. Losing it on restart is fine.
- **Windows file locking.** The write path renames a scratch file over the
  destination, and in append mode the destination is also the file being
  read. The base file handle must be closed before the rename, and a rename
  that fails with `PermissionDenied` must name the file.
- `RunFinalizeAudiobook::new` is called in 12 places: 10 in its own file
  (tests and doctest), `adapter-http/src/routes/jobs.rs:668`, and
  `bin/tests/smoke.rs:261`.

## Files to touch (and nothing else)

| Path | Crate / layer | Change |
|---|---|---|
| `crates/domain/src/transcript.rs` | domain | `Voicing`; sealed prefix; `seal_through`; `truncate_from_chapter`; `append`; accessors |
| `crates/domain/src/regeneration.rs` | domain | `RegenerateProblem::Finalized` → `Sealed(SegmentId)` per target |
| `crates/domain/src/m4b.rs` | domain | `M4bSpec::tail` |
| `crates/domain/src/book.rs` | domain | `ChapterDiff`, `diff_chapters`, `Book::replace_tail` |
| `crates/domain/src/job.rs` | domain | `JobKind::UpdateBook`, `JobKind::ExtendTranscript` |
| `crates/app/src/ports/media.rs` | app | `M4bBase`; `M4bWriter::append` (+ `&T` forwarder) |
| `crates/app/src/ports/jobs.rs` | app | `enqueue_update_book`, `enqueue_extend_transcript` (+ forwarders) |
| `crates/app/src/testing.rs` | app | `InMemoryJobQueue` (2 methods + observers); `FakeM4bWriter::append` + `last_append` |
| `crates/app/src/use_cases/jobs/mod.rs` | app | `pub mod update_book;` |
| `crates/app/src/use_cases/jobs/update_book.rs` | app | **new**: `StartUpdateBook`, `RunUpdateBook`, `BookUpdateReport` |
| `crates/app/src/use_cases/jobs/extract_book.rs` | app | extract `pub(crate) fn canonical_chapters` |
| `crates/app/src/use_cases/jobs/extract_speakers.rs` | app | extract `pub(crate) fn attribution_from_detection` |
| `crates/app/src/use_cases/jobs/generate_audiobook.rs` | app | record `Voicing`; `StartExtendTranscript`; `RunGenerateAudiobook::extend`; `render_segments` id offset |
| `crates/app/src/use_cases/jobs/finalize_audiobook.rs` | app | append mode; bring library audio home; two new generics |
| `crates/app/src/use_cases/jobs/analyze_segments.rs` | app | analyze unsealed segments only |
| `crates/adapter-media/src/mp4.rs` | adapter | base-audio copy; `ChapterStart`; `Audio::take_frames` |
| `crates/adapter-media/src/mp4_read.rs` | adapter | **new**: read an m4b's frame table and chapter starts |
| `crates/adapter-media/src/lib.rs` | adapter | `mod mp4_read;`; `append`; shared `build`; `DestinationInUse`; docs |
| `crates/adapter-media/tests/finalize.rs` | adapter | one new integration test |
| `crates/adapter-store/src/transcript.rs` | adapter | persist `voicing` + `sealed` |
| `crates/adapter-store/src/job.rs` | adapter | two `JobKindRow` variants |
| `crates/adapter-store/src/queue.rs`, `tests/queue.rs` | adapter | two queue methods |
| `crates/adapter-store/tests/transcript.rs` | adapter | round-trip assertions; one new test |
| `crates/adapter-http/src/dynports.rs` | adapter | `DynM4bWriter::append_m4b` + handle |
| `crates/adapter-http/src/state.rs` | adapter | `JobResults` reports |
| `crates/adapter-http/src/routes/jobs.rs` | adapter | two request kinds, dispatch, error maps, `report` on `JobDto`, finalize wiring |
| `crates/adapter-http/src/routes/audit.rs`, `routes/library.rs` | adapter | `sealed_segments`, `chapters` on the transcript DTOs |
| `crates/bin/tests/smoke.rs` | bin (test) | the one `RunFinalizeAudiobook::new` call gains two arguments; nothing else |
| `crates/bin/tests/http_smoke.rs` | bin (test) | multi-chapter fixture helper; one new test |
| `docs/architecture.md` | docs | Decisions entry; amendments listed in Step 12 |
| `docs/plans/006-append-chapters.md` | docs | already marked superseded; leave it |

**Must NOT be modified:** `crates/bin/src/**`; `crates/adapter-extract`,
`crates/adapter-speakers`, `crates/adapter-tts-pockettts`,
`crates/adapter-audiobookshelf`; `crates/adapter-media/src/{adts,plan}.rs`
and `src/analysis/**`; `crates/adapter-store/src/{overview,book,store}.rs`;
`crates/app/src/ports/{engine,persistence,system,extraction,library}.rs`;
`crates/app/src/use_cases/jobs/{publish_audiobook,regenerate_segments}.rs`
and `use_cases/{audit,library,library_import}.rs` beyond a compile fix
forced by a renamed error variant; `crates/domain/src/publication.rs`;
`crates/adapter-http/src/{lib,hal,error,parse}.rs` and route modules not
listed; every `Cargo.toml`; `scripts/`; **everything under `web/`** (plan
018).

**New port methods (approved):** `M4bWriter::append`,
`JobQueue::enqueue_update_book`, `JobQueue::enqueue_extend_transcript`.
**New ports:** none. **New dependency edges:** none. **New external
crates:** none. `RunFinalizeAudiobook` starts using the existing
`LibraryEntryRepository` and `LibraryPublisher` ports. If you find you need
anything else, stop and report.

## Steps

Before changing anything, record the baseline:
`cargo test --workspace 2>&1 | grep -E "^test result|Running|Doc-tests"`.
You will report counts against it (Acceptance check 1).

Work one layer at a time and get `cargo test -p <crate>` green before moving
on. State which layer each change touches.

### Step 1 — `domain`: `Transcript` gains voicing and a sealed prefix

In `crates/domain/src/transcript.rs`. **`Transcript::new` and
`Transcript::from_stored` keep their signatures.**

```rust
use crate::{casting::UncastPolicy, generation::{GenerateParams, Narration}};

/// The voice settings a transcript was generated with, so anything added to
/// it later sounds the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Voicing {
    /// The narrator's voice.
    pub narrator: VoiceId,
    /// How non-narrator speakers were voiced (the *effective* narration,
    /// after `plan_generation`'s narrator-only fallback).
    pub narration: Narration,
}

impl Voicing {
    /// Narrator-only voicing with `narrator`.
    #[must_use]
    pub const fn narrator_only(narrator: VoiceId) -> Self { ... }
}
```

`Transcript`'s fields: replace `finalized: bool` with `sealed: usize`, add
`voicing: Option<Voicing>`. `new` sets `sealed: 0, voicing: None`.

New and changed methods:

```rust
pub fn with_voicing(mut self, voicing: Voicing) -> Self   // #[must_use]
pub const fn recorded_voicing(&self) -> Option<&Voicing>  // what was stored; for adapters
pub fn voicing(&self) -> Voicing                          // recorded, else inferred
pub fn generate_params(&self) -> GenerateParams           // { book, engine, narrator, dicts, narration } from voicing()
pub const fn sealed_len(&self) -> usize
pub fn is_finalized(&self) -> bool                        // sealed == segments.len()  (no longer const)
pub fn is_sealed(&self, id: SegmentId) -> bool            // index < sealed
pub fn sealed_chapters(&self) -> usize                    // chapter runs in segments[..sealed]
pub fn next_chapter(&self) -> ChapterIdx                  // last segment's chapter + 1
pub fn mark_finalized(&mut self)                          // sealed = len (kept; same name)
pub fn seal_through(&mut self, count: usize) -> Result<(), TranscriptError>
pub fn truncate_from_chapter(&mut self, chapter: ChapterIdx) -> Result<Vec<Segment>, TranscriptError>
pub fn append(&mut self, segments: Vec<Segment>) -> Result<(), TranscriptError>
```

`voicing()` inference when nothing is recorded (document it as covering
transcripts saved before voicing was recorded): `narrator` is the voice of
the first segment whose speaker is `SpeakerRef::Narrator`, else segment 0's
voice; `narration` is `NarratorOnly` if every segment's speaker is
`Narrator`, else `Cast { uncast: UncastPolicy::UseNarrator }` (the only
choice that can't fail a later extension).

`TranscriptError`: **remove** `Finalized`; add

```rust
/// The segment's audio is already sealed into the m4b and can't change.
#[error("segment {0} is already in the finished audiobook and can no longer be edited")]
Sealed(SegmentId),
/// `seal_through`'s count is past the end of the transcript.
#[error("cannot seal {count} segments of a {len}-segment transcript")]
SealOutOfRange { count: usize, len: usize },
/// `seal_through`'s count is below the current sealed count.
#[error("cannot unseal: {sealed} segments are sealed, {requested} requested")]
CannotUnseal { sealed: usize, requested: usize },
/// `seal_through`'s count would split a chapter.
#[error("sealing {0} segments would split a chapter")]
SealMidChapter(usize),
/// `truncate_from_chapter` would remove every segment.
#[error("truncating would leave the transcript empty")]
WouldBeEmpty,
```

Behaviour:

- Move `new`'s per-segment loop into a private
  `fn check_segments(segments: &[Segment], offset: usize, prev: Option<ChapterIdx>) -> Result<(), TranscriptError>`
  (ids must equal `offset + i`, with `IdMismatch { index: offset + i, .. }`;
  chapter order against `prev` then each other; zero duration; marks fit;
  blank `spoken`). `new` calls it with `(.., 0, None)`. `append` reuses it.
- `replace_render`: resolve the index first (`UnknownSegment` wins), then
  `Sealed(id)` if the index is below `sealed`, then `ZeroDuration`, then
  `EmptySpoken`. `self` unchanged on error.
- `mark_finalized` and `seal_through` never bump `revision` (sealing changes
  no audio, so a `FinalizedAudio` made just before stays current).
- `seal_through(count)`: `SealOutOfRange` if `count > len`; `CannotUnseal`
  if `count < sealed`; `SealMidChapter(count)` if `0 < count < len` and
  `segments[count].chapter == segments[count - 1].chapter`; else
  `sealed = count`.
- `truncate_from_chapter(c)`: find the first index whose `chapter >= c`
  (segments are chapter-ordered). None found: `Ok(vec![])`, no revision
  bump. Index `0`: `Err(WouldBeEmpty)`, unchanged. Otherwise split off and
  return the tail, `sealed = sealed.min(len)`, `revision += 1`.
- `append(segments)`: validate everything before mutating. `Empty` if the
  vec is empty; then `check_segments(&segments, self.len, Some(last chapter))`;
  then `ChapterOrder(first.id)` if the first appended segment's chapter is
  not **strictly greater** than the current last segment's (appending never
  continues a chapter, which keeps the sealed boundary on a chapter
  boundary). On success extend, `revision += 1`, `sealed` unchanged.
- `sealed_chapters`: count the indices `i < sealed` where `i == 0` or
  `segments[i].chapter != segments[i - 1].chapter`.

Doctests (style: `?` + `Ok::<(), E>(())`, see memory/skill `testing-patterns`):

- Update `mark_finalized`'s doctest: the refused edit is now
  `Err(TranscriptError::Sealed(SegmentId::new(0)))`.
- `Voicing` (on the struct): a transcript built with
  `.with_voicing(Voicing { narrator, narration: Cast { uncast: Reject } })`
  returns it from `voicing()` and `generate_params()`; one built without
  infers `narrator_only(<segment voice>)`; one with a `Character` segment
  and no recorded voicing infers `Cast { uncast: UseNarrator }`.
- `seal_through`: success at a chapter boundary; `SealMidChapter`;
  `CannotUnseal`; `SealOutOfRange`; `replace_render` gives `Sealed` on a
  sealed segment while an unsealed one still works; `sealed_chapters`.
- `truncate_from_chapter`: removes and returns a tail, clamps `sealed`,
  bumps revision; `WouldBeEmpty`; a chapter past the end returns `vec![]`.
- `append`: success (revision +1, `sealed_len` unchanged, not finalized
  afterwards); `ChapterOrder` when continuing the last chapter;
  `IdMismatch`.

Update `TranscriptError`'s doc line to "Errors returned by `Transcript`'s
constructors and mutators."

### Step 2 — `domain`: regeneration, `M4bSpec::tail`, chapter diff, `JobKind`

**`regeneration.rs`**: delete `RegenerateProblem::Finalized` and the
whole-transcript early return. `NoSegments` is still checked first. Inside
the per-target loop, a segment that exists but `transcript.is_sealed(id)`
pushes `RegenerateProblem::Sealed(id)`
(`#[error("segment {0} is already in the finished audiobook and can no longer be edited")]`)
and `continue`s. Update the `# Errors` list and the doctest's finalized
case: `mark_finalized()` then two targets gives two `Sealed` problems.

**`m4b.rs`**:

```rust
/// The marks from `from` onward, shifted so mark `from` starts at zero: the
/// spec for audio appended after the first `from` chapters. Tags are kept.
/// Empty when `from >= self.chapters().len()`.
#[must_use]
pub fn tail(&self, from: usize) -> Self
```

Extend `M4bSpec`'s existing doctest (don't add a second): `spec.tail(1)`
has one mark with `(start, end) == (0, 2000)` and the same title and idx;
`spec.tail(5)` is empty.

**`book.rs`**:

```rust
/// How an updated chapter list lines up with a book's current one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterDiff {
    /// How many of the old chapters stay: `old[..kept]`.
    pub kept: usize,
    /// Where the chapters to add start in the new list: `new[added_from..]`.
    pub added_from: usize,
    /// The kept old chapters (indices into `old`) whose counterpart in the
    /// new list differs in title or body.
    pub edited: Vec<usize>,
}

/// Lines `new` up against `old`. `None` if they share no leading chapter.
#[must_use]
pub fn diff_chapters(old: &[Chapter], new: &[Chapter]) -> Option<ChapterDiff>
```

The rule (put it in the doc comment, with the reason for each half):

1. Two chapters *correspond* if their titles are equal **or** their bodies
   are equal. (Two untitled chapters therefore always correspond.)
2. **Anchor.** Front matter differs between sources, so the lists may be
   offset. Find the first pair `(i, j)` with `i < 3`, `j < 3` (a private
   `const FRONT_MATTER: usize = 3`), both in range, where `old[i]`
   corresponds to `new[j]`, trying pairs in order of increasing `i + j`,
   then increasing `i`. No such pair: `None`.
3. **Walk.** Let `span = min(old.len() - i, new.len() - j)`. Let `last` be
   the **largest** `k < span` where `old[i + k]` corresponds to
   `new[j + k]` (`k = 0` always does). Positions before `last` that don't
   correspond are still kept: across sources bodies never match, so one
   retitled chapter must not drop everything after it.
4. `kept = i + last + 1`, `added_from = j + last + 1`. `edited` is every
   `i + k` for `k in 0..=last` whose pair differs in title or in body.

Document that comparison is exact and expects canonicalized text, and the
known blind spot: a chapter inserted mid-book among chapters titled only
`Chapter N` is invisible (every title still lines up).

One doctest covering:
- cross-source: old `[Title page, Chapter 1, Chapter 2, Notes, Work details]`,
  new `[Summary, Chapter 1, Chapter 2, Chapter 3]` with every body different
  → `kept: 3, added_from: 3, edited: vec![1, 2]`;
- same-source append: old `[Summary, Chapter 1]`, new the same two plus
  `Chapter 2`, bodies equal → `kept: 2, added_from: 2, edited: vec![]`;
- a retitled middle chapter with a different body is kept and listed as
  edited (old `[A, B, C]`, new `[A, B2, C, D]`);
- nothing in common → `None`.

```rust
/// Keeps the first `kept` chapters exactly as they are and replaces the
/// rest with `added`.
///
/// # Errors
/// [`BookError::UnknownChapter`] if `kept` is past the end;
/// [`BookError::NoChapters`] if nothing would be left. Unchanged on error.
pub fn replace_tail(&mut self, kept: usize, added: Vec<Chapter>) -> Result<(), BookError>
```

Doctest: success (kept chapters untouched, tail replaced), both errors.

**`job.rs`**: add at the end of `JobKind`: `UpdateBook` ("Re-imports a
book's source and lines its chapters up with the old ones.") and
`ExtendTranscript` ("Narrates a book's chapters a transcript doesn't cover
yet."). Fix any exhaustive match the compiler then reports.

Run `cargo test -p domain`.

### Step 3 — `app`: ports and fakes

**`ports/media.rs`**:

```rust
/// An existing m4b to build on: its first `chapters` chapters stay exactly
/// as they are, and everything after them is replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M4bBase {
    /// A handle this machine can read as a file, normally
    /// `FinalizedAudio::path`.
    pub handle: String,
    /// How many of its leading chapters to keep.
    pub chapters: usize,
}
```

and on `M4bWriter`:

```rust
/// Like [`Self::write`], but keeps `base`'s first `base.chapters` chapters
/// (copied, not re-encoded) and appends `clips` after them. `spec` covers
/// the whole transcript: its first `base.chapters` marks are the kept
/// chapters (their titles are used; their positions come from the file),
/// and `clips` begin exactly at mark `base.chapters`. `clips` may be empty,
/// which just cuts the file after the kept chapters. Reports progress and
/// honors `MuxControl::Stop` as `write` does.
///
/// # Errors
/// [`M4bWriterError`] if the base can't be read, has fewer than
/// `base.chapters` chapters, its audio format differs from the new clips',
/// or anything `write` can fail on.
fn append(
    &self,
    transcript: TranscriptId,
    base: &M4bBase,
    spec: &M4bSpec,
    clips: &[MuxClip],
    progress: &dyn MuxProgress,
) -> impl Future<Output = Result<Option<String>, M4bWriterError>> + Send;
```

Add `append` to the `impl<T: M4bWriter + Sync> M4bWriter for &T` forwarder
(`media.rs:251`), in the same shape as its `write`.

**`ports/jobs.rs`**: after `enqueue_publish_audiobook`, add

```rust
fn enqueue_update_book(&self, job: JobId, book: BookId, source: ExtractionSource, dry_run: bool) -> ...
fn enqueue_extend_transcript(&self, job: JobId, transcript: TranscriptId) -> ...
```

with docs and forwarders in the existing style; add both to the trait doc's
list.

**`testing.rs`**:
- `InMemoryJobQueue`: fields
  `update_book: Mutex<BTreeMap<JobId, (BookId, ExtractionSource, bool)>>` and
  `extend_transcript: Mutex<BTreeMap<JobId, TranscriptId>>`, both methods
  (with the `take_failure` check), observers
  `update_book_params(id) -> Option<(BookId, ExtractionSource, bool)>` and
  `extend_transcript_transcript(id) -> Option<TranscriptId>`.
- `FakeM4bWriter::append`: same progress and failure behaviour as `write`;
  stores `(transcript, base.clone(), handles)` in a new `last_append`
  field; observer `last_append() -> Option<(TranscriptId, M4bBase, Vec<String>)>`;
  returns `Ok(Some(format!("m4b://{transcript}")))`. It does **not** set
  `last_write`.

### Step 4 — `app`: shared helpers

**`extract_book.rs`**: move the chapter-canonicalizing closure in
`extract_and_save` into

```rust
pub(crate) fn canonical_chapters<E>(extracted: Vec<ExtractedChapter>) -> Result<Vec<Chapter>, E>
where
    E: From<MarkupError> + From<ChapterError>,
```

and call it from `extract_and_save` with `E = RunExtractBookError`. Generic
on purpose: `RunExtractBookError` reports a bad mark as `Markup`, not
`Chapter`, and an existing test depends on that. Behaviour unchanged.

**`extract_speakers.rs`**: move the spans → `Attribution` block in
`detect_and_save` into

```rust
pub(crate) fn attribution_from_detection(book: &Book, detected: DetectedAttribution)
    -> Result<Attribution, AttributionError>
```

and call it from `detect_and_save`. Behaviour unchanged.

### Step 5 — `app`: `UpdateBook`

New `crates/app/src/use_cases/jobs/update_book.rs` (add `pub mod
update_book;` to `jobs/mod.rs`). The module doc states: the matching rule
lives in `domain::book::diff_chapters`; kept chapters are left exactly as
they are; what's dropped and added; earlier edits are only reported; a book
with an attribution gets speaker detection re-run; a dry run saves nothing.

```rust
/// One chapter named in a [`BookUpdateReport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterSummary {
    /// Its position in the book: after the update for `edited` and `added`,
    /// before it for `dropped`.
    pub index: ChapterIdx,
    pub title: Option<String>,
}

/// What an update changes, for the user to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookUpdateReport {
    pub book: BookId,
    /// `false` for a dry run: nothing was saved.
    pub applied: bool,
    /// How many leading chapters stay as they are.
    pub kept: usize,
    /// Kept chapters that differ from the new source (titles as the book has them).
    pub edited: Vec<ChapterSummary>,
    /// Old chapters after the kept ones; their segments leave every transcript.
    pub dropped: Vec<ChapterSummary>,
    /// New chapters placed after the kept ones.
    pub added: Vec<ChapterSummary>,
    /// How many of the book's transcripts lose segments (counted in a dry run too).
    pub transcripts_trimmed: usize,
}
```

**`StartUpdateBook<B, J, Q, I>`**, `new(books, jobs, queue, ids)`,
`run(book: BookId, source: ExtractionSource, dry_run: bool) -> Result<JobId, StartUpdateBookError>`:
`BookNotFound(BookId)` if the book doesn't exist (nothing persisted), else
mint the id, save `Job::new(id, JobKind::UpdateBook)`, `enqueue_update_book`.
Errors: `BookNotFound`, `Books`, `Jobs`, `Queue`.

**`RunUpdateBook<E, B, T, V, A, D, L, J>`** over `BookExtractor`,
`BookRepository`, `TranscriptRepository`, `ReviewRepository`,
`AttributionRepository`, `SpeakerDetector`, `ClipStore`, `JobRepository`;
`new(extractor, books, transcripts, reviews, attributions, detector, clips, jobs)`
with `#[allow(clippy::too_many_arguments)]`.

`run(job_id, book, source, dry_run) -> Result<BookUpdateReport, RunUpdateBookError>`
has `RunExtractBook::run`'s shape exactly (start → inner → succeed/fail →
save → return). The inner `update`, **in this order** (the order is what
keeps a crash from leaving a transcript pointing at text the book no longer
has):

1. `old = books.get(book)` → `BookNotFound`.
2. `extracted = extractor.extract(&source)`;
   `chapters: Vec<Chapter> = canonical_chapters(extracted.chapters)?`.
3. `diff = diff_chapters(old.chapters(), &chapters).ok_or(NothingInCommon(book))?`.
4. `added = chapters.split_off(diff.added_from)` (the rest of `chapters` is
   discarded). `kept = ChapterIdx::new(u32::try_from(diff.kept).expect("a book has far fewer than u32::MAX chapters"))`.
5. `found = transcripts.find_by_book(book)`. Build the report: `edited`
   from `diff.edited` with the **old** chapters' titles; `dropped` = old
   chapters `[diff.kept..]`; `added` with indices `diff.kept + n`;
   `transcripts_trimmed` = how many of `found` have a segment with
   `chapter >= kept`; `applied = !dry_run`.
6. If `dry_run`, or if `dropped` and `added` are both empty, return the
   report now. Nothing has been saved.
7. `new_book = old.clone(); new_book.replace_tail(diff.kept, added)?`. The
   title, author and source stay the old book's.
8. `attribution = match attributions.get(book).await? { Some(_) => Some(attribution_from_detection(&new_book, detector.detect(&new_book).await?)?), None => None }`.
   Before anything is saved.
9. For each `t` in `found`: `old_sealed = t.sealed_len()`;
   `removed = t.truncate_from_chapter(kept)?`. If `removed` is non-empty:
   save `t`; for each removed segment with `id >= old_sealed`,
   `let _ = clips.delete(seg.render.clip).await;` (best-effort, as finalize
   does); then if `reviews.get(t.id())` is `Some(r)`, keep only entries
   whose segment id is below `t.segments().len()`; if any were dropped,
   save `Review::from_stored(..)` with the rest, or `reviews.delete(t.id())`
   if none remain. (Read `domain/src/review.rs:134` for `from_stored`'s
   exact signature.)
10. `books.save(&new_book)`; then save `attribution` if `Some`.

Errors (`thiserror`; `#[from]` where the source is a port or domain error):
`JobNotFound`, `BookNotFound`, `NothingInCommon(BookId)` ("the new source
shares no leading chapter with book {0}; extract it as a new book
instead"), `Transition`, `Jobs`, `Extractor`, `Detector`, `Chapter`,
`Markup`, `Book`, `Attribution(AttributionError)`,
`Transcript(TranscriptError)`, `Books`, `Transcripts`, `Reviews`,
`Attributions`.

Doctests: `StartUpdateBook::run` (queued job of kind `UpdateBook`; queue
holds `(book, source, dry_run)`); `RunUpdateBook::run` (a finalized
3-segment transcript over `[Title page, Chapter 1, Notes]`, re-imported from
`[Summary, Chapter 1 (other body), Chapter 2]`: report `kept: 2`, edited
`[Chapter 1]`, dropped `[Notes]`, added `[Chapter 2]`,
`transcripts_trimmed: 1`; the book has 3 chapters under the same id, chapter
0 is still `Title page` and chapter 1 still has its **old** body; the
transcript has 2 segments and `is_finalized()`; job `Succeeded`).

`#[cfg(test)]` tests:

| Test | Asserts |
|---|---|
| `start_fails_for_an_unknown_book` | `BookNotFound`; `jobs.list()` empty |
| `run_job_not_found` | `JobNotFound` |
| `run_refuses_a_source_with_nothing_in_common` | `NothingInCommon`; book unchanged; job `Failed` |
| `a_dry_run_reports_and_saves_nothing` | report has `applied: false` and the same lists as an applied run; book, transcript and attribution unchanged; job `Succeeded` |
| `run_prunes_reviews_of_removed_segments` | entries for ids ≥ new length gone, earlier ones kept |
| `run_deletes_clips_only_of_removed_unsealed_segments` | unfinalized transcript: a removed segment's clip is gone, kept segments' clips remain |
| `run_redetects_speakers_when_the_book_had_an_attribution` | seeded attribution replaced by one with the `FakeSpeakerDetector`'s hash |
| `run_leaves_attributions_alone_when_there_were_none` | `attributions.get` still `None` |

### Step 6 — `app`: `ExtendTranscript` (in `generate_audiobook.rs`)

1. `generate` builds the transcript with
   `Transcript::new(..)?.with_voicing(Voicing { narrator: plan.narrator().clone(), narration: *plan.narration() })`.
2. `render_segments` gains a `first_id: usize` parameter;
   `SegmentId::new(u32::try_from(first_id + index).expect(..same message..))`.
   `generate` passes `0`.
3. Add `RunGenerateAudiobookError` variants
   `TranscriptNotFound(TranscriptId)` ("no such transcript: {0}"),
   `NothingToAppend(TranscriptId)` ("transcript {0} already covers every
   chapter of its book"), `TranscriptChanged(TranscriptId)` ("transcript {0}
   changed while new chapters were being narrated"), and
   `Attribution(#[from] AttributionError)`.
4. **`StartExtendTranscript<T, B, J, Q, I>`**,
   `new(transcripts, books, jobs, queue, ids)`,
   `run(transcript) -> Result<JobId, StartExtendTranscriptError>`: fetch the
   transcript (`TranscriptNotFound`), its book (`BookNotFound`),
   `NothingToAppend` if
   `usize::try_from(t.next_chapter().get()).unwrap_or(usize::MAX) >= book.chapters().len()`,
   then save `Job::new(id, JobKind::ExtendTranscript)` and
   `enqueue_extend_transcript`. Nothing is persisted on error. Errors: those
   three plus `Transcripts`, `Books`, `Jobs`, `Queue`.
5. **`RunGenerateAudiobook::extend(&self, job_id, transcript: TranscriptId) -> Result<Option<usize>, RunGenerateAudiobookError>`**:
   `run`'s shape (start → inner → `Ok(None)` leaves the job, `Ok(Some(_))`
   succeeds, `Err` fails). Returns how many segments were appended. Inner:

```rust
let transcript = self.transcripts.get(id).await?.ok_or(TranscriptNotFound(id))?;
let mut params = transcript.generate_params();
let (book, mut ctx) = gather_context(&params, &self.books, &self.attributions,
    &self.castings, &self.speakers, &self.dicts, &self.engines, &self.voices).await?;
// A dict deleted since generation is skipped, as RegenerateSegments does.
params.dicts.retain(|d| ctx.dicts.contains_key(d));

let first_new = transcript.next_chapter();
if usize::try_from(first_new.get()).unwrap_or(usize::MAX) >= book.chapters().len() {
    return Err(NothingToAppend(id));
}

let attribution = match params.narration {
    Narration::Cast { .. } => {
        let full = ctx.attribution.as_ref().ok_or(AttributionMissing(book.id()))?;
        let spans = full.spans().iter().filter(|s| s.chapter >= first_new).cloned().collect();
        // Re-validated against the book's current chapters: an attribution
        // that no longer fits them errors here instead of panicking in `segment`.
        let restricted = Attribution::new(book.id(), book.chapters(), full.content_hash().clone(), spans)?;
        ctx.content_hash = restricted.content_hash().clone();
        ctx.attribution = Some(restricted.clone());
        restricted
    }
    Narration::NarratorOnly => narrator_only_attribution(&book),
};

let plan = generation::plan_generation(&params, &ctx).map_err(Plan)?;
let drafts: Vec<_> = segment(&book, &attribution, self.limits)
    .into_iter().filter(|d| d.chapter >= first_new).collect();
// total / advance_progress(0, total) / engine lookup / prepare_segments,
// exactly as `generate` does, then:
let Some(segments) = self.render_segments(job, job_id, &engine, prepared, total,
    transcript.segments().len()).await? else { return Ok(None) };

let mut current = self.transcripts.get(id).await?.ok_or(TranscriptNotFound(id))?;
if current.revision() != transcript.revision() {
    return Err(TranscriptChanged(id));
}
let appended = segments.len();
current.append(segments)?;
self.transcripts.save(&current).await?;
Ok(Some(appended))
```

Restricting the attribution to the new chapters matters for
`plan_generation` too: it validates every span's label, and a label
detected in an old chapter that nobody cast must not block narrating the
new ones.

Update the module doc's first paragraph to mention extension.

Doctests: `StartExtendTranscript::run`; `RunGenerateAudiobook::extend` (book
of 2 chapters; transcript covering chapter 0 only, fully sealed, recorded
voicing `narrator_only(en-US-Jenny)`; afterwards 2 segments, segment 1 is
chapter 1 with id 1 and voice `en-US-Jenny`, `sealed_len()` still 1,
revision up by 1).

| Test | Asserts |
|---|---|
| `start_extend_refuses_when_nothing_is_missing` | `NothingToAppend`; `jobs.list()` empty |
| `extend_skips_dicts_deleted_since_generation` | transcript lists an absent dict id; job succeeds |
| `extend_requires_an_attribution_for_a_cast_transcript` | recorded voicing `Cast`, no attribution → `AttributionMissing`; job `Failed`; transcript unchanged |
| `extend_only_validates_labels_in_new_chapters` | cast transcript; attribution has an unresolvable label in chapter 0 and a resolvable, cast one in chapter 1 → succeeds; the new segment has the cast voice |

### Step 7 — `app`: finalize appends and brings library audio home; analyze skips sealed segments

**`finalize_audiobook.rs`.** `RunFinalizeAudiobook` gains two generics:
`E: LibraryEntryRepository` and `P: LibraryPublisher`, fields
`entries: E`, `publisher: Option<P>`, and
`new(transcripts, books, clips, writer, audio, jobs, entries, publisher: Option<P>)`
(add `#[allow(clippy::too_many_arguments)]`). `LocateFinalizedAudio`
(`use_cases/audit.rs:434`) is the precedent for `Option<P>`.

New error variants:

```rust
/// Segments are in a finished audiobook that no longer has a record.
#[error("transcript {0} has segments in a finished audiobook that no longer exists, so it can't be rebuilt")]
SealedAudioMissing(TranscriptId),
/// The audio to build on is in the library, and no library is configured.
#[error("the finished audio of transcript {0} is in the audiobook library, and no library is configured")]
NoLibraryConfigured(TranscriptId),
/// The audio is in the library and has no local path to come back to.
#[error("the finished audio of transcript {0} exists only in the library and can't be brought back")]
LibraryAudioNotRestorable(TranscriptId),
#[error(transparent)] Entries(#[from] LibraryEntryRepositoryError),
#[error(transparent)] Publisher(#[from] LibraryPublisherError),
```

`finalize` becomes:

```rust
let transcript = ...;                          // as now
let book = ...;                                // as now (move it above the check below)
let existing = self.audio.get(transcript_id).await?;
if transcript.is_finalized() && existing.as_ref().is_some_and(|a| !a.is_stale_for(&transcript)) {
    return Err(AlreadyFinalized(transcript_id));
}
let sealed = transcript.sealed_len();
let spec = M4bSpec::build(&transcript, book.chapters()).with_tags(book.title(), book.author());
let tail = &transcript.segments()[sealed..];
// segments = tail.len() as u32; total = segments + 1; advance_progress(0, total) as now.

// With sealed segments there is an m4b to build on. If it is the copy in
// the library, bring it home first: nothing appends in place there.
let mut in_library = None;
let base = if sealed == 0 {
    None
} else {
    let audio = existing.ok_or(SealedAudioMissing(transcript_id))?;
    if let Some(entry) = self.entries.get(book.id()).await?.filter(|e| e.holds(transcript_id)) {
        let publisher = self.publisher.as_ref().ok_or(NoLibraryConfigured(transcript_id))?;
        if audio.path() == entry.handle() {
            return Err(LibraryAudioNotRestorable(transcript_id));
        }
        publisher.retrieve(entry.handle(), audio.path()).await?;
        in_library = Some(entry);
    }
    Some(M4bBase { handle: audio.path().to_owned(), chapters: transcript.sealed_chapters() })
};

// Resolve clip handles for `tail` only (ClipMissing as now).
// MuxReporter { segments, .. } counts the tail.
let written = match &base {
    Some(base) => self.writer.append(transcript_id, base, &spec, &clips, &reporter).await?,
    None => self.writer.write(transcript_id, &spec, &clips, &reporter).await?,
};
// ...unchanged: take_failure; None → Ok(None); final advance_progress;
// re-fetch `current`; revision check; FinalizedAudio::new + save...
current.mark_finalized();
self.transcripts.save(&current).await?;
for segment in &current.segments()[sealed..] {
    let _ = self.clips.delete(segment.render.clip).await;
}
if let Some(entry) = in_library {
    // The library's copy is the old audio. Record first, then remove, as
    // RunPublishAudiobook does: a crash in between leaves a stray library
    // file, never a record of a missing one.
    self.entries.delete(entry.book()).await?;
    if let Some(publisher) = &self.publisher {
        let _ = publisher.remove(entry.handle()).await;
    }
}
Ok(Some(finalized))
```

If the job fails or is cancelled after `retrieve`, nothing else has
changed: the library still holds the old audio and its entry, and the
retrieved file is a harmless extra local copy (the same situation
`RunPublishAudiobook` documents). Do not add cleanup for it.

Update the `run` doc: append mode; a fully sealed transcript with a stale
m4b (after an update that only removed chapters) is rebuilt by cutting,
with no clips; audio in the library is retrieved first and taken out of the
library afterwards, so the book is "not in library" until sent again.
Update the module doc the same way. Every existing
`RunFinalizeAudiobook::new(..)` in this file gains
`, &entries, None::<&FakeLibraryPublisher>` (with an
`InMemoryLibraryEntryRepository::default()` named `entries`). The doctest
too.

New tests:

| Test | Asserts |
|---|---|
| `run_appends_unsealed_segments_to_the_existing_m4b` | 3 segments over chapters 0,1,2, `seal_through(2)`, a `FinalizedAudio` at path `"m4b://old"` seeded for the transcript's revision; `writer.last_append()` is `(id, M4bBase { handle: "m4b://old", chapters: 2 }, [tail handle])`; `last_write()` is `None`; transcript fully sealed; the tail clip is deleted; the clip store holds no entry for the sealed segments and the run still succeeds |
| `run_fails_when_sealed_audio_is_missing` | `seal_through(1)` on a 2-chapter transcript, no `FinalizedAudio` → `SealedAudioMissing`; job `Failed` |
| `run_rebuilds_a_fully_sealed_transcript_whose_m4b_is_stale` | `mark_finalized`, audio seeded at an older revision → `append` with empty clips; succeeds |
| `run_brings_library_audio_home_before_appending` | as the first test, plus a seeded `LibraryEntry` holding this transcript with handle `"library://x"` and `Some(&publisher)`; `publisher.retrieved() == [("library://x", "m4b://old")]`; afterwards `entries.get(book)` is `None` and `publisher.removed() == ["library://x"]` |
| `run_fails_without_a_library_when_the_audio_is_in_it` | same seed, `None` publisher → `NoLibraryConfigured`; entry still there; job `Failed` |
| `run_refuses_library_audio_with_no_local_home` | entry handle equal to the `FinalizedAudio` path → `LibraryAudioNotRestorable`; `publisher.retrieved()` empty |

For a stale-or-older `FinalizedAudio`, use `FinalizedAudio::from_stored`
(read its signature in `domain/src/finalized_audio.rs`).

**`analyze_segments.rs`**: keep the `Finalized` error for a fully sealed
transcript. Otherwise `total` is the unsealed count, the loop iterates
`transcript.segments()[transcript.sealed_len()..]`, and `completed` counts
within that slice. Fix `run_refuses_a_finalized_transcript` if needed. Add
`run_analyzes_only_unsealed_segments`: 2 chapters, `seal_through(1)`, clip
store seeded **only** for segment 1 → succeeds (it would be `ClipMissing` if
it touched segment 0).

Run `cargo test -p app`.

### Step 8 — `adapter-media`: read an m4b back, write with a base

**New `src/mp4_read.rs`** (`mod mp4_read;` in `lib.rs`):

```rust
//! Reading back an m4b's audio frame table and chapter positions, so a
//! later write can copy its leading chapters byte for byte instead of
//! re-encoding them.

/// The audio of an existing m4b, as a frame table.
pub struct SourceAudio {
    pub format: AudioFormat,
    /// Every frame's size, in order.
    pub sizes: Vec<u32>,
    /// Each chunk: its file offset and how many frames it holds, in order.
    pub chunks: Vec<(u64, u32)>,
    /// The frame each chapter starts at, in order.
    pub chapter_starts: Vec<u64>,
}

pub async fn read(path: &Path) -> Result<SourceAudio, Mp4Error>
```

Implementation:
- Open the file. Walk **top-level** boxes by seeking: 8-byte header (`u32`
  size, 4-byte type); size `1` means a `u64` size follows; size `0` means
  "to end of file". Read only `moov` into memory (War Games' is 20 MB). No
  `moov` → `Mp4Error::Unreadable { path, reason: "no moov box" }`.
- Write a small in-memory box iterator over `&[u8]` (same header rules).
  For each `moov/trak`: `mdia/hdlr`'s handler type is body bytes `8..12`;
  `mdia/mdhd`'s timescale is body bytes `12..16` for version 0 and `20..24`
  for version 1 (the version is body byte 0); the tables are in
  `mdia/minf/stbl`.
- **Audio** (handler `soun`, exactly one, else `Unreadable`).
  `stsd` body: 4 bytes version/flags, 4 bytes entry count, then the first
  entry box, which must be `mp4a`. Its body is a 28-byte audio sample entry
  followed by child boxes; find `esds`. In `esds`, after 4 bytes of
  version/flags, walk MPEG-4 descriptors: a tag byte, then a size of 1–4
  bytes (7 bits each, high bit set on all but the last). Enter tag `0x03`
  and skip its 3 header bytes; enter tag `0x04` and skip 13 bytes; tag
  `0x05`'s first two bytes are the AudioSpecificConfig:
  `object_type = b0 >> 3`, `frequency_index = ((b0 & 7) << 1) | (b1 >> 7)`,
  `channel_config = (b1 >> 3) & 0x0F`. A `frequency_index` of 13 or more is
  `Unreadable`. (`mp4.rs`'s `esds` at line 524 is the writer of exactly
  this; it writes 4-byte sizes, but accept 1–4.)
  `stsz` body: 4 bytes version/flags, `u32 sample_size`, `u32 count`, then
  `count` `u32` sizes when `sample_size == 0`; a non-zero `sample_size`
  means every frame is that size. `stco` (`u32` offsets) or `co64` (`u64`):
  4 bytes version/flags, `u32 count`, offsets. `stsc`: 4 bytes
  version/flags, `u32 count`, then `(first_chunk, samples_per_chunk,
  description_index)` `u32` triples, 1-based `first_chunk`; each run applies
  until the next run's `first_chunk`. Expand to a per-chunk frame count.
  The sum of chunk frame counts must equal `sizes.len()`, else `Unreadable`.
- **Chapters**: the `text` track's `stts` (4 bytes version/flags, `u32
  count`, `(sample_count, duration)` pairs) gives durations in its `mdhd`
  timescale; starts are `0, d0, d0 + d1, …`; each converts to a frame as
  `ceil(start * rate / (timescale * 1024))`, computed in `u128`. With no
  `text` track, fall back to `moov/udta/chpl`: version byte, 3 flag bytes,
  4 reserved, a count byte, then per entry a `u64` start in 100 ns units
  (timescale 10,000,000), a length byte, and that many title bytes. Neither
  present → `Unreadable { reason: "no chapters" }`.
- Every slice access is bounds-checked; a truncated box is `Unreadable`,
  never a panic.

`Mp4Error` gains `Unreadable { path: String, reason: &'static str }`
("can't read {path} as an audiobook this app wrote: {reason}") and
`TooFewChapters { path: String, wanted: usize, found: usize }`.

**`mp4.rs`**:

```rust
/// Leading audio copied from an existing m4b.
pub struct BaseAudio<'a> {
    pub path: &'a Path,
    pub source: &'a SourceAudio,
    /// How many leading frames to copy.
    pub frames: u64,
}

pub enum ChapterStart {
    /// At this frame of the finished file (a chapter kept from the base).
    Frame(u64),
    /// Where this part (an index into `parts`) begins.
    Part(usize),
}

pub struct Chapter<'a> {
    pub title: &'a str,
    pub start: ChapterStart,
}

pub async fn write(
    destination: &Path,
    base: Option<BaseAudio<'_>>,
    parts: &[PartFile<'_>],
    chapters: &[Chapter<'_>],
    tags: &Tags<'_>,
    progress: &dyn MuxProgress,
) -> Result<MuxControl, Mp4Error>
```

- After writing `head`, if there is a base: open `base.path`; walk
  `source.chunks` with a running frame index; for each chunk take
  `n = min(count, frames - copied)` frames, seek to the chunk's offset, read
  the sum of those frames' sizes, call
  `audio.take_frames(source.format, &sizes[copied..copied + n], base.path)?`,
  write the bytes, and stop once `copied == frames`. **Scope the base
  `File` so it is dropped before `write` returns.**
- `Audio::take_frames(format, sizes, path)` records frames the way
  `take_part`'s loop does (format check → `MixedFormats`; push size;
  advance offset; cut chunks at `CHUNK_TARGET`). Factor the shared
  per-frame bookkeeping into one private `push_frame(size)` used by both.
- Chapter start frames: `Frame(f)` → `f`; `Part(i)` → `part_starts[i]`
  (absolute, since `audio.frames()` already counts the base frames).
- Update the module doc: the layout is unchanged; the audio may begin with
  frames copied from an earlier file.

**`lib.rs`**:
- Move `write`'s body into a private
  `async fn build(&self, transcript, base: Option<&M4bBase>, spec, clips, progress)`.
  `write` calls `build(.., None, ..)`; `append` calls `build(.., Some(base), ..)`.
- In `build`, with a base: `source = mp4_read::read(Path::new(&base.handle))`
  **first**, before encoding anything. `TooFewChapters` if
  `base.chapters > source.chapter_starts.len()` or
  `base.chapters > spec.chapters().len()`.
  `cut = source.chapter_starts.get(base.chapters).copied().unwrap_or(source.sizes.len() as u64)`.
  Plan parts from `spec.tail(base.chapters)` (only that spec feeds
  `plan_parts`). Kept chapters are `spec.chapters()[..base.chapters]` with
  `ChapterStart::Frame(source.chapter_starts[i])`. Tail chapters come from
  the tail spec's marks via `ChapterStart::Part(first_part)`, as today.
  Tags come from `spec` as today. Without a base, behaviour is exactly
  today's (every chapter is `Part(first_part)`).
- Rename: if `tokio::fs::rename(&scratch, &destination)` fails with
  `ErrorKind::PermissionDenied`, remove the scratch file and return new
  `FfmpegM4bError::DestinationInUse { path }` ("{path} is open in another
  program (an audiobook server or player?); close it and finalize again").
- Update the crate doc: append mode; the m4b being read is closed before
  the rename; drop the sentence "nothing finalizes a transcript twice" from
  the parts-directory comment (it now can, with new clips).

Tests:
- `mp4_read` unit tests (`#[tokio::test]`, `tempfile`, which is already a
  dev-dependency): write two ADTS part files built from
  `crate::adts::tests::frame`, `mp4::write` them with two chapters, then
  `read` the result: `format` is AAC-LC 24 kHz mono, `sizes.len()` equals
  the total frames, chunk counts sum to it, `chapter_starts == [0, frames_in_part_0]`.
  A second test round-trips with a `BaseAudio` of that file cut after its
  first chapter plus a third part, and checks the result's frame sizes and
  chapter starts. One plain `#[test]` for the conversion: frame `f` →
  `floor(f * 1024 * 1000 / rate)` ms → back to `f`, for `f` in `0..10_000`
  at 24000 and 44100.
- Integration test in `tests/finalize.rs`,
  `append_keeps_leading_chapters_and_replaces_the_rest`: write a 3-chapter
  book (one 1-second clip per chapter) and probe its chapter starts; build a
  4-segment transcript over chapters `[0, 1, 2, 3]` (titles "Chapter 0..3")
  and `append` with `M4bBase { handle: <first file>, chapters: 2 }` and two
  new clips. Probe: 4 chapters titled "Chapter 0..3" (extend the probe
  helper, or add a sibling, to read `chapter_tags=title`); the first two
  starts equal the original's within 0.001 s; duration in `4.0..4.6`; a
  full decode (`ffmpeg -v error -i <file> -f null -`) prints nothing.

### Step 9 — `adapter-store`

**`transcript.rs`**:

```rust
#[derive(Serialize, Deserialize)]
enum NarrationRow { NarratorOnly, Cast { uncast: UncastPolicyRow } }
#[derive(Serialize, Deserialize)]
enum UncastPolicyRow { Reject, UseNarrator }
#[derive(Serialize, Deserialize)]
struct VoicingRow { narrator: String, narration: NarrationRow }
```

`TranscriptRow` gains `#[serde(default)] voicing: Option<VoicingRow>` (from
`transcript.recorded_voicing()`; `None` stays `None`, the domain infers)
and `#[serde(default)] sealed: Option<usize>` (always `Some(sealed_len())`
on save). Keep `finalized`, written as `is_finalized()` and read only as
the fallback. The `finalized` summary column, `TranscriptHeadRow` and
`backfill` are unchanged.

On load, after `from_stored`: `with_voicing` if the row has one; then
`let sealed = row.sealed.unwrap_or(if row.finalized { len } else { 0 });`
and `transcript.seal_through(sealed).map_err(err)?` (replacing the
`mark_finalized` call).

**`tests/transcript.rs`**: extend the existing round trip to cover a
recorded `Voicing { narration: Cast { uncast: Reject }, .. }` and a partial
`seal_through`. Add `rows_saved_before_sealing_load_as_fully_sealed`: write
a pre-change row with `SqliteStore::save_row("transcripts", id, &value)`
(`store.rs:186`), where `value` is a `serde_json::json!` literal in the old
shape: two chapters, one segment each, `"speaker": "Narrator"`, voice
`"simon"`, `"finalized": true`, and no `voicing` or `sealed` keys. Copy the
exact field names from `TranscriptRow`/`SegmentRow`/`RenderedRow`/
`UtteranceRow`. Load it with `TranscriptRepository::get` and assert
`recorded_voicing().is_none()`, `voicing() == Voicing::narrator_only(simon)`,
`sealed_len() == 2`, `is_finalized()`.

**`job.rs`**: `JobKindRow::{UpdateBook, ExtendTranscript}` and both `From`
arms. **`queue.rs`**: both enqueue methods in the existing style;
**`tests/queue.rs`**: one call each, asserting `Ok`.

### Step 10 — `adapter-http`

**`dynports.rs`** (`DynM4bWriter` at line 738): add `append_m4b(..)`
mirroring `write_m4b`, forward it in the blanket impl to
`M4bWriter::append`, and add `append` to `impl M4bWriter for
M4bWriterHandle`.

**`state.rs`**: `JobResults` becomes

```rust
#[derive(Clone, Default)]
pub struct JobResults {
    links: Arc<Mutex<BTreeMap<JobId, Link>>>,
    reports: Arc<Mutex<BTreeMap<JobId, serde_json::Value>>>,
}
```

Keep `set`/`get`/`remove` (`remove` also forgets the report); add
`set_report(&self, job, report: serde_json::Value)` and
`report(&self, job) -> Option<serde_json::Value>`.

**`routes/jobs.rs`**:
- `job_kind_str`: `UpdateBook => "update_book"`,
  `ExtendTranscript => "extend_transcript"`.
- `JobDto` gains
  `#[serde(skip_serializing_if = "Option::is_none")] pub report: Option<serde_json::Value>`.
  `job_dto(job, result, report)`; every caller passes
  `state.results.report(job.id())`.
- `CreateJobRequest::UpdateBook { book: String, source: ExtractionSourceRequest, #[serde(default)] dry_run: bool }`
  and `ExtendTranscript { transcript: String }`.
- Error maps: `StartUpdateBookError::BookNotFound` → 404, others 500;
  `StartExtendTranscriptError::{TranscriptNotFound, BookNotFound}` → 404,
  `NothingToAppend` → `ApiError::conflict`, others 500.
- Dispatch arms mirror `ExtractBook`/`GenerateAudiobook`. `UpdateBook`'s
  run is
  `RunUpdateBook::new(state.extractor.clone(), store, store, store, store, &state.detector, state.clips.clone(), store)`
  (each `store` is `state.store.clone()`); on `Ok(report)`,
  `results.set_report(job, json!({...}))`, and when `report.applied`,
  `results.set(job, "book", format!("/books/{id}"))`. Report shape:

  ```json
  {"applied": true,
   "kept": 49,
   "edited":  [{"index": 1,  "title": "Chapter 1"}],
   "dropped": [{"index": 49, "title": "Notes"}, {"index": 50, "title": "Work details"}],
   "added":   [{"index": 49, "title": "Chapter 49"}],
   "transcripts_trimmed": 1}
  ```

  (`title` is `null` for an untitled chapter.) `ExtendTranscript`'s run is
  `RunGenerateAudiobook::new(...)` built exactly as in the
  `GenerateAudiobook` arm, then `.extend(job_id, transcript_id)`; on
  `Ok(Some(_))` link `"transcript"` to `/transcripts/{id}`.
- The `FinalizeAudiobook` arm's `RunFinalizeAudiobook::new(..)` gains
  `, state.store.clone(), state.publisher.clone()`.
- Module doc: ten kinds now; still only `CleanSegments` has none.

**`routes/audit.rs`** `TranscriptDto` and **`routes/library.rs`**
`TranscriptSummaryDto`: add `pub sealed_segments: usize` and
`pub chapters: u32` (`transcript.next_chapter().get()`, how many chapters
the transcript covers). Keep `finalized`. `BookTranscriptDto` (the `GET
/books` listing) is unchanged.

### Step 11 — `bin` tests

`crates/bin/tests/smoke.rs:261`: the call becomes
`RunFinalizeAudiobook::new(&store, &store, &clips, &writer, &store, &store, &store, None::<&AudiobookshelfLibrary>)`
if that type is already imported there; otherwise use whichever
`LibraryPublisher` implementation the file can already name, or
`app::testing::FakeLibraryPublisher`. Nothing else in that file changes.

In `crates/bin/tests/http_smoke.rs`, generalize the fixture into
`write_book(dir: &Path, chapters: &[(&str, &str)])` (title, paragraph
text): one `chapterN.xhtml` per entry, manifest, spine and nav built from
the list. `write_sample_book` becomes
`write_book(dir, &[("Chapter One", "It was a dark and stormy night.")])`,
which must produce the same bytes as today.

New test `update_extend_and_append_over_http`, with the same setup as
`extract_generate_and_finalize_an_epub_over_http` (real adapters, the
`wiremock` Audiobookshelf and a temp library folder; copy that test's
setup, including plan 019's item-list mock, which must list this book's
library folder so both publishes are confirmed):

1. Extract `[("Chapter One", A), ("Chapter Two", B), ("Notes", N)]`,
   `generate_and_finalize`. Record the m4b's chapter starts with `ffprobe
   -show_chapters`. Publish it (`publish_audiobook`) → `succeeded`; the
   local m4b is gone and the library folder holds one.
2. Write `[("Chapter One", A2), ("Chapter Two", B), ("Chapter Three", C),
   ("Notes", N)]` to a second dir. `POST /jobs {"kind": "update_book",
   "book": id, "source": {"type": "epub", "path": ...}, "dry_run": true}` →
   `202` → `succeeded`; its `report` has `applied == false`, `kept == 2`,
   edited titles `["Chapter One"]`, dropped `["Notes"]`, added `["Chapter
   Three", "Notes"]`, `transcripts_trimmed == 1`. `GET /books/{id}` still
   has 3 chapters.
3. The same request without `dry_run` → `succeeded`, same lists,
   `applied == true`. `GET /books/{id}`: 4 chapters, and chapter 0's body is
   still `A` (kept chapters are untouched). `GET /books/{id}/transcripts`:
   `chapters == 2`, `sealed_segments` equals its segment count,
   `finalized == true`.
4. `POST /jobs {"kind": "extend_transcript", "transcript": id}` →
   `succeeded`; the transcript now has two more segments, the same
   `sealed_segments`, `finalized == false`. A second `extend_transcript` →
   `409`.
5. Finalize → `succeeded`. `GET /transcripts/{id}/audio`:
   `library.state == "not_in_library"` and a `publish` link; the library
   folder holds no m4b; the local m4b exists. `ffprobe`: 4 chapters titled
   `Chapter One, Chapter Two, Chapter Three, Notes`; the first two starts
   equal step 1's within 0.001 s. Transcript `finalized == true`; a new
   segment's clip answers `404` from `/clips/{id}/audio`.
6. Publish again → `succeeded`; `library.state == "in_library"`.
7. `update_book` with a source whose chapters share neither a title nor a
   body with the book → job `failed`, reason contains "shares no leading
   chapter".

Update the file's `//!` header.

### Step 12 — docs

`docs/architecture.md`:
- One Decisions entry in the established voice, "**Updating a book appends
  to its finished audiobook.**" Cover: the four user decisions; the
  matching rule (anchor within the first three chapters, keep through the
  last corresponding pair) and why, with the four source shapes and War
  Games as the example; kept chapters stay verbatim and why (renames,
  audio/text agreement, front matter); the dry run; `sealed` replacing
  `finalized` and the chapter-boundary invariant; optional `Voicing` and
  the inference; re-detected attribution and the panic it prevents;
  `M4bWriter::append` and why chapter starts come from the text track
  (`chpl`'s 255 limits); the library flow at finalize (retrieve, append
  locally, delete the entry, remove the library copy, user sends again) and
  what a failure leaves behind; `JobKind`s `UpdateBook`/`ExtendTranscript`;
  the in-memory report; `DestinationInUse`.
- Amend "Finalizing ends editing": a finalized transcript can be extended
  after its book is updated, and can be finalized again then; `mark_finalized`
  seals every segment; `RegenerateProblem::Finalized` is now `Sealed` per
  segment.
- Amend the `gather_context` sentence in the `GenerateAudiobook` entry:
  `UpdateBook` now changes a book's chapters in place and keeps attribution
  consistent by re-detecting.
- Add `diff_chapters`, `Book::replace_tail`, `M4bSpec::tail`,
  `Transcript::{seal_through, truncate_from_chapter, append}` to "Pure
  logic"; `ExtendTranscript`/`UpdateBook` to the Behaviors table's job row;
  update the Transcript and Job entries in the Domain model.
- Open questions: add that a chapter inserted mid-book among `Chapter N`
  titles is not detected; that the books listing doesn't show "has new
  chapters"; and that the inferred narrator of a pre-voicing transcript is
  its first narrator segment's voice, which a per-segment voice override
  could have changed.

## Acceptance checks

The full `/check` suite must be green:

```
cargo fmt --all
cargo clippy --workspace --all-targets     # pedantic; zero warnings
cargo test --workspace
python3 -I scripts/check-deps.py
```

`cargo xtask` runs the app from `target/release`, so debug test builds
don't collide with a running server. Never stop the user's server.

Beyond that:

1. Test counts rise by exactly what this plan adds, against the baseline
   you recorded first. Report both numbers per suite; a mismatch is
   acceptable only if explained.

   | Suite | Delta | From |
   |---|---|---|
   | `domain` doctests | **+6** | `Voicing`, `seal_through`, `truncate_from_chapter`, `append`, `diff_chapters`, `replace_tail` (`mark_finalized`, `M4bSpec` and `plan_regeneration` doctests are changed, not added) |
   | `app` unit tests | **+19** | Step 5: 8; Step 6: 4; Step 7: 6 finalize + 1 analyze |
   | `app` doctests | **+4** | `StartUpdateBook::run`, `RunUpdateBook::run`, `StartExtendTranscript::run`, `RunGenerateAudiobook::extend` |
   | `adapter-media` unit | **+3** | Step 8's `mp4_read` tests |
   | `adapter-media` `tests/finalize.rs` | **+1** | `append_keeps_leading_chapters_and_replaces_the_rest` |
   | `adapter-store` `tests/transcript.rs` | **+1** | `rows_saved_before_sealing_load_as_fully_sealed` |
   | `bin` `tests/http_smoke.rs` | **+1** | `update_extend_and_append_over_http` |

2. `cargo test -p bin --test smoke` passes with only the one call changed.
3. `git diff --stat` lists only files from the table (plus the two new
   files). `git status --short web/` prints nothing.
4. `grep -rn "serde\|tokio" crates/domain/src` prints nothing.
5. `grep -rn "RegenerateProblem::Finalized\|TranscriptError::Finalized" crates`
   prints nothing.
6. `grep -rn "Transcript::new(" crates | wc -l` is unchanged from before
   the change apart from new tests (no existing call site gained an
   argument).
7. Done by the verifier, not the implementer: restart `cargo xtask` and
   confirm against the real database that `GET /books/{War Games id}/transcripts`
   reports `sealed_segments == 4148`, `chapters == 51`, `finalized == true`;
   and, if the user supplies an AO3 HTML download of War Games, that a
   `dry_run` update reports `kept == 49` and drops only `Notes` and
   `Work details`.

## Out of scope

- Everything under `web/` (plan 018).
- Publishing automatically after an appending finalize. The user sends the
  book to the library again.
- Re-narrating edited earlier chapters. They are reported, never redone.
- Detecting a chapter inserted or removed mid-book among `Chapter N` titles.
- Showing "has new chapters" in `GET /books` (it would need a stored
  chapters-covered column per transcript).
- Speaker detection restricted to the new chapters (the whole book is
  re-detected).
- Persisting update reports beyond the process's lifetime.
- A cancel check during the base-copy pass of `append`, or progress for the
  library retrieve (a 2 GB copy shows as an indeterminate bar).
- Reading m4b files this crate didn't write.
- Repairing library entries that point at the local test library (a data
  issue the user has been told about).
- Cover art, series tags, open questions #2–#5 and #8.
- Any change to how `GenerateAudiobook` behaves beyond recording `Voicing`
  and the `first_id` parameter.

## Risks / notes for the implementer

- **The sealed boundary must stay on a chapter boundary.** If a test needs
  a partially sealed transcript, build it with `seal_through(count)` at a
  chapter change. `SealMidChapter` means the fixture is wrong, not the rule.
- **`append`'s first chapter must be new.** `ChapterOrder` from
  `Transcript::append` inside `extend` means `next_chapter()` or the draft
  filter is wrong.
- **`diff_chapters` keeps through the *last* corresponding pair, not the
  first mismatch.** A test that expects the walk to stop at the first
  mismatch is testing plan 006's rule.
- **Do not "improve" `UpdateBook` to take the new source's text for kept
  chapters, or its title and author.** Kept chapters and the book's
  identity stay as they are; this is decision 5.
- **Windows rename over an open file fails.** Make sure the base `File` in
  `mp4::write` is dropped before `build` renames. `DestinationInUse` in the
  integration test on Windows means it isn't.
- **Frame-exact chapter starts**: if the integration test's kept chapter
  starts differ by one frame (~42 ms at 24 kHz), the `ceil` conversion or
  the timescale read is wrong. Check the unit round-trip test first.
- **`mdhd` version 1.** A long book's audio track has a version-1 `mdhd`
  (War Games does). Reading the timescale at the version-0 offset gives 0.
- **Two `InMemoryJobQueue`s** implement `JobQueue` (`app::testing` and
  `adapter-store`). `E0046` means one is missing a method.
- **`Option<P>` with no publisher** needs a concrete `P` at call sites:
  `None::<&FakeLibraryPublisher>` in `app` tests. In `adapter-http`,
  `state.publisher.clone()` is already `Option<LibraryPublisherHandle>`.
- **Clippy pedantic** will want `#[allow(clippy::too_many_arguments)]` on
  `RunUpdateBook::new` and `RunFinalizeAudiobook::new`, and possibly
  `too_many_lines` on `build`, `finalize` or `update`. Add allows only
  where the lint fires.
- **Do not "fix" `gather_context`'s content-hash mirroring.** The plan
  keeps it and makes it safe by re-detecting on update.
- **If a fact in Context turns out wrong** (a signature, a file layout),
  stop and report instead of improvising around it.

## Routing log

- **Implementer:** `plan-implementer` agent, one dispatch (~82 min, 184 tool
  uses). **Round-trips:** 0 follow-ups needed.
- **Files:** exactly the plan's table (verified against the pre-run
  `git status`; plan-019 diffs and `web/` byte-identical to the start). No
  `Cargo.toml` change, no new dependency edge, `domain` still free of
  `serde`/`tokio`.
- **Deviations found in verification (all accepted):** a private
  `extend_transcript` helper the plan didn't name; one test asserts "job
  count unchanged" instead of "no jobs" because its fixture seeds a job;
  three `#[allow(clippy::too_many_lines)]`; the `update_book` report is set
  just after the job succeeds, so a client can see `succeeded` a moment
  before `report` (same race as result links). Untitled chapters
  (`None == None`) count as corresponding by title; harmless since matching
  is positional after the anchor.
- **Open question raised by the implementer, left as is:** `RunUpdateBook`
  trims transcripts one by one before saving the book, so a transcript lying
  entirely in dropped chapters fails with `WouldBeEmpty` after earlier ones
  were trimmed. A dry run shows it first (`transcripts_trimmed`).
- **Checks (re-run by the verifier):** `cargo fmt --all --check` clean;
  `cargo clippy --workspace --all-targets` no warnings; `cargo test
  --workspace` all suites ok; `python -I scripts/check-deps.py` OK. Test-count
  deltas match the plan exactly (domain doctests +6, app unit +19, app
  doctests +4, adapter-media unit +3, `tests/finalize.rs` +1, store
  `tests/transcript.rs` +1, `http_smoke` +1).
- **Real-data checks (verifier):**
  - Appended a 3 s 24 kHz chapter to a copy of a real 8-chapter m4b
    (`forge-out/audiobooks/0315523d-….m4b`) with a throwaway test (deleted
    after): all 8 kept chapter starts identical to the millisecond, new
    chapter at the old end (3495.893 s), duration +3.07 s, full decode with
    no errors.
  - After a `cargo xtask` restart, War Games' transcript reports
    `sealed_segments == 4148`, `chapters == 51`, `finalized == true`.
  - Dry-run `update_book` of War Games with the real AO3 HTML download:
    `kept 49`, `dropped [Notes, Work details]`, `added [Chapter 49]`,
    `edited` = all 48 numbered chapters (epub and HTML bodies never match),
    `transcripts_trimmed 1`, `applied false`; the book still has 51 chapters
    afterwards.
  - Not run: an applied update, an extension, or a bring-home finalize
    against the production library (each changes real data).

