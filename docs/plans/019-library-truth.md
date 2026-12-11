# Plan 019 — "In library" is what the audiobook library says, not what we recorded

Status: ready for implementation. **Implement before plans 017 and 018.**
Planned by: strong-model session, 2026-11-30.

## Context / why

A book's "In library" state is read from the app's own `library_entries`
table (`domain::publication::LibraryEntry`: book, transcript, handle),
written when a publish job succeeds. Nothing ever asks the library. On
2026-11-30 that produced 13 books shown as "In library" that the production
Audiobookshelf did not have: they had been published while `.env` pointed
at a local test server. (Those 13 rows were repaired by hand the same day:
files moved back to their local paths, rows deleted.)

**Decision (user, 2026-11-30): the Audiobookshelf API's answer is the
source of truth for the flag.** When the server can't be asked, the state
is **unknown**, shown as such, and publishing is refused until it can be.

### What the server can and can't tell us (verified live, read-only, 2026-11-30)

`GET /api/libraries/{id}/items?limit=0&minified=1` against the production
server (v2.38.0) answered in 0.08 s with 177 KB for 108 items. Each item
carries, among others: `id`, `relPath` (the item's folder relative to the
library folder, forward slashes, e.g. `idler/Run Aground`), `isFile`,
`isMissing`, and `media.numAudioFiles` / `media.numTracks`. The adapter
already makes this call for `ebooks_without_audio`.

The server knows which folders hold audio. It does not know which of a
book's transcripts produced it. So the local entry still says *which
transcript*; the server says *whether that is true*.

A library handle is the m4b's absolute path as this machine sees it
(`<library_dir>/<relPath>/<Title>.m4b`, built in `upload_inner`), so an
entry is confirmed when its handle's folder, relative to the library
folder, equals the `relPath` of an item that has audio and is not missing.
A handle outside the configured library folder can never be confirmed,
which is exactly the 2026-11-30 case.

### Decisions made in this plan

1. **A stale entry is ignored, never deleted automatically.** If the
   server marks everything missing because the NAS dropped out during a
   scan, deleting rows would lose the only record of where each book's
   audio went (the local copy is discarded on publish). The row stays; the
   state reads "missing" until the server sees the audio again or the book
   is published again (which overwrites the row).
2. **Publishing waits until the server lists the audio.** `upload` already
   asks for a rescan, which is asynchronous. Without waiting, a book would
   read "missing" for the seconds after a successful publish. So `upload`
   polls the item list until the audio is there and fails if it never
   appears.
3. **Reading the audio back is unchanged.** `LocateFinalizedAudio`
   (download), `RunPublishAudiobook`'s `retrieve`/`remove` of a replaced
   transcript, and `DeleteTranscript` act on the file through the mount,
   and already fail clearly if it isn't there. Only the *flag* and the
   *publish preflight* consult the server.
4. **No `domain` change.** `plan_publication` keeps its signature; the
   `app` preflight decides which entry to hand it.

## Files to touch (and nothing else)

| Path | Crate / layer | Change |
|---|---|---|
| `crates/app/src/ports/library.rs` | app | `LibraryPublisher::present` (+ `&T` forwarder); `LibraryStanding` |
| `crates/app/src/ports/persistence.rs` | app | `BookOverview::in_library` carries the handle (`LibraryClaim`) |
| `crates/app/src/testing.rs` | app | `FakeLibraryPublisher::present` + `mark_absent`, `fail_presence` |
| `crates/app/src/use_cases/library_state.rs` | app | **new**: `standing_of`, `GetLibraryStanding` |
| `crates/app/src/use_cases/mod.rs` | app | `pub mod library_state;` |
| `crates/app/src/use_cases/library.rs` | app | `ListBookOverviews` verifies claims |
| `crates/app/src/use_cases/jobs/publish_audiobook.rs` | app | preflight consults the library; `StartPublishAudiobook` takes the publisher |
| `crates/adapter-audiobookshelf/src/lib.rs` | adapter | `present`; `upload` waits for the scan; item DTO fields |
| `crates/adapter-audiobookshelf/tests/publish.rs` | adapter | item-list mock in the fixture; new tests |
| `crates/adapter-store/src/overview.rs`, `tests/overview.rs` | adapter | read the entry's `handle` too |
| `crates/adapter-http/src/dynports.rs` | adapter | `DynLibraryPublisher::library_presence` + handle |
| `crates/adapter-http/src/routes/library.rs` | adapter | `library` state on `GET /books` items |
| `crates/adapter-http/src/routes/audit.rs` | adapter | `missing` / `unknown` library states |
| `crates/adapter-http/src/routes/jobs.rs` | adapter | publish wiring; `LibraryUnreachable` → 409 |
| `crates/bin/tests/http_smoke.rs` | bin (test) | item-list mock; assertions for the new states |
| `web/src/api/audit.rs`, `web/src/api/library.rs` | web | new states |
| `web/src/components/vocab.rs` | web | looks for the new states |
| `web/src/pages/audit.rs` | web | actions per state |
| `web/src/pages/styleguide.rs` | web | vocabulary rows; live badges |
| `docs/ui-styleguide.md`, `docs/architecture.md` | docs | §6 rows; Decisions entry |

**Must NOT be modified:** `crates/domain/**`; `crates/bin/src/**`;
`crates/adapter-media`, `adapter-extract`, `adapter-speakers`,
`adapter-tts-pockettts`; `crates/adapter-store/src/library_entry.rs`;
`crates/app/src/use_cases/audit.rs` (`LocateFinalizedAudio`,
`GetLibraryEntry`, `DeleteTranscript` stay as they are);
`crates/app/src/use_cases/jobs/finalize_audiobook.rs`; `web/style.css`;
`web/src/pages/library.rs` beyond what a renamed/added `BookStage` variant
forces to compile; every `Cargo.toml`; `scripts/`; `.env`.

**New port method (approved):** `LibraryPublisher::present`. **New ports:**
none. **New dependency edges:** none. **New external crates:** none. If you
need anything else, stop and report.

## Steps

Record the baseline first:
`cargo test --workspace 2>&1 | grep -E "^test result|Running|Doc-tests"`.

### Step 1 — `app`: the port method and the standing type

`crates/app/src/ports/library.rs`, on `LibraryPublisher`:

```rust
/// For each library handle in `published`, whether the library itself
/// reports audio there right now. The answers are in `published`'s order.
/// A handle the library has never heard of is `false`, not an error.
///
/// This asks the library; it does not look at files. It is what makes
/// "in the library" the library's statement and not a local record.
///
/// # Errors
/// [`LibraryPublisherError`] if the library can't be asked.
fn present(
    &self,
    published: &[String],
) -> impl Future<Output = Result<Vec<bool>, LibraryPublisherError>> + Send;
```

Add it to the `&T` forwarder. Update the trait's doc: five methods become
six.

In the same file:

```rust
/// Where a book's audio stands in the audiobook library: what the app
/// recorded (`LibraryEntry`), checked against what the library reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryStanding {
    /// Nothing was recorded for the book.
    NotInLibrary,
    /// The library confirms the recorded transcript's audio.
    InLibrary(TranscriptId),
    /// An entry is recorded, and the library reports no audio there.
    Missing(TranscriptId),
    /// An entry is recorded, and the library couldn't be asked (none is
    /// configured, or it didn't answer).
    Unknown(TranscriptId),
}
```

`crates/app/src/testing.rs`, `FakeLibraryPublisher`: `present` answers
`true` for every handle except those given to a new
`mark_absent(&self, handle: &str)`; a new `fail_presence(&self)` makes the
next `present` call return an error (separate from `fail_next`, which is
for `upload`). Record each call's handles; observer `presence_checks() ->
Vec<Vec<String>>`.

### Step 2 — `app`: `library_state.rs`

New `crates/app/src/use_cases/library_state.rs` (`pub mod library_state;`):

```rust
/// Checks each recorded entry against the library, in one request.
/// `publisher` is `None` when no library is configured. Never fails: an
/// unanswered question is [`LibraryStanding::Unknown`].
pub async fn standings_of<P: LibraryPublisher>(
    publisher: Option<&P>,
    entries: &[Option<LibraryEntry>],
) -> Vec<LibraryStanding>
```

- No entry → `NotInLibrary`.
- If no entry is `Some`, don't call the publisher at all.
- `publisher` is `None`, or `present` errs, or it returns a different
  number of answers than asked → every recorded entry is
  `Unknown(transcript)`.
- Otherwise `InLibrary(transcript)` or `Missing(transcript)` per answer.

```rust
/// A book's [`LibraryStanding`].
pub struct GetLibraryStanding<E, P> { entries: E, publisher: Option<P> }
// new(entries, publisher: Option<P>)
// run(book: BookId) -> Result<LibraryStanding, LibraryEntryRepositoryError>
```

Doctest on `standings_of` covering all four outcomes (one confirmed, one
`mark_absent`, one with `None` publisher, one with no entry) and that no
entries means `presence_checks()` stays empty. Doctest on
`GetLibraryStanding::run`. One `#[cfg(test)]` test:
`an_unanswered_library_is_unknown_not_an_error` (`fail_presence`).

### Step 3 — `app`: the books listing

`ports/persistence.rs`:

```rust
/// What the app recorded about a book's audio being in the library.
/// A claim, not a fact: see `LibraryStanding`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryClaim {
    pub transcript: TranscriptId,
    /// The recorded library handle (`LibraryEntry::handle`).
    pub handle: String,
}
```

`BookOverview::in_library` becomes `Option<LibraryClaim>`, renamed
`library_claim`. Update its doc and the three places that build a
`BookOverview` (`ports/persistence.rs`, `use_cases/library.rs`,
`adapter-store/src/overview.rs`) plus `InMemoryBookOverviews`' users.

`use_cases/library.rs`: `ListBookOverviews<O, P>`,
`new(overviews, publisher: Option<P>)`,
`run(page) -> Result<Page<ListedBook>, BookOverviewsError>` with

```rust
/// A book in the listing, with its library state checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedBook {
    pub overview: BookOverview,
    pub library: LibraryStanding,
}
```

It lists the page, then checks every claim on it in **one** `present` call
(build the handles list from the items that have a claim; reuse
`standings_of`'s rules, or call a shared private helper that takes
`(transcript, handle)` pairs so neither duplicates the other). Update the
existing doctest and add one test:
`a_page_asks_the_library_once_and_marks_what_it_denies`.

### Step 4 — `app`: publish preflight

In `use_cases/jobs/publish_audiobook.rs`:

- `preflight` gains `publisher: &P` (`P: LibraryPublisher`). After reading
  `entry`:

  ```rust
  let entry = match entry {
      None => None,
      Some(e) => match publisher.present(&[e.handle().to_owned()]).await {
          Ok(answers) if answers.first() == Some(&true) => Some(e),
          // The library says it has no such audio: the record is stale,
          // and publishing proceeds as if nothing were there.
          Ok(_) => None,
          Err(source) => return Err(PublishPreflightError::LibraryUnreachable(source)),
      },
  };
  ```

- `PublishPreflightError::LibraryUnreachable(#[source] LibraryPublisherError)`:
  "the audiobook library couldn't be asked what it holds, so nothing was
  published: {0}".
- `StartPublishAudiobook` gains a `P` generic and a `publisher: P` argument,
  placed after `entries` (`new(transcripts, audio, books, series, entries,
  publisher, jobs, queue, ids)`). Update its four call sites in this file
  and the doctest.
- `RunPublishAudiobook::publish` passes `&self.publisher`.
- A stale entry of *another* transcript: `plan.replaces()` is then `None`,
  so nothing is retrieved or removed, and saving the new entry overwrites
  the stale row (entries are keyed by book). No extra code; say so in the
  `run` doc.

New tests:

| Test | Asserts |
|---|---|
| `a_stale_entry_does_not_block_publishing` | entry holds this transcript, `mark_absent(handle)` → Start succeeds; Run uploads and saves a fresh entry |
| `a_stale_entry_of_another_transcript_needs_no_replace` | other transcript's entry, absent, `replace: false` → succeeds; `retrieved()` and `removed()` empty |
| `an_unreachable_library_refuses_at_start` | `fail_presence` → `Preflight(LibraryUnreachable)`; `jobs.list()` empty |
| `a_confirmed_entry_still_refuses` | present → `AlreadyInLibrary`, as today |

### Step 5 — `adapter-audiobookshelf`

`ItemDto` gains `#[serde(rename_all = "camelCase")]` and
`rel_path: Option<String>`, `is_missing: Option<bool>`,
`is_file: Option<bool>` (all `#[serde(default)]`).

Factor the list request out of `ebooks_inner` into
`async fn items(&self) -> Result<Vec<ItemDto>, AudiobookshelfError>`, with
a 5-second timeout on the request (`RequestBuilder::timeout`), so an
unreachable server costs a page load 5 seconds, not the OS's connect
timeout. `ebooks_inner` uses it.

```rust
/// The library-relative folder of the audio at `published`, as the server
/// writes `relPath` (forward slashes), or `None` if `published` isn't a
/// file inside the library folder.
fn rel_dir(root: &Path, published: &str) -> Option<String>
```

(`Path::new(published).strip_prefix(root)`, drop the file name, require at
least one component and only `Component::Normal`s, join with `/`.)

`present_inner(&self, published)`: `root = std::path::absolute(&self.library_dir)?`;
`items()` once; collect the `relPath`s of items where `is_missing` is not
`true` and (`num_audio_files > 0` or `num_tracks > 0`) into a set; answer
`rel_dir(..).is_some_and(|d| set.contains(&d))` per handle. Comparison is
exact (the server is case-sensitive). Implement `LibraryPublisher::present`
with it.

`upload_inner`, after the scan request succeeds: wait until
`present_inner(&[dest])` is `true`, polling every `scan_poll` up to
`scan_wait`. New fields with builder setters
`with_scan_wait(Duration)` (default 120 s) and
`with_scan_poll(Duration)` (default 1 s). On timeout:

```rust
/// The file is in place, but the server never listed its audio.
#[error("copied to {path}, but Audiobookshelf did not list audio there within {seconds}s; check the server's scan, then send again")]
ScanNotSeen { path: String, seconds: u64 },
```

A poll that errors (the list request failed) is retried until the deadline,
then reported as `ScanNotSeen`. Update the crate doc's "Why the rescan is
required" section and add a "What the library holds" paragraph: `present`
is the only statement of what is in the library; a handle is confirmed by
folder, not by file name; an item folder moved or renamed on the server
reads as missing.

`tests/publish.rs`: add `mount_items(server, rel_paths: &[&str])` (items
with `numAudioFiles: 1`, `isMissing: false`) and mount it wherever an
upload is expected to succeed, with the folder that test publishes into.
Give the fixture's publisher `with_scan_wait(Duration::from_secs(2))` and
`with_scan_poll(Duration::from_millis(20))`. New tests:

| Test | Asserts |
|---|---|
| `present_confirms_audio_the_server_lists` | handle under the library folder whose folder is listed with audio → `true` |
| `present_denies_a_folder_with_no_audio` | listed, `numAudioFiles: 0` → `false` |
| `present_denies_a_missing_item` | listed, `isMissing: true` → `false` |
| `present_denies_a_handle_outside_the_library` | → `false`, and still one list request |
| `present_fails_when_the_server_refuses` | list answers 401 → `Err` |
| `upload_waits_for_the_scan` | the list answers without the item for the first two requests, then with it (`wiremock`'s `up_to_n_times`) → upload succeeds |
| `upload_fails_when_the_scan_never_shows_the_audio` | never listed → `ScanNotSeen`; the file is in place |

`tests/live.rs` is opt-in and ignored by default; make it compile, and if
its upload assertion needs nothing else, leave its behaviour alone.

### Step 6 — `adapter-store`

`overview.rs`: `EntryTranscript` also reads `handle`; build
`LibraryClaim { transcript, handle }`. `tests/overview.rs`: assert the
handle comes through.

### Step 7 — `adapter-http`

**`dynports.rs`**: add `library_presence(&self, published: &[String])` to
`DynLibraryPublisher`, the blanket impl, and `present` on
`impl LibraryPublisher for LibraryPublisherHandle`.

**`routes/library.rs`**: `ListBookOverviews::new(state.store.clone(),
state.publisher.clone())`. `BookSummaryDto`:
- `in_library: Option<String>` stays, and is now the transcript id **only
  when the library confirms it** (`LibraryStanding::InLibrary`).
- new `library: &'static str`: `"not_in_library"`, `"in_library"`,
  `"missing"`, or `"unknown"`.
- new `#[serde(skip_serializing_if = "Option::is_none")] library_transcript: Option<String>`:
  the recorded transcript for `missing` and `unknown`.

**`routes/audit.rs`**: `LibraryStateDto` gains `Missing` and `Unknown`
(serialized `"missing"`, `"unknown"`). `get_finalized_audio` uses
`GetLibraryStanding::new(state.store.clone(), state.publisher.clone())`
for the transcript's book, then, for transcript `id`:

| Standing | State |
|---|---|
| `NotInLibrary` | `not_in_library` |
| `InLibrary(t)`, `t == id` | `in_library` |
| `InLibrary(t)`, other | `other_transcript { transcript }` |
| `Missing(t)`, `t == id` | `missing` |
| `Missing(t)`, other | `not_in_library` |
| `Unknown(_)` | `unknown` |

The `publish` link is offered when a library is configured and the state
is `not_in_library`, `other_transcript` or `missing`. Not for `in_library`
or `unknown`.

**`routes/jobs.rs`**: `StartPublishAudiobook::new(.., state.store.clone() /* entries */, publisher.clone(), ..)`;
`PublishPreflightError::LibraryUnreachable` → `ApiError::conflict`.

### Step 8 — `bin` test

`crates/bin/tests/http_smoke.rs`: mount an item-list mock
(`GET /api/libraries/lib-1/items`) on every `wiremock` Audiobookshelf that
a publish runs against, listing the folders those tests publish into with
`numAudioFiles: 1`; give the `AudiobookshelfLibrary` a short
`with_scan_poll`. The third test already mocks this URL for the catalog;
keep its items and add `relPath`s only if that test publishes. In the
first test, after the publish: `GET /books` reports
`library == "in_library"` and `in_library == <transcript id>`; and add one
block: remount the list **without** the book's folder (reset the mock
server's mocks, remount scan + list), then
`GET /transcripts/{id}/audio` reports `library.state == "missing"` with a
`publish` link, and `GET /books` reports `library == "missing"`,
`in_library == null`, `library_transcript == <id>`.

### Step 9 — web

Read `docs/ui-styleguide.md` first.

- `api/audit.rs`: `LibraryState` gains `Missing` and `Unknown`.
- `api/library.rs`: `BookSummary` gains
  `#[serde(default)] pub library: String` and
  `#[serde(default)] pub library_transcript: Option<String>`. `BookStage`
  gains `MissingFromLibrary` and `LibraryUnknown`, declared between
  `Finalized` and `InLibrary`, added to `ALL` and `key()` (`"missing"`,
  `"library-unknown"`). `stage()`: `in_library.is_some()` → `InLibrary`;
  else `library == "unknown"` → `LibraryUnknown`; else
  `library == "missing"` → `MissingFromLibrary`; else as today.
- `components/vocab.rs`: `book_stage_look`:
  `MissingFromLibrary => (Tone::Warning, Some(Glyph::Warning), "Missing from library")`,
  `LibraryUnknown => (Tone::Neutral, Some(Glyph::Info), "Library unknown")`.
  `LibraryBadge`: `Missing` → the same Warning look, "Missing from
  library"; `Unknown` → the same Neutral look, "Library unknown".
- `pages/audit.rs`, the `match f.library.clone()` block:
  `Missing` → `<LibraryBadge library=LibraryState::Missing />` plus
  `offered.then(|| action(false))`; `Unknown` → the badge only. The
  series-picker condition (`f.library != LibraryState::InLibrary && …`)
  must also exclude `Unknown`.
- `pages/styleguide.rs`: vocabulary rows
  `("Library", "recorded here, but the library has no such audio", "Warning", "Warning", "Missing from library + Send to library action")`,
  `("Library", "recorded here, and the library can't be asked", "Neutral", "Info", "Library unknown")`,
  and the matching two `Book` rows; render both new `LibraryBadge`s in the
  "Library" group. `BookStage::ALL` already feeds the "Book stage" group.
- `docs/ui-styleguide.md` §6: the same four rows, and one sentence under
  the table: "In library" is shown only when the audiobook library itself
  confirms it.

Build: `cd web && cargo build --target wasm32-unknown-unknown && cargo clippy --target wasm32-unknown-unknown && trunk build`.

### Step 10 — docs

`docs/architecture.md`, one Decisions entry, "**The audiobook library, not
our record, says what is in it.**": the incident; what the server can and
can't say; the folder-based match; `LibraryStanding`'s four states and
where each is used; unknown refuses publishing; stale entries are ignored
and never deleted, and why; `upload` waits for the scan; reading audio
back is unchanged. Amend "One library entry per book": the entry is a
claim. Add `LibraryPublisher::present` to the port's description. Open
questions: an item folder moved or renamed on the server reads as missing
(recording the server's item id at publish would fix it, and is open
question #9's third bullet); the listing asks the server once per page
with no cache.

## Acceptance checks

The full `/check` suite must be green, plus the web build above.

1. Counts rise by exactly: `app` doctests **+2** (`standings_of`,
   `GetLibraryStanding::run`); `app` unit tests **+6** (Step 2: 1, Step 3:
   1, Step 4: 4); `adapter-audiobookshelf` `tests/publish.rs` **+7**.
   `http_smoke` gains assertions, no new test. Report against your
   baseline.
2. `git diff --stat crates/domain` is empty.
3. `grep -rn "in_library" crates --include=*.rs` shows it only as the DTO
   field in `adapter-http/src/routes/library.rs` and its tests.
4. `git diff --stat` lists only files from the table (plus the new file).
5. Done by the verifier against the real stack (restart `cargo xtask`):
   `GET /books` reports `library == "in_library"` for exactly the books the
   production server lists audio for at their recorded folder (5 on
   2026-11-30); with `FORGE_ABS_URL` pointed at an unreachable address,
   the same books report `"unknown"` within about 5 seconds and a publish
   request answers 409.

## Out of scope

- Recording the server's item id at publish, or following a folder moved
  on the server.
- Deleting or repairing stale entries.
- Caching the item list.
- Verifying before download, retrieve, remove, or `DeleteTranscript`.
- Plans 017 and 018.
- The duplicate War Games item on the server (the ebook under
  `All's Fair/Vol 2 - War Games`, the audio under `War Games`): a library
  link question, open question #9.

## Risks / notes for the implementer

- **`upload` now needs the item list in every test that uploads.** A hang
  of exactly the scan wait in a previously passing test means its mock
  server has no item list, or lists a different folder. `wiremock` returns
  404 for an unmatched request, which the poll treats as "not yet".
- **`relPath` uses forward slashes; local paths on Windows use
  backslashes.** Build the comparison string from path components, never
  with string replacement on the whole path.
- **Don't canonicalize.** `std::path::absolute` only, as the crate doc
  explains (a mapped drive becomes `\\?\UNC\…`).
- **`Unknown` is not an error to the listing.** `GET /books` must still
  answer 200 with the server unreachable.
- **Two different "not there" answers.** `present` returning `false` means
  the server answered; an `Err` means it didn't. Only the second is
  `Unknown`. Don't collapse them.
- **`StartPublishAudiobook::new`'s argument order** changes; the compiler
  catches every call site, but generic inference errors there usually mean
  the publisher and entries arguments are swapped.
- If a fact in Context turns out wrong, stop and report.

## Routing log

- **Implementer:** the `plan-implementer` agent (cheaper model), one
  dispatch, about 34 minutes.
- **Round-trips:** 0. The first run was accepted, with two hand-fixes by
  the verifier (below), each smaller than a round-trip.
- **Diff audit** (`git diff`, every hunk read against its step): 22 files
  modified and 1 added (`use_cases/library_state.rs`), all from the files
  table. `crates/domain` untouched. No new dependency edge, port, or
  crate; `LibraryPublisher::present` is the one authorized port method.
  DTO changes stay in `adapter-http` and `web`.
- **Deviations found:**
  - `wait_for_scan` uses `tokio::time`, which `adapter-audiobookshelf`'s
    manifest did not enable (it compiled only through feature unification
    with `reqwest`). The plan forbade manifest edits, so the implementer
    reported it instead of fixing it; the verifier added `"time"` to that
    crate's tokio features. A plan gap, not an implementer fault.
  - The plan told the implementer to add `ItemDto::is_file`, which nothing
    reads; it came back with `#[allow(dead_code)]`. Removed by the
    verifier. Also a plan error.
  - `standings_of_claims` (a `pub(crate)` helper taking
    `(transcript, handle)` pairs) is shared by `standings_of` and the books
    listing, which the plan allowed.
  - `trunk build` was run with `--dist` to a scratch folder so it could not
    disturb the running `trunk serve`. Reasonable.
- **Check suite, re-run by the verifier:** `cargo fmt --all -- --check`
  clean; `cargo clippy --workspace --all-targets` zero warnings;
  `cargo test --workspace` all passing; `scripts/check-deps.py` OK. Counts
  match the plan: `app` doctests 55 → 57, `app` unit 82 → 88,
  `adapter-audiobookshelf` `tests/publish.rs` 18 → 25, `http_smoke` 3 → 3.
- **Acceptance check 5, against the real stack** (dev server restarted):
  `GET /books` reports `in_library` for exactly the 5 books the production
  server lists audio for, and `not_in_library` for the other 14. With the
  server started at an unreachable `--abs-url`, the listing still answers
  200 (in 5.0 s, the list timeout), those 5 read `unknown` with
  `in_library` null, the audit endpoint reports `unknown` with no `publish`
  link, and a publish request answers 409 with nothing persisted. Server
  restored to `.env` afterwards.
- **Not verified:** a real publish under the new wait-for-scan (no book was
  sent to production), so how long the production server takes to list
  new audio after a scan request is unmeasured against the 120 s default;
  the `missing` state on the real server (covered by `wiremock` in
  `http_smoke` only); the web pages by eye.
