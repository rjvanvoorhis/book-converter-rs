# Architecture

Status key: **[done]** implemented in `domain`, **[next]** planned, **[later]**.

## Behaviors

Everything long-running is a **job** executed by a worker; REST returns
`202 Accepted` with a job id and clients poll `GET /jobs/{id}`.

| Area | Use cases |
|---|---|
| Jobs (worker-executed) | `ExtractBook`, `ExtractSpeakers`, `GenerateAudiobook`, `AnalyzeSegments`, `RegenerateSegments`, `CleanSegments`, `FinalizeAudiobook` |
| Job control | `GetJob`, `ListJobs`, `CancelJob` |
| Library | `GetBook`, `ListBooks`, series CRUD, `AddToSeries`, `Reorder` |
| Speakers | `ListSpeakers`, `RegisterSpeaker`, `LinkAlias`, `RenameSpeaker`, `MergeSpeakers`, `GetAttribution` |
| Narration config | pronunciation dict CRUD, `ListEngines`, `ListVoices`, `RefreshVoices`, `AssignVoice`/`UnassignVoice`/`GetCasting` |
| Audit | `GetTranscript` (segments with computed starts), `GetClip`, `GetAnalysis`, `GetFinalizedAudio`, `GetReviewStatus`, `SetReviewStatus` |

Each job kind has a synchronous `Start*` use case (preflight, persist, enqueue)
and an async `Run*` that the worker calls. The worker is a *driving adapter*,
like an HTTP handler: use cases don't know who invoked them.

## Domain model

**Book** **[done]**: id, title, author, `BookSource` (data only: `Folder |
Epub | Url`), `Vec<Chapter>`. "Already extracted text" is just an existing
`Book`. A book needs a non-empty title and at least one chapter; a chapter
needs a non-empty body (title is optional).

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
and bumps `revision`.

**Segment**: id (= position), chapter, speaker, original `text` (what an auditor
reads), and `Rendered { voice, utterance, clip, duration }`. Clips are
immutable, addressed by `ClipRef`.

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

**Job** **[done]**: `id: JobId`, `kind: JobKind` (the six kinds above, a plain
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

## Pure logic (domain, no mocks needed)

`Lexicon::{compile, apply}` [done]; `Transcript::{new, timeline, replace_render}`
[done]; `Casting::{resolve, reassign}` [done]; `M4bSpec::build` [done]; `JobState`
transitions [done]; `Analysis::new` [done]; `Attribution::new` [done];
`FinalizedAudio::new` [done]; `plan_generation(params, ctx) -> Result<Plan,
Vec<Problem>>` [done] (returns *all* problems); `segment(book, attribution,
limits)` [done]; `Speaker::{rename, absorb}` [done]; `Series::{rename,
add_book, reorder}` [done]; `text::canonicalize` [done]. The domain model's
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
- Regeneration: `RegenerateParams { transcript, segments, voice_overrides }`.
  Default voice = the segment's recorded voice; same engine only. Pronunciation
  always uses the *current* dicts.

## Ports (traits in `app`)

`BookExtractor`, `SpeakerDetector`, `TtsEngine` (+ `EngineRegistry`),
`VoiceCatalog` (cache over engine voice lists), `AudioProcessor` (probe, clean),
`M4bWriter`, `ClipStore`, repositories (Book, Series, Speaker, Attribution,
Casting, PronunciationDict, Transcript, FinalizedAudio, Analysis, Review),
`JobRepository`,
`JobQueue`, `ProgressSink`, plus ports for time and id generation.

`TtsEngine` accepts text of arbitrary length — any chunking needed to fit an
underlying model's token limit is internal to that adapter and invisible to
callers. This is why `domain`'s segment-length target (see Generation
semantics) is a soft batching/auditing aim, not something derived from an
engine capability.

## Crate layout

See `CLAUDE.md` for the dependency rules. Planned crates: `domain`, `app`,
`adapter-store`, `adapter-extract`, `adapter-media`, `adapter-tts-<engine>`,
`adapter-speakers`, `adapter-http`, `adapter-worker`, `bin`.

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
- Per-segment clips are the source of truth; the m4b is derived and versioned
  by transcript `revision`.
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
  scope rather than dropped.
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
    this once that stops being true.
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
  the matching `Run*`, same one-process-worker-pool decision as always).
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
  instead. The only production fakes left are `FakeAudioProcessor` (no
  real `AudioProcessor` adapter exists yet) and `InMemoryJobQueue`
  (in-memory by the one-process design) — `EngineRegistry`/`VoiceCatalog`
  stay `app::testing` types too, but as the already-documented
  process-local caches, not a simplification.

## Open questions

1. Keep previous clips so a user can revert a regeneration? (Leaning: immutable
   content-addressed clips make history nearly free.)
2. Cover art source for the m4b: epub, URL, upload, or none?
3. Can a book belong to more than one series? Which one goes in m4b tags?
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
   cancellation, but a process crash mid-render loses all progress
   — `Transcript::new` only accepts a complete, fully-rendered segment list,
   so there's no partial transcript a retry could resume from. True
   crash-resume (reusing clips a prior, interrupted attempt already
   rendered) needs either a deterministic `ClipRef` scheme plus a way to
   recover a previously-rendered clip's duration (e.g. an
   `AudioProcessor::probe` port, not yet designed), or a dedicated
   partial-progress repository. Deliberately deferred rather than guessed
   at; `RegenerateSegments`/`CleanSegments` may inform the shape once built.
7. `FinalizeAudiobook`'s exact splice mechanism: given the Decisions entry
   above (splice only what changed, don't rebuild), how does it know *which*
   segments changed since the existing `FinalizedAudio` was built? Candidates:
   have `FinalizedAudio` retain a snapshot of the segment clips/timeline it
   was built from (so a pure `domain` diff can compare old vs. new), or have
   `RunFinalizeAudiobook` track it some other way. Not designed — deferred
   until the `RegenerateSegments`/`CleanSegments`/`FinalizeAudiobook` rounds
   are actually built.
8. Inline formatting (italics, bold, ...) from a source like epub is
   discarded entirely today — `adapter-extract`'s `html2text` pass strips
   all markup, and `Chapter::body`/`Segment::text` are bare `String`s with
   nowhere to put span-level formatting even if it were captured.
   Deliberately not building anywhere to put it yet: `adapter-tts-pockettts`
   reports empty `capabilities()` (no IPA, no SSML/emphasis), so captured
   formatting would have nowhere to go on the one engine that exists —
   same "don't build a port nothing consumes" discipline as `ProgressSink`/
   `Clock`/`AudioProcessor::clean`. If an engine that can use it shows up,
   the shape to reach for is already proven elsewhere in this model:
   `Attribution`/`DialogueSpan` already tags byte ranges of a chapter's body
   with out-of-band info (there, speaker) separately from the stored text,
   and `Utterance` already carries a second kind of span (`IpaSpan`)
   alongside plain text, rendered into engine-specific markup by the engine
   adapter itself. Emphasis would mirror both rather than inventing a third
   pattern.
