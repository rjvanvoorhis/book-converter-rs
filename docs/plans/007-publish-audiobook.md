# Plan 007 — `PublishAudiobook`: move a finished m4b into the Audiobookshelf library

Status: ready for implementation
Planned by: strong-model session, 2026-11-19.

## Context / why

Finished m4b files currently stay on this machine under
`<output-dir>/audiobooks/<transcript>.m4b`. Their permanent home is the
user's Audiobookshelf (ABS) library:

- Production ABS runs on another machine, `http://192.168.0.206:13378`.
  Its library folder is a network mount of a NAS (.204, ~7 TB).
- This machine mounts the same NAS share as `Y:\fic-library`.
- `scripts/audiobookshelf-compose.yml` is a **local test ABS only**.
  **Never** send a request to the production server from code, tests, or
  acceptance checks. The verifier may do one live check later, with the
  user's approval.

The user wants local disk use kept low once a book is done. So publishing
**moves** the m4b: it copies the file into the library, records the new
location, then deletes the local copy. This takes "finalizing ends editing"
(which already deletes clips) one step further. The agreed shape is in
`docs/architecture.md` → Decisions → "The audiobook library is the permanent
home of a finished m4b…". This plan builds it.

Facts the implementer must not re-derive:

- **ABS API.** Taken from the ABS server source, then **checked live on
  2026-11-19 against the local test ABS** (`scripts/audiobookshelf-compose.yml`,
  ABS **2.37.2**, `http://localhost:13378`). The published API docs say
  they are out of date; trust the source and these results instead.
  - Auth header: `Authorization: Bearer <token>`. Use `reqwest`'s
    `.bearer_auth(token)`.
  - Rescan: `POST {base}/api/libraries/{library_id}/scan`, no body. Live
    results:
    - admin token → `200` with body `OK` in ~20 ms. The scan runs in the
      background.
    - no token → `401 Unauthorized`
    - unknown library id → `404 Library not found`
    - A non-admin gets 403 (source; not checked live).

    Do not pass `force`.
  - **Use an API key for `--abs-token`.** Create it in ABS under
    Settings → API Keys, owned by an admin; `POST /api/api-keys` also
    works. API keys are long-lived and work for the rescan (checked live).
    `POST /login` returns a short-lived `accessToken` plus `refreshToken`.
    That works for tests but must not be what `bin` is configured with.
  - `GET /api/libraries` → `{"libraries": [{"id", "name", "mediaType",
    "folders": [{"fullPath"}]}]}`. The test server has one book library
    named `audiobooks`, with folder `/audiobooks`.
  - The rescan is required, not optional. The production server's library
    is itself a network mount, and ABS's file watcher does not see writes
    from other machines there.
- **ABS folder layout.** From ABS's directory-structure docs, then
  **checked live**:
  - A tagged m4b was written from this machine to `Zz Plan Check
    Author/Zz Plan Series/Vol 2 - Zz Plan Title/Zz Plan Title.m4b`, then
    rescanned. ABS indexed it with the author `Zz Plan Check Author`,
    series `Zz Plan Series`, and sequence `"2"`.
  - A folder holding only a `….m4b.part` file did **not** become a book.
  - A book is a folder: `{Author}/{Series}/{Book}` or `{Author}/{Book}`.
  - ABS ranks tags in the audio file above folder names, so the folder
    names only need to be reasonable.
  - Search response shape (used by the live test below):
    `GET /api/libraries/{id}/search?q=…` → `{"book": [{"libraryItem":
    {"id", "relPath", "media": {"metadata": {"title", "authors": [{"name"}],
    "series": [{"name", "sequence"}]}}}}]}`.
  - Removing an item: `DELETE /api/items/{id}` → 200.
- **Test platform.** The local docker-compose ABS is the test server.
  Its admin credentials are in the env vars `TEST_AUDIOBOOKSHELF_USER` and
  `TEST_AUDIOBOOKSHELF_PASS`, set by the project's `.claude` settings.
  **Never** put them in a file, print them, or pass them in argv; read
  them only via `std::env::var` in the live test (Step 7).
- **Settled decisions (do not revisit):**
  1. **Choosing the series.** The request has an optional `series`. If it
     is given, the book must be a member of that series. If it is not
     given:
     - book in no series → `Author/Title/`
     - book in exactly one series → that series
     - book in two or more series → preflight problem
       `AmbiguousSeries`, returned as HTTP 400.
  2. **Sequence number.** It is the book's 1-based position in an
     `Ordered` series. An `Unordered` series gets `Author/Series/Title/`
     with no `Vol N - `.
  3. **Empty author.** `Book::new` does not validate author, so it can be
     empty. Use the folder name `Unknown Author`.
  4. **Moving happens in two phases**, so a crash at any point never leaves
     the database pointing at a missing file:
     1. `publish`: copy, verify the size, rename into place, rescan.
     2. Save the relocated `FinalizedAudio`.
     3. `discard` the old copy. This is best-effort, like clip deletion
        after finalize.
  5. **A failed rescan fails the job.** The file is already in the library
     at that point, but `FinalizedAudio` still points at the local copy, so
     nothing is lost. Publishing again just overwrites the same
     destination.
  6. **Publishing again is idempotent.** If the recorded path already is
     the destination, there is no copy and no discard; it only rescans.
  7. **`bin` and `xtask` switch to named flags parsed with `clap`.**
     This is the user's call. One flag spelling serves both. The token
     flag also reads the env var `FORGE_ABS_TOKEN` (clap's `env`), so it
     can stay out of shell history. `xtask` passes the token to `bin` only
     through that env var, never in argv, and never prints it.
  8. The web UI button is a separate plan. This plan stops at
     `POST /jobs` kind `publish_audiobook`.
- **New port: `LibraryPublisher`**, in a new `app::ports::library` module.
- **New crate: `adapter-audiobookshelf`**, depending on `app` and `domain`.
- **New dependency edge:** `bin → adapter-audiobookshelf`.
- **New external crates:**
  - `reqwest` and `tokio` in the new adapter (same versions as
    `adapter-tts-pockettts`)
  - `clap` in `bin` and `xtask`
  - `wiremock` as a dev-dependency of the new adapter and of `bin`

  None of these go into `domain` or `app`.
- **The audio-file route already works with any absolute path.**
  `GET /transcripts/{id}/audio/file` serves `FinalizedAudio::path()`
  through `ServeFile` (`crates/adapter-http/src/routes/audit.rs`). After
  relocation it serves the file from `Y:\…` with no change. Do not touch
  that route.

## Files to touch (and nothing else)

| Path | Layer | Change |
|---|---|---|
| `crates/domain/src/lib.rs` | domain | `pub mod publication;` |
| `crates/domain/src/publication.rs` | domain | **new**: `PublishParams`, `ShelfSeries`, `ShelfLocation`, `ShelfError`, `PublishProblem`, `PublishPlan`, `plan_publication` |
| `crates/domain/src/finalized_audio.rs` | domain | `FinalizedAudio::relocate` |
| `crates/domain/src/job.rs` | domain | `JobKind::PublishAudiobook` |
| `crates/app/src/ports/mod.rs` | app | `pub mod library;` |
| `crates/app/src/ports/library.rs` | app | **new**: `LibraryPublisher`, `LibraryPublisherError`, forwarding `&T` impl |
| `crates/app/src/ports/jobs.rs` | app | `JobQueue::enqueue_publish_audiobook` (+ forwarding impl, + list in trait doc) |
| `crates/app/src/testing.rs` | app | `InMemoryJobQueue` method + accessor; new `FakeLibraryPublisher` |
| `crates/app/src/use_cases/jobs/mod.rs` | app | `pub mod publish_audiobook;` |
| `crates/app/src/use_cases/jobs/publish_audiobook.rs` | app | **new**: `PublishPreflightError`, `StartPublishAudiobook`, `RunPublishAudiobook` |
| `crates/adapter-store/src/job.rs` | adapter | `JobKindRow::PublishAudiobook` both directions |
| `crates/adapter-store/src/queue.rs` | adapter | `enqueue_publish_audiobook` |
| `crates/adapter-audiobookshelf/Cargo.toml` | adapter | **new crate** |
| `crates/adapter-audiobookshelf/src/lib.rs` | adapter | **new**: `AudiobookshelfLibrary`, `AudiobookshelfError`, folder naming |
| `crates/adapter-audiobookshelf/tests/publish.rs` | adapter | **new** integration tests (tempdir + wiremock) |
| `crates/adapter-audiobookshelf/tests/live.rs` | adapter | **new** `#[ignore]`d test against the local test ABS |
| `crates/adapter-http/src/dynports.rs` | adapter | `DynLibraryPublisher` + `LibraryPublisherHandle` |
| `crates/adapter-http/src/state.rs` | adapter | `publisher: Option<LibraryPublisherHandle>` + `with_publisher` |
| `crates/adapter-http/src/routes/jobs.rs` | adapter | `job_kind_str`, `CreateJobRequest::PublishAudiobook`, error mapping, dispatch |
| `crates/bin/Cargo.toml` | bin | `adapter-audiobookshelf`, `clap`; dev-dep `wiremock` |
| `crates/bin/src/main.rs` | bin | clap CLI, library config, wiring |
| `crates/bin/tests/http_smoke.rs` | bin | publish step in the main test; 409 check in the uploads test |
| `xtask/Cargo.toml`, `xtask/src/main.rs` (+ `xtask/Cargo.lock`) | tooling | clap, new flags, forward to `bin` |
| `scripts/audiobookshelf-compose.yml`, `scripts/audiobookshelf.ps1` | tooling | test library becomes `forge-out/library` |
| `CLAUDE.md` | docs | xtask command line, "Built:" list |
| `docs/architecture.md` | docs | Decisions entry → built; Ports list |

Must **not** be modified:
- `web/` (anything)
- `crates/adapter-media/**`
- `crates/adapter-http/src/routes/audit.rs`
- any other use case
- `domain::series` / `domain::book`
- `check-deps.py`

No other new port, dependency edge, or external crate.

## Steps

### Step 1 — `domain`: `FinalizedAudio::relocate` and `JobKind::PublishAudiobook`

In `finalized_audio.rs`:

```rust
/// Points this record at `path`, where the same audio now lives (it was
/// moved, e.g. into an audiobook library). `revision` is unchanged: the
/// audio itself didn't change.
///
/// # Errors
/// [`FinalizedAudioError::EmptyPath`] if `path` is empty after trimming;
/// `self` is unchanged then.
pub fn relocate(&mut self, path: &str) -> Result<(), FinalizedAudioError>
```

Extend the type's existing doctest (don't start a new one) with:
- a relocate that changes `path()` and keeps `revision()`
- an empty-path relocate that errors and leaves `path()` unchanged

In `job.rs`, append `PublishAudiobook` to `JobKind` after
`GenerateSample`, with the doc comment `/// Moves a finished m4b into the
audiobook library.`. Any `match` this breaks must be fixed in the files
listed above, and only there.

### Step 2 — `domain`: `publication` module

New `crates/domain/src/publication.rs`. Imports only `std` and sibling
modules. Sketch (doc comments abbreviated here; write full ones):

```rust
pub const UNKNOWN_AUTHOR: &str = "Unknown Author";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishParams {
    pub transcript: TranscriptId,
    /// Which series to file the book under; `None` = decide automatically.
    pub series: Option<SeriesId>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ShelfError {
    #[error("shelf title must not be empty")]
    EmptyTitle,
    #[error("shelf series name must not be empty")]
    EmptySeriesName,
}

/// The series part of a shelf location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfSeries { name: String, sequence: Option<NonZeroU32> }
impl ShelfSeries {
    /// `name` trimmed, must be non-empty.
    pub fn new(name: &str, sequence: Option<NonZeroU32>) -> Result<Self, ShelfError>;
    pub fn name(&self) -> &str;
    pub const fn sequence(&self) -> Option<NonZeroU32>;
}

/// Where a book belongs in an audiobook library, as logical parts. Turning
/// it into folder names is the library adapter's job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfLocation { author: String, series: Option<ShelfSeries>, title: String }
impl ShelfLocation {
    /// `author`/`title` trimmed; an empty author becomes [`UNKNOWN_AUTHOR`].
    /// # Errors  [`ShelfError::EmptyTitle`]
    pub fn new(author: &str, title: &str, series: Option<ShelfSeries>) -> Result<Self, ShelfError>;
    pub fn author(&self) -> &str;
    pub fn title(&self) -> &str;
    pub const fn series(&self) -> Option<&ShelfSeries>;   // or non-const fn; clippy decides
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PublishProblem {
    #[error("the transcript has no finished audio yet; finalize it first")]
    NotFinalized,
    #[error("the finished audio is out of date (built at revision {built}, transcript is at {current}); finalize again")]
    Stale { built: u64, current: u64 },
    #[error("no such series: {0}")]
    UnknownSeries(SeriesId),
    #[error("the book is not in series {0}")]
    NotInSeries(SeriesId),
    #[error("the book is in several series ({}); choose one", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "))]
    AmbiguousSeries(Vec<SeriesId>),
}

/// A preflighted publish: the audio to move and where it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishPlan { audio: FinalizedAudio, location: ShelfLocation }
impl PublishPlan {
    pub const fn audio(&self) -> &FinalizedAudio;
    pub const fn location(&self) -> &ShelfLocation;
    pub fn into_parts(self) -> (FinalizedAudio, ShelfLocation);
}

pub fn plan_publication(
    params: &PublishParams,
    transcript: &Transcript,
    finalized: Option<&FinalizedAudio>,
    book: &Book,
    series: &[Series],
) -> Result<PublishPlan, Vec<PublishProblem>>;
```

`plan_publication` collects **every** problem, like
`plan_generation` and `plan_regeneration`:

1. **Audio.** `finalized` is `None` → `NotFinalized`. If it is
   `Some(f)` and `f.is_stale_for(transcript)` → `Stale { built:
   f.revision(), current: transcript.revision() }`.
2. **Series.** Membership means:
   - `Membership::Ordered(v)`: `v.contains(&book.id())`
   - `Membership::Unordered(s)`: `s.contains(&book.id())`

   Then:
   - `params.series == Some(id)`:
     - no series in `series` has that id → `UnknownSeries(id)`
     - it exists but doesn't contain the book → `NotInSeries(id)`
     - otherwise use it
   - `params.series == None`: gather the ids of every series containing
     the book, sorted by `SeriesId`'s `Ord`.
     - zero → no series
     - one → use it
     - two or more → `AmbiguousSeries(ids)`
3. **Sequence.** Ordered → `NonZeroU32` of index + 1 (use
   `u32::try_from` and `NonZeroU32::new`; on the impossible overflow, use
   `None` rather than panicking). Unordered → `None`.
4. If there are no problems, build:
   ```rust
   ShelfLocation::new(
       book.author(),
       book.title(),
       Some(ShelfSeries::new(series.name(), sequence)?),
   )
   ```
   The `?` can't fail here: `Book` and `Series` already guarantee
   non-empty strings. Map an `Err` with `.expect("Book/Series guarantee
   non-empty names")` and keep that comment — a documented invariant is
   allowed.
5. Return `PublishPlan { audio: finalized.clone(), location }`.

The function does **not** check `transcript.is_finalized()`. Transcripts
finalized before the "finalizing ends editing" change have an m4b but no
flag, and they must still publish if not stale.

The function **does** check `transcript.book() == book.id()` and
`finalized.transcript() == transcript.id()`, via `debug_assert_eq!`. Both
are caller wiring errors, not user problems.

Doctests, following the `finalized_audio.rs` example style (helper
`segment` fn, `?` + `Ok::<(), Box<dyn std::error::Error>>(())`):
- `ShelfLocation::new`: unknown author fallback; `EmptyTitle`.
- `ShelfSeries::new`: `EmptySeriesName`.
- `plan_publication`:
  - book in no series → location has no series
  - book third in an `Ordered` series → sequence 3
  - book in an `Unordered` series → series with no sequence
  - no `finalized` **and** two series → `Err(vec![NotFinalized,
    AmbiguousSeries([a, b])])` (both problems, in this order)
  - explicit unknown series → `UnknownSeries`
  - explicit series without the book → `NotInSeries`
  - stale audio → `Stale`

  If one doctest grows past ~120 lines, move the error cases into a
  `#[cfg(test)] mod tests` table instead.

Add `pub mod publication;` to `lib.rs`, in alphabetical position.

### Step 3 — `app`: `LibraryPublisher` port

New `crates/app/src/ports/library.rs`. Follow `media.rs`'s exact style:
an opaque error newtype, `impl Future + Send` methods, and a forwarding
`impl<T: LibraryPublisher + Sync> LibraryPublisher for &T`.

```rust
#[derive(Debug, thiserror::Error)]
#[error("library publisher error: {0}")]
pub struct LibraryPublisherError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Places finished audiobooks in the audiobook library a listener uses.
pub trait LibraryPublisher {
    /// Copies the audio at `audio` (a [`FinalizedAudio::path`] handle) into
    /// the library at `location`, makes it visible there only once
    /// complete, and asks the library to pick it up. Returns the handle of
    /// the library's copy. Leaves `audio` itself in place — see `discard`.
    /// If `audio` already *is* that library copy, nothing is copied; the
    /// library is still asked to rescan, and the same handle is returned.
    fn publish(&self, audio: &str, location: &ShelfLocation)
        -> impl Future<Output = Result<String, LibraryPublisherError>> + Send;

    /// Deletes the audio at `audio`, a copy `publish` has superseded.
    /// Deleting audio that doesn't exist succeeds.
    fn discard(&self, audio: &str)
        -> impl Future<Output = Result<(), LibraryPublisherError>> + Send;
}
```

Add `pub mod library;` to `ports/mod.rs`.

### Step 4 — `app`: queue method and fakes

1. **`ports/jobs.rs`.**
   - Add `fn enqueue_publish_audiobook(&self, job: JobId, params:
     PublishParams) -> impl Future<Output = Result<(), JobQueueError>> +
     Send;`. Mirror `enqueue_regenerate_segments`, including its doc.
   - Add it to the forwarding `&T` impl.
   - Add `enqueue_publish_audiobook` to the list in the trait's doc
     comment.
2. **`testing.rs`, `InMemoryJobQueue`.**
   - Add a `publish_audiobook: Mutex<BTreeMap<JobId, PublishParams>>`
     field and the trait method.
   - Add an accessor `pub fn publish_audiobook_params(&self, id: JobId) ->
     Option<PublishParams>`, shaped like `finalize_audiobook_transcript`.
3. **`testing.rs`, new `FakeLibraryPublisher`.** Shaped like
   `FakeM4bWriter`, with `#[derive(Default)]`:
   - Fields:
     - `published: Mutex<Vec<(String, ShelfLocation)>>`
     - `discarded: Mutex<Vec<String>>`
     - `fail_next: Mutex<bool>`
   - `publish` returns `Ok(format!("library://{}/{}", location.author(),
     location.title()))` and records `(audio, location)`. If `fail_next`
     was set, it clears the flag and returns an error instead.
   - `discard` records the handle and returns `Ok(())`.
   - Accessors `published()` and `discarded()` return clones;
     `fail_next()` sets the flag.
   - The doc says it is a test fake (same doc style as `FakeM4bWriter`).

### Step 5 — `app`: the use cases

New `crates/app/src/use_cases/jobs/publish_audiobook.rs`. Add `pub mod
publish_audiobook;` to `jobs/mod.rs`.

**Shared preflight.** This mirrors `generate_audiobook`'s
`GatherContextError` / `gather_context` split:

```rust
#[derive(Debug, thiserror::Error)]
pub enum PublishPreflightError {
    #[error("no such transcript: {0}")] TranscriptNotFound(TranscriptId),
    #[error("no such book: {0}")]       BookNotFound(BookId),
    #[error("publish preflight failed: {0:?}")] Plan(Vec<PublishProblem>),
    #[error(transparent)] Transcripts(#[from] TranscriptRepositoryError),
    #[error(transparent)] Books(#[from] BookRepositoryError),
    #[error(transparent)] Audio(#[from] FinalizedAudioRepositoryError),
    #[error(transparent)] Series(#[from] SeriesRepositoryError),
}

async fn preflight<T, F, B, S>(transcripts: &T, audio: &F, books: &B, series: &S, params: &PublishParams)
    -> Result<PublishPlan, PublishPreflightError>
// get transcript (None -> TranscriptNotFound), audio.get(transcript id),
// book (transcript.book(); None -> BookNotFound), series.list(),
// then plan_publication(...).map_err(PublishPreflightError::Plan)
```

**`StartPublishAudiobook<T, F, B, S, J, Q, I>`.** `new(transcripts, audio,
books, series, jobs, queue, ids)`.

`run(params: PublishParams) -> Result<JobId, StartPublishAudiobookError>`:
1. Call `preflight` **before** persisting anything (like
   `StartRegenerateSegments`), so a bad request fails immediately.
2. Mint the id.
3. `Job::new(id, JobKind::PublishAudiobook)` and save it.
4. `enqueue_publish_audiobook(id, params)`.

Error enum: `Preflight(#[from] PublishPreflightError)` (transparent),
`Jobs`, `Queue`.

Doctest: a happy path that checks the job is `Queued` with kind
`PublishAudiobook` and that `queue.publish_audiobook_params(id) ==
Some(params)`. Add one `#[cfg(test)]` test showing that a transcript with
no `FinalizedAudio` returns `Preflight(Plan([NotFinalized]))` **and
persists no job** (`jobs.list()` is empty).

**`RunPublishAudiobook<T, F, B, S, P, J>`.** `new(transcripts, audio,
books, series, publisher, jobs)`, with `J: JobRepository + Sync`.

`run(job_id, params) -> Result<Option<FinalizedAudio>,
RunPublishAudiobookError>` has the exact outer shape of
`RunFinalizeAudiobook::run`: get job → `start` → save → inner → succeed
or fail → save → return. `Ok(None)` means the job was cancelled; leave
its state alone.

Inner `publish(&self, job_id, params)`, in this order:

1. `let plan = preflight(...).await?;` then `let (mut finalized, location)
   = plan.into_parts();`.
2. `advance_progress(&self.jobs, job_id, Progress::new(0, 1)?)`. `None`
   → return `Ok(None)`.
   - Copy finalize's private `advance_progress` into this module and
     change only its error type. That helper is already duplicated per
     module (4 copies); don't unify it.
3. `let old = finalized.path().to_owned();`
   `let new = self.publisher.publish(&old, &location).await?;`
4. `advance_progress(..., Progress::new(1, 1)?)`. `None` → return
   `Ok(None)`. The library copy stays; nothing records it; publishing
   again overwrites it. Say so in a comment.
5. Re-fetch `FinalizedAudio` for `params.transcript`. If it is gone, or
   its `revision()` or `path()` differs from `finalized`'s → return
   `Err(AudioChanged(params.transcript))`. The transcript was finalized
   again mid-publish; don't overwrite that.
6. `finalized.relocate(&new)?; self.audio.save(&finalized).await?;`
7. `if old != new { let _ = self.publisher.discard(&old).await; }`
   Best-effort, with the same comment wording as finalize's clip
   deletion: "a local copy that won't delete is only wasted disk, not a
   reason to fail a job whose library copy is recorded".
8. `Ok(Some(finalized))`.

`RunPublishAudiobookError` variants:
- `JobNotFound(JobId)`
- `Preflight(#[from] PublishPreflightError)` (transparent)
- `AudioChanged(TranscriptId)`, message `"finished audio for transcript
  {0} changed while it was being published"`
- `Transition(#[from] JobError)`
- `Progress(#[from] ProgressError)`
- `Jobs(#[from] JobRepositoryError)`
- `Audio(#[from] FinalizedAudioRepositoryError)` — step 5 and 6 reads and
  saves go through this. It has the same source type as the `Audio`
  variant inside `PublishPreflightError`. That is fine: they are different
  enums. Call it `Audio` here too.
- `Publisher(#[from] LibraryPublisherError)`
- `FinalizedAudio(#[from] FinalizedAudioError)`

Tests: doctest happy path plus `#[cfg(test)]`, using the in-memory fakes
and `FakeLibraryPublisher`.

1. **Happy-path doctest.** Seed a book, a transcript, and
   `FinalizedAudio::new(&transcript, "local.m4b")`, then run. Assert:
   - the stored `FinalizedAudio.path() == "library://Author/Title"` and
     its revision is unchanged
   - `publisher.discarded() == ["local.m4b"]`
   - the job is `Succeeded`
2. Republishing when the stored path already equals what the fake returns
   (seed `FinalizedAudio` with path `"library://Author/Title"`) → nothing
   is discarded, and the job succeeds.
3. Publisher failure (`fail_next`) → the job is `Failed`, the stored
   `FinalizedAudio` path is unchanged, and nothing is discarded.
4. Preflight failure at run time (the `FinalizedAudio` was deleted
   between Start and Run) → the job is `Failed` with
   `Preflight(Plan([NotFinalized]))`.
5. Cancelled before publishing. Use a `CancelingTranscriptRepository`
   wrapper copied from finalize's tests; it cancels on the first `get`.
   Expect `Ok(None)`, the job stays `Cancelled`, and
   `publisher.published()` is empty.
6. Series pass-through. Book in two series, `params.series = Some(b)` →
   the fake's recorded `ShelfLocation` has series `b`'s name and the
   right sequence.

### Step 6 — `adapter-store`

- `job.rs`: add `PublishAudiobook` to `JobKindRow` and both `From` impls.
  Serde names variants, so appending is backward compatible with stored
  rows.
- `queue.rs`: add a `publish_audiobook: Mutex<BTreeMap<JobId,
  PublishParams>>` field and the method, like `regenerate_segments`.

### Step 7 — new crate `adapter-audiobookshelf`

`crates/adapter-audiobookshelf/Cargo.toml`:

```toml
[package]
name = "adapter-audiobookshelf"
description = "LibraryPublisher for an Audiobookshelf server's library folder"
version.workspace = true
edition.workspace = true
license.workspace = true

[dependencies]
app.workspace = true
domain.workspace = true
thiserror.workspace = true
reqwest = { version = "0.12", default-features = false, features = ["rustls-tls"] }
tokio = { version = "1", default-features = false, features = ["fs"] }

[dev-dependencies]
tokio = { version = "1", default-features = false, features = ["rt-multi-thread", "macros", "process"] }
reqwest = { version = "0.12", default-features = false, features = ["json", "rustls-tls"] }
serde_json = "1"
wiremock = "0.6"
tempfile = "3"

[lints]
workspace = true
```

`src/lib.rs`. Start with a module doc covering:
- the layout
- the two-phase move
- why the rescan is required
- that `audio` handles are read as local filesystem paths (the same
  assumption `adapter-http`'s byte routes make)

```rust
#[derive(Debug, thiserror::Error)]
pub enum AudiobookshelfError {
    #[error("audio to publish not found: {path}")]
    SourceMissing { path: String },
    #[error("copy of {path} is {actual} bytes, expected {expected}")]
    SizeMismatch { path: String, expected: u64, actual: u64 },
    #[error("Audiobookshelf refused the library scan ({status}): {body} — check that the token is an admin's API key and the library id is right")]
    ScanRejected { status: u16, body: String },
    #[error(transparent)] Http(#[from] reqwest::Error),
    #[error(transparent)] Io(#[from] std::io::Error),
}

/// Not `Debug`-derived: it holds the API token.
#[derive(Clone)]
pub struct AudiobookshelfLibrary {
    library_dir: PathBuf, client: reqwest::Client, base_url: String,
    library_id: String, token: String,
}
impl AudiobookshelfLibrary {
    pub fn new(client: reqwest::Client, base_url: impl Into<String>, library_id: impl Into<String>,
               token: impl Into<String>, library_dir: impl Into<PathBuf>) -> Self;
}
```

**Folder naming.** Private, pure functions, unit-tested in
`#[cfg(test)] mod tests` in `lib.rs`.

`fn component(raw: &str) -> String` makes one safe path component on
Windows, SMB, and Linux:
1. Replace `< > : " / \ | ? *` and every `char` below `' '` with `_`.
2. Trim trailing `.` and spaces, then leading spaces.
3. Truncate to 120 `char`s, on a char boundary; trim again after
   truncating.
4. If the result is empty → `"_"`.
5. If the result, case-insensitive and ignoring any extension, is one of
   `CON PRN AUX NUL COM1-9 LPT1-9` → append `_`.

`fn relative_dir(location: &ShelfLocation) -> PathBuf` returns one of:
- `component(author)/component(series.name)/Vol {n} - component(title)`
  (ordered series)
- `component(author)/component(series.name)/component(title)`
  (unordered series)
- `component(author)/component(title)` (no series)

`fn file_name(location) -> String` returns `format!("{}.m4b",
component(title))`.

Unit tests:
- each forbidden character becomes `_`
- a trailing dot or space is trimmed
- `CON` → `CON_`
- an empty string → `_`
- 200 multibyte characters truncate without panicking
- the three `relative_dir` shapes

**`impl LibraryPublisher for AudiobookshelfLibrary`.** Write the work in
private inherent `async fn`s returning `Result<_, AudiobookshelfError>`.
The trait methods wrap them with `.map_err(|e|
LibraryPublisherError(Box::new(e)))`, like `adapter-media`'s `err()`.

`publish(audio, location)`:
1. `let root = std::path::absolute(&self.library_dir)?;`
   `let dir = root.join(relative_dir(location));`
   `let dest = dir.join(file_name(location));`
2. If `Path::new(audio) == dest`, skip to step 6. This is the republish
   case: the stored handle is exactly the string returned last time.
3. `let expected = tokio::fs::metadata(audio).await` → `NotFound` maps to
   `SourceMissing { path: audio.to_owned() }`. Then `.len()`.
4. `create_dir_all(&dir)`, then
   `let partial = dir.join(format!("{}.part", file_name(location)));`,
   then `tokio::fs::copy(audio, &partial)`. Then compare
   `tokio::fs::metadata(&partial).len()` with `expected`. On a mismatch,
   `remove_file(&partial)` (ignore its result) and return `SizeMismatch`.
5. `tokio::fs::rename(&partial, &dest)`. On Windows this replaces an
   existing `dest` (std uses `MoveFileExW` with `REPLACE_EXISTING`). On
   error, best-effort remove `partial`, then return the error.
6. Rescan:
   ```rust
   self.client
       .post(format!("{}/api/libraries/{}/scan", base.trim_end_matches('/'), library_id))
       .bearer_auth(&self.token)
       .send()
       .await?
   ```
   If the status is not a success: `ScanRejected { status:
   status.as_u16(), body: response.text().await.unwrap_or_default() }`.
7. `Ok(dest.to_string_lossy().into_owned())`.

`discard(audio)`: `tokio::fs::remove_file(audio)`. `NotFound` → `Ok(())`.
Do not remove now-empty parent folders.

Never log or `Display` the token. `reqwest` errors don't include headers.

**`tests/publish.rs`.** `#[tokio::test]` with a `tempfile::tempdir()`
holding a `local/` source file of known bytes (e.g. 64 KiB of a
pattern), a `library/` root, and a `wiremock::MockServer`. Mount
`Mock::given(method("POST")).and(path("/api/libraries/lib-1/scan")).and(header("authorization",
"Bearer tok"))` responding 200, and use `.expect(n)` so the mock server
verifies the call count when dropped.

1. Ordered series (sequence 2):
   - the file lands at `library/Jane Doe/The Saga/Vol 2 - First Light/First Light.m4b`
   - its bytes equal the source
   - the source still exists
   - no `*.part` file remains
   - the returned handle equals that path, made absolute
   - the scan was called once
2. No series → `library/Jane Doe/First Light/First Light.m4b`.
3. Republish with `audio` = the handle returned by test 1's call →
   `Ok(same handle)`, the file is intact, and the scan was called again
   (`expect(2)` across both calls in one test).
4. Scan returns 403 → `Err`. The error's `Display` (via
   `LibraryPublisherError`) contains `403`. The file **is** at its
   destination (documented behaviour).
5. Missing source → `Err`, and **no** scan request (`.expect(0)`).
6. `discard` deletes a file; `discard` of a missing path is `Ok`.

**`tests/live.rs`.** A single `#[tokio::test] #[ignore = "needs the
local test Audiobookshelf; see docs/plans/007"]` test,
`publishes_into_the_test_audiobookshelf`. It runs only with `cargo test
-p adapter-audiobookshelf -- --ignored`.

1. **Configuration from env vars.** If any required one is unset,
   `eprintln!` which one and `return` (pass). The test must be harmless
   on a machine without the server.
   - `TEST_AUDIOBOOKSHELF_USER`, `TEST_AUDIOBOOKSHELF_PASS` (required)
   - `TEST_AUDIOBOOKSHELF_LIBRARY_DIR` (required). The **host** folder the
     container mounts as `/audiobooks`. Today that is
     `<repo>/forge-out/audiobooks`; after Step 12's compose change and a
     container restart it will be `<repo>/forge-out/library`. Do not
     guess it.
   - `TEST_AUDIOBOOKSHELF_URL` (optional; default
     `http://localhost:13378`). **Refuse to run** (panic with a clear
     message) if its host is anything other than `localhost` or
     `127.0.0.1`. This test must never touch the production server.
2. **Login and library.** `POST {url}/login` with JSON `{"username",
   "password"}`. Take `user.accessToken` from the response; it works as
   the bearer token for the scan. Then `GET /api/libraries` and pick the
   library whose `folders[*].fullPath == "/audiobooks"`. Fail if there
   isn't exactly one.
3. **Leftovers.** First search `q=Forge Live Test` and `DELETE
   /api/items/{id}` for every hit. Then remove
   `<library dir>/Forge Live Test/` if it exists. A previous failed run
   may have left these.
4. **A source m4b.** Make a tiny real one in a tempdir with `ffmpeg -v
   error -y -f lavfi -i sine=f=440:d=3:r=24000 -ac 1 -c:a aac -b:a 48k
   -metadata title="Live Title" -metadata artist="Forge Live Test" -f ipod
   <tmp>/src.m4b` (via `tokio::process::Command`).
5. **Publish.** Build an `AudiobookshelfLibrary` with that library id and
   token. Call `publish(src, ShelfLocation::new("Forge Live Test", "Live
   Title", Some(ShelfSeries::new("Live Series", NonZeroU32::new(2))?))?)`.
   Assert the returned handle ends with `Forge Live Test/Live
   Series/Vol 2 - Live Title/Live Title.m4b`, compared as `Path`
   components.
6. **Check what ABS indexed.** Poll `GET /api/libraries/{id}/search?q=Live
   Title` up to 15 times, 1 s apart, until a `book` hit appears. Assert:
   - `relPath == "Forge Live Test/Live Series/Vol 2 - Live Title"`
   - authors `["Forge Live Test"]`
   - series `[("Live Series", "2")]`
7. **Clean up**, even after a failed assertion. Do it in a block that
   runs before re-raising: collect the assertion outcome first, or use a
   guard struct with `Drop` that does blocking cleanup with
   `std::fs::remove_dir_all`.
   - `discard` the published file.
   - Remove the `Forge Live Test` folder.
   - `DELETE /api/items/{id}`.
   - Rescan once more.

Write the module doc to say it is opt-in, which env vars it reads, and
that it refuses non-local servers. Use `reqwest`'s `json` feature (a
dev-dependency only) and `serde_json::Value` for the responses. Don't
define DTO structs for a test.

### Step 8 — `adapter-http`

1. **`dynports.rs`.** Add, following `DynM4bWriter`/`M4bWriterHandle`
   exactly:
   - `#[async_trait] pub trait DynLibraryPublisher: Send + Sync {
     async fn publish_to_library(&self, audio: &str, location:
     &ShelfLocation) -> Result<String, LibraryPublisherError>; async fn
     discard_audio(&self, audio: &str) -> Result<(),
     LibraryPublisherError>; }`
   - its blanket impl for `T: LibraryPublisher + Send + Sync`
   - `#[derive(Clone)] pub struct LibraryPublisherHandle(pub Arc<dyn
     DynLibraryPublisher>);` implementing `LibraryPublisher`

   Update the module doc's port count/list to include `adapter-audiobookshelf`.
2. **`state.rs`.**
   - Add the field `pub publisher: Option<LibraryPublisherHandle>`, doc
     "`None` when no audiobook library is configured; publishing is then
     refused".
   - `AppState::new` sets it to `None`. **Do not change `new`'s
     signature**: three callers rely on it.
   - Add:
     ```rust
     #[must_use]
     pub fn with_publisher<P: LibraryPublisher + Send + Sync + 'static>(mut self, publisher: P) -> Self
     ```
3. **`routes/jobs.rs`.**
   - `job_kind_str`: `JobKind::PublishAudiobook => "publish_audiobook"`.
   - `CreateJobRequest::PublishAudiobook { transcript: String,
     #[serde(default)] series: Option<String> }`.
   - Error mapping:
     ```rust
     impl From<PublishPreflightError> for ApiError {
         // TranscriptNotFound | BookNotFound -> not_found
         // Plan -> bad_request
         // the rest -> internal
     }
     impl From<StartPublishAudiobookError> for ApiError {
         // Preflight(e) -> e.into()
         // Jobs | Queue -> internal
     }
     ```
   - Dispatch arm:
     1. Parse `transcript`, and `series` via `parse::uuid_id(raw,
        SeriesId::from_uuid)`.
     2. `let Some(publisher) = state.publisher.clone() else { return
        Err(ApiError::conflict("no audiobook library is configured; start
        bin with --library-dir, --abs-url, --abs-library-id and
        --abs-token")) };`
     3. Call `StartPublishAudiobook::new(state.store.clone(),
        state.store.clone(), state.store.clone(), state.store.clone(),
        state.store.clone(), &*state.queue, &state.ids)`.
     4. Spawn `RunPublishAudiobook::new(store ×4, publisher,
        state.store.clone())`. On `Ok(Some(_))`, set the result link
        `"audio"` → `/transcripts/{transcript_id}/audio`. On error,
        `eprintln!` like the other arms.
   - Update the module doc's job-kind count.

### Step 9 — `bin`: clap CLI and wiring

`Cargo.toml`:
- dependencies: `adapter-audiobookshelf = { path =
  "../adapter-audiobookshelf" }`, `clap = { version = "4.5", features =
  ["derive", "env"] }`
- dev-dependencies: `wiremock = "0.6"`

`main.rs`. Replace the positional parsing and the `bail!` usage line with:

```rust
/// Audiobook Forge: the REST API and in-process job worker.
#[derive(clap::Parser)]
#[command(version, about)]
struct Cli {
    /// pocket-tts-adapter base URL.
    #[arg(long, default_value = "http://localhost:8000")]
    engine_url: String,
    /// Address the HTTP API listens on.
    #[arg(long, default_value = "127.0.0.1:3000")]
    bind_addr: SocketAddr,
    /// Data directory (database, clips, samples, finished m4b files).
    #[arg(long, default_value = "forge-out")]
    output_dir: PathBuf,
    /// GLiNER model directory for NER-backed speaker detection; omitted, detection is heuristic-only.
    #[arg(long)]
    ner_model_dir: Option<PathBuf>,
    #[command(flatten)]
    library: LibraryArgs,
}

/// Where finished audiobooks are published. All four, or none (publishing disabled).
#[derive(clap::Args)]
struct LibraryArgs {
    /// The Audiobookshelf library folder as this machine sees it, e.g. Y:\fic-library.
    #[arg(long)]
    library_dir: Option<PathBuf>,
    /// Audiobookshelf server URL, e.g. http://192.168.0.206:13378.
    #[arg(long)]
    abs_url: Option<String>,
    /// The Audiobookshelf library id (Settings → Libraries, or GET /api/libraries).
    #[arg(long)]
    abs_library_id: Option<String>,
    /// An Audiobookshelf admin's API token.
    #[arg(long, env = "FORGE_ABS_TOKEN", hide_env_values = true)]
    abs_token: Option<String>,
}

struct LibraryConfig { dir: PathBuf, url: String, library_id: String, token: String }

impl LibraryArgs {
    /// `Ok(None)` when publishing isn't configured.
    fn config(self) -> anyhow::Result<Option<LibraryConfig>>;
}
```

`config` rules:
- **`library_dir` is `None`:**
  - `abs_url` or `abs_library_id` is set → `bail!("--abs-url and
    --abs-library-id need --library-dir")`
  - otherwise `Ok(None)`. Ignore a lone token, which may come from a
    globally exported env var.
- **`library_dir` is `Some`:** collect the names of the missing
  `--abs-url`, `--abs-library-id`, `--abs-token`. If any are missing,
  `bail!` with `"--library-dir also needs: <comma-separated>"`. Otherwise
  return `Some`.

Add a `#[cfg(test)] mod tests` in `main.rs` covering:
- all unset → `None`
- all set → `Some`
- dir only → error naming all three
- url without dir → error

Build `LibraryArgs` directly in the tests; don't parse argv.

**Wiring.**
- `let cli = Cli::parse();` replaces the arg reads. `bind_addr` is
  already a `SocketAddr`, so drop the later `.parse()`. `with_ner(&dir)`
  accepts a `PathBuf`.
- Keep the startup `println!` for a missing NER dir. Reword it to mention
  `--ner-model-dir`.
- After `AppState::new(...)`:
  ```rust
  let state = match cli.library.config()? {
      Some(c) => {
          println!("Publishing to {} (Audiobookshelf {}, library {})", c.dir.display(), c.url, c.library_id);
          state.with_publisher(AudiobookshelfLibrary::new(http.clone(), c.url, c.library_id, c.token, c.dir))
      }
      None => {
          println!("No --library-dir given: publishing to an audiobook library is disabled.");
          state
      }
  };
  ```
  **Never print the token.**
- Update the crate doc comment: the "optional 4th positional arg"
  sentence becomes the flag, and publishing gets a short paragraph.
- No startup reachability check against ABS. Publishing failures surface
  per job; ABS being down must not stop generation work.

### Step 10 — `bin/tests/http_smoke.rs`

**Main test** (`extract_generate_and_finalize_an_epub_over_http`):
1. At the start, `let abs = wiremock::MockServer::start().await;` and
   mount the scan mock for `/api/libraries/lib-1/scan` with `Bearer tok`,
   responding 200, `.expect(2)`.
2. Build the state as
   `AppState::new(...).with_publisher(AudiobookshelfLibrary::new(reqwest::Client::new(),
   abs.uri(), "lib-1", "tok", temp.path().join("library")))`.
3. After the existing "regenerating is refused" assertion at the end, add
   **Step 5: publish**:
   1. Keep the earlier finalize step's `path` as `let local_m4b =
      path.to_owned();`. Bind it right after the existing `let path = …`
      line, before `audio` is shadowed.
   2. `POST /jobs {"kind": "publish_audiobook", "transcript":
      transcript_id}` → 202. `await_job` → `"succeeded"`. Follow the
      `"audio"` result href; its `path` must:
      - start with `temp.path().join("library")` (compare as `Path`
        `starts_with`, after `std::path::absolute`)
      - end with `Path::new("HTTP Smoke Test Book").join("HTTP Smoke Test
        Book.m4b")`
      - exist
   3. `local_m4b` no longer exists.
   4. `GET /transcripts/{id}/audio/file` → 200 (served from the library).
   5. POST publish again → succeeded, the same `path`, and it still
      exists. The mock's `.expect(2)` covers both scans.
   6. Unknown transcript → 404. `"series"` set to a random uuid → 400
      (`UnknownSeries`). Neither may hit the mock: preflight fails before
      enqueueing.
4. Update the file's top doc's flow list to include `publish_audiobook`.

**Uploads test.** Built without `with_publisher`. Add `POST /jobs
{"kind": "publish_audiobook", "transcript": "<any uuid>"}` → **409**.
The `conflict` check happens before preflight.

Do **not** change `tests/smoke.rs`.

### Step 11 — `xtask`

- `xtask/Cargo.toml`: `[dependencies] clap = { version = "4.5", features
  = ["derive", "env"] }`.
- `main.rs`: replace `Args`, `parse_args`, and `print_help` with a
  `#[derive(clap::Parser)]` struct:
  - `--engine-url`, `--bind-addr`, and `--output-dir` keep their current
    defaults.
  - `--ner-model-dir`, `--library-dir`, `--abs-url`, `--abs-library-id`
    are `Option<String>`.
  - `--abs-token` is `Option<String>` with `env = "FORGE_ABS_TOKEN",
    hide_env_values = true`.
  - The `about` text carries today's help prose (the pocket-tts note).
- Build the `bin` command as `cargo run --quiet -p bin -- --engine-url X
  --bind-addr Y --output-dir Z`, plus each optional flag only when set.
  - Pass the token with `bin_cmd.env("FORGE_ABS_TOKEN", token)`, never as
    an argument.
  - xtask does **not** validate the all-or-nothing rule. `bin` owns it.
- The `[xtask] starting bin:` echo prints the flags it passes. It does not
  print the token, but it may say `(abs token via env)`.
- Rewrite the module doc's "No dependencies beyond std … not worth clap"
  sentence: clap is used for argument parsing, per the user's call.
  Everything else stays plain std process orchestration.

### Step 12 — tooling and docs

- **`scripts/audiobookshelf-compose.yml`.** The library volume becomes
  `../forge-out/library:/audiobooks:ro`. Update its comment: it mirrors
  production, where the library holds only published books. Publishing
  writes there from the host, and ABS is told to rescan.
  Edit the file only. **Do not** run `docker compose` or the script: the
  running container keeps its old mount until the user restarts it.
- **`scripts/audiobookshelf.ps1`.**
  - Create `forge-out/library` instead of `forge-out/audiobooks`.
  - Delete the `parts/.ignore` block. Parts no longer live in the library
    folder.
  - In the closing message, add: "then run `cargo xtask --library-dir
    forge-out/library --abs-url http://localhost:13378 --abs-library-id
    <id> --abs-token <admin API key>`".
- **`CLAUDE.md`.**
  - Update the `cargo xtask [...]` usage line with the four new flags and
    a sentence on them, including the `FORGE_ABS_TOKEN` env fallback.
  - Add `adapter-audiobookshelf` (LibraryPublisher: move m4b into an ABS
    library + rescan) to the "Built:" list.
- **`docs/architecture.md`.**
  - In the "The audiobook library is the permanent home…" Decisions
    entry, change "(planned, not built)" to built, then add:
    - the port's two methods and the two-phase order
    - that a failed rescan fails the job
    - the idempotent republish
    - the series-choice rule (open question #3 is answered *for publishing
      only*: an explicit choice, or the only series)
    - `Unknown Author`
    - `bin`/`xtask` named flags via clap
  - In the Ports section's list, add `LibraryPublisher`.
  - In "Crate layout"'s planned list, add `adapter-audiobookshelf`.
  - Edit open question #3 to say m4b *tags* still carry no series.

## Acceptance checks

The full `/check` suite (fmt, clippy pedantic clean, `cargo test
--workspace`, `check-deps.py`) is implied. If `target/debug/bin.exe` is
locked by a running dev server, run `bin`'s tests with
`CARGO_TARGET_DIR=<scratch dir>`; don't kill the user's process.
Beyond the suite:

1. `python3 -I scripts/check-deps.py` lists **10** crates, including
   `adapter-audiobookshelf`, and reports "dependency direction OK".
2. `cargo test -p domain --doc publication` passes, with the cases from
   Step 2. `grep -n "serde\|tokio" crates/domain/src/publication.rs`
   prints nothing.
3. `cargo test -p app publish_audiobook` passes: the six cases from
   Step 5 plus the Start test.
4. `cargo test -p adapter-audiobookshelf` passes: the six integration
   tests plus the naming unit tests.
5. `cargo test -p bin --test http_smoke` passes, including the publish
   step (the m4b moved into `library/…`, the local copy gone, the file
   still served, the republish idempotent) and the 409.
6. `cargo test -p bin` passes the `LibraryArgs::config` unit tests.
7. `cargo build --manifest-path xtask/Cargo.toml` succeeds.
   `cargo run --manifest-path xtask/Cargo.toml -- --help` lists all eight
   flags and shows `[env: FORGE_ABS_TOKEN]` without a value.
8. `cargo run -p bin -- --help` lists the same flags.
   `cargo run -p bin -- --library-dir x` exits non-zero naming
   `--abs-url, --abs-library-id, --abs-token` (when `FORGE_ABS_TOKEN` is
   unset).
9. **Live adapter test, run by the implementer** against the
   already-running local test ABS. Do **not** restart or reconfigure the
   container; its library is still mounted from `forge-out/audiobooks`
   until the user restarts it:

   ```
   TEST_AUDIOBOOKSHELF_LIBRARY_DIR="$PWD/forge-out/audiobooks" \
     cargo test -p adapter-audiobookshelf --test live -- --ignored
   ```

   - **Expected:** 1 passed.
   - **Afterwards:** `ls forge-out/audiobooks` shows no `Forge Live Test`
     folder, and a search for `Live Title` returns no books.
   - **If `curl -s localhost:13378/ping` doesn't answer
     `{"success":true}`:** report that and skip this check. Don't start
     docker.
10. **End-to-end check: done by the verifier, not the implementer.** It
    runs after the user restarts the test ABS with Step 12's compose
    change, so its library is `forge-out/library`.
    1. Create an admin API key.
    2. Run `bin` with `--library-dir forge-out/library --abs-url
       http://localhost:13378 --abs-library-id <id>` and
       `FORGE_ABS_TOKEN`, on an isolated `--output-dir` and port.
    3. Publish a finalized transcript with curl.
    4. Confirm the book appears in ABS under the right author/series, and
       the local m4b is gone.
    5. Delete the API key afterwards.

    Production (`192.168.0.206`) only with the user's explicit go-ahead.

## Out of scope

- The web UI "Send to library" button (separate plan).
- Writing series/sequence tags (`mvnm`/`mvin`) or cover art into the m4b,
  and sidecar files (`desc.txt`, `metadata.json`, `cover.jpg`).
- Looking up the ABS library item id after the scan; the
  `/api/watcher/update` endpoint; `force=1` scans.
- Removing old library folders left empty by a re-publish under a new
  title or series.
- `DeleteTranscript` touching the library copy. It must keep leaving files
  alone.
- The orphan sweep job (open questions #1/#7); transcoding
  already-finalized 128k m4b files.
- Any startup connectivity check against ABS.
- Changing `AppState::new`'s signature or any other use case.

## Risks / notes for the implementer

- **Never contact `192.168.0.206`.**
  - Unit and integration tests use `wiremock`.
  - The one live test (`tests/live.rs`) runs only with `--ignored`, and
    refuses any host but localhost.
  - The production URL appears only as a `--abs-url` help example
    string.
- **Test credentials** come only from `TEST_AUDIOBOOKSHELF_USER` and
  `TEST_AUDIOBOOKSHELF_PASS`. Never echo them, write them to a file, put
  them in a command line, or include them in an assertion message.
- **The live test's search can lag the scan.** The scan returns before
  indexing finishes (~1–2 s observed for one tiny book), so poll; a
  single immediate search will flake.
- **The live test must clean up** even when an assertion fails. If it
  leaves `Forge Live Test` behind, the next run's leftover step removes
  it, but don't rely on that.
- **`clap`'s `env` attribute needs the `env` feature.** Without it,
  `#[arg(env = …)]` fails to compile with a confusing error. Check
  `features = ["derive", "env"]` before changing anything else.
- **Clippy pedantic will flag:**
  - missing `# Errors` docs on new `pub fn`s that return `Result`
  - `needless_pass_by_value` on `LibraryArgs::config(self)` (consuming is
    intended: the strings move out)
  - `missing_panics_doc` on the `expect` in `plan_publication`

  Fix with docs, not new `#[allow]`s. `config` taking `self` should be
  fine because fields are moved out; if clippy still objects, take
  `&self` and clone.
- **`std::path::absolute`** is lexical: it doesn't touch the disk or
  resolve symlinks or mapped drives. That is what we want: `Y:\…` stays
  `Y:\…`. Don't replace it with `canonicalize`, which turns mapped drives
  into `\\?\UNC\…` and breaks the republish equality check.
- **The republish equality check** (`Path::new(audio) == dest`) depends
  on the stored handle being exactly the string `publish` returned last
  time. Don't normalise either side differently. If test 3 in
  `tests/publish.rs` fails, look at how `dest` is built before suspecting
  the design.
- **`wiremock` with `#[tokio::test]`** works on the default current-thread
  runtime. `.expect(n)` is checked when the `MockServer` drops, at the end
  of the test, so a wrong count fails there, not at the call.
- **`DynLibraryPublisher` method names** must not collide with methods
  already on `StoreHandle`-erased traits. That is why they are
  `publish_to_library`/`discard_audio`, following `write_m4b`/`delete_clip`.
- **`JobKind` exhaustive matches.** The compiler finds all of them:
  `adapter-store/src/job.rs` (twice) and `adapter-http/src/routes/jobs.rs`.
  `web/` matches on strings, so it needs no change.
- **ABS `.part` files.** ABS ignores non-audio extensions, and a folder
  holding only a `.part` file isn't a book, so a scan that happens to run
  mid-copy is harmless.
- If `tokio::fs::rename` fails with "Access is denied" on Windows during
  tests, a previous run left a file open. The test suite uses fresh temp
  dirs, so this would point at a real handle leak in the code (e.g.
  holding a `File` across the rename). It does not mean the approach is
  wrong.

## Routing log

- **Implementer:** the `plan-implementer` agent (cheaper model), one
  dispatch, ~49 minutes, 70 tool calls.
- **Round-trips:** 0. One hand-fix by the verifier, too small for a
  round-trip: the HTTP 409 message literal in `routes/jobs.rs` held 22
  stray spaces where a `\` line continuation had been lost.
- **Diff audit.** Compared against a tree snapshot of the working tree
  taken just before dispatch, not `HEAD`; the tree already had
  uncommitted earlier rounds. 30 files changed, all on the files table.
  No `web/`, `adapter-media`, `routes/audit.rs`, or other use case
  touched. No `#[allow]` added. `domain::publication` imports only `std`
  and sibling modules, with no `serde`/`tokio`. `adapter-audiobookshelf`
  depends only on `app`/`domain` (+ `reqwest`/`tokio`/`thiserror`).
  `adapter-http` reaches it only through `bin`, via the new
  `LibraryPublisherHandle`.
- **Load-bearing behaviour, checked by reading the code, not the report:**
  - `StartPublishAudiobook` preflights before saving the job.
  - `RunPublishAudiobook::publish` follows Step 5's order exactly:
    preflight → tick 0/1 → `publish` → tick 1/1 → re-fetch and compare
    revision+path (`AudioChanged`) → `relocate` + save → `discard` only if
    the path changed, best-effort.
  - The adapter skips the copy when the source is already the destination;
    on mismatch, `.part` is removed; the rescan uses `bearer_auth`; the
    token is never formatted.
  - `xtask` sends the token only through `FORGE_ABS_TOKEN`.
  - The live test's host guard rejects `localhost@192.168.0.206` and
    `localhost.evil.com`-style lookalikes. It never prints credentials, and
    it cleans up before re-raising.
- **Deviations (all accepted):**
  1. `bin` validates the library flags right after `Cli::parse()`, before
     opening the store or contacting the TTS engine. This is better than
     the plan's placement: a bad flag combination now touches nothing
     (verified: the `--output-dir` isn't even created).
  2. `plan_publication`'s error cases live in a `#[cfg(test)]` table, as
     the plan allowed.
  3. A transient cp1252 write by the implementer, which it fixed itself.
     Verified: all changed files decode as UTF-8, with no mojibake.
- **Check suite, re-run independently:**
  - `cargo fmt --all -- --check` clean.
  - `cargo clippy --workspace --all-targets` zero warnings (only the
    upstream `esaxx-rs` build note).
  - `check-deps.py` → "dependency direction OK" over **10** crates.
  - `cargo test --workspace --exclude bin` 275 passed / 0 failed / 1
    ignored (the live test).
  - `cargo test -p bin` (separate `CARGO_TARGET_DIR`, since the user's
    `bin.exe` was running): 5 unit, `http_smoke` 2, `smoke` 1 passed.
    Re-run after the hand-fix.
- **Acceptance checks:**
  - 1–8 re-run and passed. `bin --help` and `xtask --help` list all 8
    flags; `[env: FORGE_ABS_TOKEN]` is shown with no value; `bin
    --library-dir x` exits 1 naming the three missing flags.
  - **9 (live)** re-run by the verifier against the local test
    Audiobookshelf 2.37.2, with `--nocapture` to rule out a silent skip:
    1 passed in 1.8 s. Afterwards there is no `Forge Live Test` folder
    and zero books/authors for `Live Title` or `Forge Live Test` in the
    library. That closes the half the implementer couldn't confirm
    without putting credentials in argv.
  - **10 (end-to-end through `bin`) passed**, run by the verifier after
    the user restarted the test container. The container mount was
    confirmed as `forge-out/library -> /audiobooks`.
    - **Setup.** An isolated `bin` (port 3107, scratch `--output-dir`,
      real `pocket-tts-adapter`) with a temporary admin API key passed
      via `FORGE_ABS_TOKEN`. The key appears 0 times in `bin`'s output.
    - **Flow, all over HTTP.** Two folder books extracted → ordered
      series "Forge E2E Saga" [prequel, book] → `generate_audiobook`
      (`pocket-tts-fast`/`alba`) → `finalize_audiobook` →
      `publish_audiobook`.
    - **Result.**
      - The m4b moved to `forge-out/library/Unknown Author/Forge E2E
        Saga/Vol 2 - Forge E2E Book/Forge E2E Book.m4b`.
      - The local copy is gone.
      - `GET /transcripts/{id}/audio/file` served the same 25,329 bytes
        from the library.
      - Republish: same path, file intact.
      - Unknown `series` → 400.
    - **What ABS indexed:** `relPath` `Unknown Author/Forge E2E
      Saga/Vol 2 - Forge E2E Book`, authors `[Unknown Author]`, series
      `[("Forge E2E Saga", "2")]`, duration 3.9 s.
    - **Cleanup:** ABS item deleted, library folder empty again, API key
      deleted, scratch output removed.
- **Follow-up noticed, not a deviation.** The plan itself specified
  `PublishPreflightError::Plan` as `{0:?}`, copying
  `StartRegenerateSegmentsError`. So a 400 reads `publish preflight
  failed: [UnknownSeries(SeriesId(…))]` instead of `PublishProblem`'s own
  readable messages. **Resolved right after verification**, for all three
  job kinds: a `pub(crate) fn join_problems` in `use_cases/jobs/mod.rs`
  joins each problem's `Display` with `"; "`. The five `Plan` error
  attributes use it (generate Start/Run, regenerate Start/Run, publish
  preflight). Covered by a `#[cfg(test)]` test of the helper and by an
  exact-message assertion in `start_without_finished_audio_persists_no_job`.
