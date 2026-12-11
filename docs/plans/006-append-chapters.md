# Plan 006 — Append new chapters of an updating story to a finalized audiobook

Status: **superseded by `017-append-chapters.md` (backend) and
`018-append-chapters-ui.md` (web), 2026-11-30. Never implemented; do not
implement this file.** It predates formatting marks, spoken overrides, AO3
HTML extraction, library publishing, and job history, and its chapter
matching rule refuses a re-import from a different source format.
Planned by: strong-model session, 2026-11-17.

## Context / why

Some books in the library are fan works that are still being written
("War Games" is 51 chapters and counting). A new chapter appears a few times
a year. Since the previous round, finalizing a transcript **deletes its
clips** and makes the m4b the only copy of the audio (see `docs/architecture.md`
Decisions, "Finalizing ends editing"). So today the only way to get a new
chapter into the book is to extract it as a new book and regenerate all 59
hours.

This round lets the user re-import the updated epub into the existing book,
narrate just what's new, and finalize again, which **appends** to the
existing m4b without re-encoding the audio already in it.

### Decisions already made with the user (do not revisit)

1. **Input is a re-import of the full updated epub**, matched against the
   book's existing chapters.
2. **An earlier chapter whose text changed is ignored but reported**: audio
   already in the m4b is final.
3. **Appended chapters inherit the original generation's settings**: engine,
   narrator voice, pronunciation dicts, and narration mode (narrator-only, or
   cast with its uncast policy).

### Findings that shaped the design (verified against real data, do not rediscover)

- **AO3 epubs end with non-story chapters.** Every AO3 book in
  `forge-out/forge.db` ends with `"Notes"` and/or `"Work details"` chapters
  (author's end notes; work stats such as word count and chapter count). The
  existing m4b files contain audio for them. A naive "append after the last
  chapter" would put Chapter 49 *after* the end notes. So the rule is:
  - Walk old and new chapter lists in parallel from the start. A position
    *matches* if the titles are equal **or** the bodies are equal; it is
    *edited* if it matches but title or body differ. Stop at the first
    position that doesn't match. Call the number of matched positions
    `kept`.
  - Old chapters `[kept..]` are **dropped**: their segments leave the
    transcript and their audio is cut from the m4b. New chapters `[kept..]`
    are **added** and narrated. For War Games that means the old
    `Notes`/`Work details` audio is replaced by `Chapter 49, Notes, Work
    details`, which is the correct reading order.
  - `kept == 0` (nothing in common) is refused: that's a different book.
  - Other epubs in the db (FanFicFare-style) open with a table-of-contents
    chapter whose body changes every update but whose title doesn't, so it
    matches as *edited*.
- **The existing m4b layout is known exactly**, because every current file
  was written by `adapter-media`'s own `mp4.rs` (checked on War Games'
  2 GB file): `ftyp`, `free`, `mdat` (32-bit size), `moov` at the end; one
  `soun` track at 24 kHz, 1024 samples per frame, `stsz` with a per-frame
  table (5,009,598 frames), `stsc` + `stco`; a `text` chapter track with
  `mdhd` timescale 1000 and one `stts` entry per chapter (duration in ms);
  `udta/chpl` with the same chapters. Chapter starts in the text track are
  `floor(frame * 1024 * 1000 / rate)` ms (see `mp4.rs` `moov`'s `to_ms`), so
  the frame a chapter starts at is recovered exactly with
  `ceil(ms * rate / (1000 * 1024))` — the interval of `ms` values one frame
  maps to is narrower than one frame at any AAC rate.
- `chpl` holds at most 255 chapters and truncates titles to 255 bytes (see
  `mp4.rs` `chpl`). Read chapter **starts** from the text track, not `chpl`;
  read no titles from the file at all (they come from the book).
- **Frame boundaries are the only cut points needed.** `M4bSpec::build`
  makes one chapter mark per run of consecutive segments with the same
  chapter, and `FfmpegM4bWriter` writes one file chapter per mark, so the
  m4b's chapter `k` is the transcript's `k`-th chapter run. Every book
  chapter yields at least one segment (`Chapter::new` rejects a blank body
  and `segmentation::push_run` emits at least one draft for non-blank text),
  so chapter runs and book chapters line up `0..n`.
- `gather_context` (`crates/app/src/use_cases/jobs/generate_audiobook.rs:76-150`)
  sets `content_hash` to the attribution's *own* hash, so an attribution
  can never look stale, because "nothing mutates a book's content in place".
  **This round breaks that assumption**, so an attribution left over from
  before an update would have spans indexing the wrong chapter bodies, and
  `segmentation::segment` slices `body[span.range]`, which would panic out
  of bounds. Hence: updating a book that has an attribution **re-runs speaker
  detection** on the updated text before saving anything, and extending a
  cast transcript validates its (restricted) attribution with
  `Attribution::new`, which turns a mismatch into an error instead of a
  panic.
- A transcript today records `engine` and `dicts` but **not** the narrator
  voice or the narration mode. Those are added (`Voicing`). Old rows don't
  have them; `adapter-store` infers them on load (all 8 transcripts in the
  real db are narrator-only, every segment voiced `simon`, so the inference
  is exact for real data).
- `Transcript`'s `finalized: bool` (added last round) becomes a **sealed
  prefix length**: the first `sealed` segments are in the m4b and have no
  clips. Fully sealed = finalized. The sealed boundary is always a chapter
  boundary (finalize seals everything; truncation cuts at a chapter), and
  `seal_through` enforces it.
- Job results (`adapter-http`'s `JobResults`, `crates/adapter-http/src/state.rs:56`)
  are in-memory links only. The update report ("added Chapter 49; replaced
  Notes, Work details; Title page changed") must reach the UI, so
  `JobResults` gains an in-memory JSON report per job. Losing it on restart
  is fine: it is a one-time message.
- `adapter-http` already depends on `serde_json`. `adapter-media` has
  `tempfile` as a dev-dependency. `crate::adts::tests::frame` (a `pub fn`
  inside `#[cfg(test)] pub mod tests` in `adts.rs`) builds a valid 24 kHz
  mono ADTS frame for unit tests.
- **Windows file locking.** Earlier this session, replacing an m4b failed
  with "Access is denied" while the Audiobookshelf container had it open.
  The write path renames a scratch file over the destination, and in append
  mode the destination is also the file being read from. The base file
  handle must be closed before the rename, and a rename failure with
  `PermissionDenied` must surface as a readable error naming the file.

## Files to touch (and nothing else)

| Path | Crate / layer | Change |
|---|---|---|
| `crates/domain/src/transcript.rs` | domain | `Voicing`; sealed prefix; `truncate_from_chapter`; `append`; new accessors; remove `mark_finalized` |
| `crates/domain/src/regeneration.rs` | domain | `RegenerateProblem::Finalized` → `Sealed(SegmentId)` per target |
| `crates/domain/src/m4b.rs` | domain | `M4bSpec::tail` |
| `crates/domain/src/book.rs` | domain | `ChapterDiff`, `diff_chapters` |
| `crates/domain/src/job.rs` | domain | `JobKind::UpdateBook`, `JobKind::ExtendTranscript` |
| `crates/domain/src/analysis.rs`, `finalized_audio.rs`, `review.rs` | domain | doctest call-site updates for `Transcript::new` only |
| `crates/app/src/ports/media.rs` | app | `M4bBase`; `M4bWriter::append` (+ `&T` forwarder) |
| `crates/app/src/ports/jobs.rs` | app | `enqueue_update_book`, `enqueue_extend_transcript` (+ forwarders) |
| `crates/app/src/testing.rs` | app | `InMemoryJobQueue` (2 methods + observers); `FakeM4bWriter::append` + `last_append` |
| `crates/app/src/use_cases/jobs/mod.rs` | app | `pub mod update_book;` |
| `crates/app/src/use_cases/jobs/update_book.rs` | app | **new**: `StartUpdateBook`, `RunUpdateBook`, `BookUpdateReport` |
| `crates/app/src/use_cases/jobs/extract_book.rs` | app | extract `pub(crate) fn canonical_chapters` |
| `crates/app/src/use_cases/jobs/extract_speakers.rs` | app | extract `pub(crate) fn attribution_from_detection` |
| `crates/app/src/use_cases/jobs/generate_audiobook.rs` | app | `Voicing` on new transcripts; `StartExtendTranscript`; `RunGenerateAudiobook::extend`; `render_segments` id offset |
| `crates/app/src/use_cases/jobs/finalize_audiobook.rs` | app | append mode, sealed-aware |
| `crates/app/src/use_cases/jobs/analyze_segments.rs` | app | analyze unsealed segments only |
| `crates/app/src/use_cases/jobs/regenerate_segments.rs`, `crates/app/src/use_cases/audit.rs` | app | test/doctest call-site updates only |
| `crates/adapter-media/src/mp4.rs` | adapter | base-audio copy; `ChapterStart`; `Audio::take_frames` |
| `crates/adapter-media/src/mp4_read.rs` | adapter | **new**: read an m4b's audio frames + chapter starts |
| `crates/adapter-media/src/lib.rs` | adapter | `mod mp4_read;`; `append`; shared `build`; `DestinationInUse` error; doc |
| `crates/adapter-media/src/plan.rs`, `crates/adapter-media/tests/finalize.rs` | adapter | `Transcript::new` call sites; one new integration test |
| `crates/adapter-store/src/transcript.rs` | adapter | persist `voicing` + `sealed`; legacy inference |
| `crates/adapter-store/src/job.rs` | adapter | two `JobKindRow` variants |
| `crates/adapter-store/src/queue.rs`, `crates/adapter-store/tests/queue.rs` | adapter | two queue methods |
| `crates/adapter-store/tests/{transcript,analysis,finalized_audio,review}.rs` | adapter | call sites; round-trip assertions |
| `crates/adapter-http/src/dynports.rs` | adapter | `DynM4bWriter::append_m4b` + handle |
| `crates/adapter-http/src/state.rs` | adapter | `JobResults` reports |
| `crates/adapter-http/src/routes/jobs.rs` | adapter | two request kinds, dispatch, error maps, `report` on `JobDto`, `job_kind_str` |
| `crates/adapter-http/src/routes/audit.rs`, `routes/library.rs` | adapter | `sealed_segments`, `chapters` on transcript DTOs; test call sites |
| `crates/bin/tests/http_smoke.rs` | bin (test) | multi-chapter fixture helper; one new test |
| `web/src/api/jobs.rs`, `web/src/api/audit.rs` | web | DTO fields, `CreateJob` variants, `UpdateReport` |
| `web/src/pages/book_detail.rs`, `web/src/pages/audit.rs` | web | update control, "narrate new chapters", sealed-aware audit |
| `web/src/components/vocab.rs`, `web/src/components/mod.rs`, `web/src/pages/styleguide.rs` | web | `NewChaptersBadge` + vocabulary row |
| `docs/architecture.md`, `docs/ui-styleguide.md` | docs | Decisions entry; §6 row |

**Must NOT be modified:** `crates/bin/src/**`; `crates/bin/tests/smoke.rs`;
`crates/adapter-extract`, `crates/adapter-speakers`,
`crates/adapter-tts-pockettts`; `crates/adapter-media/src/{adts,plan}.rs`
beyond the `Transcript::new` call site in `plan.rs`'s tests;
`crates/app/src/ports/{engine,persistence,system,extraction}.rs`;
`crates/adapter-http/src/{lib,hal,error,parse}.rs` and the route modules not
listed; every `Cargo.toml`; `scripts/`; `web/style.css` (no new CSS: reuse
`.stacked-form`, `.row`, `.btn`, `Alert`, `Badge`, `ProgressBar`).

**New port methods (called out, approved):** `M4bWriter::append`,
`JobQueue::enqueue_update_book`, `JobQueue::enqueue_extend_transcript`.
**New ports:** none. **New dependency edges:** none. **New external crates:**
none. If you find you need any other, stop and report.

## Steps

Work one layer at a time and get `cargo test -p <crate>` green before moving
on. Domain call-site churn (`Transcript::new` gains an argument) ripples into
every crate's tests; fix those mechanically as you reach each crate.

### Step 1 — `domain`: `Transcript` gains voicing and a sealed prefix

In `crates/domain/src/transcript.rs`:

```rust
use crate::generation::{GenerateParams, Narration};

/// The voice settings a transcript was generated with, so anything added
/// to it later sounds the same.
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

`Transcript` gains fields `voicing: Voicing` and `sealed: usize`.

Signatures (argument order is load-bearing for every call site):

```rust
pub fn new(id, book, engine, dicts: Vec<DictId>, voicing: Voicing, segments: Vec<Segment>)
    -> Result<Self, TranscriptError>          // sealed = 0, revision = 0
pub fn from_stored(id, book, engine, dicts, voicing, segments, revision: u64)
    -> Result<Self, TranscriptError>          // sealed = 0; the store calls seal_through after
pub const fn voicing(&self) -> &Voicing
pub fn generate_params(&self) -> GenerateParams   // { book, engine, narrator, dicts, narration }
pub const fn sealed_len(&self) -> usize
pub fn is_finalized(&self) -> bool                 // sealed_len() == segments.len()
pub fn is_sealed(&self, id: SegmentId) -> bool     // id < sealed
pub fn sealed_chapters(&self) -> usize             // number of chapter runs in segments[..sealed]
pub fn next_chapter(&self) -> ChapterIdx           // last segment's chapter + 1
pub fn seal_all(&mut self)
pub fn seal_through(&mut self, count: usize) -> Result<(), TranscriptError>
pub fn truncate_from_chapter(&mut self, chapter: ChapterIdx) -> Result<Vec<Segment>, TranscriptError>
pub fn append(&mut self, segments: Vec<Segment>) -> Result<(), TranscriptError>
```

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

- `replace_render`: resolve the index first (`UnknownSegment` wins), then
  `Sealed(id)` if `id < sealed`, then `ZeroDuration`. Self unchanged on error.
- `seal_all`: `sealed = len`. Never bumps `revision` (sealing changes no
  audio, so a `FinalizedAudio` made just before stays current).
- `seal_through(count)`: `SealOutOfRange` if `count > len`; `CannotUnseal` if
  `count < sealed`; `SealMidChapter(count)` if `0 < count < len` and
  `segments[count].chapter == segments[count - 1].chapter`. Otherwise
  `sealed = count`, no revision bump.
- `truncate_from_chapter(c)`: segments are chapter-ordered, so find the first
  index whose `chapter >= c`; nothing to remove returns `Ok(vec![])` with no
  revision bump; index `0` returns `Err(WouldBeEmpty)`, self unchanged;
  otherwise split off and return the tail, `sealed = sealed.min(len)`,
  `revision += 1`.
- `append(segments)`: validate everything **before** mutating. `Empty` if the
  vec is empty; `IdMismatch` unless each id equals `self.len() + i`;
  `ChapterOrder(id)` if the **first** appended segment's chapter is not
  strictly greater than the current last segment's chapter (appending never
  continues a chapter, which keeps the sealed boundary on a chapter
  boundary), or if chapters decrease within the batch; `ZeroDuration(id)`.
  On success extend and `revision += 1`. `sealed` unchanged.
- `sealed_chapters`: count chapter changes in `segments[..sealed]`
  (`0` when nothing is sealed).

Doctests: update every existing doctest in this file for the new `new`
argument (use `Voicing::narrator_only(VoiceId::parse("en-US-Jenny")?)` or
`.unwrap()` in helpers, matching each doctest's style). Replace
`mark_finalized`'s doctest with one on `seal_through` covering: success at a
chapter boundary, `SealMidChapter`, `CannotUnseal`, `SealOutOfRange`,
`replace_render` → `Sealed` on a sealed segment while an unsealed one still
works, and `is_finalized` after `seal_all`. Add one doctest each for
`truncate_from_chapter` (removes a tail, returns it, clamps `sealed`, bumps
revision; `WouldBeEmpty`) and `append` (success + `ChapterOrder` when
continuing the last chapter + `IdMismatch`). Add one for `generate_params`.

Update `TranscriptError`'s doc line to "Errors returned by `Transcript`'s
constructors and mutators."

### Step 2 — `domain`: regeneration, `M4bSpec::tail`, `diff_chapters`, `JobKind`

`regeneration.rs`: delete `RegenerateProblem::Finalized` and the
whole-transcript early return. Inside the per-target loop, a segment that
exists but `transcript.is_sealed(id)` pushes
`RegenerateProblem::Sealed(id)` (`#[error("segment {0} is already in the
finished audiobook and can no longer be edited")]`). `NoSegments` is still
checked first. Update the `# Errors` list and the doctest's finalized case:
`seal_all()` then two targets → two `Sealed` problems.

`m4b.rs`: add

```rust
/// The marks from `from` onward, shifted so mark `from` starts at zero —
/// the spec for audio appended after the first `from` chapters. Tags are
/// kept. Empty when `from >= self.chapters().len()`.
#[must_use]
pub fn tail(&self, from: usize) -> Self
```

Extend `M4bSpec`'s doctest (don't add a second one): `spec.tail(1)` has one
mark with `(start, end) == (0, 2000)` and the same title, and `spec.tail(5)`
is empty.

`book.rs`: add

```rust
/// How an updated chapter list lines up with the old one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterDiff {
    /// How many leading chapters correspond, position by position.
    pub kept: usize,
    /// Which of those corresponding positions changed title or text.
    pub edited: Vec<usize>,
}

pub fn diff_chapters(old: &[Chapter], new: &[Chapter]) -> ChapterDiff
```

The rule is the one in Context: position `i` corresponds if `title == title`
**or** `body == body`; walk until the first non-corresponding position or
the shorter list's end. Document that comparison is exact and expects
already-canonicalized text, and that two untitled chapters always
correspond (a folder book's chapter inserted mid-book shows up as edits,
not as new chapters). One doctest: the War Games shape `[Title page, Ch 1,
Notes]` → `[Title page (body changed), Ch 1, Ch 2, Notes]` gives `kept: 2,
edited: vec![0]`; plus a renamed chapter with the same body corresponding;
plus nothing in common giving `kept: 0`.

`job.rs`: add `UpdateBook` (doc: "Re-imports a book's source and lines its
chapters up with the old ones.") and `ExtendTranscript` (doc: "Narrates a
book's chapters a transcript doesn't cover yet.") at the end of `JobKind`.

Run `cargo test -p domain`. Then fix every other `Transcript::new` /
`from_stored` call site in `domain` (`analysis.rs`, `finalized_audio.rs`,
`m4b.rs`, `regeneration.rs`, `review.rs` doctests).

### Step 3 — `app`: ports and fakes

`ports/media.rs`:

```rust
/// An existing m4b to build on: its first `chapters` chapters stay exactly
/// as they are, and everything after them is replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M4bBase {
    /// The existing file's handle, from `FinalizedAudio::path`.
    pub handle: String,
    /// How many of its leading chapters to keep.
    pub chapters: usize,
}

/// Like [`Self::write`], but keeps `base`'s first `base.chapters` chapters
/// — copied, not re-encoded — and appends `clips` after them. `spec`
/// covers the whole transcript: its first `base.chapters` marks are the
/// kept chapters (their titles are used; their positions come from the
/// file), and `clips` begin exactly at mark `base.chapters`. `clips` may be
/// empty, which just cuts the file after the kept chapters. Reports
/// progress and honors `MuxControl::Stop` as `write` does.
///
/// # Errors
/// [`M4bWriterError`] if the base can't be read, has fewer than
/// `base.chapters` chapters, its audio format differs from the new
/// clips', or anything `write` can fail on.
fn append(
    &self,
    transcript: TranscriptId,
    base: &M4bBase,
    spec: &M4bSpec,
    clips: &[MuxClip],
    progress: &dyn MuxProgress,
) -> impl Future<Output = Result<Option<String>, M4bWriterError>> + Send;
```

Add `append` to the existing `impl<T: M4bWriter + Sync> M4bWriter for &T`
forwarder (`media.rs:251`), in the same shape as its `write`.

`ports/jobs.rs`: after `enqueue_regenerate_segments`, add
`enqueue_update_book(&self, job: JobId, book: BookId, source:
ExtractionSource)` and `enqueue_extend_transcript(&self, job: JobId,
transcript: TranscriptId)`, with docs and forwarders in the existing style,
and add both names to the trait doc's list.

`testing.rs`:
- `InMemoryJobQueue`: fields `update_book: Mutex<BTreeMap<JobId, (BookId,
  ExtractionSource)>>` and `extend_transcript: Mutex<BTreeMap<JobId,
  TranscriptId>>`, both methods (with the `take_failure` check), and
  observers `update_book_params(id) -> Option<(BookId, ExtractionSource)>`
  and `extend_transcript_transcript(id) -> Option<TranscriptId>`.
- `FakeM4bWriter::append`: same progress/failure behaviour as `write`; store
  `(transcript, base.clone(), handles)` in a new `last_append` field;
  observer `last_append() -> Option<(TranscriptId, M4bBase, Vec<String>)>`;
  return `Ok(Some(format!("m4b://{transcript}")))`.

### Step 4 — `app`: shared helpers

`extract_book.rs`: move the chapter-canonicalizing closure in
`extract_and_save` into

```rust
pub(crate) fn canonical_chapters(
    extracted: Vec<ExtractedChapter>,
) -> Result<Vec<Chapter>, ChapterError>
```

and call it from `extract_and_save`. Behaviour unchanged.

`extract_speakers.rs`: move the spans → `Attribution` block in
`detect_and_save` into

```rust
pub(crate) fn attribution_from_detection(
    book: &Book,
    detected: DetectedAttribution,
) -> Result<Attribution, AttributionError>
```

and call it from `detect_and_save`. Behaviour unchanged.

### Step 5 — `app`: `UpdateBook`

New `crates/app/src/use_cases/jobs/update_book.rs`. The module doc states
the matching rule, what's dropped and added, that earlier edits are only
reported, and that a book with an attribution gets speaker detection re-run.

```rust
/// One chapter named in a [`BookUpdateReport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterSummary {
    /// Its position: in the new book for `edited`/`added`, in the old book
    /// for `dropped`.
    pub index: ChapterIdx,
    pub title: Option<String>,
}

/// What an update changed, for the user to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookUpdateReport {
    pub book: BookId,
    pub kept: usize,
    pub edited: Vec<ChapterSummary>,
    pub dropped: Vec<ChapterSummary>,
    pub added: Vec<ChapterSummary>,
    /// How many of the book's transcripts lost segments.
    pub transcripts_trimmed: usize,
}
```

**`StartUpdateBook<B, J, Q, I>`**, `new(books, jobs, queue, ids)`,
`run(book: BookId, source: ExtractionSource) -> Result<JobId,
StartUpdateBookError>`: `BookNotFound(BookId)` if the book doesn't exist
(nothing persisted), else mint id, save `Job::new(id, JobKind::UpdateBook)`,
`enqueue_update_book`. Errors: `BookNotFound`, `Books`, `Jobs`, `Queue`.

**`RunUpdateBook<E, B, T, V, A, D, L, J>`** over `BookExtractor`,
`BookRepository`, `TranscriptRepository`, `ReviewRepository`,
`AttributionRepository`, `SpeakerDetector`, `ClipStore`, `JobRepository`;
`new(extractor, books, transcripts, reviews, attributions, detector, clips,
jobs)` with `#[allow(clippy::too_many_arguments)]`.

`run(job_id, book, source) -> Result<BookUpdateReport, RunUpdateBookError>`
has `RunExtractBook::run`'s shape exactly (start → inner → succeed/fail →
save → return). Inner `update`, in this order (the order is what keeps a
crash from leaving transcripts pointing at the wrong text):

1. `old = books.get(book)` → `BookNotFound`.
2. `extracted = extractor.extract(&source)`; `chapters =
   canonical_chapters(extracted.chapters)?`.
3. `diff = diff_chapters(old.chapters(), &chapters)`; `diff.kept == 0` →
   `NothingInCommon(book)`.
4. `new_book = Book::new(old.id(), &canonicalize(&extracted.title),
   &canonicalize(&extracted.author), source.book_source(), chapters)?`.
5. `attribution = match attributions.get(book).await? { Some(_) =>
   Some(attribution_from_detection(&new_book, detector.detect(&new_book).await?)?),
   None => None }`. This runs **before** anything is saved.
6. For each `t` in `transcripts.find_by_book(book)`: `old_sealed =
   t.sealed_len()`; `removed = t.truncate_from_chapter(ChapterIdx::new(u32::try_from(kept)
   .expect("a book has far fewer than u32::MAX chapters")))?` (if the transcript would become empty, `WouldBeEmpty` cannot
   happen since `kept >= 1` and every transcript covers chapter 0; let it
   propagate as `Transcript(_)` anyway). If `removed` is non-empty: save
   `t`; count it in `transcripts_trimmed`; for each removed segment with
   `id >= old_sealed`, `let _ = clips.delete(seg.render.clip).await;`
   (best-effort, same as finalize); then if `reviews.get(t.id())` is
   `Some(r)`, keep only entries with `id < t.segments().len()`, and if any
   were dropped save `Review::from_stored(t.id(), kept_entries)`.
7. `books.save(&new_book)`; then if `attribution` is `Some`, save it.
8. Build the report: `edited` from `diff.edited` with **new** titles;
   `dropped` = old chapters `[kept..]` with old indices/titles; `added` = new
   chapters `[kept..]`.

Errors (`thiserror`, transparent `#[from]` where the type is a port or
domain error): `JobNotFound`, `BookNotFound`, `NothingInCommon(BookId)` ("the
new source shares no leading chapter with book {0}; extract it as a new
book instead"), `Transition`, `Jobs`, `Extractor`, `Detector`, `Chapter`,
`Book`, `Attribution(AttributionError)`, `Transcript(TranscriptError)`,
`Books`, `Transcripts`, `Reviews`, `Attributions`.

Tests: one doctest on `RunUpdateBook::run` (the War Games shape: a finalized
3-segment transcript over `[Title page, Chapter 1, Notes]`, re-imported as
`[Title page (new body), Chapter 1, Chapter 2, Notes]`; assert the report,
the book's 4 chapters under the same id, the transcript at 2 segments and
fully sealed, job `Succeeded`). `#[cfg(test)]` tests:

| Test | Asserts |
|---|---|
| `start_fails_for_an_unknown_book` | `BookNotFound`; `jobs.list()` empty |
| `run_job_not_found` | `JobNotFound` |
| `run_refuses_a_source_with_nothing_in_common` | `NothingInCommon`; book unchanged; job `Failed` |
| `run_prunes_reviews_of_removed_segments` | review entries for ids ≥ new length gone, earlier ones kept |
| `run_deletes_clips_only_of_removed_unsealed_segments` | unfinalized transcript: removed segment's clip gone, kept segments' clips present |
| `run_redetects_speakers_when_the_book_had_an_attribution` | seeded attribution replaced by one with the `FakeSpeakerDetector`'s hash |
| `run_leaves_attributions_alone_when_there_were_none` | `attributions.get` still `None` |

### Step 6 — `app`: `ExtendTranscript` (in `generate_audiobook.rs`)

1. `RunGenerateAudiobook::generate` passes `Voicing { narrator:
   plan.narrator().clone(), narration: *plan.narration() }` to
   `Transcript::new`.
2. `render_segments` gains a `first_id: usize` parameter;
   `SegmentId::new(first_id + index)` (same `expect` message). `generate`
   passes `0`.
3. Add `RunGenerateAudiobookError` variants `TranscriptNotFound(TranscriptId)`,
   `NothingToAppend(TranscriptId)` ("transcript {0} already covers every
   chapter of its book"), `TranscriptChanged(TranscriptId)` ("transcript {0}
   changed while new chapters were being narrated"), and
   `Attribution(#[from] AttributionError)`.
4. **`StartExtendTranscript<T, B, J, Q, I>`**, `new(transcripts, books,
   jobs, queue, ids)`, `run(transcript) -> Result<JobId,
   StartExtendTranscriptError>`: fetch transcript (`TranscriptNotFound`),
   fetch its book (`BookNotFound`), `NothingToAppend` if
   `transcript.next_chapter().get() as usize >= book.chapters().len()`,
   then save `Job::new(id, JobKind::ExtendTranscript)` and
   `enqueue_extend_transcript`. Nothing is persisted on error. Errors:
   those three plus `Transcripts`, `Books`, `Jobs`, `Queue`.
5. **`RunGenerateAudiobook::extend(&self, job_id, transcript: TranscriptId)
   -> Result<Option<usize>, RunGenerateAudiobookError>`**: `run`'s shape
   (start → inner → `Ok(None)` leaves the job, `Ok(Some(_))` succeeds, `Err`
   fails). Returns how many segments were appended. Inner `extend_inner`:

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
        // that no longer fits them errors here instead of panicking in
        // `segment`.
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

Restricting the attribution to new chapters matters for `plan_generation`
too: it validates *every* span's label, and a label detected in an old
chapter that nobody cast must not block narrating the new ones.

Update the module doc (first paragraph) to mention extension.

Tests: one doctest on `extend` (book of 2 chapters; transcript covering
chapter 0 only, fully sealed, voiced `en-US-Jenny`; after `extend` the
transcript has 2 segments, segment 1 is chapter 1 with id 1 and voice
`en-US-Jenny`, `sealed_len()` still 1, revision bumped by 1). Plus:

| Test | Asserts |
|---|---|
| `start_extend_refuses_when_nothing_is_missing` | `NothingToAppend`; `jobs.list()` empty |
| `extend_skips_dicts_deleted_since_generation` | transcript lists an absent dict id; job succeeds |
| `extend_requires_an_attribution_for_a_cast_transcript` | voicing `Cast`, no attribution → `AttributionMissing`; job `Failed`; transcript unchanged |
| `extend_only_validates_labels_in_new_chapters` | cast transcript; attribution has an unresolvable label in chapter 0 and a resolvable, cast one in chapter 1 → succeeds; new segment voiced with the cast voice |

### Step 7 — `app`: finalize appends; analyze skips sealed segments

`finalize_audiobook.rs`, `finalize`:

```rust
let transcript = ...;                    // as now
let book = ...;                          // as now
let existing = self.audio.get(transcript_id).await?;
if transcript.is_finalized()
    && existing.as_ref().is_some_and(|a| !a.is_stale_for(&transcript))
{
    return Err(AlreadyFinalized(transcript_id));
}
let sealed = transcript.sealed_len();
let base = if sealed == 0 {
    None
} else {
    let audio = existing.ok_or(SealedAudioMissing(transcript_id))?;
    Some(M4bBase { handle: audio.path().to_owned(), chapters: transcript.sealed_chapters() })
};
let spec = M4bSpec::build(&transcript, book.chapters()).with_tags(book.title(), book.author());
let tail = &transcript.segments()[sealed..];
// total = tail.len() + 1; resolve clip handles for `tail` only;
// MuxReporter { segments: tail count, .. }
let written = match &base {
    Some(base) => self.writer.append(transcript_id, base, &spec, &clips, &reporter).await?,
    None => self.writer.write(transcript_id, &spec, &clips, &reporter).await?,
};
// ...unchanged: take_failure, None → Ok(None), final advance_progress,
// re-fetch `current`, revision check, FinalizedAudio::new + save...
current.seal_all();
self.transcripts.save(&current).await?;
for segment in &current.segments()[sealed..] {
    let _ = self.clips.delete(segment.render.clip).await;
}
```

Add `SealedAudioMissing(TranscriptId)` ("transcript {0} has segments in a
finished audiobook that no longer exists, so it can't be rebuilt"). Update
the `run` doc to describe append mode (fully sealed + stale m4b, e.g. after
an update that only removed chapters, rebuilds by cutting with zero new
clips). Fix the doctest's `mark_finalized` references to `is_finalized`.
New tests:

| Test | Asserts |
|---|---|
| `run_appends_unsealed_segments_to_the_existing_m4b` | 3 segments over chapters 0,1,2, `seal_through(2)`, `FinalizedAudio::from_stored(id, revision, "m4b://old")` seeded; `writer.last_append()` = `(id, M4bBase { handle: "m4b://old", chapters: 2 }, [tail handle])`; `last_write()` is `None`; transcript fully sealed; tail clip deleted, sealed clips not queried |
| `run_fails_when_sealed_audio_is_missing` | `seal_through(1)` on a 2-chapter transcript, no `FinalizedAudio` → `SealedAudioMissing`; job `Failed` |
| `run_rebuilds_a_fully_sealed_transcript_whose_m4b_is_stale` | `seal_all`, seeded audio at an older revision → `append` with empty clips; succeeds |

`analyze_segments.rs`: keep the `Finalized` error for a fully sealed
transcript. Otherwise `total` = unsealed count, iterate
`transcript.segments()[transcript.sealed_len()..]`, and compute
`completed` from the position within that slice. Fix
`run_refuses_a_finalized_transcript` (`seal_all`). Add
`run_analyzes_only_unsealed_segments`: 2 chapters, `seal_through(1)`, clip
store seeded **only** for segment 1 → succeeds (it would be `ClipMissing`
if it touched segment 0).

Fix the remaining `Transcript::new` call sites in `app`
(`use_cases/audit.rs`, `regenerate_segments.rs`, `analyze_segments.rs`,
`finalize_audiobook.rs`, `generate_audiobook.rs` tests). Run `cargo test -p app`.

### Step 8 — `adapter-media`: read an m4b back, write with a base

**New `src/mp4_read.rs`** (`mod mp4_read;` in `lib.rs`):

```rust
//! Reading back an m4b's audio and chapter positions, so a later write can
//! copy its leading chapters byte-for-byte instead of re-encoding them.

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
- Open the file. Walk **top-level** boxes by seeking (8-byte header; size
  `1` means a 64-bit size follows; size `0` means "to end of file"). Read
  only `moov` into memory (War Games' is 20 MB). No `moov` →
  `Mp4Error::Unreadable { path, reason: "no moov box" }`.
- Write a small in-memory box iterator over `&[u8]` (same header rules) and
  find each `trak`'s `mdia/hdlr` handler type (bytes 8..12 of the `hdlr`
  body), `mdia/mdhd` timescale (version 0: body bytes 12..16; version 1:
  20..24), and `mdia/minf/stbl`.
- **Audio** (`soun`, exactly one, else `Unreadable`): `stsd` → first entry
  `mp4a` → its child `esds` starts after the 28-byte audio sample entry
  body. In `esds` (after 4 bytes of version/flags), walk descriptors (tag
  byte, then a size of 1–4 bytes, 7 bits each, continuation in the high bit)
  into `0x03` (skip its 3 header bytes, or more if its flags say so; this
  crate's and ffmpeg's set none), then `0x04` (skip 13 bytes), then `0x05`;
  its first two bytes are the AudioSpecificConfig: `object_type = b0 >> 3`,
  `frequency_index = ((b0 & 7) << 1) | (b1 >> 7)`, `channel_config = (b1 >>
  3) & 0x0F`. `stsz`: a non-zero `sample_size` means every frame is that
  size. `stco` or `co64` gives chunk offsets; `stsc`'s `(first_chunk,
  samples_per_chunk)` runs expand to a per-chunk frame count. The sum of
  chunk frame counts must equal `sizes.len()`, else `Unreadable`.
- **Chapters**: the `text` track's `stts` durations in its `mdhd` timescale
  give starts `0, d0, d0+d1, ...`; each start converts to a frame as
  `ceil(start * rate / (timescale * 1024))`, computed in `u128`. With no
  `text` track, fall back to `moov/udta/chpl` (version byte, 3 flag bytes,
  4 reserved, a count byte, then per entry a `u64` start in 100 ns units
  (timescale 10,000,000), a length byte, and the title). Neither present →
  `Unreadable { reason: "no chapters" }`.

`Mp4Error` gains `Unreadable { path: String, reason: &'static str }` and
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

- After writing `head`, if there's a base: open `base.path`; walk
  `source.chunks` with a running frame index; for each chunk take `n =
  min(count, frames - copied)` frames, read their bytes (sum of the sizes)
  at the chunk's offset, call `audio.take_frames(source.format,
  &sizes[copied..copied + n], base.path)?`, write the bytes, and stop once
  `copied == frames`. **Drop the base `File` before returning** (scope it).
- `Audio::take_frames(format, sizes, path)` records the frames the way
  `take_part`'s loop does (format check → `MixedFormats`; push size; advance
  offset; cut chunks at `CHUNK_TARGET`). Factor the shared per-frame
  bookkeeping into one private `push_frame(size)` used by both.
- Chapter start frames: `Frame(f)` → `f`; `Part(i)` → `part_starts[i]`
  (absolute, base frames included, since `audio.frames()` counts them).
- Update the module doc: layout unchanged; the audio may begin with frames
  copied from an earlier file.

**`lib.rs`**:
- Move `write`'s body into a private `async fn build(&self, transcript,
  base: Option<&M4bBase>, spec, clips, progress)`. `write` calls
  `build(.., None, ..)`, `append` calls `build(.., Some(base), ..)`.
- In `build`, when there's a base: `source = mp4_read::read(Path::new(&base.handle))`
  **first**, before encoding anything. Error with `TooFewChapters` if
  `base.chapters > source.chapter_starts.len()` or `base.chapters >
  spec.chapters().len()`. `cut = source.chapter_starts.get(base.chapters)
  .copied().unwrap_or(source.sizes.len() as u64)`. Plan parts from
  `spec.tail(base.chapters)` (only that spec feeds `plan_parts`). Kept
  chapters are `spec.chapters()[..base.chapters]` with
  `ChapterStart::Frame(source.chapter_starts[i])`. Tail chapters come from
  the tail spec's marks via `ChapterStart::Part(first_part)`, as today.
  Without a base, behaviour is exactly today's.
- Rename: if `tokio::fs::rename(&scratch, &destination)` fails with
  `ErrorKind::PermissionDenied`, remove the scratch file and return new
  `FfmpegM4bError::DestinationInUse { path }` ("{path} is open in another
  program (an audiobook server or player?); close it and finalize again").
- Update the crate doc: append mode, and that the m4b being read is closed
  before the rename.

Tests:
- `mp4_read` unit tests (`#[tokio::test]`, `tempfile`): write two ADTS part
  files from `crate::adts::tests::frame`, `mp4::write` them with two
  chapters, then `read` the result: `format` is 24 kHz mono AAC-LC,
  `sizes.len()` equals total frames, chunk counts sum to it,
  `chapter_starts == [0, frames_in_part_0]`. A second test round-trips with
  a `BaseAudio` of the first file cut after its first chapter plus a third
  part, and checks the frames and chapter starts of the result. One plain
  `#[test]` for the `ceil` conversion: frame `f` → `floor(f*1024*1000/rate)`
  ms → back to `f`, for `f` in `0..10_000` at 24000 and 44100.
- Integration test in `tests/finalize.rs`,
  `append_keeps_leading_chapters_and_replaces_the_rest`: write a 3-chapter
  book (one 1-second clip per chapter) and probe its chapter starts; build
  a 4-segment transcript over chapters `[0, 1, 2, 3]` (titles "Chapter
  0..3") and `append` with `M4bBase { handle: <first file>, chapters: 2 }`
  and two new clips. Probe: 4 chapters; the first two starts equal the
  original's within 0.001 s; duration in `4.0..4.6`; full decode with no
  stderr. Extend `probe` (or add a sibling helper) to return chapter titles
  via `chapter_tags=title`, and assert the titles are "Chapter 0..3".

Fix `plan.rs`'s test helper and `tests/finalize.rs`'s `one_second_clips`
for the new `Transcript::new` argument.

### Step 9 — `adapter-store`

`transcript.rs`:

```rust
#[derive(Serialize, Deserialize)]
enum NarrationRow { NarratorOnly, Cast { uncast: UncastPolicyRow } }
#[derive(Serialize, Deserialize)]
enum UncastPolicyRow { Reject, UseNarrator }
#[derive(Serialize, Deserialize)]
struct VoicingRow { narrator: String, narration: NarrationRow }
```

`TranscriptRow` gains `#[serde(default)] voicing: Option<VoicingRow>` and
`#[serde(default)] sealed: Option<usize>`; keep `finalized` (written as
`is_finalized()`, read only as a fallback). On save write `Some` for both.
On load:
- `voicing`: the row's, else **inferred**: narrator = voice of the first
  segment whose speaker is `Narrator` (else segment 0's voice); narration =
  `NarratorOnly` if every segment is `Narrator`, else `Cast { uncast:
  UseNarrator }` (the only choice that can't fail a later extension).
  Comment this as a migration for rows saved before voicing was recorded.
- `sealed`: the row's, else `len` if `finalized`, else `0`; apply with
  `transcript.seal_through(n).map_err(err)?`.

`tests/transcript.rs`: replace the `mark_finalized` round trip with
`seal_through` + voicing `Cast { uncast: Reject }`, and add
`legacy_rows_infer_voicing_and_sealing`: write a pre-change row with the
public `SqliteStore::save_row("transcripts", id, &value)`, where `value` is
a `serde_json::json!` literal in the old shape (`serde_json` is a normal
dependency of `adapter-store`, so integration tests can use it). Use two
chapters with one segment each, `"speaker": "Narrator"` (unit variants
serialize as bare strings, which is how the real db stores them), `voice:
"simon"`, `"finalized": true`, and no `voicing`/`sealed` keys. Load it with
`TranscriptRepository::get` and assert `voicing() ==
&Voicing::narrator_only(simon)`, `sealed_len() == 2`, and `is_finalized()`.
Copy the exact row shape from `TranscriptRow`/`SegmentRow`/`RenderedRow`/
`UtteranceRow` in `src/transcript.rs`.

`job.rs`: `JobKindRow::{UpdateBook, ExtendTranscript}` and both `From`
arms. `queue.rs`: both enqueue methods in the existing style;
`tests/queue.rs`: one call each, asserting `Ok`. Fix the other tests'
`Transcript::new` call sites.

### Step 10 — `adapter-http`

`dynports.rs` (`DynM4bWriter` at `:598`): add `append_m4b(...)` mirroring
`write_m4b` (`:608`), forward it in the blanket impl (`:618`) to
`M4bWriter::append`, and add `append` to `impl M4bWriter for
M4bWriterHandle` next to its `write` (`:636`).

`state.rs`: `JobResults` becomes

```rust
#[derive(Clone, Default)]
pub struct JobResults {
    links: Arc<Mutex<BTreeMap<JobId, Link>>>,
    reports: Arc<Mutex<BTreeMap<JobId, serde_json::Value>>>,
}
```

Keep `set`/`get`; add `set_report(&self, job, report: serde_json::Value)`
and `report(&self, job) -> Option<serde_json::Value>`. If `JobResults` is
currently a tuple struct constructed with `JobResults::default()`, that
call keeps working.

`routes/jobs.rs`:
- `job_kind_str`: `UpdateBook => "update_book"`, `ExtendTranscript =>
  "extend_transcript"`.
- `JobDto` gains `#[serde(skip_serializing_if = "Option::is_none")] pub
  report: Option<serde_json::Value>`; `job_dto(job, result, report)`; every
  caller passes `state.results.report(job.id())`.
- `CreateJobRequest::UpdateBook { book: String, source:
  ExtractionSourceRequest }` and `ExtendTranscript { transcript: String }`.
- Error maps: `StartUpdateBookError::BookNotFound` → 404, others 500;
  `StartExtendTranscriptError::{TranscriptNotFound, BookNotFound}` → 404,
  `NothingToAppend` → `ApiError::conflict`, others 500.
- Dispatch arms mirror `ExtractBook`/`GenerateAudiobook`. `UpdateBook`'s
  `Run` is `RunUpdateBook::new(state.extractor.clone(), store, store, store,
  store, &state.detector, state.clips.clone(), store)`; on `Ok(report)`,
  `results.set(job, "book", "/books/{id}")` and `results.set_report(job,
  json!({...}))` with shape

  ```json
  {"kept": 49,
   "edited":  [{"index": 0,  "title": "Title page"}],
   "dropped": [{"index": 49, "title": "Notes"}, {"index": 50, "title": "Work details"}],
   "added":   [{"index": 49, "title": "Chapter 49"}, {"index": 50, "title": "Notes"}, {"index": 51, "title": "Work details"}],
   "transcripts_trimmed": 1}
  ```

  (`title` is `null` for an untitled chapter). `ExtendTranscript`'s `Run`
  is `RunGenerateAudiobook::new(...)` built exactly as in the
  `GenerateAudiobook` arm, then `.extend(job_id, transcript_id)`; on
  `Ok(Some(_))` link `"transcript"` to `/transcripts/{id}`.
- Module doc: nine kinds now; still only `CleanSegments` has none.

`routes/audit.rs` `TranscriptDto` and `routes/library.rs`
`TranscriptSummaryDto`: add `pub sealed_segments: usize` and `pub chapters:
u32` (= `transcript.next_chapter().get()`, the number of chapters it
covers). Keep `finalized`. Fix the `Transcript::new` call sites in
`audit.rs`'s tests.

### Step 11 — `bin` smoke test

In `crates/bin/tests/http_smoke.rs`, generalize the fixture into
`write_book(dir: &Path, chapters: &[(&str, &str)])` (title, paragraph text):
one `chapterN.xhtml` per entry, manifest/spine/nav built from the list.
`write_sample_book` becomes `write_book(dir, &[("Chapter One", "It was a
dark and stormy night.")])`, so the existing tests' bytes are unchanged.

New test `update_extend_and_append_over_http` (same setup as the first test):
1. Extract `[("Chapter One", A), ("Chapter Two", B), ("Notes", N)]`,
   generate, finalize. Record the m4b's chapter starts with `ffprobe
   -show_chapters`.
2. Write the update `[("Chapter One", A2), ("Chapter Two", B), ("Chapter
   Three", C), ("Notes", N)]` to a second dir. `POST /jobs {"kind":
   "update_book", "book": id, "source": {"type": "epub", "path": ...}}` →
   `202` → `succeeded`. Its `report`: `kept == 2`, `edited` titles
   `["Chapter One"]`, `dropped` `["Notes"]`, `added` `["Chapter Three",
   "Notes"]`, `transcripts_trimmed == 1`.
3. `GET /books/{id}/transcripts`: `chapters == 2`, `sealed_segments == 2`.
   `GET /books/{id}`: 4 chapters.
4. `POST /jobs {"kind": "extend_transcript", ...}` → `succeeded`; transcript
   now 4 segments, `sealed_segments == 2`, `finalized == false`. A second
   `extend_transcript` → `409`.
5. Finalize → `succeeded`. `ffprobe`: 4 chapters, titles `Chapter One,
   Chapter Two, Chapter Three, Notes`; the first two starts equal step 1's
   within 0.001 s. Transcript `finalized == true`; the new segments' clips
   return `404` from `/clips/{id}/audio`.
6. `update_book` with a source whose first chapter shares neither title nor
   body → job `failed`, reason contains "shares no leading chapter".

Update the file's `//!` header.

### Step 12 — web

Read `docs/ui-styleguide.md` first (`CLAUDE.md` requires it).

- `api/jobs.rs`: `CreateJob::UpdateBook { book: String, source:
  ExtractionSource }`, `CreateJob::ExtendTranscript { transcript: String }`;
  `Job` gains `#[serde(default)] pub report: Option<UpdateReport>` with
  `UpdateReport { kept: u32, edited, dropped, added: Vec<ChapterRef>,
  transcripts_trimmed: u32 }` and `ChapterRef { index: u32, title:
  Option<String> }`, all `#[serde(default)]`-tolerant. Add
  `ChapterRef::label(&self) -> String` (title, else `format!("Chapter {}",
  index + 1)`).
- `api/audit.rs`: `Transcript` gains `#[serde(default)] pub
  sealed_segments: u32`; `TranscriptSummary` gains `sealed_segments` and
  `chapters`, both `#[serde(default)]`.
- `components/vocab.rs`: `NewChaptersBadge { count: usize }` → `Badge`
  `Tone::Warning`, `Glyph::Plus`, label `"1 new chapter"` / `"{n} new
  chapters"`. Export from `components/mod.rs`. Add the row `("Transcript",
  "book has chapters it doesn't cover", "Warning", "Plus", "N new chapters")`
  to `StatusVocabulary` in `styleguide.rs`, and the same row to §6 of
  `docs/ui-styleguide.md`.
- `pages/book_detail.rs`, panel 1 "Extract": an "Update from new epub"
  button (`.btn .btn-sm`, `Glyph::Refresh`) toggles a `.stacked-form` with an
  epub file input. Picking a file uploads it (`upload_epub`, as
  `library.rs` does), starts `CreateJob::UpdateBook`, and `await_job`s it.
  While running, the control is disabled with `Glyph::Spinner`
  "Updating…". On success, show an `Alert` (`Tone::Info`) built from the
  report, e.g. "Added 3 chapters: Chapter 49, Notes, Work details.
  Replaced 2: Notes, Work details. Changed but already narrated: Title
  page.", omitting empty clauses, then `reload()`. On failure, show the
  reason in an `Alert` (`Tone::Danger`).
- Same page, "Already generated" rows: when `book.chapters.len() >
  t.chapters`, add `NewChaptersBadge` to `row-meta` and a `.btn .btn-sm`
  "Narrate new chapters" to `row-actions` that starts
  `CreateJob::ExtendTranscript`, shows a `ProgressBar` (`await_job_with`, as
  generation does) keyed per transcript id like `deleting` is, and
  `reload()`s on success; failures go to `error`. At most one
  `.btn-primary` stays on the page, so this is `.btn`.
- `pages/audit.rs`: `let sealed = t.sealed_segments;`. A segment is
  editable when `seg.id >= sealed`; the play button and review buttons
  render only for editable segments (the review badge still shows). The
  Analysis panel renders when `!is_final` (unsealed segments exist), and its
  hint says it scans "segments not yet in the finished audiobook". The
  finalize button shows when `finalize_pending || !is_final ||
  finalized.get().is_some_and(|f| f.revision != revision)`. The
  pre-finalize hint, when `sealed > 0`: "Finalizing adds the new chapters to
  the existing m4b, then deletes their segment audio. Fix any problem
  segments first." Keep the existing hints otherwise.

Build with `cd web && cargo build --target wasm32-unknown-unknown` and
`cargo clippy --target wasm32-unknown-unknown`: both clean.

### Step 13 — docs

`docs/architecture.md`: one Decisions entry, in the established voice,
"**Updating a finalized book appends to its m4b.**" Cover the three user
decisions; the title-or-body matching rule and why (AO3 end matter, with
War Games as the example); `sealed` replacing `finalized` and the
chapter-boundary invariant; `Voicing` and the legacy inference; re-detected
attribution and the panic it prevents; `M4bWriter::append` and why chapter
starts come from the text track (`chpl`'s 255 limits); `JobKind`s
`UpdateBook`/`ExtendTranscript`; the in-memory update report; and the
Windows `DestinationInUse` error. Amend the `gather_context` sentence in
the `GenerateAudiobook` entry: books are now mutated in place by
`UpdateBook`, which keeps attribution consistent by re-detecting. Add the
two pure functions (`diff_chapters`, `M4bSpec::tail`) to "Pure logic".

## Acceptance checks

The full `/check` suite must be green:

```
cargo fmt --all
cargo clippy --workspace --all-targets     # pedantic; zero warnings
cargo test --workspace
python3 -I scripts/check-deps.py
```

If `target/debug/bin.exe` is locked by a running server, run `bin`'s tests
with `cargo test -p bin --target-dir target/verify` and delete
`target/verify` afterwards. Never stop the user's server.

Beyond that:

1. Counts rise by exactly what this plan adds, against the baseline below.
   Report the actual numbers; a mismatch is acceptable only if explained.

   | Suite | Delta | From |
   |---|---|---|
   | `domain` doctests | **+4** | `truncate_from_chapter`, `append`, `generate_params`, `diff_chapters` (the `seal_through` doctest replaces `mark_finalized`'s; `M4bSpec` and `plan_regeneration` doctests are extended, not added) |
   | `app` unit tests | **+15** | Step 5: 7, Step 6: 4, Step 7: 3 finalize + 1 analyze |
   | `app` doctests | **+2** | `RunUpdateBook::run`, `RunGenerateAudiobook::extend` |
   | `adapter-media` unit | **+3** | Step 8's `mp4_read` tests |
   | `adapter-media` `tests/finalize.rs` | **+1** | `append_keeps_leading_chapters_and_replaces_the_rest` |
   | `adapter-store` `tests/transcript.rs` | **+1** | `legacy_rows_infer_voicing_and_sealing` |
   | `bin` `tests/http_smoke.rs` | **+1** | `update_extend_and_append_over_http` |

   Baseline, measured 2026-11-17 before this round (working tree on top of
   `f1c38ab`, uncommitted): `domain` 45 doctests; `app` 61 unit tests + 44
   doctests; `adapter-media` 18 unit + 5 in `tests/finalize.rs`;
   `adapter-store` `tests/transcript.rs` 2; `bin` `tests/http_smoke.rs` 2.
   Expected afterwards: `domain` 49; `app` 76 + 46; `adapter-media` 21 + 6;
   `adapter-store` `tests/transcript.rs` 3; `http_smoke` 3.
2. `cargo test -p bin --test smoke` passes **unedited**.
3. `git diff --stat` lists only files from the table (plus the new files).
4. `grep -rn "serde\|tokio" crates/domain/src` prints nothing.
5. `grep -rn "mark_finalized\|RegenerateProblem::Finalized\|TranscriptError::Finalized" crates web/src`
   prints nothing.
6. Live check, done by the verifier: against a **copy** of `forge-out` (never
   the real one), run `bin` with `--output-dir` pointing at the copy and
   confirm War Games' transcript loads with `sealed_segments == 4148` and
   `chapters == 51`, so the legacy inference works on real rows.

## Out of scope

- Appending to a book whose source is a folder or URL through the UI (the
  API accepts any `ExtractionSource`; the UI offers epub only).
- Re-narrating *edited* earlier chapters. They're reported, never re-done.
- Speaker detection restricted to new chapters (the whole book is
  re-detected).
- Persisting update reports beyond process lifetime.
- A cancel hook during the base-copy pass of `append` (it is a few seconds
  of sequential I/O).
- Reading m4b files this crate didn't write, beyond what the parser above
  handles. ffmpeg-`ipod` files share the layout, but nothing here tests one.
- Cover art, series tags, open questions #2–#5 and #8.
- Any change to how `GenerateAudiobook` itself behaves, beyond recording
  `Voicing` and the `first_id` parameter.

## Risks / notes for the implementer

- **The sealed boundary must stay on a chapter boundary.** If a test needs
  a partially sealed transcript, build it with `seal_through(count)` at a
  chapter change. `SealMidChapter` means the test fixture is wrong, not the
  rule.
- **`append`'s first chapter must be new.** `ChapterOrder` from
  `Transcript::append` in `extend` means `next_chapter()` or the draft
  filter is wrong.
- **Windows rename over an open file** fails. Make sure the base `File` in
  `mp4::write` is dropped before `build` renames. A `DestinationInUse`
  error in the integration test on Windows means it isn't.
- **Frame-exact chapter starts**: if the integration test's kept chapter
  starts differ by one frame (~42 ms at 24 kHz), the `ceil` conversion or
  the timescale read is wrong. Check the unit round-trip test first.
- **`esds` descriptor sizes** are written by this crate as 4-byte forms
  (`0x80 0x80 0x80 len`), but the parser must accept 1–4 byte sizes.
- **Two `InMemoryJobQueue`s** implement `JobQueue` (`app::testing` and
  `adapter-store`). `E0046` means one is missing a method.
- **`FakeM4bWriter`** is used by `adapter-http`'s second smoke test. Its
  `append` must exist or that crate won't compile.
- **Clippy pedantic** will want `#[allow(clippy::too_many_arguments)]` on
  `RunUpdateBook::new` and possibly `too_many_lines` on `build`/`create_job`
  (the latter already has it). Add allows only where the lint fires.
- **Do not "fix" `gather_context`'s content-hash mirroring.** The plan
  keeps it and makes it safe by re-detecting on update.
- **If a fact in Context turns out wrong** (a signature, a file layout),
  stop and report rather than improvising around it.

## Routing log

