# Architecture

Status key: **[done]** implemented in `domain`, **[next]** planned, **[later]**.

## Behaviors

Everything long-running is a **job** executed by a worker; REST returns
`202 Accepted` with a job id and clients poll `GET /jobs/{id}`.

| Area | Use cases |
|---|---|
| Jobs (worker-executed) | `ExtractBook`, `ExtractSpeakers`, `GenerateAudiobook`, `AnalyzeSegments`, `RegenerateSegments`, `CleanSegments`, `FinalizeAudiobook`, `UpdateBook`, `ExtendTranscript` |
| Job control | `GetJob`, `ListJobs`, `CancelJob` |
| Library | `GetBook`, `ListBooks`, `SetBookTags`, series CRUD, `AddToSeries`, `Reorder` |
| Audiobook library import | `ListLibraryEbooks`, `StartImportLibraryEbook` (fetch, then an ordinary `ExtractBook` job) |
| Speakers | `ListSpeakers`, `RegisterSpeaker`, `LinkAlias`, `RenameSpeaker`, `MergeSpeakers`, `GetAttribution` |
| Narration config | pronunciation dict CRUD, `ListEngines`, `ListVoices`, `RefreshVoices`, `AssignVoice`/`UnassignVoice`/`GetCasting` |
| Audit | `GetTranscript` (segments with computed starts), `GetClip`, `GetAnalysis`, `GetFinalizedAudio`, `GetReviewStatus`, `SetReviewStatus` |

Each job kind has a synchronous `Start*` use case (preflight, persist, enqueue)
and an async `Run*` that the worker calls. The worker is a *driving adapter*,
like an HTTP handler: use cases don't know who invoked them.

## Domain model

**Book** **[done]**: id, title, author, `BookSource` (data only: `Folder |
Epub | Ao3 | Url`), `Vec<Chapter>`, tags. "Already extracted text" is just an existing
`Book`. A book needs a non-empty title and at least one chapter; a chapter
needs a non-empty body (title is optional). Tags are free-text labels with no
kinds; `Book::set_tags` normalizes rather than rejects (trimmed, blanks
dropped, unique ignoring case, sorted ignoring case).

**Series** **[done]**: name; members are `Ordered(Vec<BookId>)` or `Unordered(BTreeSet<BookId>)`.
Books are referenced by id (series can span authors).

**Speaker** (global) **[done]**: id, name, aliases. `SpeakerRef = Narrator | Character(SpeakerId)`.
The narrator is a variant, not a row.

**Attribution** **[done]** (output of `ExtractSpeakers`, stored separately
from `Book`): `book: BookId`, `content_hash: ContentHash`, `spans:
Vec<DialogueSpan>` — a flat list (not nested per chapter, to avoid an empty
placeholder for every narrator-only chapter), each `DialogueSpan { chapter,
range: Range<usize>, label: SpeakerLabel }` a byte range into that chapter's
body. Text outside any span is narrator. `SpeakerLabel` is the raw, detected
label — it is *not* resolved to a `SpeakerId` here; that happens through
names/aliases at plan time, so merging/renaming speakers never rewrites
attribution. `Attribution::new(book, chapters, content_hash, spans)`
validates every span's chapter exists, that spans are in non-decreasing
`(chapter, start)` order and non-overlapping within a chapter, and that each
span is in bounds and on char boundaries (empty `spans` is valid — an
all-narrator book). `is_stale(current_hash)` mirrors `Analysis`'s/
`FinalizedAudio`'s staleness-by-comparison idea.

**Pronunciation** **[done]**: `PronunciationDict` is *either* `Respelling` *or*
`Ipa` content (never mixed). `required_capabilities()` says whether an engine
needs `Capability::Ipa`. `Lexicon::compile(&[dicts])` merges an ordered
selection (later overrides earlier); `apply(text)` returns an `Utterance`.

**Utterance** **[done]**: spoken text (respellings applied) + `IpaSpan`s (byte
ranges). Engine adapters render IPA into their own markup; the domain contains
no SSML.

**Casting** **[done]**: per engine, `speaker -> voice`. The narrator voice is a
job parameter, not part of the casting. Assigning a voice doesn't validate it
against the engine (voices are validated at use time, per Decisions below).
`resolve(speaker, narrator, uncast: UncastPolicy)` gives the narrator's voice
for `SpeakerRef::Narrator`, a character's assigned voice if any, or — per
`UncastPolicy::Reject | UseNarrator` — an error or the narrator's voice.

**Transcript** **[done]**: id, book, engine (fixed for the transcript), ordered
dict ids, `Vec<Segment>`, `revision`. A `Transcript` only exists when every
segment has audio; in-flight progress belongs to the job. Segment starts are
*not stored*; `timeline()` computes prefix sums of integer-millisecond
durations. `replace_render` swaps one segment's audio, returns the old render,
and bumps `revision`. The first `sealed` segments are in the finished m4b and
have no clips (`seal_through`; fully sealed is finalized, and the boundary is
always a chapter boundary); `replace_render` refuses a sealed segment.
`truncate_from_chapter` drops a tail and `append` adds new chapters, each
bumping `revision`. An optional `Voicing { narrator, narration }` records what
the transcript was generated with, inferred from its segments when absent.

**Segment**: id (= position), chapter, speaker, original `text` (what an auditor
reads), `spoken: Option<String>` (a spoken-only override of `text`; `None`
means `text` is spoken), and `Rendered { voice, utterance, clip, duration }`.
Clips are immutable, addressed by `ClipRef`.

**SegmentDraft** **[done]** (`segment(book, attribution, limits)`'s output,
pure, infallible): `{ chapter, speaker: Option<SpeakerLabel>, text }` — a
not-yet-rendered `Segment`. `speaker` is the *raw* label, not a resolved
`SpeakerId`: label resolution happens later, at plan time (reusing
`plan_generation`'s label-matching logic), using a speaker roster
`segment()` doesn't have access to. Turning a `SegmentDraft` into a real
`Segment` (resolving the label, rendering audio) happens outside `domain`'s
pure logic. `SegmentLimits { target_chars }` is a *soft* length target, not a
hard cap — see Generation semantics' `TtsEngine` note. The only hard segment
boundary is a speaker change; within one speaker's stretch of text, whole
paragraphs (blank-line separated — an assumption tied to still-open question
#4) are packed greedily toward `target_chars` without ever being split; a
paragraph that alone exceeds the target just stands as its own segment.

**Job** **[done]**: `id: JobId`, `kind: JobKind` (the kinds above, including `UpdateBook` and `ExtendTranscript`, a plain
tag with no payload), `state: JobState` (`Queued | Running{progress:
Progress} | Succeeded | Failed{reason} | Cancelled`), each variant carrying
only its valid data. `Progress { completed, total }` validates `completed <=
total`. Transitions (`start`/`advance`/`succeed`/`fail`/`cancel`) are `&mut
self` methods returning `Result<(), JobError>`, leaving state unchanged on an
invalid transition; `fail` is only reachable from `Running` (preflight
happens before a `Job` exists, so a persisted job has already passed it).
`Job` holds only identity/kind/state — per-run parameters (which book, which
transcript, ...) aren't modeled yet and aren't part of this type.

**Finalized audio** **[done]**: `FinalizedAudio { transcript, revision, path }`.
The m4b is derived; it is stale when the transcript's `revision` has moved.
`path` is an opaque, externally-supplied handle to wherever `adapter-media`
wrote the file (filesystem path, URL, whatever) — `domain` just stores and
compares it, the same arm's-length treatment as `ContentHash`.
`FinalizedAudio::new(transcript, path)` captures `transcript`'s id and
current revision and validates `path` is non-empty; `is_stale_for` mirrors
`Analysis`'s.
`M4bSpec::build` (pure) **[done]**: groups a transcript's `timeline()` entries
into `ChapterMark { idx, start, end, title }` by consecutive chapter, looking
up each chapter's title by position in a `&[Chapter]` slice (missing/
out-of-range just means no title, not an error); only the ffmpeg call that
turns a spec into an actual m4b file is I/O, and that lives in `adapter-media`.

**Library entry** **[done]**: `LibraryEntry { book, transcript, handle }`,
which transcript of a book is in the audiobook library and the library's opaque
handle for it. Stored per book, so a book can never have two transcripts in the
library. `LibraryEntry::new` trims the handle and rejects an empty one;
`holds(transcript)` says whether a given transcript is the one in the library.
`plan_publication` takes the book's entry and turns it into the
`AlreadyInLibrary` / `OtherInLibrary` preflight problems, or a `replaces()` on
the plan.

**Library link** **[done]**: `LibraryLink { book, work }`, the work in the
audiobook library that a book is the same work as (the library already holds
its ebook, say). `work` is opaque, like `LibraryEntry::handle`: the library
adapter's own reference. Stored per book, so a book is linked to at most one
work; independent of `LibraryEntry` (taking audio out of the library leaves
the link). `plan_publication` turns it into the plan's `Placement`:
`Existing { work, title }` for a linked book, `New(ShelfLocation)` otherwise.
One or the other, so a linked book cannot also be filed by its own details.

**Analysis** **[done]**: `transcript: TranscriptId`, `revision` (the
transcript revision it was computed against — stale, via `is_stale_for`,
once that moves, the same idea as `FinalizedAudio`'s staleness), `flagged:
Vec<SegmentAnalysis>`. A `SegmentAnalysis { segment, findings: Vec<Finding> }`
is never present with zero findings; a `Finding { range: Range<Millis>,
kind: IssueKind }` (`DeadAir | NoiseArtifact`) is a time range within that
segment's clip. `Analysis::new(transcript, flagged)` validates every
findings range is in-bounds, sorted, and non-overlapping per segment (the
same loop `Utterance::new` uses for `IpaSpan`s, timed in `Millis` instead of
byte offsets) and that no segment is flagged twice. This is what
`AnalyzeSegments` (see Behaviors) produces for a human to review before
deciding what to send to `RegenerateSegments`.

**Review** **[done]**: per-segment *human* triage state, kept separate from
`Analysis`'s automated findings — a human auditor's own record of which
segments they've already looked at, not something `AnalyzeSegments` produces.
`ReviewStatus::{Ok, Flagged, Fixed}` plus an optional free-text note;
`Review { transcript: TranscriptId, entries: BTreeMap<SegmentId,
SegmentReview> }`, where absence from `entries` means "unreviewed" (only
explicit decisions are persisted, nothing defaults to "ok"). Unlike
`Analysis`/`FinalizedAudio`, this has no staleness-by-revision concept:
`SegmentId` is a stable position and nothing in this codebase re-segments an
already-rendered `Transcript`, so a review entry never needs to be
invalidated out from under the segment it describes.

**Markup** **[done]**: inline formatting kept *beside* text, never in it.
`TextStyle::{Italic, Bold, Strikethrough}`; `StyleSpan { range: Range<usize>,
style }` is a byte range; `Marks` is a validated list of them (sorted by
start, none empty, no two of the same style overlapping; different styles may
overlap or nest, so bold italic works). `Marks::fits(text)` checks bounds and
char boundaries. `Chapter` (`Chapter::with_marks`) and `Segment` carry
`Marks`; `Utterance` does not, so nothing reaches a TTS engine.

## Pure logic (domain, no mocks needed)

`Lexicon::{compile, apply}` [done]; `Transcript::{new, timeline, replace_render}`
[done]; `Casting::{resolve, reassign}` [done]; `M4bSpec::build` [done]; `JobState`
transitions [done]; `Analysis::new` [done]; `Attribution::new` [done];
`FinalizedAudio::new` [done]; `plan_generation(params, ctx) -> Result<Plan,
Vec<Problem>>` [done] (returns *all* problems); `segment(book, attribution,
limits)` [done]; `Speaker::{rename, absorb}` [done]; `Series::{rename,
add_book, reorder}` [done]; `text::canonicalize` [done];
`plan_regeneration(params, transcript)` [done]; `diff_chapters` and
`Book::replace_tail` [done]; `M4bSpec::tail` [done];
`Transcript::{seal_through, truncate_from_chapter, append}` [done]. The domain model's
entire pure-logic roadmap is now complete — these last few items were added
while building the `app` layer, once a use case actually needed them, rather
than guessed at up front.

## Generation semantics

- `GenerateParams` **[done]**, scoped to already-extracted books only:
  `{ book: BookId, engine: EngineId, narrator: VoiceId, dicts: Vec<DictId>
  (ordered), narration: Narration }`. (Architecture originally sketched
  `input: Source | ExistingBook`; the fresh-`Source`-triggers-extraction case
  is deferred to the not-yet-built `ExtractBook` job — `plan_generation`'s
  checks never needed it, since only an already-extracted book can have
  attribution/casting to validate against.)
- `Narration = NarratorOnly | Cast { uncast: casting::UncastPolicy }`
  **[done]**. `Cast` requires attribution; if the book has none, or a stale
  one (per `Attribution::is_stale`), `plan_generation` silently produces a
  `Plan` with `NarratorOnly` instead — no `Problem` is raised for this, it's
  the documented fallback, not an error.
- `plan_generation(params: &GenerateParams, ctx: &GenerationContext) ->
  Result<Plan, Vec<Problem>>` **[done]**, pure. `GenerationContext` is a
  plain snapshot the caller assembles (`domain` can't query a voice catalog
  or registry itself): known engines + their capabilities, voices per
  engine, available dicts, known speakers, the book's current content hash,
  and optional attribution/casting. Checks, collecting every failure rather
  than stopping at the first: engine exists; narrator voice exists; every
  dict exists and the engine supports its required capabilities; and — only
  when the effective narration is `Cast` — every attributed label resolves
  to a known speaker (exact, case-sensitive match on name or alias) and
  every resolved speaker has a voice (reusing `Casting::resolve` directly
  rather than re-deriving that logic). `Plan` bundles the resolved engine,
  narrator, a pre-compiled `Lexicon`, and the *effective* narration (which
  the `Run*` use case trusts completely).
- Retries are per segment. Each finished clip is persisted so a crash/cancel
  resumes at segment granularity. Concurrency is bounded (config).
- Cancellation via `tokio_util::sync::CancellationToken`.
- Regeneration **[done]**: `RegenerateParams { transcript, targets:
  BTreeMap<SegmentId, Option<VoiceId>> }`.
  Default voice = the segment's recorded voice; same engine only. Pronunciation
  always uses the *current* dicts.

## Ports (traits in `app`)

`BookExtractor`, `SpeakerDetector`, `TtsEngine` (+ `EngineRegistry`),
`VoiceCatalog` (cache over engine voice lists), `AudioProcessor` (probe, clean; `probe` is `adapter-media`'s `PcmClipAnalyzer`),
`M4bWriter`, `ClipStore`, repositories (Book, Series, Speaker, Attribution,
Casting, PronunciationDict, Transcript, FinalizedAudio, Analysis, Review,
LibraryEntry), `BookOverviews` (the paged, read-only books listing),
`JobRepository`,
`JobQueue`, `LibraryPublisher`, `LibraryCatalog`, `ProgressSink`, plus ports for time and id generation.

`TtsEngine` accepts text of arbitrary length — any chunking needed to fit an
underlying model's token limit is internal to that adapter and invisible to
callers. This is why `domain`'s segment-length target (see Generation
semantics) is a soft batching/auditing aim, not something derived from an
engine capability.

## Crate layout

See `CLAUDE.md` for the dependency rules. Planned crates: `domain`, `app`,
`adapter-store`, `adapter-extract`, `adapter-media`, `adapter-tts-<engine>`,
`adapter-speakers`, `adapter-audiobookshelf`, `adapter-http`,
`adapter-worker`, `bin`.

## Decisions

- Port behavior and dependency direction, not Python/C# ceremony.
- Generics-first for use cases; `Arc<dyn TtsEngine>` only in the engine
  registry (runtime selection). Native async-fn traits aren't dyn-compatible;
  use `async-trait` only where `dyn` is needed.
- Voices are discovered from engines and cached; castings and segments store
  `VoiceId` references, validated at use time.
- Pronunciation dicts are global, named, and ordered at generation time; kind
  (respelling vs IPA) is per dict; later overrides earlier; longest match wins;
  matching is case-sensitive with word boundaries.
- `Lexicon::compile` is infallible (precedence resolves all conflicts).
- Durations are integer milliseconds; starts are derived.
- Engine is tied to the transcript; overrides must use the same engine.
- Per-segment clips are the source of truth *until finalize*; the m4b is
  derived and versioned by transcript `revision`. Finalizing hands that
  role to the m4b and deletes the clips — see "Finalizing ends editing"
  below, which supersedes this entry's original unconditional form.
- Attribution stores raw labels, resolved to global speakers at plan time.
- `BookSource` carries no payload (unit variants only): the real provenance
  (a path, a URL) belongs to `adapter-extract`, not `domain`; it only records
  which kind of source produced a book.
- The `Reject | UseNarrator` choice described under Generation semantics is
  named `casting::UncastPolicy`, defined alongside `Casting` rather than
  waiting for `Narration` to exist, since `Casting::resolve` needs it now;
  `Narration::Cast` will reference this same type rather than redefining it.
- All long-running work is a job; one process with an in-process worker pool
  for now; progress by polling; resume at segment granularity.
- `CleanSegments` stays a worker job even though a human usually triggers it:
  the edit itself (e.g. trimming a span of dead air at a given timestamp) is
  an `AudioProcessor` operation — infrastructure work, not something that
  stops being a job just because a person decided to request it.
- `AnalyzeSegments` is the job that actually benefits from automation: it
  scrubs rendered clips and surfaces an `Analysis` flagging segments that
  warrant review, so a human doesn't have to listen to every clip. Deciding
  what to do about a flagged segment (regenerate, ignore) stays a human
  step via `RegenerateSegments` — `AnalyzeSegments` only surfaces findings,
  it never acts on them.
- **`IssueKind::DeadAir` is a real, confirmed detection target** (not
  speculative): long pauses, static, or otherwise sections of a clip with no
  actual speech. Grounded against this project's own Python predecessor,
  `book_converter` — see the new `reference_book_converter` memory — whose
  own audit pass only ever implemented the *other* `IssueKind`,
  `NoiseArtifact` (a specific pocket-tts failure mode: generation devolving
  into sustained broadband-noise-then-tonal-murk instead of cleanly
  stopping, detected via a three-stage amplitude-trigger /
  spectral-centroid-confirm / duration-gate pipeline). `DeadAir` needs its
  own, simpler detector (energy/silence-run based) when `AudioProcessor`'s
  concrete adapter gets built — not designed yet, just confirmed as in
  scope rather than dropped. Both detectors are now built; see "Audio
  analysis is real" below.
- **`FinalizeAudiobook` splices rather than rebuilds.** It's a
  once-per-edit-session job, run after a batch of `RegenerateSegments`/
  `CleanSegments` edits has landed — not something that fires after every
  single small edit — and it bakes those changes into the m4b by splicing
  only the spans that actually changed (stream-copying everything
  untouched), the same approach `book_converter`'s `apply_pending_edits`
  proved out against real multi-hour audiobooks rather than re-encoding the
  whole book from `M4bSpec::build` every time. `RegenerateSegments`/
  `CleanSegments` themselves still just update the `Transcript` directly
  (`Transcript::replace_render`, bumping `revision`) — no separate
  "pending edit" side-store needed the way `book_converter` has one,
  since `FinalizedAudio::is_stale_for` already gives `FinalizeAudiobook` a
  revision to compare against. The exact mechanism for knowing *which*
  segments changed since the last finalize (so only their spans get
  re-spliced) isn't designed yet — see Open questions.
- **A `Review` capability is being added** (segment-level human triage —
  `Ok | Flagged | Fixed` plus an optional note — kept separate from
  `Analysis`'s automated findings), queued alongside the `AnalyzeSegments`
  round rather than deferred, since an auditor acting on `Analysis`'s
  findings is the first real consumer of it. See the Domain model's new
  `Review` entry.
- `ContentHash` is an opaque, externally-computed value — `domain` never
  hashes anything itself. A real, stable hash needs a specific algorithm;
  `std`'s `DefaultHasher` isn't guaranteed stable across Rust versions (wrong
  tool for a value that gets persisted and compared later), and a real hash
  crate would be a new `domain` dependency. Same reasoning as never
  generating ids or timestamps in `domain`: compute it at the edge, store and
  compare it here.
- `GenerateParams` only references an already-extracted `Book`; the
  fresh-`Source`-triggers-extraction half of the originally sketched `input:
  Source | ExistingBook` is deferred to whenever `ExtractBook` is built, not
  guessed at now.
- `Narration::Cast` requested against a book with no attribution, or a stale
  one, is not a `plan_generation` error — it silently produces a `Plan` with
  `NarratorOnly`, matching the literal "generation without attribution is
  narrator-only" wording. A caller that wants to be warned about this should
  check `plan.narration()` against what it requested, not expect a `Problem`.
- **Segmentation** (resolves former open question #5): a `TtsEngine` accepts
  text of arbitrary length — any internal chunking against a model's token
  limit is that adapter's problem, never something `domain` or its callers
  need to know about. So a segment's length target is a *soft* number aimed
  at producing roughly equal units of work for batching and auditing, not a
  hard ceiling the engine requires. The one real hard boundary is a speaker
  change: text attributed to a different speaker (or the narrator) than the
  previous stretch always starts a new segment, regardless of length.
  Within one speaker's stretch of text, `segment()` greedily packs whole
  paragraphs together aiming for the soft target, but never splits a
  paragraph apart to hit it — a single paragraph that alone exceeds the
  target just becomes one oversized segment. No sentence-boundary detection
  is needed.

- **App-layer ports are async, generics-first, and `Send`.** Real adapters are
  all I/O-bound (SQLite, ffmpeg, TTS HTTP calls) and `bin` runs an axum server
  plus a worker pool that spawns jobs onto `tokio` tasks, so a port's futures
  must be `Send`. Native `async fn` in a trait can't express that bound (it
  triggers the `async_fn_in_trait` lint), so every port method is declared
  `fn name(&self, ...) -> impl Future<Output = Result<...>> + Send` instead —
  implementations still just write `async fn` as normal; only the trait
  declaration spells out the future type. This is the default wherever a use
  case takes the port generically — the one exception is `TtsEngine`, which
  needs `#[async_trait]` because it's `dyn`-dispatched at runtime (behind
  `EngineRegistry`'s `Arc<dyn TtsEngine>` map). `app` takes `tokio` as a
  dev-dependency only (to drive async fns in tests/doctests); its production
  dependencies stay infrastructure-free, per the ports-and-adapters checklist.
  Each port also gets a forwarding `impl Port for &T where T: Port + Sync`, so
  a use case can hold its port generic by value (`repo: R`) while callers
  share one fake/adapter across several use cases via `&repo`.
- **`TtsEngine` is the one `#[async_trait]`, `dyn`-dispatched port**, exactly
  as planned: `EngineRegistry` maps `EngineId -> Arc<dyn TtsEngine>` and is
  itself a plain generic, sync (no I/O) port — only what's *behind* the
  `Arc<dyn TtsEngine>` is async/I/O-bound. `EngineRegistry`/`VoiceCatalog`
  only expose what Round 4 (`ListEngines`/`ListVoices`/`RefreshVoices`)
  needs; rendering methods on `TtsEngine` wait for `GenerateAudiobook`
  (Round 7). `async-trait` is now a workspace dependency (added alongside
  `app`'s existing `thiserror`/`uuid`/`domain`), used only by this one port.
- **`JobQueue` only has `cancel` so far**, not the `enqueue` the Ports
  section's description implies — nothing before Round 7's `Start*` use
  cases needs to enqueue anything, so that method waits until one of them
  does (same incremental-growth discipline as every other port). A queue
  adapter's `cancel` implementation is expected to internally track whatever
  it needs to actually stop in-flight work (e.g. a per-job
  `tokio_util::sync::CancellationToken` a `Run*` use case checks mid-flight,
  per the Generation semantics decision) — `app` doesn't need `tokio_util`
  as a dependency itself for this, since that's the adapter's concern, not
  the port's.
- **`ProgressSink` isn't built yet** either, despite being named in the
  Ports section: no `Run*` use case exists yet to call it (that's Round 7).
  Same reasoning as the `Clock` port above.
- **`Series::reorder` errors on an `Unordered` series** (`SeriesError::NotOrdered`)
  rather than silently converting it to `Ordered`. Reordering something with
  no defined order isn't a sensible no-op default; a caller that wants an
  order has to ask for one explicitly (there's no `Reorder`-as-upgrade use
  case). `Series::add_book` is the mirror case: appending to `Ordered`
  checks for a duplicate (`SeriesError::DuplicateMember`), while inserting
  into `Unordered` is a harmless no-op, since a set can't contain duplicates
  anyway — no error needed there.
- **`Casting::reassign(old, new)`** (used by `MergeSpeakers`) moves `old`'s
  voice assignment to `new`, but if `new` already has one, `old`'s is simply
  dropped rather than overriding it — merging two speakers shouldn't
  silently clobber a deliberate voice choice already made for the surviving
  one. `CastingRepository::reassign` applies this across every engine's
  stored casting in one bulk call, specifically so the use case never needs
  to enumerate known engines itself (no `EngineRegistry` dependency).
- **App-layer ports are grown incrementally**, not fully speculated up front:
  e.g. `BookRepository` gets `get`/`list` when `GetBook`/`ListBooks` need them,
  and `save` only when `ExtractBook` needs to persist a newly extracted book.
  Same "model what a behavior needs" discipline the domain layer used.
- A `Clock` port, despite being named in this doc's Ports section, isn't built
  yet: no current domain type takes a timestamp (`Job` has no `created_at`),
  so there's no consumer to design it around. Build it when a use case
  actually needs one.
  Job history (timestamps on jobs) didn't need one either: the job store
  stamps its own times (see "Job times are recorded by the job store").
- **`Analysis` gets its own dedicated `AnalysisRepository`**, not folded
  into `TranscriptRepository`. Resolves former open question #6.
- **`ClipStore::get` and `FinalizedAudio::path` both return an opaque
  `String` handle**, never clip/audio bytes — large data crosses a port by
  handle, per the existing Decision below. Neither introduces a dedicated
  newtype (unlike `ContentHash`): nothing else references these values, so a
  wrapper type would be speculative abstraction for its own sake.
- **`JobQueue` gets one `enqueue_<kind>` method per job kind**
  (`enqueue_extract_book` is the first), not one generic method over a
  shared payload type. Per the one-process decision below, the worker that
  dequeues this runs in the same process, so there's no serialization
  boundary forcing every job kind's parameters through a shared enum or
  `Box<dyn Any>` — a plain typed method per kind is simpler and keeps each
  round's addition isolated to this one port, the same incremental growth
  every other port gets.
- **A job-backed `Run*` use case's own parameters (e.g. `ExtractBook`'s
  source location) are never stored on `domain::job::Job`** — exactly as
  already decided ("`Job` holds only identity/kind/state"). They flow
  `Start*` -> `JobQueue::enqueue_<kind>` -> (future) worker -> `Run*` as a
  plain function argument. There's no "per-run params" repository: the
  queue adapter is expected to hold onto whatever it was enqueued with
  until the worker dequeues it.
- **`RunExtractBook` establishes the `Run*` shape every later job kind
  reuses**: fetch the `Job`, call `Job::start`, persist; run the actual work
  in a separate inner method returning `Result<T, E>`; match on that result
  to call `Job::succeed` or `Job::fail(error.to_string())`; persist the
  final state; return the original result. `ExtractBook` has only one unit
  of work, so there's nothing to resume and no `Progress` worth reporting —
  per-segment resumability and `ProgressSink` wait for `GenerateAudiobook`.
  `RunExtractSpeakers` reuses this same shape unchanged.
- **`SpeakerDetector::detect` returns the book's content hash alongside the
  detected spans**, rather than a separate hashing port. The detector
  already reads the whole book's text to find dialogue, so it's well
  positioned to hash that same text in the same pass — a dedicated
  `ContentHasher` port would just force a second full-text read for one
  field. `domain` still never computes the hash itself.
- **A port returns raw, unvalidated data; the `Run*` use case calls
  `domain` constructors to validate it** — `SpeakerDetector` returns plain
  `String` labels, not `domain::attribution::SpeakerLabel`s, the same
  division `BookExtractor` already established (raw `String` title/body,
  not validated `Chapter`s). Adapters stay dumb; validation stays in one
  place.
- **`GetAttribution` was added once `AttributionRepository` existed**
  (alongside `ExtractSpeakers`, not back in Round 1 when the other Speakers
  use cases were built) and lives in `use_cases::speakers` by product-area
  grouping (matching this doc's Behaviors table), even though its port has
  nothing to do with `SpeakerRepository`.
- **`GenerateAudiobook` is done**, as a deliberately scoped first pass (see
  Open questions below for what's deferred). Built:
  - `domain::generation` gained `resolve_speaker(label, narration, speakers,
    casting, narrator)`, extracted from `plan_generation`'s own per-span
    validation loop so both preflight and actual rendering resolve a raw
    label to a `SpeakerRef` + voice via the exact same rule, rather than two
    copies drifting apart. `plan_generation` itself now calls it instead of
    re-deriving the logic inline.
  - **Audio crosses the `TtsEngine`/`ClipStore` boundary by handle, not
    bytes**, continuing the existing "large data by handle" decision:
    `ClipStore` gained `reserve(clip: ClipRef) -> String`, which takes a
    pre-minted `ClipRef` (from `IdGenerator::new_clip_ref`, the same "every
    id comes from `IdGenerator`" rule every other entity follows) and
    returns a destination handle (a path, a URL — whatever `adapter-media`
    chooses); `TtsEngine` gained `render(utterance, voice, destination) ->
    Millis`, which writes its output to that handle and returns only the
    resulting duration. No `Vec<u8>` ever crosses either port.
  - `IdGenerator` gained `new_clip_ref` and `new_transcript_id`.
  - `TranscriptRepository` gained `save` (had been read-only since Round 6).
  - `JobQueue` gained `enqueue_generate_audiobook(job, params:
    GenerateParams)` — carries the raw, unvalidated params, not the `Plan`
    `StartGenerateAudiobook` computed from them. `RunGenerateAudiobook`
    re-gathers context and re-calls `plan_generation` itself from live state
    rather than trusting a snapshot that may be stale by the time the worker
    picks the job up — the same "trust fresh state" reasoning already used
    elsewhere in this job pipeline.
  - A new private `gather_context` function (in
    `use_cases::jobs::generate_audiobook`, not a port) assembles a
    `GenerationContext` from `BookRepository`, `AttributionRepository`,
    `CastingRepository`, `SpeakerRepository`, `PronunciationDictRepository`,
    `EngineRegistry`, and `VoiceCatalog`, shared by both `Start*` and `Run*`
    so neither re-derives the other's context-gathering. Its
    `content_hash` deliberately mirrors the attribution's own stored hash
    rather than an independently computed "current" one — nothing in this
    codebase mutates a book's content in place once extracted (`ExtractBook`
    always mints a fresh `BookId`), so the attribution's hash *is* the
    book's current hash for now; a real content-hashing port can replace
    this once that stops being true. (`UpdateBook` has since made that stop
    being true: it changes a book's chapters in place, and keeps attribution
    consistent by re-detecting speakers; see "Updating a book appends to its
    finished audiobook".)
  - `StartGenerateAudiobook` preflights with `plan_generation` *before*
    persisting anything — unlike `ExtractBook`/`ExtractSpeakers`, a bad
    request fails immediately with every `Problem` found, rather than being
    queued only to fail later as a `Failed` job.
  - `RunGenerateAudiobook` fetches the book, resolves the attribution to
    segment against (the book's real one when the plan's effective
    narration is `Cast`; a freshly built empty-spans one — segmentation's
    only hard boundary is a speaker change, so "no spans" reads as one
    continuous narrator stretch — when it's `NarratorOnly`, since a stale or
    absent attribution's spans aren't safe to index against regardless),
    segments it, and renders each segment in sequence, persisting progress
    after each one.
  - **Cancellation re-fetches the job from `JobRepository` rather than
    mutating a long-held local copy.** A naive design that calls
    `Job::advance` on one `&mut Job` held for the whole run and saves it
    after each segment would silently resurrect a job a concurrent
    `CancelJob` had just cancelled, since the stale local copy doesn't know
    about that write. Instead, every progress update re-fetches the job's
    current stored state first; if it's already `Cancelled`, the run stops
    without saving over it and `RunGenerateAudiobook::run` returns `Ok(None)`
    instead of transitioning the job at all.

- **`adapter-tts-pockettts` is the workspace's first adapter crate**,
  implementing `TtsEngine` against the `pocket-tts-adapter` Python REST
  service (a separate project, not in this workspace) built alongside it:
  `GET /voices` for `list_voices`, `GET /health` for `max_concurrency`, and
  `POST /synthesize` for `render`. It reports an empty `capabilities()` (no
  IPA support) and `render` rejects an `Utterance` carrying IPA spans
  outright rather than silently dropping them, per the "engines own their
  markup" rule — there's no markup for this engine to render them into.
  `render`'s `destination` is treated as a plain local filesystem path
  (`tokio::fs::write`): `adapter-media`/`ClipStore` don't exist yet, so
  that's the simplest handle interpretation available, not a deliberate
  restriction against URLs or other handle kinds later. Tested in `tests/`
  against a `wiremock` HTTP fixture rather than the real Python service,
  since that needs a model download to even start. Not yet wired into
  `bin` — `bin` has no `EngineRegistry` implementation, axum server, or
  worker loop yet for it to be registered with; that's deferred to
  whichever round builds the composition root.
- **`TtsEngine` gained `max_concurrency() -> Result<Option<NonZeroUsize>,
  TtsEngineError>`**, so a `Run*` use case can size how many `render` calls
  it issues in parallel against how much an engine can actually do at once,
  instead of guessing a number independently of the deployed engine's real
  capacity. It's async (unlike the static `capabilities()`) because the
  answer lives on the far side of whatever the engine's infrastructure is —
  `adapter-tts-pockettts` asks the live service's `GET /health` rather than
  the Rust side keeping its own copy of `POCKET_TTS_WORKERS` that could
  drift from the real deployment. `None` means the engine has no fixed
  notion of capacity (e.g. a cloud API billed by rate limit rather than a
  worker count) and the caller should fall back to its own configured
  default. It's documented as a *hint*, not a permit a caller must acquire
  first: `pocket-tts-adapter`'s own worker pool already queues requests
  beyond its size rather than rejecting them, so exceeding this number is
  safe, just wasteful.
- **`RunGenerateAudiobook` now fans segments out concurrently**, bounded by
  `max_concurrency()` (falling back to a `default_concurrency` the use case
  is constructed with, when the engine reports `None`). Implementation
  split into three methods: `generate` orchestrates; the new
  `prepare_segments` does the pure half (resolving every draft's speaker and
  applying pronunciation) for *all* segments up front, before any render
  call, so an unresolvable speaker fails fast rather than after wasting
  earlier renders; the new `render_segments` does the concurrent I/O, via
  `futures_util::stream::iter(...).buffer_unordered(n)` — the first
  non-`domain`/`thiserror`/`uuid`/`async-trait` dependency `app` has taken,
  justified the same way `idiomatic Rust wins` is justified elsewhere:
  hand-rolling bounded concurrent polling over `Vec<Pin<Box<dyn Future>>>`
  would be strictly worse than the standard combinator for it, and
  `futures-util` itself is a pure, runtime-agnostic combinator crate (no
  I/O, no reactor, no executor) — it doesn't compromise `app`'s
  infrastructure-free production dependencies the way pulling in `tokio`
  itself would.
  Since `buffer_unordered` yields results in *completion* order, not
  original order, `render_segments` reassembles them into a `Vec<Option<Segment>>`
  indexed by each segment's original position before returning. Cancellation
  granularity necessarily got coarser: the previous sequential version
  checked `job`'s state between every single render, so at most one render
  could be "wasted" after a concurrent `CancelJob`; now, up to `N - 1` other
  renders already admitted into the buffer may still complete after
  cancellation is noticed, since there is no per-render cancellation token
  (the `tokio_util::sync::CancellationToken` named in Generation semantics)
  to abort them with. Verified with a dedicated test (a `TtsEngine` fake
  whose `render` sleeps for a duration that *decreases* with segment index)
  that fan-out is real (completion order differs from dispatch order),
  bounded correctly (peak concurrent renders never exceeds the engine's
  reported `max_concurrency`), and reassembly is correct (final segment
  order always matches the original draft order regardless of completion
  order) — not just that the existing sequential-shaped tests still happen
  to pass.
- **`AnalyzeSegments` is done.** Built: `app::ports::media` gained
  `AudioProcessor` (one method so far, `probe(clip) -> Vec<Finding>`, reusing
  `domain::analysis::Finding` directly rather than inventing a parallel DTO —
  a probe result needs no further validation step the way `BookExtractor`'s
  raw strings do, so there's nothing for a separate adapter-owned type to
  add); `AnalysisRepository` gained `save` (had been read-only since Round
  6); `JobQueue` gained `enqueue_analyze_segments`. `StartAnalyzeSegments`/
  `RunAnalyzeSegments` reuse `RunExtractSpeakers`'s single-id-parameter
  shape, but — like `GenerateAudiobook` — loop over a transcript's segments
  with per-segment `Progress`/cancellation, since scanning an hours-long
  audiobook's clips is not a single unit of work. Deliberately **not**
  fanned out concurrently like `RunGenerateAudiobook`: nothing analogous to
  an engine's `max_concurrency` exists for a local, non-networked
  `AudioProcessor`, so there's no concrete capacity to size fan-out against;
  revisit if a real need shows up rather than copying the shape
  speculatively. A segment's clip missing from `ClipStore` (shouldn't happen
  for an already-rendered transcript) surfaces as a hard failure rather than
  being silently skipped.
  Design informed by this project's Python predecessor `book_converter` (see
  `reference_book_converter` memory): confirmed `IssueKind::DeadAir` (long
  pauses, static, no-speech stretches) as a real, distinct detection target
  from `NoiseArtifact` (a specific garbled-TTS-tail failure mode) — no
  concrete detector built yet for either, just the port they'll plug into.
- **`Analysis`/`FinalizedAudio` gained `from_stored`**, alongside the first
  real persistence work (`adapter-store`, SQLite). Both types' only
  constructor (`new`) *derives* `revision` from a live `&Transcript` at
  construction time — correct for stamping fresh state right after a job
  computes it, but it means neither type could be reconstructed from a
  persisted `(transcript_id, revision, ...)` row: a bare repository `get()`
  has no live, exactly-matching-revision `Transcript` on hand, and
  re-deriving `revision` from whatever the *current* transcript happens to
  be would silently stamp the wrong value, defeating `is_stale_for` entirely.
  `from_stored` takes `transcript`/`revision` directly instead of deriving
  them, trusting the row was already validated once by `new` before it was
  saved (`Analysis::from_stored` in particular does no re-validation against
  a transcript at all) — it exists purely for a repository adapter's
  load path; everything else keeps using `new`.
- **`Transcript` gained the identical `from_stored` fix**, found while
  building `adapter-store` (just below): `Transcript::new` always resets
  `revision` to `0`, since that's correct for a freshly rendered transcript
  — but it meant reloading an *edited* transcript (anything that had called
  `replace_render`) would silently lose its revision history, the same
  staleness-defeating bug `Analysis`/`FinalizedAudio` had. `from_stored`
  takes `revision` directly and otherwise runs `new`'s exact same
  validation — unlike the other two, re-validation is both possible and
  worthwhile here, since `Transcript`'s invariants don't depend on any
  other live aggregate.
- **`adapter-store` is the workspace's first persistence adapter**, chosen
  as SQLite used as a document store — one `(id TEXT PRIMARY KEY, data TEXT)`
  table per entity, the entity JSON-serialized into `data` — rather than a
  normalized relational schema, since every repository port here is "get by
  id" / "list all" / "save", never a real relational query. `rusqlite`
  (sync) + `tokio::task::spawn_blocking` per call, not `sqlx`: nothing here
  needs compile-time query checking (the whole point of `sqlx`'s own
  machinery), and `rusqlite` behind one connection guarded by a `std::sync::Mutex`
  is simpler for a single-process app that doesn't benefit from more
  concurrent SQLite writers anyway. One `SqliteStore` struct implements
  `BookRepository`/`TranscriptRepository`/`JobRepository`/
  `FinalizedAudioRepository` (the four the job pipeline — `ExtractBook` ->
  `GenerateAudiobook` -> `FinalizeAudiobook` — touches first);
  `Series`/`Speaker`/`Attribution`/`Casting`/`PronunciationDict`/`Analysis`/
  `Review` follow the exact same mechanical pattern — and, per a later
  Decisions entry below, now are implemented too, so `SqliteStore` covers
  every repository port in `app::ports::persistence`.
  Each repository owns its own `*Row` DTOs (e.g. `TranscriptRow`, nesting
  `SegmentRow`/`RenderedRow`/`UtteranceRow`/`IpaSpanRow`), mapped to/from the
  domain type by hand — domain types never gain `serde` derives, per the
  existing DTOs-live-at-the-edge rule. `JobQueue` and `ClipStore` live in
  this same crate (matching `CLAUDE.md`'s "adapter-store: SQLite repos +
  job queue + clip files") but aren't SQLite-backed: `InMemoryJobQueue` is
  plain in-memory maps (no separate async worker reads it back yet — the
  pipeline is driven by calling each `Run*` directly after its `Start*` in
  the same process), and `FileClipStore` needs no storage at all — a clip's
  path is a pure function of its `ClipRef` (`<clips_dir>/<clip>.wav`), so
  `reserve`/`get` just compute it (`get` additionally checks the file
  actually exists). Verified with real integration tests per repository
  (not just "it compiles") against `SqliteStore::open_in_memory`, including
  a transcript with IPA spans, a cast speaker, and a bumped revision, to
  prove the nested DTO mapping round-trips faithfully.
  `FinalizedAudioRepository` gained `save` in the same pass (had been
  read-only, waiting on `FinalizeAudiobook` — not built yet, but needed to
  exist now for `adapter-store` to implement the trait at all).
- **`adapter-extract` implements `BookExtractor` for local epub files and
  folders of text files** (`ExtractionSource::Url` still unsupported — no
  consumer needs it yet). Uses `rbook` (Apache-2.0) + `html2text` (MIT) for
  epub parsing, not the more obvious `epub` crate — that one is
  GPL-3.0-or-later, which would impose copyleft obligations on this
  (MIT-licensed) binary via static linking; ruled out on license grounds
  alone, independent of API quality. `rbook` hands back each chapter's raw
  XHTML and a separate table-of-contents tree, not plain text or
  title-matched chapters, so `FileBookExtractor` does two things itself:
  walks the spine via `rbook`'s reader in canonical reading order and
  strips each chapter's XHTML with `html2text`, normalizing its line-wrap
  output back into one-line-per-paragraph/blank-line-between-paragraphs
  (the shape `domain::segmentation::segment` expects) since wrapping
  behavior isn't a hard guarantee; and separately flattens the TOC into a
  resource-path -> label map to recover each chapter's title, falling back
  to no title (not an error — `Chapter::title` already treats that as
  normal) when a spine item has no matching TOC entry. `rbook`/`html2text`
  are synchronous and CPU-bound, so epub extraction runs via
  `tokio::task::spawn_blocking`; the folder extractor is async-native
  (`tokio::fs`) throughout. Verified against a real (if minimal) EPUB3 book
  built at test time — not a binary fixture vendored into the repo — proving
  spine order, TOC-based titles, and paragraph-boundary preservation
  through HTML stripping all actually work, not just that the code compiles.
- **`domain::text::canonicalize` normalizes "smart" typography** (curly
  quotes, en/em dashes, the ellipsis character, no-break space, soft hyphen,
  zero-width space) into plain ASCII, or drops it outright for the
  invisible-formatting characters. A plain `char`-by-`char` table, not a
  `unicode-normalization`-style crate — the set of characters that actually
  cause problems is small and fixed, so a new `domain` dependency isn't
  justified for it. Called by `RunExtractBook`, once, on every extracted
  chapter's title/body (and the book's own title/author) *before*
  `Chapter::new`/`Book::new` — not inside those constructors, since this is
  a transform, not a validation, and bundling a non-trivial rewrite into a
  constructor whose contract is "accept or reject what you're given" would
  blur that contract. Doing it in the one use case every `BookExtractor`
  source already funnels through (rather than in each adapter) is what
  makes it apply uniformly regardless of source. Motivated by two concrete
  problems, not hypothetical ones: pronunciation dict terms are typed with
  plain punctuation, so a book's original curly apostrophes silently defeat
  `Lexicon::apply`'s exact-match lookups unless both sides already agree on
  one canonical form before matching ever runs; and the user's own past
  experience is that un-normalized smart typography has caused garbled
  speech generation. Formatting that has no textual representation at all
  (italics, bold, ...) is a separate, deliberately deferred problem — see
  Open questions below.

- **`M4bWriter` is built, and so is `FinalizeAudiobook`** — the last missing
  piece of the `app`-layer job pipeline. `app::ports::media` gained
  `M4bWriter`, one method (`write(transcript, spec, clips) -> String`):
  takes an `M4bSpec` (chapter boundaries only, no audio) and `clips` (one
  handle per segment, in the same order `M4bSpec::build` was given that
  transcript's segments — resolved via the existing `ClipStore::get`) and
  returns the opaque handle to the finished file. There's no `reserve`-style
  "mint a destination first" step the way `ClipStore` has: an m4b's
  destination is a pure function of its `TranscriptId`, the same
  handle-from-id treatment `adapter-store`'s `FileClipStore` already gives a
  clip's path from its `ClipRef`, so a concrete writer can compute it
  without needing one minted ahead of time. `JobQueue` gained
  `enqueue_finalize_audiobook` (one more `enqueue_<kind>` method, same
  per-kind-method decision as every earlier job). `StartFinalizeAudiobook`/
  `RunFinalizeAudiobook` reuse `RunExtractBook`'s exact `Run*` shape (fetch
  job -> start -> persist -> one inner method -> succeed/fail -> persist ->
  return) rather than `GenerateAudiobook`/`AnalyzeSegments`'s per-segment
  `Progress`/cancellation loop — finalizing is a once-per-edit-session job,
  not something that needs resumability at segment granularity.
  `RunFinalizeAudiobook` fetches the transcript and its book, builds the
  `M4bSpec` from the book's chapters, resolves every segment's clip to a
  handle (failing fast, as `AnalyzeSegments` does, if one is unexpectedly
  missing), calls `M4bWriter::write`, and persists the result via
  `FinalizedAudio::new` + the existing `FinalizedAudioRepository::save`
  (had been read-only since Round 6).
  **Scoped to a full rebuild only**, per the existing splice-later decision
  below: every call re-muxes every clip from scratch, never a partial
  splice of just what changed — that still needs
  `RegenerateSegments`/`CleanSegments` to exist first (to produce something
  to splice around), and the exact mechanism is still open question #7.
- **`adapter-media` is the workspace's second adapter crate to shell out to
  an external binary** (after `adapter-tts-pockettts`'s HTTP calls to a
  separate process) — its first dependency on an external *CLI tool*
  rather than a Rust crate or a network service: `FfmpegM4bWriter` drives
  the real `ffmpeg` binary via `tokio::process::Command`. Clips arrive as
  WAV (whatever `adapter-tts-pockettts`'s `render` wrote), and the
  destination is AAC in an mp4 container, so stream-copying was never an
  option — every mux re-encodes via ffmpeg's `concat` demuxer, with
  `M4bSpec`'s chapter marks embedded via ffmpeg's own `;FFMETADATA1`
  metadata-file format (`-map_metadata`/`-map_chapters` against a second,
  stream-less input) rather than per-chapter `-metadata:s` flags — the
  metadata-file route is the one ffmpeg itself documents for chapters and
  keeps chapter encoding (including escaping `=`/`;`/`#`/`\`/newline in a
  title, per that format's own escaping rule) in one pure, independently
  tested function. A missing `ffmpeg` binary is detected via the spawn
  itself failing with `io::ErrorKind::NotFound` (not a separate
  preflight/version check) and surfaced as a dedicated
  `FfmpegM4bError::FfmpegNotFound`, distinct from `FfmpegFailed` (ffmpeg
  ran but exited non-zero) and a bare `Io` (any other I/O failure writing
  the scratch concat-list/metadata files) — both wrapped into the opaque
  `M4bWriterError` at the port boundary, the same `Box<dyn Error>` opacity
  every other port error gets. Verified with a real integration test
  against the actual `ffmpeg`/`ffprobe` binaries (not a mock) — generates
  real short silent WAV clips via ffmpeg's own `lavfi` source (no vendored
  binary fixture), mixes them with `FfmpegM4bWriter::write`, then reads the
  result back with `ffprobe` to confirm both the chapter count and the
  total duration actually landed in the finished file — plus a second
  integration test pointing at a nonexistent binary name to confirm the
  missing-ffmpeg path surfaces cleanly instead of panicking. `app`'s own
  `#[cfg(test)]`/doctests for `RunFinalizeAudiobook` use a hand-written
  `FakeM4bWriter` instead (no process spawning in `app`'s test suite,
  same reasoning `FakeBookExtractor`/`FakeSpeakerDetector` already use for
  their own adapters).

- **`bin` is wired up, and the epub -> m4b pipeline runs end to end.** The
  composition root (`crates/bin/src/main.rs`) parses `<epub-path>
  <pocket-tts-adapter-base-url> <narrator-voice-id> [output-dir]`, wires
  every real adapter built so far (`SqliteStore`, `FileClipStore`,
  `FileBookExtractor`, `PocketTtsEngine`, `FfmpegM4bWriter`), and runs
  `StartExtractBook`/`RunExtractBook` ->
  `StartGenerateAudiobook`/`RunGenerateAudiobook` (narrator-only) ->
  `StartFinalizeAudiobook`/`RunFinalizeAudiobook` directly in sequence,
  exactly matching the earlier one-process decision (`Start*` still
  persists a `Queued` job and enqueues into `adapter-store`'s
  `InMemoryJobQueue` first, just not read back from there — there's still
  no real async worker).
  **`IdGenerator` gets its first real (non-test) implementation**: `bin`'s
  own `RandomIds` (`crates/bin/src/ids.rs`), minting ids via
  `Uuid::new_v4()`. This matters for correctness, not just style:
  `app::testing::SequentialIds`' counter resets to zero every process
  start, which would mint colliding ids across separate runs against the
  same persisted `SqliteStore` file — a real bug against durable storage,
  not just an inappropriate test tool. `RandomIds` has no natural
  adapter-crate home (minting an id is a pure, CPU-only concern tied to no
  technology cluster), so it lives directly in `bin`, consistent with
  `bin`'s role as the composition root.
  **`EngineRegistry`/`VoiceCatalog` are wired using `app::testing`'s
  existing in-memory types, and this is *not* a simplification**: both are
  documented, process-local caches by design (`VoiceCatalog`'s own doc
  comment calls it "a cache over each engine's voice list"), rebuilt at
  startup by calling the existing `RefreshVoices` use case against the
  real, live `PocketTtsEngine` — there was never a reason for either to be
  durable.
  **`SpeakerRepository`/`AttributionRepository`/`CastingRepository`/
  `PronunciationDictRepository` *are* wired with the same `app::testing`
  in-memory types, and this genuinely is a called-out simplification**:
  this first `bin` pass is deliberately scoped to the narrator-only happy
  path (no `ExtractSpeakers`, no casting, no pronunciation dicts — see the
  "explicitly out of scope" note in `[[project_adapter_layer_status]]`), so
  nothing ever writes to these repositories in this run; losing their
  (empty) contents between runs doesn't matter yet. The right fix, once a
  real feature needs them, is SQLite-backed implementations in
  `adapter-store` mirroring `book.rs`'s existing mechanical pattern — not
  something this round built, since nothing exercises it.
  **The whole pipeline is proven end to end by
  `crates/bin/tests/smoke.rs`**, a real (not mocked) integration test: it
  builds a minimal real epub fixture, runs the exact same
  `Extract -> Generate -> Finalize` sequence against the real `SqliteStore`
  (in-memory mode)/`FileClipStore`/`FileBookExtractor`/`FfmpegM4bWriter`,
  and confirms a real, playable m4b comes out the other end via `ffprobe`.
  The one adapter it can't exercise for real is `PocketTtsEngine` itself —
  that needs a live `pocket-tts-adapter` service with a downloaded model,
  which no test suite here can assume — so a small test-local
  `SilentTtsEngine` stands in for it, but (deliberately, to keep the test
  meaningful) still writes a *real* short WAV clip per segment via
  ffmpeg's own `lavfi` silence source rather than a no-op, so every
  adapter downstream of the TTS call still operates on real audio files.
  Manually verified too: running the actual `bin` executable against a
  missing TTS service fails cleanly with a readable `anyhow` error chain
  (not a panic), and running it with no arguments prints a usage message —
  both via `anyhow`, the one place in this codebase it's allowed per
  `CLAUDE.md`.

- **`adapter-http` is done, undocumented catch-up entry.** Somewhere in the
  rounds above (not tracked turn-by-turn here) `adapter-http` was built in
  full: a REST API over every use case listed in this doc's Behaviors
  table, via `axum`, with HATEOAS `_links` on every resource and
  collections wrapped `{data, total, page, _links}` (see
  `crates/adapter-http/src/lib.rs`/`hal.rs`). `bin` runs it as an
  in-process server (`POST /jobs` persists+enqueues then `tokio::spawn`s
  the matching `Run*`, same one-process-worker-pool decision as always;
  heavy kinds now go through a one-at-a-time worker instead, see "Heavy jobs
  run one at a time").
  Recording this now because the gap between code and doc was only
  noticed while scaffolding the web UI below — nothing architecturally
  new here, just closing a doc lag.
- **A Leptos web UI was added, as a new top-level `web/` package that is
  deliberately *not* a member of the root Cargo workspace.** It's a pure
  CSR (Trunk-built) HTTP client of `adapter-http` with zero dependency on
  `domain`/`app` — client-side DTOs are plain `serde::Deserialize` structs
  mirroring `adapter-http`'s own response shapes (the "DTOs live at the
  edge" rule, applied at the browser edge too). It doesn't fit the
  `domain`/`app`/`bin`/`adapter-<name>` naming `scripts/check-deps.py`
  enforces under `crates/*` — nor should it try to, since it isn't part of
  the hexagon's inward-pointing dependency graph at all, any more than a
  curl script or a mobile app driving the same REST API would be. Screens
  are organized around this API's resources (library/series, speakers,
  narration, jobs, transcript audit) rather than 1:1 porting the old
  `book_converter` Angular UI's screens/interactions — that project was
  consulted only for look-and-feel and as one example of solving the same
  problems (202+poll for long jobs, `<audio src>` pointed straight at a
  backend URL), per an explicit steer not to recreate it. The audit screen
  in particular is intentionally simpler than the old one: it plays a
  clip, shows `Analysis` findings as plain labeled ranges, and sets a
  segment's `Review` status — no staged-edit workflow, since
  `RegenerateSegments`/`CleanSegments` (open question #7) aren't built.
- **`adapter-http` gained two byte-serving routes and a permissive CORS
  layer**, purely to make the web UI possible: `GET /clips/{id}/audio` and
  `GET /transcripts/{id}/audio/file` return raw bytes (`tokio::fs::read`
  the handle `GetClip`/`GetFinalizedAudio` already resolve, no new ports)
  with the right `Content-Type`, since the existing `GET /clips/{id}` and
  `GET /transcripts/{id}/audio` only ever returned a `handle`/`path`
  string — a local filesystem path, by the existing "large data by
  handle" decision, not fetchable from a browser. Whole-file reads, not
  range-request streaming: fine for short rendered clips, a known
  limitation for the (likely much larger) finalized m4b if that turns out
  to matter. CORS is `tower_http::cors::CorsLayer::permissive()` — this
  API has no auth anywhere yet, so a browser UI being on a different
  origin than `bin` isn't loosening anything that was ever tightened.
- **`DeleteTranscript` is a new `app` use case, driving the web UI's "delete
  a revision" feature.** Since a `Transcript` only has a single `revision`
  counter bumped in place (no revision-history table), "delete a revision"
  means deleting that whole generated `Transcript` — one Cast & generate
  attempt — cascading to its `Analysis`/`Review`/`FinalizedAudio` (each
  deleted first, then the transcript itself; each repository's `delete` is
  a no-op if the row doesn't exist, same convention as
  `SeriesRepository::delete`/`SpeakerRepository::delete`). Rendered clip
  files are deliberately left on disk — `DeleteTranscript` never touches
  `ClipStore` — consistent with open question #1's "immutable
  content-addressed clips make history nearly free" framing; nothing
  currently reclaims orphaned clips, same as today.
- **`RunFinalizeAudiobook` now reports `domain::job::Progress` and supports
  mid-run cancellation**, reversing the earlier "single unit of work, no
  Progress" decision above. Driven by the web UI needing a real finalize
  progress indicator rather than a bare spinner. Reworked to mirror
  `RunAnalyzeSegments`'s exact shape: one `Progress` tick per segment as its
  clip handle is resolved, plus one *final* tick for the `M4bWriter::write`
  mux step itself — without that last tick the UI would sit at "N/N" while
  ffmpeg is still re-encoding, which is often the slowest part of the whole
  job. Cancellation is checked at every tick via the same re-fetch-and-check
  `advance_progress` pattern `RunAnalyzeSegments`/`RunGenerateAudiobook`
  already use; if `CancelJob` lands on the very last tick (mux already
  finished), the computed `FinalizedAudio` is simply discarded rather than
  saved over a `Cancelled` job — the wasted mux work is the same
  coarse-cancellation tradeoff `RunGenerateAudiobook`'s concurrent fan-out
  already accepts.

- **The web UI now has a design system, specified in
  `docs/ui-styleguide.md`.** Driven by the UI having grown a mix of plain
  text, Unicode characters standing in for icons, and no shared visual
  language at all. What landed:
  - **A token layer in `web/style.css`** — color, type, spacing, radius,
    elevation, motion — with the rule that no raw literal appears outside
    it. Light and dark are the same token *names* with different values,
    so no component carries a theme branch. The palette is "warm literary"
    (warm paper neutrals, oxblood accent, a system serif stack) and every
    text pair was measured at >= 4.5:1 and every control border at >= 3:1 in
    both themes, rather than eyeballed. `--rule` (a decorative hairline)
    and `--border-control` (a real 3:1 interactive border) are deliberately
    separate tokens.
  - **The reading-zone / control-zone rule**, which is what reconciles a
    book-ish visual direction with this app's job tables: serif, relaxed
    leading, and a capped ~70-character measure for prose a person reads
    (page titles, panel headings, extracted chapter text, segment text);
    sans, compact, tabular numerals for data a person scans.
  - **`web/src/components/icon.rs`: a `Glyph` enum of 25 hand-authored
    inline SVG icons**, replacing the `▶ ⚠ … ▾ ▸ ↑ ↓ →` typed into markup.
    Vendored rather than the Material Symbols web font for the same
    offline-first reasons the adapters get, plus the decisive one: a
    missing icon is a compile error, not a blank square. (Verified that
    Leptos preserves the `viewBox` attribute's camelCase through to the
    wasm binary — lowercasing it would have silently broken every icon's
    scaling.)
  - **A status vocabulary**: a single table mapping each domain condition
    (job state, review status, analysis/finalized staleness, sample
    rendered-ness) to a fixed tone, glyph, and label, implemented by
    `Tone`/`Badge` rather than re-decided per page. Staleness is always
    Warning, never Danger — a stale m4b is correct output from an earlier
    revision, not a failure. An unreviewed segment gets no badge at all,
    since absence from `Review::entries` is not a state the domain models.
  - **Semantic components** for the things that were previously bare prose:
    `Badge`/`Tag`, `Alert`/`ErrorBanner`, `ProgressBar` (which renders
    `total == 0` — `Progress::default()`, set while the worker is still
    preflighting — as an indeterminate bar rather than a stalled-looking
    "0/0"), and `EmptyState`.
  - **A live `/styleguide` route** rendering every token, icon, and
    component in every state, with a System/Light/Dark switch. It exists
    because a written guide drifts the moment someone edits CSS without
    reading it; the page renders from the same tokens the product uses and
    breaks visibly when they do.
  Every legacy class name was kept and restyled rather than renamed, so all
  seven existing pages picked up the new look without being touched;
  per-page adoption of the new components is tracked in the style guide's
  migration table. Verified by building with `trunk` and screenshotting
  `/styleguide` headlessly in both themes — which is how two real bugs were
  caught: a full-bleed submit button in `.stacked-form`, and native widgets
  (checkboxes, file inputs, `<audio>`) still painting light under a forced
  dark theme because `color-scheme` wasn't flipped alongside the tokens.

- **All seven web pages were migrated onto the design system**, in the round
  after it landed. The token layer had already restyled every page through
  the retained legacy class names; this round replaced what the CSS could
  not reach — the markup and the vocabulary:
  - **`web/src/components/vocab.rs` implements the status vocabulary once**
    over the API DTOs (`JobBadge`, `ReviewBadge`, `AnalysisBadge`,
    `FinalizedBadge`), rather than each page choosing a tone and wording for
    the same condition. This is the piece that actually stops the drift the
    design system was written to fix; the guide's table and this module are
    the two halves of one decision.
  - `sample.rs`'s `sample_button_label` (which returned `"▶"`/`"⚠"`/`"…"`)
    became `sample_button`, returning a `SampleButton { glyph, label,
    pending }` — glyph for the icon, label as the icon-only button's
    accessible name, flag to disable it mid-generation. That was the last
    shared logic hard-coding Unicode icons; the UI now has **zero** glyphs
    standing in for icons and **zero** inline `style=` attributes outside
    `/styleguide` itself (where swatches are the subject matter).
  - Progress is a real bar everywhere a job reports one (generate, finalize,
    the jobs table), with `total == 0` rendering indeterminate rather than
    "0/0"; a failed job's reason moved out of its badge into the meta line
    beside it, since a badge is scanned and a reason is read.
  - Verified by screenshotting the built UI headlessly against the **real
    running `bin` server**, not a mock — which is what caught three bugs,
    all systemic rather than per-page: a `Badge` stretching to full width
    inside any column flex container (`align-items` defaults to `stretch`);
    `.inline-form` giving checkboxes the text-input `flex: 1 1 12rem`, which
    starved the adjacent label into a three-line wrap; and `.stacked-form`'s
    stretch making its submit button full-bleed. `series_detail.rs` is the
    one page not visually verified — the running instance has no series, and
    creating one would have meant writing to live data.

- **The one `pocket-tts-adapter` service is registered as two engines**,
  `pocket-tts-fast` (the distilled 18M model) and `pocket-tts-quality`
  (the 100M model), matching the service's own per-request `model` tier
  selection on `POST /synthesize`. The tier is a constructor parameter of
  `PocketTtsEngine` — invisible above the `TtsEngine` port, so choosing a
  tier is just choosing an engine, reusing `EngineRegistry`/castings/
  voice catalogs with no new concept. Per-tier correctness is real, not
  cosmetic: each tier has its own worker pool (`max_concurrency` reads
  `models.<tier>.workers.total` from `GET /health`, not the
  backward-compat top-level count, which describes the fast pool only),
  and `list_voices` filters `GET /voices` by the tier's `model_key`, since
  a legacy-migrated cloned voice can have a derived state for one model
  and not the other. The adapter now requires the tiered service version;
  the pre-tiering response shapes are not supported.

- **`adapter-speakers` is built: a quote-attribution sieve with
  GLiNER-backed person mentions, CPU-only** (`QuoteSpeakerDetector`),
  replacing `adapter-http`'s `NoOpSpeakerDetector` stub (now deleted;
  `AppState` holds the detector behind the same `dynports` handle
  pattern as the other real adapters, and `bin` constructs it, with an
  optional `ner-model-dir` arg). Cloud LLMs and GPU-dependent models
  were explicitly ruled out by the user; CPU ML is in. No Rust crate
  does quote attribution itself (it's research-grade NLP — cf. the
  two-stage sieve literature), so the pipeline is ours: straight-quote
  pairing per paragraph (safe because `RunExtractBook` already
  canonicalizes curly quotes), the dangling-opener convention for
  quotes continuing across paragraphs, explicit speech-verb tags in
  both orders against a fixed lexicon, one speaker per paragraph, and
  two-party alternation within an unbroken dialogue run showing exactly
  two explicit labels. What a crate *does* provide is mention
  recognition: `gline-rs` (Apache-2.0) runs GLiNER zero-shot NER over
  ONNX Runtime asking for `"person"` entities, which beats
  capitalization-guessing and can surface nominal mentions ("the old
  man") as labels; with no model configured the detector degrades to
  the capitalization heuristic, so tests and model-less installs still
  work. Spans cover the quote only (marks included) — attribution tags
  and action beats stay narrator, matching audiobook convention under
  per-character casting (the predecessor's whole-paragraph spans fit
  its single-dialogue-voice model instead). Deliberately unresolved:
  pronoun-only tags, coreference, single-quote dialects — an
  unattributed quote is read by the narrator, which is always safe,
  never a wrong voice. The detector computes the `ContentHash` as
  FNV-1a 64 over chapter bodies (0xFF separators), per the existing
  detector-computes-the-hash decision.

- **All eleven repository ports in `app::ports::persistence` are now
  SQLite-backed by the one `SqliteStore`.** The seven previously missing —
  `Series`, `Speaker`, `Attribution`, `Casting`, `PronunciationDict`,
  `Analysis`, `Review` — follow `book.rs`'s mechanical simple-row pattern
  exactly (`*Row` DTOs, hand-written `From`/`rebuild`, the trait impl);
  `Attribution`/`Review` gained their own `from_stored` (alongside
  `attribution.rs`/`review.rs` in `domain`), for the same reason
  `Analysis`/`FinalizedAudio`/`Transcript` already have one: their only
  other constructor (`Attribution::new`, `Review::set`) needs a live
  aggregate (`&[Chapter]`, `&Transcript`) a bare repository `get` doesn't
  have. `CastingRepository::reassign` rebuilds the domain `Casting` from
  every stored row and calls `Casting::reassign` on it rather than editing
  the stored assignment map directly, so the "don't clobber a voice `new`
  already has" rule lives in exactly one place; it isn't transactional
  across engines, matching the in-memory fake. `adapter-http`'s `DynStore`
  shadow trait (`crates/adapter-http/src/dynports.rs`) grew from covering
  four repositories to all eleven, rather than gaining a second handle —
  one `SqliteStore` implements them all, so one shadow still covers it.
  `AppState` dropped its seven `app::testing`-backed fields
  (`series`/`speakers`/`attributions`/`castings`/`dicts`/`analyses`/
  `reviews`); every route that used one now passes `state.store.clone()`
  instead. The only production fake left is `InMemoryJobQueue`
  (in-memory by the one-process design; `FakeAudioProcessor`, formerly
  also here, was replaced by `PcmClipAnalyzer`, see "Audio analysis is
  real") — `EngineRegistry`/`VoiceCatalog`
  stay `app::testing` types too, but as the already-documented
  process-local caches, not a simplification.

- **`RegenerateSegments` is done, end to end** (`domain::regeneration`, a
  `Start*`/`Run*` pair in `app`, `POST /jobs` kind `regenerate_segments`).
  Settled decisions:
  1. `RegenerateParams` is `{ transcript, targets: BTreeMap<SegmentId,
     Option<VoiceId>> }` — one map from segment to optional voice override,
     replacing the earlier `{ transcript, segments, voice_overrides }`
     sketch. One map makes a duplicate segment, or an override for a segment
     that wasn't requested, unrepresentable.
  2. The default voice is the segment's recorded `render.voice`; the engine
     is always the transcript's own, so there is no engine parameter.
  3. Pronunciation uses the transcript's recorded dict ids
     (`Transcript::dicts()`, in order), re-fetched at run time so their
     *current* content applies. A dict deleted since is skipped, not an
     error — a deleted dict must not permanently block repairing a
     transcript.
  4. Override voices are not checked against `VoiceCatalog` (voices are
     validated at use time); an unknown voice surfaces as the engine's
     render error and a `Failed` job.
  5. Each finished render is applied and saved on its own (re-fetch
     transcript, `replace_render`, save), so the transcript is durable and
     consistent after every segment. Cancellation or a mid-run failure
     leaves already-replaced segments replaced, with no rollback; `revision`
     rises by one per regenerated segment.
  6. The replaced clip's file is left on disk; `RunRegenerateSegments` never
     deletes from `ClipStore` (the port has no delete).
  7. A segment's `speaker` and `text` never change. `render` and `spoken` (a
     spoken-only text override, plan 014) change together.
  `Transcript::replace_render` now rejects a zero-duration render
  (`TranscriptError::ZeroDuration`), as `Transcript::new` always did. The
  hole mattered: a transcript saved with a zero-duration segment could
  never be loaded again, since `from_stored` re-runs `new`'s validation.
  `plan_regeneration(params, transcript)` is the pure preflight (returns
  every problem found, like `plan_generation`). `JobQueue` gained
  `enqueue_regenerate_segments`. `StartRegenerateSegments` preflights before
  persisting anything, like `StartGenerateAudiobook`, so a bad request
  fails immediately rather than becoming a `Failed` job. The web UI has no
  control for this yet.

- **`FinalizeAudiobook` encodes in parallel, reuses what it encoded last
  time, and reports progress through both of its passes.** Driven by a
  59-hour book (4,148 segments) whose finalize took over an hour while the
  progress bar sat on its last tick. What changed:
  - `FfmpegM4bWriter` cuts the book into **parts** — runs of consecutive
    clips, never spanning a chapter, about ten minutes long — and encodes
    each with its own ffmpeg process, as many at once as the machine has
    cores, to a raw AAC (ADTS) file. The parts are then copied into the
    m4b by `adapter-media`'s own MP4 writer (next bullet), not by ffmpeg.
  - **`adapter-media` writes the MP4 container itself** (`mp4.rs`, about
    700 lines with tests). ffmpeg's MP4 writer takes time proportional to
    the square of the file's length — 10 s, 26 s, 90 s, 356 s for 6, 12,
    24, 59 hours of this audio, where Matroska output of the same input is
    linear — and that, more than encoding, was most of the original hour.
    The job is narrow: the parts are already AAC frames, so the writer
    strips each frame's ADTS header into `mdat` and describes the frames in
    `moov`. Its box layout mirrors, field for field, what ffmpeg's `ipod`
    muxer writes (read off a file ffmpeg produced): one audio track, the
    chapters as a QuickTime text track, and again as a Nero `chpl` list.
    Checked against ffmpeg's own mux of the same 363 parts: identical box
    tree apart from chunk grouping and the omitted encoder tag, identical
    audio packets (stream-copy MD5), the same 51 chapter titles, and all
    59 hours decode without error. Not checked: files past 4 GiB (about
    120 hours at this bitrate), where the 64-bit `mdat` size and `co64`
    paths are covered by unit tests only; and players other than ffmpeg.
  - Encoded parts are kept in `<output_dir>/parts/<transcript>/`, named by a
    hash of the clip paths they hold. A regenerated segment has a new clip,
    so only the part around it is encoded again on the next finalize; parts
    no longer used are deleted after a successful write. This is the
    "splice only what changed" idea from the earlier decision, done at part
    granularity and entirely inside the adapter — no domain snapshot of the
    previous finalize was needed. `DeleteTranscript` does not remove this
    directory (nor the m4b), the same as it leaves clips.
  - Separately encoded parts cannot be joined sample-exactly: every join
    adds about 60 ms of near-silence (encoder priming plus frame padding),
    about 22 s over that book's 363 joins. Joins fall between segments.
    Chapter marks are therefore placed where each chapter's first part
    actually starts in the file, counted in frames as it is written, not at
    `M4bSpec`'s nominal times, so they do not drift.
  - `M4bWriter::write` now takes `&[MuxClip]` (handle plus duration, which
    the writer needs to find chapter boundaries among the clips) and a
    `&dyn MuxProgress`, and returns `None` when the progress hook answers
    `MuxControl::Stop`. `MuxProgress` is the second `#[async_trait]` port
    after `TtsEngine`, for the same reason: the writer is `dyn`-dispatched
    in `adapter-http`, so it cannot take a generic parameter, and the hook
    has to await a job save.
  - `RunFinalizeAudiobook`'s progress counts segments as their audio is
    encoded, plus one final unit for writing the file (total = segments +
    1, as before this work). Resolving clip handles no longer ticks, and
    the write pass — a few seconds now — is that single last unit rather
    than a second count of every segment, which briefly made the total read
    as twice the book's segments. A cancel is noticed at the next report in
    either pass and the writer kills its ffmpeg processes (`kill_on_drop`),
    where before ffmpeg ran to the end regardless.
  - The byte-serving routes (`/clips/{id}/audio`, the voice sample route,
    `/transcripts/{id}/audio/file`) stream from disk and honor `Range`
    requests via `tower_http`'s `ServeFile`, replacing the whole-file read
    noted above; a 2 GB m4b no longer costs 2 GB of memory per request, and
    a player can seek in it.
  Measured on that book, 16 cores: encode pass 6 min 20 s; write pass
  under 10 s; a re-finalize with every part cached is the write pass alone.

- **Finished m4b files carry the book's title and author as tags.** Before
  this, they had only chapters, so a library server (Audiobookshelf) or a
  player fell back to the file name, a transcript UUID. `M4bSpec` gained
  optional `title`/`author`, set by `with_tags(title, author)` (an empty
  author is left untagged); `M4bSpec::build`'s signature and the
  `M4bWriter` port are unchanged, since the spec already crosses that port.
  `RunFinalizeAudiobook` sets them from the `Book` it already fetches.
  `adapter-media`'s MP4 writer emits a `udta/meta/ilst` box, laid out as
  ffmpeg's `ipod` muxer writes it: title as `©nam` and `©alb`, author as
  `©ART` and `aART`, `©gen` "Audiobook", and `stik` 2 (audiobook). Checked
  by an integration test reading the tags back with `ffprobe`. Files
  finalized before this change were tagged once by hand, with an ffmpeg
  stream copy; any re-finalize now produces tags itself.

- **Finalizing ends editing: it deletes the transcript's clips and parts,
  and the m4b becomes the only copy of the audio.** Driven by disk use
  (clips were 28 GB of WAV against 4.4 GB of finished m4b) and by how the
  app is actually used: one listener, for travel, whose workflow is
  generate -> analyze for TTS glitches -> regenerate those -> finalize. A
  mispronunciation noticed hours into listening is lived with, not fixed,
  so keeping every clip for a later fix-and-refinalize loop cost far more
  than it was worth. Supersedes the "per-segment clips are the source of
  truth" decision above (now scoped to before finalize) and the
  re-finalize-reuses-unchanged-parts part of the parallel-encoding entry
  above.
  - `domain`: `Transcript` gained `mark_finalized`/`is_finalized`. A
    finalized transcript refuses `replace_render`
    (`TranscriptError::Sealed` per segment, since the sealed-prefix change
    below), and `plan_regeneration` reports `RegenerateProblem::Sealed` for
    each requested segment, so `StartRegenerateSegments` rejects the request
    up front (HTTP 400). There is no un-finalize: the clips an edit would
    need are gone. The text, speakers, and timeline stay, so the audit page
    can still show what was read. (Amended: a finalized transcript can be
    extended once its book is updated with new chapters, and can then be
    finalized again; `mark_finalized` now seals every segment.)
  - `app`: `ClipStore` gained `delete` (deleting a missing clip succeeds).
    `RunFinalizeAudiobook`, after writing the m4b, re-fetches the
    transcript and fails with `TranscriptChanged` if its revision moved
    during the write (saving the flag from the stale copy would undo that
    edit); otherwise it saves the `FinalizedAudio`, marks and saves the
    transcript, then deletes every clip best-effort — a clip that won't
    delete is wasted disk, not a reason to fail a job whose m4b is done. A
    finalized transcript can't be finalized again (`AlreadyFinalized`) or
    analyzed (`RunAnalyzeSegmentsError::Finalized`); both surface as a
    `Failed` job, since their `Start*` halves don't read the transcript,
    and the UI never offers either.
  - `adapter-media`: a successful write deletes
    `<output_dir>/parts/<transcript>/` outright. A stopped or failed write
    still leaves its finished parts, so a retry encodes only what's
    missing — the one job the part cache still has.
  - `adapter-store`: the transcript row gained `finalized`, defaulting to
    `false` for rows saved before this, which were all still editable.
  - Transcripts finalized before this change have an m4b but are not
    marked finalized, so they keep their clips; the UI still offers
    "Finalize audiobook" for them, and running it is what releases their
    clips.

- **m4b audio is mono AAC-LC at 48 kbit/s**, not ffmpeg's ~128 kbit/s
  default, which the encoder had been left on. The clips are speech at
  24 kHz (pocket-tts), so nothing above 12 kHz exists to keep; at 128k the
  59-hour book was ~3.4 GB, at 48k it is ~1.3 GB. 48k is about the floor
  for ffmpeg's native AAC encoder on speech. HE-AAC would go lower but
  needs the non-free `libfdk_aac` (absent from ordinary ffmpeg builds) and
  SBR signalling in our MP4 writer; Opus would go lower still but doesn't
  fit m4b or that writer. The bitrate is an `FfmpegM4bWriter` setting
  (`with_bitrate`, default `DEFAULT_BITRATE_KBPS`), invisible above the
  `M4bWriter` port; `bin` uses the default. The sample rate is left as the
  clips have it; stereo input is downmixed. The encoder arguments are
  hashed into each cached part's name, so a part encoded with other
  settings is never reused into a new m4b. m4b files finalized before this
  keep their 128k audio (their clips are gone); a one-off ffmpeg transcode
  (`-c:a aac -b:a 48k -ac 1 -map_metadata 0 -map_chapters 0`) shrinks them.
- **The audiobook library is the permanent home of a finished m4b, and
  publishing moves the file there** (built). The library is
  Audiobookshelf on another machine, reading a folder on a NAS that this
  machine also mounts; local disk should hold nothing for a book once it is
  published, continuing "finalizing ends editing" (clips deleted) one step
  further (the m4b moved). A `PublishAudiobook` job (`Start*`/`Run*`) sits
  behind a `LibraryPublisher` port, implemented by the
  `adapter-audiobookshelf` crate, which copies the m4b into the library's
  `Author/Series/Vol N - Title/` layout under a temporary name, verifies
  its size, renames it into place (so the library never scans a
  half-copied file), and asks Audiobookshelf to rescan. The rescan call is
  required, not optional: the server's library folder is itself a network
  mount, where its file watcher doesn't see writes from other machines.
  Which transcript is in the library is recorded per book; see "One
  library entry per book" below. The folder layout comes from
  a pure `domain` function over book and series (`plan_publication`, giving
  a `ShelfLocation`); the adapter turns it into safe folder names.
  Details:
  - The port has seven methods (the seventh, `moved`, is described in
    "Publishing drops the library's leftover record when audio moves"
    below): `upload` (copy, verify, rename, rescan;
    returns the library copy's handle), `download` (a handle this machine
    can read as a file), `retrieve` (copy the library copy to a local
    destination), `remove` (delete the library copy), `discard` (delete
    a superseded local copy; deleting a missing one succeeds), and
    `present` (ask the library which handles it holds audio for; see "The
    audiobook library, not our record, says what is in it" below).
    `RunPublishAudiobook` calls `upload`, saves the book's `LibraryEntry`,
    and only then `discard`s the old local copy, best-effort, so a crash
    never leaves the database pointing at a missing file.
  - A failed rescan fails the job. The file is already in the library but
    no entry records it and `FinalizedAudio` still points at the local
    copy, so nothing is lost; "Send to library" again overwrites the same
    destination.
  - Series choice (open question #3, answered *for publishing only*): an
    explicit `series` in the request must contain the book; otherwise the
    book's only series is used, none if it is in none, and several is an
    `AmbiguousSeries` preflight problem (HTTP 400). The sequence is the
    book's 1-based position in an `Ordered` series; an `Unordered` series
    gets no `Vol N - ` prefix. An empty author is filed under
    `Unknown Author`.
  - `bin` and `xtask` take named flags, parsed with `clap`
    (`--library-dir`, `--abs-url`, `--abs-library-id`, `--abs-token` /
    `FORGE_ABS_TOKEN`; all four or none), replacing `bin`'s positional
    arguments. Without them publishing is disabled and `POST /jobs` with
    kind `publish_audiobook` answers 409.
  A sweep for orphaned clips/parts/m4b files (open questions #1, #7) is the
  companion piece, not built.
- **One library entry per book; replacing swaps which transcript holds
  it.** Every transcript of a book publishes to the same
  `Author/Series/Title/Title.m4b`, so a per-transcript `published` flag
  (the first design) let a second publish silently overwrite the first
  file while both transcripts claimed to be in the library. The record is
  now per book: `domain::publication::LibraryEntry { book, transcript,
  handle }`, stored by a new `LibraryEntryRepository` (`save`, `get(book)`,
  `delete(book)`), so at most one transcript of a book is in the library
  by construction. `FinalizedAudio` lost `published`, `mark_published` and
  `is_published`, and its `path` is now permanent: it is where `adapter-media`
  wrote the m4b, absent from disk while the audio is in the library, and
  where the audio returns to if another transcript of the book replaces
  it. The library's own handle lives on the `LibraryEntry`. The entry is a
  *claim* about which transcript is in the library, not proof that it is:
  the library confirms it (see "The audiobook library, not our record, says
  what is in it" below).
  - Replacing brings the previous audio home first, because a finalized
    transcript's clips are gone and its audio cannot be rebuilt. The order
    inside `RunPublishAudiobook` is the design: `retrieve` the previous
    transcript's audio to its `FinalizedAudio::path`; delete its entry;
    `remove` its library copy; `upload` the new audio; save the new entry;
    `discard` the new audio's local copy. A crash between delete-entry and
    remove leaves a stray library file nothing points at, never a record
    of a missing file; a crash after `retrieve` leaves a harmless extra
    local copy; a failed upload leaves the previous audio local and the
    book with no entry, so "Send to library" is the retry. If the previous
    transcript's `FinalizedAudio::path` already equals its library handle
    (a leftover row from the first design), the run fails with
    `PreviousAudioNotRestorable` before `retrieve`, so the only copy is
    never removed.
  - Replacing is explicit. `PublishParams` gained `replace`; without it,
    publishing while another transcript is in the library is the
    `OtherInLibrary` preflight problem (HTTP 400), so a stale page cannot
    replace by accident. Publishing the transcript that already is in the
    library is `AlreadyInLibrary`, also a 400; this removes the earlier
    "publishing again only rescans" path.
  - `LibraryPublisher` has seven methods: `upload` (was `publish`),
    `download`, `retrieve`, `remove`, `discard`, `present` and `moved`. `download` returns a
    handle (a `String`) that this machine can read as a local file, not
    bytes and not a stream: the same convention as `ClipStore::get`, so
    `adapter-http` serves it with `ServeFile` and keeps `Range` support. For
    `adapter-audiobookshelf` the library folder is mounted, so `download`
    returns the library path itself and copies nothing; a library reachable
    only over REST would fetch into a cache file and return that path. A
    stream was rejected: it would need `Range` plumbed through the port and
    a byte-stream type in `app`.
  - `GET /transcripts/{id}/audio/file` resolves its file through
    `LocateFinalizedAudio`: the local m4b, or `download` when this
    transcript is the one in the library. It answers 409 if the audio is in
    the library but `bin` has no library configured.
    `GET /transcripts/{id}/audio` reports a `library` state (`not_in_library`,
    `in_library`, or `other_transcript` with that transcript's id) instead of
    `published`, and offers the `publish` link unless the transcript is
    already in the library.
  - `DeleteTranscript` clears the book's entry when it is the deleted
    transcript's, and leaves the library file where it is, like the m4b and
    clips.
  - The audit page shows one indicator per library state: nothing of the
    book in the library is the "Send to library" action with no badge; this
    transcript in the library is the "In library" badge with no action;
    another transcript in the library is an "Other version in library" badge
    that links to it, plus a "Replace" action. Whole-file playback is
    removed (download stays), so the sticky player only plays segment clips
    and is hidden for a finalized transcript.

- **Inline formatting is carried as spans beside the text, and never written
  into it.** Before this, `adapter-extract` used `html2text::from_read`,
  whose plain decorator writes markup as characters: across the eleven books
  in the store, bodies held thousands of `*italic*` and `**bold**` runs (2,949
  in one book), 337 paragraphs starting `# `, 1,564 starting `* `,
  `[text][3]` link references, and 118 `[3]: http...` definition paragraphs,
  all of it sent to the TTS engine. Now a custom `html2text` decorator
  (`MarkDecorator`, not the crate's `rich` mode, which still writes `*`,
  backticks, `# ` and `> `) writes no markup characters and tags italic, bold
  and strikethrough; `epub::to_marked_text` turns the tagged lines into
  paragraph text plus byte-range `StyleSpan`s. Headings, list bullets, block
  quotes, links, code and superscripts therefore come through as plain
  paragraphs with no prefix and no mark; ordered-list numbers are kept.
  - `ExtractedChapter` carries the spans unvalidated; `RunExtractBook`
    validates them (`Marks::new`, `fits`), then runs
    `text::canonicalize_marked`, which does `canonicalize`'s rewrite while
    moving every span boundary to where its character ended up (a span whose
    text vanishes is dropped), and builds the chapter with
    `Chapter::with_marks`.
  - `segment` re-bases a chapter's marks onto each `SegmentDraft`: segmentation
    trims and re-joins paragraphs, so a draft's text is not a slice of the
    body. A mark never crosses a paragraph break or speaker change in a
    draft; one that did is split.
  - `RunGenerateAudiobook` copies `draft.marks` onto the `Segment`;
    `Transcript::new`/`from_stored` check they fit the text. The text sent to
    the engine is built from `Segment::text` exactly as before: marks are
    never sent to a TTS engine.
  - `adapter-store` rows gained `#[serde(default)] marks`, so existing books
    and transcripts load with no marks and keep their old text, asterisks
    included. Converting them is a separate decision.

- **AO3 HTML downloads are a source of their own.** After an outage, Archive
  of Our Own's work downloads are HTML only (no epub), and AO3 is this
  project's main source of books. `ExtractionSource::Ao3`/`BookSource::Ao3`
  rather than a generic HTML source: the parser depends on AO3's layout
  (`#preface`, `#chapters`, `.meta.group`, `h2.heading`), so a generic name
  would promise something it doesn't do. Kept: the title, the byline's
  authors (a `rel="author"` link elsewhere, such as a related work in the
  afterword, is ignored), the work summary as an opening chapter titled
  `Summary`, and each chapter body titled by its heading. Dropped, by the
  user's choice: tags and stats, every kind of author note (work, chapter,
  and end notes), chapter summaries, and AO3's boilerplate. `scraper` (ISC)
  selects the parts; each body then goes through the shared
  `html::to_marked_text` (moved out of the epub extractor, unchanged), so
  italics become marks and paragraphs follow the epub rules. An image-only
  chapter is dropped rather than failing the extraction (epub now does the
  same for an empty spine item; see "Epub extraction skips textless spine
  items" below). The single-chapter fallback (no
  `div.userstuff` child of `#chapters`: the whole element is one untitled
  chapter) is unverified against a real one-chapter download. `----`
  scene-break paragraphs pass through as text, as `* * *` does from epubs.

- **Edits to what is said are spoken-only overrides; chapter names are
  edited on the book** (plan 014). Two decisions made with the user: a text
  edit changes only what the engine is asked to say, and a chapter rename
  applies to the book.
  - The override is `Segment::spoken: Option<String>`. The segment keeps the
    author's `text` for the audit page's reading text, for the generated
    epub, and for its italics (`marks`); the override sits beside it and only
    the TTS path sees it (`Segment::spoken_text`). Pronunciation dicts still
    apply on top of it. It lives on `Segment`, and is persisted, because a
    later regeneration of the same segment (a voice change, say) must keep
    saying the edited words; it can't be recovered from
    `Rendered::utterance`, which is the text *after* pronunciation rules.
  - `spoken` and `render` change together: `Transcript::replace_render`
    takes the override and sets both, so the stored audio always matches
    the stored override, and nothing sets `spoken` alone. A blank override is
    rejected (`TranscriptError::EmptySpoken`).
  - `RegenerateParams::targets` maps each segment to a `TargetEdit { voice,
    spoken: SpokenEdit }`, where `SpokenEdit` is `Keep | Set(text) | Clear`.
    `plan_regeneration` normalizes: a `Set` is trimmed, a blank one is a
    problem (`EmptySpokenText`), and one equal to the segment's own text
    (trimmed) resolves to no override. `RunRegenerateSegments` passes the
    resolved value straight to `replace_render`. Over HTTP the request's
    `spoken` is absent or `"keep"`, `{"set": "..."}`, or `"clear"`.
  - The audit page batches: edits and plain re-renders collect into one
    pending batch (client state only; a reload drops it), sent as a single
    `regenerate_segments` job, because repairs come in groups (everything
    analysis flagged) and one job per segment would flood the jobs list.
  - A chapter rename is `Book::rename_chapter` through a `RenameChapter` use
    case, so every transcript of the book, its m4b chapter markers at the
    next finalize, and its epub use the new name. Chapter titles are not
    spoken, so a rename re-renders nothing. `GET /books/{id}/chapters`
    (index and title only) exists because `GET /books/{id}` carries every
    chapter body, megabytes for a long book; `PUT /books/{id}/chapters/{index}`
    renames. A finalized transcript's m4b keeps the names it was written with
    (its clips are gone, so it is never re-finalized); re-tagging an existing
    m4b is out of scope.

- **Audio analysis is real: `PcmClipAnalyzer` ports the predecessor's noise
  detector and adds a dead-air detector.** Until now `AnalyzeSegments` ran
  against `app::testing::FakeAudioProcessor` in production, so the analyze
  step of generate -> analyze -> regenerate -> finalize was silently a
  no-op. `adapter-media` now implements `AudioProcessor::probe`
  (`PcmClipAnalyzer`: read the file, decode and analyze in
  `spawn_blocking`), the port itself unchanged. `adapter-http` holds it
  through the same shadow-trait pair as the other real adapters
  (`DynAudioProcessor`/`AudioProcessorHandle`) and `AppState::new` takes it
  as an argument, so no fake remains in production wiring except the job
  queue.
  - **`NoiseArtifact` is a faithful port** of `book_converter`'s
    `noise_artifact_filter.py` detection half (amplitude trigger, spectral
    centroid confirmation, centroid extension), constants unchanged. They
    were tuned against an 8.5-hour book and a 45-candidate labelled set
    (the file's comments, now in `analysis/noise.rs`, are the only record).
    The splice/fade half is not ported: nothing cuts audio yet.
  - **`DeadAir` thresholds come from measuring this project's real clips**
    (2,177 mono 16-bit 24 kHz WAVs, 20 ms frames, silent = more than 40 dB
    below the clip's loudest frame): leading silence max 0.76 s, trailing
    max 1.74 s, longest interior silence max 2.40 s (p99 1.86 s). Dead air
    is an interior silent run of at least 3.0 s, or a leading/trailing run
    of at least 2.0 s; that flags nothing in this corpus, which was already
    listened to.
  - **Dead air wins over an overlapping noise span.** The predecessor's
    detector flags digital silence as an artifact (silence has no dips and
    a perfectly still centroid); it had no dead-air detector to claim it. A
    noise span overlapping any dead-air span is dropped, and the remaining
    noise spans are merged where they overlap or touch.
  - **A clip that is not mono 16-bit PCM WAV is an error**, not "no
    findings" (the predecessor passed it through silently). Every clip this
    app renders is that format; another one means something upstream
    changed, and a clean-looking analysis would hide it. The WAV reader is
    hand-written (~60 lines) because rendered clips can declare a `data`
    chunk of 0x7FFFFFFF frames, which `hound` refuses; the declared size is
    clamped to the bytes present.
  - **Findings are clamped to `Rendered::duration`** by `RunAnalyzeSegments`
    (empty ones dropped): the recorded duration comes from the engine's
    `X-Duration-Ms` header, not the samples, so a finding ending at the last
    frame can overshoot it by a millisecond and fail `Analysis::new`'s
    bounds check.
  - `realfft` (MIT; pulls in `rustfft`) is a new external crate in
    `adapter-media`, for the spectral centroid. `domain`/`app` gain no
    dependency.
  - Parity with the Python detector was checked by the verifier on
    synthetic artifacts. There are still no real artifacts in the corpus to
    test against.

- **Job times are recorded by the job store, not the domain.** Driven by the
  need to filter and delete old jobs on the jobs page, which listed every job
  ever run in no useful order. `SqliteStore` stamps `created_at` when it
  first saves a job and `finished_at` when it first saves it in a finished
  state (`Succeeded`, `Failed`, `Cancelled`); neither changes afterwards (an
  `ON CONFLICT ... COALESCE` keeps the first finish time). `JobRepository::
  list` returns `JobRecord { job, created_ms, finished_ms }` (milliseconds
  since the Unix epoch). No `Clock` port and no timestamp type: nothing
  varies that would justify the port, and the alternative (a clock generic on
  every `Start*`/`Run*`, `Job::new(.., at)`, timed transitions) meant 60+
  `Job::new` sites for the same result. `domain::job::Job` is unchanged. Jobs
  saved before this have no times: they list with both `None`, sort last, and
  match no age filter. The `jobs` table's new columns are added by an
  idempotent `ALTER TABLE` on open. `ListJobs` returns newest first.
  `DeleteJob` (`DELETE /jobs/{id}`) removes a finished job's record only
  (409 for a queued or running one; cancel first); what the job produced is
  untouched.

- **`GET /books` lists summaries with pipeline facts, not full books.**
  Driven by the web Books page, which showed only title/author/source and
  had no way to tell what had been done for a book. Each item now carries
  chapter and word counts, whether speakers were detected, every transcript
  (`id`, `revision`, `finalized`, and the revision its m4b was written at),
  and which transcript is in the library — and no chapter bodies, which had
  made the list megabytes per book. `GET /books/{id}` still returns the full
  book. The facts come from a new `ListBookOverviews` use case
  (`app::use_cases::library`, returning `BookOverview`s). It reads
  transcripts through a new port method, `TranscriptRepository::
  list_summaries` (a `TranscriptSummary { id, book, revision, finalized }`),
  because `find_by_book` builds every segment of every transcript: per book
  that would deserialize the whole transcripts table once per book.
  `SqliteStore` implements it by deserializing only the row's header fields
  (serde skips `segments` unparsed into any type). The API reports facts,
  not a stage: summarizing them as one badge (where the book's latest
  transcript stands) is the web client's presentation choice
  (`BookSummary::stage`, mapped in the UI's status vocabulary). Series membership stays on the series resource; the
  page joins the two client-side.

- **The books listing is paged and answered from stored summaries; nothing
  that doesn't change is computed per request.** Supersedes how the entry
  above gathered its facts. Measured before: `GET /books` took 1.1 s for 15
  books, because every request read all 15.6 MB of book JSON and 34.5 MB of
  transcript JSON and counted 2.7 million words, in a debug build. The cost
  grew with the library and with the length of every book in it. Rules now:
  - **A fact that is fixed when a row is saved is stored then.**
    `Book::word_count` (pure, in `domain`) is called once, by the store, on
    save. The `books` table keeps `title`, `author`, `source`, `chapters`
    and `words` in their own columns beside the JSON; `transcripts` keeps
    `book`, `revision` and `finalized`. They are rewritten on every save, so
    a renamed chapter or a new revision can't leave them stale. Indexes:
    books by title, transcripts by book.
  - **A listing's cost depends on the page, not the library.** A new read
    port, `BookOverviews::list(PageRequest) -> Page<BookOverview>`, returns
    one page ordered by title (ignoring ASCII case), then id. `SqliteStore`
    answers it with a count, one page of summary columns, and four lookups
    restricted to that page's books (transcripts joined to their m4b
    revision, attribution existence, library entry, library link). It never
    reads a chapter body or a segment.
  - A port of its own, not a use case composed from the repositories as
    before: composing needed either unbounded reads (`list_summaries` for
    every transcript, `list_links` for every link) or a batch method on
    each of five repositories, each repeated in the trait, its `&T`
    forward, its fake, and three places in `adapter-http`'s shadow. The
    join is a query, and belongs to the store. What it gives up: the
    in-memory fake (`InMemoryBookOverviews`) is seeded with finished
    overviews, so the join itself is tested only against real SQLite, in
    `adapter-store/tests/overview.rs`. `ListBookOverviews` is now a thin
    use case over the port.
  - `GET /books?page=&per_page=` (defaults 1 and 50; `per_page` 1 to 200;
    anything else is 400). The collection envelope gained `per_page` and
    `prev`/`next` links, and `total` is the whole listing. A page past the
    end is empty, not an error. `GET /books/{id}` is unchanged: the full
    book, chapter text included.
  - Existing databases are upgraded on open: the columns are added and
    filled once (`book::backfill`, `transcript::backfill`), reading each old
    row a single time; later opens find nothing to fill.
  - `TranscriptRepository::find_by_book` uses the `book` column instead of
    parsing every transcript and filtering, and `list_summaries` reads the
    columns. Nothing calls `list_summaries` or
    `LibraryEntryRepository::list_links` any more; both remain on their
    ports.
  - **The web Library page still loads every book**, 200 per request, and
    filters, counts and selects in the browser. Each request is bounded and
    a summary is a few hundred bytes, but the page's total work is linear in
    the library. Moving its stage/series/source filters and search to the
    server is open question #10.
  - `cargo xtask` now runs `bin` with `--release`. It is the everyday way
    to start the app, and the debug build was several times slower at
    everything it does with text.

- **The audiobook library's ebooks that have no audiobook can be listed and
  imported.** The library already holds epubs waiting for an audio version;
  this finds them and feeds one into the existing pipeline.
  - A new port, `LibraryCatalog` (`app::ports::library`), with two methods:
    `ebooks_without_audio()` returning raw `LibraryEbook { id, title, author,
    series }`, and `fetch_ebook(item, destination)`, which copies the epub to
    a local path that appears only once complete. A port because
    `adapter-http` cannot call `adapter-audiobookshelf` directly; a separate
    trait from `LibraryPublisher`, not two more methods on it, so the publish
    use cases and their fakes are untouched. `AudiobookshelfLibrary`
    implements both, and `bin` hands the one value to
    `AppState::with_publisher` and `with_catalog`: the same four
    `--library-dir`/`--abs-*` flags enable both.
  - Importing adds no job kind and no `ExtractionSource` variant.
    `StartImportLibraryEbook` fetches the epub, then delegates to
    `StartExtractBook` with `ExtractionSource::Epub(destination)`; the book
    is an ordinary `BookSource::Epub` book. The fetch runs inside the HTTP
    request, before a job exists: an epub is a few megabytes, and a work the
    library can't supply is then an error response (502) with no failed job
    left behind. `adapter-http` mints the destination under `uploads_dir`,
    as it does for a browser upload.
  - The adapter uses the server's API only, not the mounted folder:
    `GET /api/libraries/{id}/items?limit=0&minified=1` to list (keeping
    items whose `ebookFormat` is `epub` and whose `numAudioFiles` and
    `numTracks` are both zero), and `GET /api/items/{id}/ebook` to fetch.
    The API knows which file is the ebook; path arithmetic against one mount
    point would have to guess, and breaks for a library with several
    folders. Other ebook formats are not listed, since only epub is
    extracted. **Not verified against a live server**: the response shape
    is from Audiobookshelf's source and is covered by `wiremock` tests only.
  - REST: `GET /library/ebooks`, `POST /library/ebooks/{id}/imports` (202
    with the `extract_book` job). Both answer 409 with no library
    configured. The library's series (a display string such as
    `The Saga #2`) is shown but not turned into a `Series`.
  - Which library work a book came from is recorded; see the next entry.

- **An imported book is linked to its library work, and its audio is
  published into that work, never beside it.** Before this, an imported
  book's m4b was filed by `Author/Series/Vol N - Title/`, which is the
  ebook's folder only when the library happens to follow that layout and the
  book is in the same series here; otherwise the library showed two works,
  one with the ebook and one with the audio.
  - `domain` knows only that a book may be the same work as something the
    library holds (`LibraryLink`, an opaque `work` reference) and that
    published audio goes to exactly one of two places (`Placement::Existing`
    or `Placement::New`). Item ids, folders, and `Vol N -` naming stay in
    `adapter-audiobookshelf`. Another library backend would put its own
    reference in `work` and resolve it its own way.
  - For a linked book `plan_publication` does not consult series at all:
    `params.series` is ignored and `AmbiguousSeries` is not raised, since
    series only ever chose a folder for a new placement. The audio and
    library-entry checks are unchanged.
  - `LibraryPublisher::upload` takes the `Placement`. The port's contract
    for `Existing` is to land beside what the library already holds or
    fail; an implementation must not fall back to a new location, because
    that recreates the duplicate. `AudiobookshelfLibrary` asks
    `GET /api/items/{id}` for the item's `relPath` on every upload (so an
    item moved or renamed inside Audiobookshelf is still found) and writes
    `<title>.m4b` into that folder. It refuses, copying nothing, when the
    item is gone, when it is a single loose file with no folder of its own
    (`isFile`), or when that folder is not a directory under the library
    folder as mounted here. Like the catalog calls, this endpoint's shape is
    covered by `wiremock` tests only, not yet by a live server.
  - The link is written by `RunImportLibraryEbook`, which wraps
    `RunExtractBook` and saves the link once the book exists. That is after
    the job is marked succeeded, so a failed link save leaves an extracted,
    unlinked book behind a succeeded job; the error is returned and logged.
    The work reference travels from the HTTP handler to the run as a plain
    argument, like every other job's parameters.
  - Links live in `LibraryEntryRepository` (`save_link`, `get_link`,
    `list_links`; a `library_links` table) rather than a repository of
    their own: every reader of a link also reads the entry, one store backs
    both, and a new port would have added a type parameter to both publish
    use cases and every construction of them for no behavior.
  - Publishing does not consume the link, so replacing the book's audio
    later goes to the same work.
  - `GET /books` items carry `library_work`. The web tab pairs a waiting
    ebook with a book by that field only, and shows the book's stage in
    place of the import action. It no longer matches by title and author: a
    book added some other way is not that library work as far as publishing
    goes, and showing it as imported would hide that.

- **The audiobook library, not our record, says what is in it.** A book's
  "In library" state used to be read from the app's own `library_entries`
  table, written when a publish job succeeded; nothing asked the library.
  On 2026-11-30 that showed 13 books as "In library" that the production
  Audiobookshelf did not have: they had been published while the
  configuration pointed at a local test server. The decision (user): the
  Audiobookshelf API's answer is the source of truth for the flag. When the
  server can't be asked the state is *unknown*, shown as such, and
  publishing is refused until it can be.
  - What the server can say: `GET /api/libraries/{id}/items?limit=0&minified=1`
    lists every item with its `relPath` (the item's folder relative to the
    library folder, forward slashes), `isMissing`, and audio counts. It
    knows which folders hold audio. It does not know which of a book's
    transcripts produced it, so the local entry still says *which
    transcript*; the server says *whether that is true*.
  - The match is by folder. A library handle is the m4b's absolute path as
    this machine sees it, so an entry is confirmed when its handle's
    folder, relative to the library folder, equals the `relPath` of an item
    that has audio and is not missing. A handle outside the configured
    library folder is never confirmed. The comparison is exact (the server
    is case-sensitive) and built from path components, never string
    replacement on a whole path.
  - `LibraryPublisher::present(&[String]) -> Vec<bool>` asks once for any
    number of handles. A handle the library has never heard of is `false`;
    an `Err` means the library could not be asked. Those are different
    answers and are never collapsed.
  - `app::ports::library::LibraryStanding` has four states, computed by
    `use_cases::library_state` (`standings_of`, `GetLibraryStanding`):
    `NotInLibrary` (nothing recorded), `InLibrary(t)` (recorded and
    confirmed), `Missing(t)` (recorded, the library reports no audio) and
    `Unknown(t)` (recorded, and no library is configured or it did not
    answer). `ListBookOverviews` checks every claim on a page in one
    `present` call and yields `ListedBook { overview, library }`;
    `BookOverview::in_library` became `library_claim`
    (`LibraryClaim { transcript, handle }`). `GET /books` reports
    `library` (`not_in_library | in_library | missing | unknown`),
    `in_library` only when confirmed, and `library_transcript` for the other
    two. `GET /transcripts/{id}/audio` gained the `missing` and `unknown`
    library states and offers `publish` for `not_in_library`,
    `other_transcript` and `missing`, never for `in_library` or `unknown`.
    An unreachable server makes the listing answer 200 with `unknown`, not
    an error; the item-list request has a 5-second timeout.
  - Publishing consults the library too. `StartPublishAudiobook` (and the
    run-time preflight) asks `present` about a recorded entry: confirmed,
    it is handed to `plan_publication` as before; absent, it is ignored as
    stale (publishing proceeds as if nothing were there, and saving the new
    entry overwrites the stale row, since entries are keyed by book); an
    error is `PublishPreflightError::LibraryUnreachable`, HTTP 409, and
    nothing is persisted. `domain` is unchanged.
  - A stale entry is ignored, never deleted automatically. If the server
    marks everything missing because the NAS dropped out during a scan,
    deleting rows would lose the only record of where each book's audio
    went (the local copy is discarded on publish). The row stays and the
    state reads "missing" until the server sees the audio again or the book
    is published again.
  - `upload` waits for the server to list the audio. Its rescan request is
    asynchronous; without waiting, a book would read "missing" for the
    seconds after a successful publish. After the scan request it polls
    `present` every second (configurable) for up to 120 s (configurable),
    retrying a failed poll, and fails with `ScanNotSeen` if the audio never
    appears. The file is then in place; sending again retries.
  - Reading the audio back is unchanged: `LocateFinalizedAudio` (download),
    `RunPublishAudiobook`'s `retrieve`/`remove` of a replaced transcript,
    and `DeleteTranscript` act on the file through the mount and already
    fail clearly if it isn't there. Only the flag and the publish preflight
    consult the server.

- **Updating a book appends to its finished audiobook.** Some books are fan
  works still being written ("War Games" is 51 chapters and counting).
  Finalizing deletes a transcript's clips and makes the m4b the only copy of
  its audio, and publishing moves that m4b into the library, so the only way
  to get a new chapter into a book was to extract the updated story as a new
  book and narrate all 59 hours again. Now the user re-imports the updated
  story into the existing book, narrates only what is new, and finalizes
  again, which appends to the existing m4b without re-encoding the audio
  already in it. Four decisions made with the user: the input is a re-import
  of the *full* updated story, lined up against the book's existing
  chapters; an earlier chapter whose text changed is ignored but reported
  (audio already in the m4b is final); appended chapters inherit the
  original generation's settings (engine, narrator voice, dicts, narration
  mode); and a book whose m4b is in the library is brought home first.
  - **The matching rule is `domain::book::diff_chapters`**, and it is a
    heuristic, because chapter titles agree across sources while bodies
    never do. The four source shapes (read from the 19 books in the store):
    an older AO3 epub (`Title page, Chapter 1, ..., Notes, Work details`), a
    newer one (`Preface, Chapter 1: ..., Afterword`), a FanFicFare epub
    (`Title page, <title>, Chapter 1, ...`), and an AO3 HTML download
    (`Summary, Chapter 1: ...`). Epub bodies include chapter notes that the
    HTML extractor drops, and front matter differs in title and body. Two
    chapters *correspond* if their titles or their bodies are equal. The
    lists are *anchored* at the first corresponding pair within the first
    three chapters of each (increasing `i + j`, then `i`), then walked, and
    everything through the **last** corresponding pair is kept: a retitled
    chapter in the middle must not drop everything after it. War Games is
    the example: `Title page` against `Summary` doesn't correspond, so the
    anchor lands at `Chapter 1`, the walk keeps through `Chapter 48`, and
    only `Notes` and `Work details` are dropped (49 kept). The plan this
    replaced (006) walked from position 0 and stopped at the first mismatch,
    which refused War Games outright.
  - **Kept chapters stay exactly as they are in the book**: title, text and
    marks, and the book's title, author and source too. Only the tail is
    replaced (`Book::replace_tail`). Taking the new source's text would
    overwrite chapter renames, leave a kept chapter's text different from
    what its audio says, and has no meaning for front matter that lines up
    with nothing in the new source. It also keeps attribution spans in kept
    chapters valid.
  - **An update can be previewed.** `UpdateBook` takes `dry_run`; a dry run
    reports what would happen and saves nothing, because applying trims
    transcripts (which can't be undone) and the matching rule is a
    heuristic. The report (`applied`, `kept`, `edited`, `dropped`, `added`,
    `transcripts_trimmed`) reaches the UI as `report` on the job resource,
    held in `adapter-http`'s `JobResults` in memory only; it is gone after a
    restart.
  - **`Transcript`'s `finalized` flag became a sealed prefix length.** The
    first `sealed` segments are in the m4b and have no clips; fully sealed
    is finalized. `mark_finalized` seals every segment, `seal_through` seals
    a prefix, never backwards and never mid-chapter, so the boundary is
    always a chapter boundary. Neither bumps `revision` (sealing changes no
    audio). `replace_render` refuses a sealed segment (`Sealed`), and
    `plan_regeneration` reports `RegenerateProblem::Sealed` per segment
    instead of one whole-transcript `Finalized`. `truncate_from_chapter`
    (an update that drops chapters) and `append` (an extension) are the only
    ways segments come or go; `append` never continues a chapter. Stored
    rows gained `sealed`; one saved before it loads as fully sealed if
    `finalized`, else not at all.
  - **A transcript's voicing is optional and inferred when absent.**
    `Voicing { narrator, narration }` is recorded by `RunGenerateAudiobook`
    (the *effective* narration, after the narrator-only fallback). A
    required argument to `Transcript::new` would have touched 66 call sites,
    so the field is optional: a transcript saved before voicing was recorded
    infers the narrator from its first narrator segment's voice and
    `NarratorOnly` or `Cast { UseNarrator }` (the one choice that can't fail
    a later extension) from its speakers. `Transcript::generate_params`
    gives the parameters that would generate it again.
  - **`UpdateBook` re-detects speakers, and the order of its saves is the
    design.** `gather_context` mirrors the attribution's own hash, so an
    attribution never looks stale; that was safe while a book's chapters
    never changed after extraction, and `segmentation::segment` slices
    `body[span.range]`, so a span left over from before an update could
    panic. An update of a book that has an attribution therefore re-runs
    speaker detection on the updated book *before* anything is saved (the
    whole book, not only the new chapters), and extending a cast transcript
    re-validates its attribution against the book with `Attribution::new`,
    restricted to the new chapters (so an unresolvable label in a chapter
    nobody is narrating can't block the extension). Saves go: transcripts
    (trimmed, their removed segments' clips deleted if not sealed, review
    entries pruned), then the book, then the attribution, so a crash can't
    leave a transcript pointing at text the book no longer has.
  - **`M4bWriter::append` copies the base and encodes only what is new.**
    It takes an `M4bBase { handle, chapters }`: the first `chapters` chapters
    of the existing file are copied frame for frame (not re-encoded) and the
    new clips are encoded after them. `adapter-media` reads the m4b's frame
    table back (`mp4_read`) and writes the same layout as ever, starting
    with the copied frames. Chapter *starts* come from the text track, not
    the Nero `chpl` list, whose count byte and title length cap at 255; a
    chapter's start frame is recovered exactly from its millisecond time as
    `ceil(ms * rate / (1000 * 1024))`. Titles are not read from the file:
    they come from the book. Existing audio at ~128 kbit/s and new parts at
    48 kbit/s share one track, since both are AAC-LC 24 kHz mono; the
    bitrate difference is not an error. The base file is closed before the
    new file is renamed over it (Windows refuses otherwise), and a rename
    refused with `PermissionDenied` is reported as `DestinationInUse`,
    naming the file.
  - **Finalizing a book whose audio is in the library brings it home,
    appends, and puts it back, in the same job.** `RunFinalizeAudiobook`
    retrieves the library's m4b to `FinalizedAudio::path`, appends locally,
    saves the `FinalizedAudio` and the sealed transcript, then replaces the
    library copy the way publishing's replace path does: delete the entry,
    `remove` the old library copy, `upload` the new m4b to where
    `plan_publication` puts it (the book's library work if linked, otherwise
    its shelf location; the transcript's own entry is passed as `None`,
    since it is the one being replaced), save the new entry, `discard` the
    local copy. Removing before uploading lets the upload's rescan see both
    changes. Nothing ever appends in place on the network share. A failed
    re-upload fails the job with `LibraryNotUpdated`: the m4b is complete on
    local disk, the book has no library entry, and "Send to library" is the
    retry. This replaced plan 017's "out of the library until re-sent",
    which the user found unintuitive; the audit page's button now reads
    "Finalize and update library". Progress has one more unit (segments + 2)
    for the library update. It acts on the recorded entry and the file, and
    does not call `present`: it fails clearly if the file isn't there. A
    failure after `retrieve` and before the library copy is removed leaves
    the library's copy and entry as they were and a harmless extra local
    copy, as `RunPublishAudiobook` documents. A fully sealed transcript
    whose m4b is stale (an update that only removed chapters) is rebuilt by
    cutting, with no clips.
  - **Two job kinds, `UpdateBook` and `ExtendTranscript`**, each with a
    `Start*`/`Run*` pair and a `JobQueue::enqueue_*` method, exposed as
    `POST /jobs` kinds `update_book` (404 for an unknown book) and
    `extend_transcript` (409 when the transcript already covers every
    chapter). Transcript DTOs gained `sealed_segments` and `chapters`. The
    web UI previews every update with a dry run before applying it, and the
    audit page treats sealed segments, not whole transcripts, as read-only.
    The audit page also doesn't offer Finalize while the book has chapters
    the transcript doesn't cover: a Warning alert sends the user to the book
    page to narrate them first. The UI is the only guard; the server still
    accepts a finalize in that state.
- **A book can be linked to a library work by hand.** Until now a
  `LibraryLink` was only written by importing, so a book added by upload
  whose ebook is also in the library would publish as a new work beside it
  (War Games is the case: its ebook sits in `All's Fair/Vol 2 - War Games`
  with no audio). `LinkLibraryWork` (book exists, `LibraryLink::new`
  validates, `save_link` replaces any earlier link) and `GetLibraryLink` in
  `app::use_cases::library`, over the existing `LibraryEntryRepository`: no
  new port. `GET`/`PUT /books/{id}/library-link` (`{"work": "<id>"}`; 404 for
  an unknown book or, on GET, no link; 400 for an empty work). The book
  page's Extract panel shows the link and offers a picker over the library's
  ebooks without audio, listing those titled like the book first. The work
  id is opaque and is not verified against the library; the UI only offers
  ids the library listed.

- **Publishing drops the library's leftover record when audio moves.**
  War Games' audio lived in its own Audiobookshelf item; after the book was
  linked to its ebook's item and re-published, the m4b sat beside the ebook,
  but the old item stayed, marked `isMissing`, and playing it failed with
  "path not found". ABS never deletes a missing item itself. The cleanup is
  a port method, `LibraryPublisher::moved(old, new)`, called by
  `RunPublishAudiobook` and `RunFinalizeAudiobook` after a successful
  `upload` that replaced a library copy. It has to be called after the
  upload: `remove` runs first and deletes an emptied folder, so at that
  point a move and an in-place replacement look the same, and an in-place
  replacement must keep its item, since the listener's progress and
  bookmarks live on its id. `adapter-audiobookshelf` does nothing when both
  handles are in the same folder or the old folder still exists (an ebook
  may be there); otherwise it deletes only an item ABS itself reports
  missing at exactly the old folder, with `DELETE /api/items/{id}` and never
  `hard`, so no file is touched. Best-effort: a failure leaves a stale
  record, not lost audio. The failure path (`LibraryNotUpdated`) does not
  call it, so a missing item can remain there. Items left missing by
  earlier runs are not swept.

- **The Library page sorts in the browser; a transcript's generation time
  is recorded by the store.** The page can order its books by title (the
  server's order), author, word count, or when the book's newest audiobook
  was generated. It already holds every summary (open question #10), so the
  sort is client-side, applied after the filters, and `GET /books` gained no
  sort parameter. The one missing fact was a generation date:
  `SqliteStore` stamps `transcripts.created_at` on a transcript's first
  save and never changes it, the same treatment as job times (no `Clock`
  port, `domain::transcript::Transcript` unchanged). It surfaces as
  `TranscriptOverview::created_ms` and `created_ms` on each `GET /books`
  transcript. Transcripts saved before this have no time; their books sort
  after every dated one in either direction. Tags are a filter, not a sort
  order (next entry).

- **Books carry plain tags, ours to edit; an AO3 import starts with the
  work's fandoms.** Decided with the user: one flat set of free-text labels
  per book, no kinds, used to filter the Library page (a book with several
  tags has no single place in a tag-sorted list, so tags are not a sort
  order).
  - `domain`: `Book::tags()` / `Book::set_tags`. `Book::new` is unchanged
    (a new book has no tags), so no call site moved. `set_tags` is a
    normalizing setter, not a validating constructor: there is nothing a
    caller could usefully do with a "blank tag" error. Two tags that differ
    only in case are one tag *within a book*; across books nothing merges
    them, and the web page groups them ignoring case.
  - Fandom is not its own field. `ExtractedBook` gained `tags` (raw labels
    the source files the book under), which `RunExtractBook` canonicalizes
    and sets as the book's first tags. `adapter-extract`'s AO3 parser fills
    it from the preface tag list's `Fandom:` row (one tag per link); epub
    and folder sources leave it empty. Every other AO3 tag (rating,
    warnings, relationships, characters, freeform) is still dropped. The
    cost, accepted: once imported a fandom is indistinguishable from any
    other tag, so a dedicated fandom column would need kinds added later.
    **Not verified against a real AO3 download**: the `Fandom:` row's
    markup is from memory of AO3's download template and is covered by a
    hand-written fixture only.
  - `UpdateBook` keeps the book's tags and ignores the new source's.
  - `SetBookTags` (`app::use_cases::library`) over `BookRepository`: no new
    port. `PUT /books/{id}/tags` (`{"tags": [...]}`, replaces the whole
    set, answers with the normalized set; 404 for an unknown book).
    `GET /books/{id}` and each `GET /books` item carry `tags`.
  - `adapter-store`: tags are in the book's JSON and in a `tags` summary
    column (a JSON array) so the listing never opens a book. A row saved
    before tags has neither and reads as untagged; nothing is backfilled.
  - Web: the book page lists tags (each a button that removes it) with an
    "Add a tag" field; the Library page shows a book's tags under its meta
    line, has a Tag filter ("All tags", "Untagged", then each tag), and the
    selection bar's "Add tag" menu tags every selected book, one request
    per book.

- **Epub extraction skips textless spine items, the copyright page and
  publisher ads, and never reads image alt text.** Driven by a retail epub (*The Shadow of Kyoshi*, Amulet Books)
  that would not import: its cover page is an SVG image and nothing else,
  so its chapter body was empty, `Chapter::new` refused it, and the whole
  extraction failed. The publisher also sets `alt="Images"` on every
  decorative image, which came through as a paragraph reading "Images" on
  the title page, the foreword and the back cover. Now
  `html::to_marked_text`'s decorator writes nothing for an image (alt text
  is not prose a narrator reads; this applies to AO3 too), and the epub
  extractor skips a spine item whose text is empty, as the AO3 extractor
  already did for an image-only chapter. A book whose every spine item is
  empty still fails, at `Book::new` (no chapters).
  The copyright page and publisher ads are dropped too (user's choice; the
  foreword and acknowledgments are kept). A page is a copyright page when
  its `<body>`/`<section>` carries `epub:type="copyright-page"`, or its toc
  title starts with "Copyright" (for epubs with no semantics). A page is an
  ad when it is not in the toc and its only `epub:type` is generic
  `backmatter`: acknowledgments, an afterword or an author's note say what
  they are or are listed, and unlisted *front* matter (an untitled
  foreword) is kept. `scraper` reads the semantics. Of the 134 epubs in
  Downloads only this book carries any of these markers, and the change
  removes exactly its two pages; an ad in an epub with no semantics is
  still extracted.

- **Heavy jobs run one at a time, in order; a restart fails what it
  interrupted.** Until now `POST /jobs` `tokio::spawn`ed every job's `Run*`
  at once, so `Queued` lasted milliseconds and nothing limited work across
  jobs: each generation capped its own renders at the engine's
  `max_concurrency`, so three books meant three times the engine's workers
  in flight. The engine queued the excess rather than failing, so books
  shared it and all finished late together; a fast-tier and a quality-tier
  job (separate worker pools) or a finalize (one ffmpeg per core) beside a
  generation genuinely oversubscribed the laptop's CPU. And a restart left
  whatever was running `Running` forever, undeletable without a cancel.
  - `adapter-http`'s `JobWorker` (`worker.rs`) runs generate, extend
    transcript, regenerate segments and finalize jobs one at a time, in the
    order the server accepted them: an unbounded channel drained by one
    task, started on the first submit. Every other kind (extract, detect
    speakers, voice sample, analyze, publish, update book) still starts at
    once: they are short, CPU-light, or awaited by the UI (an update's dry
    run, a voice sample), and putting them behind a 3-hour generation would
    make the page wait for it. One lane for all heavy kinds rather than one
    per engine tier, because the tiers share the CPU.
  - A job waits in `Queued` until its turn, so the state now means
    something; the UI says "Queued…". Before running one, the worker
    re-reads it and skips it unless it is still `Queued` (cancelled while
    waiting). Each job runs in its own `tokio::spawn`, so a panic ends that
    job, not the worker; the job is then marked failed.
  - Not a rework of the `JobQueue` port, which still only records what was
    enqueued: the parameters already reach `Run*` as a closure's captures,
    and a typed queue the worker reads back would have needed a payload
    enum over every kind. The queue is in memory either way.
  - `FailInterruptedJobs` (`app::use_cases::job_control`) fails every
    `Queued`/`Running` job with a reason; `bin` calls it once at startup,
    before serving, since in-memory parameters can't be resumed. A `Queued`
    job is started and then failed: the domain only fails a running job,
    and composing two legal transitions avoided changing that invariant.
    What a failed job leaves behind is as before: orphaned clips from a
    generation (open question #1), a finalize's cached parts (a retry
    reuses them), already-regenerated segments.
  - Cancelling a running heavy job still stops it at its next progress
    report, after which the worker moves on.

- **A stored job records the book it is about; `Job` still doesn't.** For
  queueing many generations at once: the jobs page names each job's book, and
  the Library page has Queued and Generating statuses.
  - `JobRepository::save_about(job, JobSubject)` is `save` plus what the job
    is about, a book or a transcript. Every `Start*` that knows one calls it;
    `RunExtractBook` calls it on success, when its book first exists. The
    store resolves a transcript to its book at that moment, so the record
    outlives a deleted transcript. `domain::job::Job` is unchanged.
  - `JobRecord` gained `book` (id and title). The title is joined when read,
    from an index holding only ids and titles, never from the book's row.
    `GetJob` now returns a `JobRecord`, so `GET /jobs/{id}` carries `book`
    and the times, as `GET /jobs` does.
  - `BookOverview::narration_job` (`queued`/`running`, from the book's
    unfinished `GenerateAudiobook`/`ExtendTranscript` jobs) is on each
    `GET /books` item. Filtering stays in the browser (open question #10).
    Other queued kinds (finalize, regenerate) don't change a book's status.
  - Jobs saved before this have no book, and nothing is backfilled: their
    parameters were never stored.

## Open questions

1. Before finalize, a regenerated segment's old clip is orphaned on disk,
   not retained as history, and nothing deletes it. Finalizing deletes only
   the clips the transcript currently references, so those orphans survive
   it. Reclaim them (on regenerate, or by a sweep), or keep them for undo?
   Given finalize now discards all history anyway, undo looks unlikely.
2. Cover art source for the m4b: epub, URL, upload, or none?
3. Can a book belong to more than one series? Which one goes in m4b tags?
   (Publishing answers the folder-placement half: an explicit choice, or
   the only series. m4b *tags* still carry no series.)
4. What is the "unified ebook format" that `ExtractBook` exports?
5. A book's cover-art source (open question #2) and multi-series membership
   (open question #3) are still unresolved, but Round 2's `CreateSeries`/
   `AddToSeries` already let a book belong to more than one series in
   practice (nothing stops creating two `Series` that both reference the
   same `BookId`) — the open question is specifically about m4b tagging when
   that happens, not whether the data model allows it.
6. `GenerateAudiobook`'s crash-resume: the current `RunGenerateAudiobook`
   renders segments concurrently (bounded by the engine's reported
   `max_concurrency`) within one `Run` call and stops cleanly on external
   cancellation, but a process crash mid-render loses all progress (the
   job is marked failed at the next startup, so it doesn't sit `Running`)
   — `Transcript::new` only accepts a complete, fully-rendered segment list,
   so there's no partial transcript a retry could resume from. True
   crash-resume (reusing clips a prior, interrupted attempt already
   rendered) needs either a deterministic `ClipRef` scheme plus a way to
   recover a previously-rendered clip's duration (e.g. an
   `AudioProcessor::probe` port, not yet designed), or a dedicated
   partial-progress repository. Deliberately deferred rather than guessed
   at; `RegenerateSegments`/`CleanSegments` may inform the shape once built.
7. `DeleteTranscript` still leaves the m4b, any parts from an unfinished
   finalize, and (for an unfinalized transcript) its clips on disk. Fold
   into whatever answers question #1's orphaned-clip cleanup. It also
   leaves the library's copy when the deleted transcript was the one in the
   library.
8. Italics, bold, and strikethrough are now carried as marks (see the
   Decision "Inline formatting is carried as spans beside the text"). Still
   open: block structure (headings, lists, block quotes, scene breaks), which
   is dropped to plain paragraphs, and whether any engine should act on the
   marks (`adapter-tts-pockettts` reports no emphasis capability).
9. Library links are created by importing or by hand (the book page).
   Still open:
   - No way to *remove* a link, in the API or the UI.
   - Showing where a publish will land (joins its library work, or creates a
     new one) before the user sends it.
   - Whether `upload` should return a work reference for a new placement
     too, so every published book is linked after its first publish and a
     later replace cannot move if the book's title or series changed.
   - Whether a linked work's series in the library should become a `Series`
     here. Placement no longer needs it.
   - A loose-file ebook is refused at publish, after the audiobook has been
     generated. Refusing or warning at import would be kinder; it needs the
     catalog to report it.
10. The API pages the books listing, but the web Library page fetches every
    page and filters in the browser (stage, series, source, title/author
    search, with a count beside each choice). For a library large enough
    that this matters, those filters and counts have to move to the server:
    stage is derived from transcripts, m4b revisions and library entries,
    so it would need to be stored or expressed in SQL, and series
    membership lives in the series rows. Other unpaged collections
    (`/jobs`, `/series`, `/speakers`, `/library/ebooks`) still return
    everything. `GET /books/{id}` returns every chapter body at once, which
    is megabytes for a long book; its callers that only need titles already
    use `/books/{id}/chapters`.
11. The library check matches an item by folder, so an item folder moved or
    renamed on the server reads as missing. Recording the server's item id
    at publish would fix it, and is open question #9's third bullet. Also,
    the books listing asks the server once per page, with no cache: a slow
    server costs each page load up to the 5-second timeout.
12. `diff_chapters` cannot see a chapter inserted (or removed) mid-book among
    chapters titled only `Chapter N`: every title still lines up, so the
    chapters after it are kept as if nothing moved. The dry run is the
    safeguard; its `edited` list would show the shifted chapters.
13. `GET /books` doesn't show "has new chapters" for a book whose transcript
    covers fewer chapters than the book. That would need a stored
    chapters-covered column per transcript, as the summary columns have.
14. The inferred narrator of a transcript saved before voicing was recorded
    is its first narrator segment's voice, which a per-segment voice
    override could have changed. All 19 stored transcripts are narrator-only
    with one voice, so none is affected today.

15. Tags have no rename or merge across books: fixing a tag's spelling
    means removing it from each book and adding the new one. AO3 epubs
    (and FanFicFare epubs) also name the fandom in their front matter, but
    the epub extractor doesn't read it. The existing books were extracted
    before tags and have none until tagged by hand.
