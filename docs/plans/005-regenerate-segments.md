# Plan 005 — `RegenerateSegments`: re-render chosen segments of an existing transcript

Status: ready for implementation
Planned by: strong-model session, 2026-11-13.

## Context / why

The product's pitch is "audit and repair narration without regenerating the
whole book". The audit half exists (`AnalyzeSegments`, `Review`, clip
playback). The repair half does not:
`crates/app/src/use_cases/jobs/regenerate_segments.rs` is a two-line
doc-comment stub, and `POST /jobs` has no `regenerate_segments` kind
(`crates/adapter-http/src/routes/jobs.rs:1-6` says so). Today the only fix
for one bad clip is a full `GenerateAudiobook` run.

This round builds `RegenerateSegments` end to end: one pure `domain`
function, a `Start*`/`Run*` pair in `app`, one new `JobQueue` method, and
the `POST /jobs` kind. It is the first caller of
`Transcript::replace_render` outside tests.

Facts the implementer must not re-derive:

- **`JobKind::RegenerateSegments` already exists** (`crates/domain/src/job.rs`),
  `adapter-store`'s job row mapping already handles it, and
  `job_kind_str` in `routes/jobs.rs:64` already emits
  `"regenerate_segments"`. Do not add or rename a variant.
- **`Transcript::replace_render(id, render)`** (`crates/domain/src/transcript.rs:388`)
  swaps one segment's `Rendered`, returns the old one, and bumps `revision`
  by one. `Analysis::is_stale_for` / `FinalizedAudio::is_stale_for` compare
  against `revision`, so staleness after a regeneration is already
  automatic — nothing in this round touches `Analysis`, `Review`, or
  `FinalizedAudio`.
- **`replace_render` has an invariant hole this round must close first.**
  `Transcript::new` rejects a zero-duration segment
  (`TranscriptError::ZeroDuration`), but `replace_render` accepts one. A
  transcript saved in that state can never be loaded again, because
  `Transcript::from_stored` re-runs `new`'s validation. Step 1 fixes it.
- **Design decisions already settled for this round** (record them in
  `architecture.md` in Step 6; do not revisit):
  1. `RegenerateParams` is `{ transcript, targets: BTreeMap<SegmentId,
     Option<VoiceId>> }` — one map from segment to optional voice override,
     replacing the `{ transcript, segments, voice_overrides }` sketch in
     `architecture.md`'s Generation semantics. One map makes "duplicate
     segment" and "override for a segment that wasn't requested"
     unrepresentable.
  2. Default voice is the segment's recorded `render.voice`. The engine is
     always the transcript's own engine; there is no engine parameter.
  3. Pronunciation uses the transcript's recorded dict ids (`Transcript::dicts()`,
     in order), re-fetched at run time so their **current** content
     applies. A dict that has since been deleted is **skipped**, not an
     error — a deleted dict must not permanently block repairing a
     transcript.
  4. Override voices are **not** checked against `VoiceCatalog` — voices are
     validated at use time (same reasoning as `StartGenerateSample`'s doc
     comment). An unknown voice surfaces as the engine's render error and a
     `Failed` job.
  5. Each finished render is applied and saved on its own (re-fetch
     transcript → `replace_render` → save), so the transcript is durable
     and consistent after every segment. Cancellation or a mid-run failure
     leaves already-replaced segments replaced; there is no rollback.
     `revision` therefore rises by one per regenerated segment.
  6. The replaced clip's file is left on disk. `RunRegenerateSegments`
     never deletes from `ClipStore` (the port has no delete; see open
     question #1 in `architecture.md`).
  7. The segment's `speaker` and `text` never change — only `render`.
- **Two `InMemoryJobQueue` types implement `JobQueue`**, and both need the
  new method or the workspace will not compile (`E0046`):
  `crates/app/src/testing.rs:673` (used by `app` tests *and* by
  `adapter-http`'s `AppState`) and `crates/adapter-store/src/queue.rs`
  (used by `crates/bin/tests/smoke.rs`).
- **`adapter-http` needs no `dynports.rs` change.** Every port
  `RunRegenerateSegments` takes is already reachable from `AppState`:
  `state.store` (transcripts, dicts, jobs), `state.engines`, `state.clips`,
  `state.ids`, `state.default_concurrency`.
- **The concurrency and cancellation patterns to copy are in
  `crates/app/src/use_cases/jobs/generate_audiobook.rs`**:
  `advance_progress` (`:598-614`) and `render_segments` (`:722-794`). Read
  both before writing Step 3. The reason `advance_progress` re-fetches the
  job instead of mutating a long-held copy is in its doc comment; the same
  rule applies here.
- **`FakeTtsEngine::render`** (`crates/app/src/testing.rs:515`) ignores its
  arguments and always returns `FakeTtsEngine::RENDER_DURATION` (1000 ms).
  `InMemoryClipStore::reserve` returns `"clip://{clip}"`. `SequentialIds`
  mints deterministic ids. Tests below rely on these.
- **Baseline test counts** (measured 2026-11-13): `domain` 43 doctests;
  `app` 49 unit tests + 42 doctests.
- This repo has a git baseline now (`f1c38ab`), so `git diff` works.

## Files to touch (and nothing else)

| Path | Crate / layer | Change |
|---|---|---|
| `crates/domain/src/transcript.rs` | domain | `replace_render` rejects zero duration; extend its doctest |
| `crates/domain/src/regeneration.rs` | domain | **new** — `RegenerateParams`, `RegenerateProblem`, `RegenerationTarget`, `plan_regeneration` |
| `crates/domain/src/lib.rs` | domain | `pub mod regeneration;` (alphabetical, after `pronunciation`) |
| `crates/app/src/ports/jobs.rs` | app | `JobQueue::enqueue_regenerate_segments` + `&T` forwarding impl; update the trait doc's list of methods |
| `crates/app/src/testing.rs` | app | `InMemoryJobQueue`: new field, `enqueue_regenerate_segments`, `regenerate_segments_params` observer |
| `crates/app/src/use_cases/jobs/regenerate_segments.rs` | app | replace the stub with `StartRegenerateSegments` / `RunRegenerateSegments` + tests |
| `crates/adapter-store/src/queue.rs` | adapter | new field + `enqueue_regenerate_segments` |
| `crates/adapter-store/tests/queue.rs` | adapter | one extra enqueue call in the existing test |
| `crates/adapter-http/src/routes/jobs.rs` | adapter | `CreateJobRequest::RegenerateSegments`, error mapping, dispatch arm, module doc |
| `crates/bin/tests/http_smoke.rs` | bin (test) | a regenerate step appended to the first test |
| `docs/architecture.md` | docs | Generation semantics bullet, pure-logic list, one Decisions entry |

**Must NOT be modified:** `crates/app/src/use_cases/jobs/clean_segments.rs`
(stays a stub); every other file under `crates/app/src/use_cases/`;
`crates/app/src/ports/{engine,media,persistence,system,extraction}.rs`;
`crates/adapter-http/src/{dynports,state,lib,hal,error,parse}.rs` and the
other route modules; `crates/adapter-store/src/` other than `queue.rs`;
`crates/adapter-media`, `crates/adapter-extract`, `crates/adapter-speakers`,
`crates/adapter-tts-pockettts`; `crates/bin/src/**`;
`crates/bin/tests/smoke.rs`; `web/**`; every `Cargo.toml`;
`scripts/check-deps.py`.

**New ports:** none (one new method on the existing `JobQueue` port).
**New dependency edges:** none. **New external crates:** none —
`futures-util` is already an `app` dependency. If you find yourself wanting
any of the three, stop and report.

## Steps

### Step 1 — `domain`: close the `replace_render` hole

In `crates/domain/src/transcript.rs`, `replace_render`: after resolving
`idx` and before the `std::mem::replace`, add

```rust
if render.duration.is_zero() {
    return Err(TranscriptError::ZeroDuration(id));
}
```

Update the `# Errors` section to list both errors and state that `self` is
unchanged in either case. Extend the existing doctest (do not add a second
one) with a zero-duration case asserting
`Err(TranscriptError::ZeroDuration(_))` and that `revision()` and
`total_duration()` are unchanged. Order matters: an unknown id with a zero
duration reports `UnknownSegment`.

### Step 2 — `domain`: `regeneration` module

New file `crates/domain/src/regeneration.rs`, registered in `lib.rs`.

```rust
//! Preflighting a request to re-render specific segments of an existing
//! transcript.

use std::collections::BTreeMap;

use crate::{
    ids::{SegmentId, TranscriptId, VoiceId},
    transcript::Transcript,
};

/// A request to re-render some of a transcript's segments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegenerateParams {
    /// The transcript to repair.
    pub transcript: TranscriptId,
    /// The segments to re-render, each with an optional voice override.
    /// `None` keeps the voice the segment was last rendered with.
    pub targets: BTreeMap<SegmentId, Option<VoiceId>>,
}

/// A problem found while preflighting a regeneration request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegenerateProblem {
    /// `targets` was empty.
    #[error("no segments were requested")]
    NoSegments,
    /// A requested segment isn't in the transcript.
    #[error("no such segment: {0}")]
    UnknownSegment(SegmentId),
}

/// One segment to re-render, with its voice resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegenerationTarget {
    /// The segment to replace.
    pub segment: SegmentId,
    /// The voice to render with: the override, or the recorded voice.
    pub voice: VoiceId,
    /// The segment's source text, before pronunciation overrides.
    pub text: String,
}

pub fn plan_regeneration(
    params: &RegenerateParams,
    transcript: &Transcript,
) -> Result<Vec<RegenerationTarget>, Vec<RegenerateProblem>>
```

Behaviour of `plan_regeneration`:

- Empty `targets` → `Err(vec![NoSegments])`.
- Otherwise walk `targets` in map order (ascending `SegmentId`). For each,
  `transcript.segment(id)`: `None` pushes `UnknownSegment(id)`; `Some(seg)`
  yields `RegenerationTarget { segment: id, voice: override.clone()
  .unwrap_or_else(|| seg.render.voice.clone()), text: seg.text.clone() }`.
- Return `Err(problems)` if any were collected (all of them, like
  `plan_generation`), else `Ok(targets)` in ascending segment order.
- It does **not** compare `params.transcript` with `transcript.id()`; the
  doc comment says the caller passes the transcript it fetched by
  `params.transcript`.

Give it a `# Errors` section and **one** doctest covering: a default-voice
target, an overridden target, the returned order, `NoSegments`, and two
unknown segments reported together. Doctest style per this repo: `?` with a
trailing `# Ok::<(), Box<dyn std::error::Error>>(())`, never `.unwrap()` on
the value under test (helper constructors may `unwrap`, as
`transcript.rs`'s doctests do).

### Step 3 — `app`: `JobQueue` method and fakes

`crates/app/src/ports/jobs.rs` — add to the trait (after
`enqueue_generate_sample`, before `cancel`) and to the `&T` forwarding
impl, copying the existing methods' shape exactly:

```rust
/// Enqueues a `RegenerateSegments` job's parameters for the worker to
/// pick up. Carries the raw [`RegenerateParams`]; the worker re-plans
/// against the live transcript when it runs.
///
/// # Errors
/// [`JobQueueError`] if the queue fails.
fn enqueue_regenerate_segments(
    &self,
    job: JobId,
    params: RegenerateParams,
) -> impl Future<Output = Result<(), JobQueueError>> + Send;
```

Import `domain::regeneration::RegenerateParams`. Add the method name to the
trait doc's parenthesised list.

`crates/app/src/testing.rs`, `InMemoryJobQueue`: add field
`regenerate_segments: Mutex<BTreeMap<JobId, RegenerateParams>>`, the
`enqueue_regenerate_segments` impl (with the `take_failure` check, like its
siblings), and

```rust
#[must_use]
pub fn regenerate_segments_params(&self, id: JobId) -> Option<RegenerateParams>
```

with the same `# Panics` doc as `generate_audiobook_params`.

### Step 4 — `app`: the use cases

Replace `crates/app/src/use_cases/jobs/regenerate_segments.rs` entirely.
Keep a `//!` module doc that states decisions 2, 3, 5 and 6 from Context.

**`StartRegenerateSegments<T, J, Q, I>`** over `TranscriptRepository`,
`JobRepository`, `JobQueue`, `IdGenerator`; `new(transcripts, jobs, queue, ids)`.

```rust
#[derive(Debug, thiserror::Error)]
pub enum StartRegenerateSegmentsError {
    #[error("no such transcript: {0}")]
    TranscriptNotFound(TranscriptId),
    #[error("regeneration preflight failed: {0:?}")]
    Plan(Vec<RegenerateProblem>),
    #[error(transparent)] Transcripts(#[from] TranscriptRepositoryError),
    #[error(transparent)] Jobs(#[from] JobRepositoryError),
    #[error(transparent)] Queue(#[from] JobQueueError),
}

pub async fn run(&self, params: RegenerateParams) -> Result<JobId, StartRegenerateSegmentsError>
```

`run`: fetch `params.transcript` (→ `TranscriptNotFound`);
`plan_regeneration(&params, &transcript).map_err(Plan)?` (result discarded);
mint job id; save `Job::new(id, JobKind::RegenerateSegments)`;
`enqueue_regenerate_segments(id, params)`; return the id. Nothing is
persisted or enqueued when preflight fails — same as
`StartGenerateAudiobook`.

**`RunRegenerateSegments<T, D, R, L, J, I>`** over `TranscriptRepository`,
`PronunciationDictRepository`, `EngineRegistry`, `ClipStore`,
`JobRepository`, `IdGenerator`, plus `default_concurrency: NonZeroUsize`;
`new(transcripts, dicts, engines, clips, jobs, ids, default_concurrency)`.

```rust
#[derive(Debug, thiserror::Error)]
pub enum RunRegenerateSegmentsError {
    #[error("no such job: {0}")] JobNotFound(JobId),
    #[error("no such transcript: {0}")] TranscriptNotFound(TranscriptId),
    #[error("regeneration preflight failed: {0:?}")] Plan(Vec<RegenerateProblem>),
    #[error("no such engine: {0}")] UnknownEngine(EngineId),
    #[error(transparent)] Transition(#[from] JobError),
    #[error(transparent)] Progress(#[from] ProgressError),
    #[error(transparent)] Jobs(#[from] JobRepositoryError),
    #[error(transparent)] Transcripts(#[from] TranscriptRepositoryError),
    #[error(transparent)] Dicts(#[from] PronunciationDictRepositoryError),
    #[error(transparent)] Clips(#[from] ClipStoreError),
    #[error(transparent)] Engine(#[from] TtsEngineError),
    #[error(transparent)] Transcript(#[from] TranscriptError),
}

/// Returns the transcript's new revision, or `None` if the job was
/// cancelled mid-run.
pub async fn run(&self, job_id: JobId, params: RegenerateParams)
    -> Result<Option<u64>, RunRegenerateSegmentsError>
```

`run` is `RunAnalyzeSegments::run` verbatim in shape
(`crates/app/src/use_cases/jobs/analyze_segments.rs:264-294`): fetch job →
`start` → save → inner method → on `Ok(None)` leave the job alone, on
`Ok(Some(_))` `succeed` + save, on `Err` `fail(error.to_string())` + save →
return the result. Copy `advance_progress` from the same file, with this
error type.

Inner method `regenerate(&self, job: &mut Job, job_id, params)`, in this
order:

1. Fetch the transcript (→ `TranscriptNotFound`).
2. `plan_regeneration(params, &transcript).map_err(Plan)?` → `targets`.
3. `self.engines.get(transcript.engine())` → `UnknownEngine(transcript.engine().clone())`.
4. Load dicts: for each id in `transcript.dicts()`, in order,
   `self.dicts.get(*id).await?`; push `Some`, skip `None`. Then
   `Lexicon::compile(&loaded)`.
5. `total = u32::try_from(targets.len())` (use the same `expect` message
   the other jobs use). `advance_progress(job_id, Progress::new(0, total)?)`;
   on `None` return `Ok(None)`; else `*job = started`.
6. `concurrency = engine.max_concurrency().await?.unwrap_or(self.default_concurrency)`.
7. Fan out renders, apply each as it completes:

```rust
let mut renders = stream::iter(targets)
    .map(|target| {
        let engine = &engine;
        let lexicon = &lexicon;
        async move {
            let utterance = lexicon.apply(&target.text);
            let clip = self.ids.new_clip_ref();
            let destination = self.clips.reserve(clip).await?;
            let duration = engine
                .render(&utterance, &target.voice, &destination)
                .await?;
            Ok::<_, RunRegenerateSegmentsError>((
                target.segment,
                Rendered { voice: target.voice, utterance, clip, duration },
            ))
        }
    })
    .buffer_unordered(concurrency.get());

let mut revision = transcript.revision();
let mut completed: u32 = 0;
while let Some(result) = renders.next().await {
    let (segment, render) = result?;
    // Re-fetch rather than mutate the copy loaded in step 1: another
    // edit may have landed on a different segment since.
    let mut current = self
        .transcripts
        .get(params.transcript)
        .await?
        .ok_or(RunRegenerateSegmentsError::TranscriptNotFound(params.transcript))?;
    current.replace_render(segment, render)?;
    self.transcripts.save(&current).await?;
    revision = current.revision();

    completed += 1;
    let Some(updated) = self
        .advance_progress(job_id, Progress::new(completed, total)?)
        .await?
    else {
        return Ok(None);
    };
    *job = updated;
}
Ok(Some(revision))
```

Apply-then-check-cancellation is deliberate (decision 5): a finished render
is kept even if the job was cancelled while it was in flight.

**Already handled — do not "fix":** do not delete the old clip; do not
touch `Analysis`/`Review`/`FinalizedAudio`; do not validate voices against
`VoiceCatalog`; do not add a capability check for IPA dicts (an engine
without IPA support already rejects such an utterance in `render`); do not
extract a shared `advance_progress` helper across job modules — each
module has its own copy by existing convention.

**Tests.** Two doctests (happy path of `StartRegenerateSegments::run` and
of `RunRegenerateSegments::run`), written like their `analyze_segments.rs`
counterparts. The `Run` doctest: a two-segment transcript whose seeded
renders have `Millis::new(2000)`; regenerate segment 1 with a voice
override; assert the returned revision is `Some(1)`, segment 1's voice is
the override, its duration is `FakeTtsEngine::RENDER_DURATION`, its clip
differs from the seeded one, segment 0's render is untouched, and the job
is `Succeeded`.

Then a `#[cfg(test)] mod tests` with exactly these nine tests:

| Test | Asserts |
|---|---|
| `start_fails_for_an_unknown_transcript` | `TranscriptNotFound`; `jobs.list()` empty |
| `start_fails_without_queuing_when_preflight_finds_problems` | unknown segment → `Plan(_)`; `jobs.list()` empty |
| `run_job_not_found` | `JobNotFound` |
| `run_fails_the_job_when_the_transcript_is_missing` | `TranscriptNotFound`; job `Failed` |
| `run_fails_the_job_when_the_engine_is_not_registered` | `UnknownEngine`; job `Failed`; transcript revision still 0 |
| `run_fails_the_job_when_the_engine_errors` | `engine.fail_next()` before `run` (see note below); `Engine(_)`; job `Failed` |
| `run_keeps_the_recorded_voice_and_applies_current_dicts` | see below |
| `run_bumps_revision_once_per_regenerated_segment` | 3 targets on a 3-segment transcript → `Some(3)`, all three clips changed |
| `run_stops_without_replacing_once_the_job_is_cancelled` | `Ok(None)`; job `Cancelled`; stored transcript revision 0 |

Notes on three of them:

- *engine errors*: `FakeTtsEngine::fail_next` fails the **next** call of
  any of `list_voices`/`max_concurrency`/`render`. `max_concurrency` is
  called first, so the failure surfaces there — still
  `RunRegenerateSegmentsError::Engine`, which is what the test asserts.
- *recorded voice + current dicts*: the transcript lists two dict ids. The
  dict repository holds only the first, a respelling dict mapping `Ruby` →
  `ROO-bee`; the second id is absent (a deleted dict). The segment's text
  is `"Ruby runs."` and its seeded utterance is
  `Utterance::plain("Ruby runs.")`. Regenerate it with `None` as the
  override. Assert: the job succeeds (the missing dict is skipped),
  `render.utterance.text() == "ROO-bee runs."`, `segment.text` is still
  `"Ruby runs."`, and `render.voice` equals the seeded voice. Build the
  dict with `PronunciationDict::new(id, name, DictContent::Respelling(map))`
  using `Term::parse`/`Respelling::parse`; check
  `crates/domain/src/pronunciation.rs` for the exact map type.
- *cancellation*: copy `CancelingTranscriptRepository` from
  `analyze_segments.rs`'s tests. It cancels the job inside
  `TranscriptRepository::get`; with the step order above, `get` is called
  exactly once before the first `advance_progress` returns `None`, so the
  wrapper's `job.cancel().unwrap()` runs once. If it panics on a second
  call, the step order has drifted from this plan.

Expected `app` counts afterwards: 58 unit tests, 44 doctests.

### Step 5 — adapters

**`crates/adapter-store/src/queue.rs`**: add
`regenerate_segments: Mutex<BTreeMap<JobId, RegenerateParams>>` and the
`enqueue_regenerate_segments` impl in the existing style. In
`crates/adapter-store/tests/queue.rs`, add one
`enqueue_regenerate_segments` call (any transcript id, one target) to the
existing test, asserting it returns `Ok`.

**`crates/adapter-http/src/routes/jobs.rs`**:

- Rewrite the module doc's first paragraph: six kinds now have a
  `Start*`/`Run*` pair; only `CleanSegments` has no `kind`.
- Request shape:

  ```rust
  #[derive(Deserialize)]
  pub struct RegenerateSegmentRequest {
      pub id: u32,
      #[serde(default)]
      pub voice: Option<String>,
  }

  // new CreateJobRequest variant
  RegenerateSegments {
      transcript: String,
      segments: Vec<RegenerateSegmentRequest>,
  },
  ```

  i.e. `{"kind":"regenerate_segments","transcript":"<uuid>","segments":[{"id":0},{"id":3,"voice":"alba"}]}`.
- A helper `to_regenerate_params(transcript: TranscriptId, segments:
  Vec<RegenerateSegmentRequest>) -> Result<RegenerateParams, ApiError>`:
  build the `BTreeMap`, parsing each `voice` with `parse::voice_id`; if
  `insert` returns `Some` (a repeated `id`), return
  `ApiError::bad_request(format!("segment {id} listed more than once"))`.
  An empty `segments` array is passed through — `plan_regeneration`
  rejects it as `NoSegments`.
- Error mapping:

  ```rust
  impl From<StartRegenerateSegmentsError> for ApiError {
      fn from(e: StartRegenerateSegmentsError) -> Self {
          match e {
              StartRegenerateSegmentsError::TranscriptNotFound(_) => Self::not_found(e.to_string()),
              StartRegenerateSegmentsError::Plan(_) => Self::bad_request(e.to_string()),
              StartRegenerateSegmentsError::Transcripts(_)
              | StartRegenerateSegmentsError::Jobs(_)
              | StartRegenerateSegmentsError::Queue(_) => Self::internal(e.to_string()),
          }
      }
  }
  ```
- Dispatch arm in `create_job`, mirroring the `AnalyzeSegments` arm:

  ```rust
  CreateJobRequest::RegenerateSegments { transcript, segments } => {
      let transcript_id = parse::uuid_id(&transcript, TranscriptId::from_uuid)?;
      let params = to_regenerate_params(transcript_id, segments)?;
      let job_id = StartRegenerateSegments::new(
          state.store.clone(), state.store.clone(), &*state.queue, &state.ids,
      )
      .run(params.clone())
      .await?;

      let state = state.clone();
      let default_concurrency = state.default_concurrency;
      tokio::spawn(async move {
          let result = RunRegenerateSegments::new(
              state.store.clone(),   // transcripts
              state.store.clone(),   // dicts
              &*state.engines,
              state.clips.clone(),
              state.store.clone(),   // jobs
              &state.ids,
              default_concurrency,
          )
          .run(job_id, params)
          .await;
          match result {
              Ok(Some(_)) => state.results.set(
                  job_id, "transcript", format!("/transcripts/{transcript_id}"),
              ),
              Ok(None) => {}
              Err(e) => eprintln!("RegenerateSegments job {job_id} failed: {e}"),
          }
      });
      job_id
  }
  ```

**`crates/bin/tests/http_smoke.rs`**: append to
`extract_generate_and_finalize_an_epub_over_http`, after the `ffprobe`
assertion. Capture `transcript["segments"][0]["render"]["clip"]` from the
transcript fetched in step 2 of that test (it is already in scope as
`transcript`). Then:

1. `POST /jobs` `{"kind":"regenerate_segments","transcript":transcript_id,"segments":[{"id":0}]}`
   → `202`; `await_job` → `succeeded`; `result_href(&finished, "transcript")`
   equals `transcript_href`.
2. `GET` the transcript: `revision == 1`; segment 0's `render.clip` differs
   from the captured one; `GET /clips/{new_clip}/audio` returns `200`.
3. `POST /jobs` with `"segments":[{"id":99}]` → `400`.
4. `POST /jobs` with a random UUID as `transcript` → `404`.

Update the file's `//!` header to mention the regenerate step.

### Step 6 — docs

`docs/architecture.md`:

- Generation semantics, the `Regeneration:` bullet (line ~186): replace
  the params sketch with `RegenerateParams { transcript, targets:
  BTreeMap<SegmentId, Option<VoiceId>> }` and mark it **[done]**; keep the
  "same engine only" and "current dicts" sentences.
- Pure logic list: add `plan_regeneration(params, transcript)` [done].
- Add one Decisions entry, in the established voice, recording Context
  decisions 1–7, the `replace_render` zero-duration fix and why it
  mattered (an unloadable transcript), that `JobQueue` gained
  `enqueue_regenerate_segments`, that `StartRegenerateSegments` preflights
  before persisting (like `StartGenerateAudiobook`), and that the web UI
  has no control for it yet. Note under open question #1 that regenerated
  segments' old clips are currently orphaned on disk, not retained as
  history.

## Acceptance checks

The full `/check` suite is implied and must be green:

```
cargo fmt --all
cargo clippy --workspace --all-targets     # pedantic; zero warnings
cargo test --workspace
python3 -I scripts/check-deps.py
```

Beyond it:

1. `cargo test -p domain --doc` → **44** passed (was 43: +1 for
   `plan_regeneration`; `replace_render`'s doctest is extended, not
   duplicated).
2. `cargo test -p app` → **58** unit tests (was 49) and **44** doctests
   (was 42).
3. `cargo test -p bin --test http_smoke` passes with the regenerate step
   (needs `ffmpeg`/`ffprobe` on `PATH`, as it already does).
4. `cargo test -p bin --test smoke` passes **unedited**.
5. `git diff --stat` lists only the files in the table above.
6. `grep -rn "serde\|tokio" crates/domain/src` prints nothing.
7. Live check, only if `pocket-tts-adapter` is running (the verifier will
   run this otherwise): start `cargo xtask`, pick a transcript id from
   `GET /books/{id}/transcripts`, then

   ```
   curl -s -X POST localhost:3000/jobs -H 'content-type: application/json' \
        -d '{"kind":"regenerate_segments","transcript":"<id>","segments":[{"id":0}]}'
   ```

   Poll `GET /jobs/{id}` to `succeeded`; `GET /transcripts/<id>` shows
   `revision` one higher and a new `clip` for segment 0. Use an isolated
   `--output-dir` so the real `forge-out/forge.db` is not modified.

## Out of scope

- **`CleanSegments`** and `AudioProcessor::clean`. The stub stays.
- **A real `AudioProcessor`** (dead-air / noise detectors).
- **Partial-splice `FinalizeAudiobook`** (open question #7). Finalize still
  rebuilds the whole m4b.
- **The web UI.** No "Regenerate" button, no `web/` change of any kind;
  that is a separate plan once this API exists.
- **Clip history / revert / garbage collection** (open question #1).
- **Automatically updating `Review` status** after a regeneration.
- **A HATEOAS `regenerate` link on the transcript resource.**
- **Fixing `adapter-http/src/lib.rs`'s stale crate doc** (it still
  describes fakes that plan 004 removed). Known, not this round's.
- **Changing `GenerateAudiobook`** in any way, including sharing code
  with it.

## Risks / notes for the implementer

- **Borrowing in the fan-out stream.** The closure passed to `.map` must
  not move `engine` or `lexicon` into the first future; shadow them as
  references first (`let engine = &engine;`), exactly as
  `render_segments` does. `targets` is consumed by value so each future
  owns its `RegenerationTarget`.
- **`renders` holds borrows of `self`** while the `while let` body also
  calls `self.transcripts`/`self.advance_progress`. That is fine (shared
  borrows), and `generate_audiobook.rs` does the same. If the borrow
  checker objects, compare against that file before restructuring.
- **Clippy pedantic** will likely want `#[allow(clippy::too_many_arguments)]`
  on `RunRegenerateSegments::new` (7 parameters is at the threshold — add
  the allow only if the lint actually fires) and may flag
  `too_many_lines` on `create_job`, which already carries that allow.
- **`Option<Option<VoiceId>>` confusion.** `targets.get(&id)` on the map
  returns `Option<&Option<VoiceId>>`. Iterate the map instead of looking
  up, as Step 2 describes.
- **`E0046` after Step 3** means one of the two `InMemoryJobQueue` impls is
  missing the new method. `cargo clippy --workspace --all-targets` shows
  both.
- **The smoke test's transcript has exactly one segment** (`target_chars:
  1000` and a tiny book), so segment id `0` is the only valid target and
  `99` is reliably unknown.
- **If `http_smoke`'s regenerate step times out in `await_job`**, look at
  stderr for the `RegenerateSegments job … failed:` line before suspecting
  the test harness; `SilentTtsEngine` shells out to `ffmpeg` per render.
- Report anything you touched that is not in the files table, and any
  place where the code you found contradicted a fact stated in Context.

## Routing log

- **Implementer:** the `plan-implementer` agent (cheaper model), one
  dispatch, ~11 minutes.
- **Round-trips:** 0 — the first run was accepted as-is. No hand-fixes.
- **Diff audit** (`git diff` against `f1c38ab`, every hunk read): 10 files
  modified + 1 added (`crates/domain/src/regeneration.rs`), matching the
  files table exactly. No `Cargo.toml`, `web/`, `scripts/`, `dynports.rs`,
  `state.rs`, `clean_segments.rs`, or `bin/tests/smoke.rs` change. No
  `#[allow]` added anywhere. `domain` still has no `serde`/`tokio`
  occurrence; `domain::regeneration` imports only `std` and sibling
  modules. The only new cross-crate use is adapters importing
  `domain::regeneration::RegenerateParams`, an edge that already existed.
- **Load-bearing behaviour, checked by reading the code, not the report:**
  `replace_render` checks the id before the duration (unknown id still
  wins); `regenerate` follows the plan's step order exactly, so the
  cancellation test's wrapper fires once; each completed render re-fetches
  the transcript before `replace_render` + save; deleted dicts are skipped;
  `to_regenerate_params` rejects a repeated segment id with 400.
- **Check suite, re-run independently:** `cargo fmt --all -- --check`
  clean; `cargo clippy --workspace --all-targets` zero warnings (only the
  pre-existing upstream `esaxx-rs` build note); `cargo test --workspace` 0
  failures; `check-deps.py` → "dependency direction OK" over 9 crates.
  Counts as specified: `domain` doctests 43 → **44**; `app` unit 49 →
  **58**, doctests 42 → **44**; `http_smoke` 2 passed with the new
  regenerate step; `smoke.rs` 1 passed, unedited.
- **Live check (acceptance 7), run at verification** against the real
  `pocket-tts-adapter`, with `bin` on an isolated port and output dir (the
  real `forge-out` was not touched): extracted a two-paragraph folder book,
  generated it with `pocket-tts-fast`/`alba`, then regenerated segment 0
  with a voice override of `anna`. Result: job `succeeded` with a
  `transcript` result link; `revision` 0 → 1; segment 0's voice `alba` →
  `anna`, a new clip id, duration 3600 ms → 4880 ms; `GET
  /clips/{new}/audio` served 234 KB of `audio/wav`. Negative paths:
  unknown segment → 400, duplicate segment → 400, empty `segments` → 400,
  and an unknown override voice → a `failed` job whose reason is the
  engine's own "unknown voice" message, with the transcript left at
  revision 1 (decision 4 behaving as designed). Both the old and new clip
  files remain on disk (decision 6).
- **Deviations found:** four, all benign and all reported by the
  implementer rather than discovered in the diff.
  1. The plan said "six kinds" have a `Start*`/`Run*` pair; the correct
     count is seven. The implementer wrote "seven". **This was a plan
     error**, not an implementer one.
  2. `plan_regeneration`'s doctest uses `.map_err(|p| format!("{p:?}"))?`
     because `Vec<RegenerateProblem>` is not an `Error` — the plan's
     "use `?`" instruction didn't anticipate that.
  3. The smoke test's 404 case uses a literal UUID string, since `bin` has
     no `uuid` dev-dependency and `Cargo.toml` changes were banned.
  4. The smoke test fetches `/clips/{id}/audio` with an inline
     `Request::builder` because the `send` helper parses JSON.
- **Not covered:** cancellation mid-run against the real engine (covered
  only by the unit test with a fake), and two regenerate jobs running
  concurrently against the same transcript (the re-fetch narrows that
  window; nothing tests it).
- **Verdict:** the routing paid off again. The judgement calls (params
  shape, deleted-dict policy, apply-then-check-cancellation ordering, the
  `replace_render` invariant fix) were settled in the plan, and the
  implementer's three small improvisations were all forced by constraints
  the plan itself imposed and were disclosed. The one outright mistake in
  this round was mine, in the plan's prose.
