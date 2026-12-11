# Plan 009 — One library record per book, "Replace", and download through the library port

Status: ready for implementation
Planned by: strong-model session, 2026-11-19.

## Context / why

Plan 008 put a `published: bool` on `FinalizedAudio` and a "Send to
library" block in the audit page's "Finalized audio" panel. The user
reviewed it and asked for four revisions, all decided:

1. **One indicator per library state.** No "Not in library" badge; the
   "Send to library" action already says that. The three states:
   - nothing of this book is in the library: the "Send to library" action,
     no badge;
   - this transcript is in the library: the "In library" badge, no action;
   - another transcript of the same book is in the library: a badge that
     links to that transcript's audit page, plus a "Replace" action.
     Replacing swaps the two roles.
2. **The action sits in the panel header**, beside the "Finalized" badge
   and the download button.
3. **No whole-file play button.** Download stays.
4. **Download goes through the library port**, so it works the same
   whether or not the audio is in the library.

Why the model changes, and what was decided while planning:

- **"Which transcript is in the library" is per-book state.** Every
  transcript of a book publishes to the same
  `Author/Series/Title/Title.m4b`. With a per-transcript flag, publishing
  a second transcript silently overwrote the file and both transcripts
  claimed to be published. The fix is a new domain record keyed by book,
  `LibraryEntry { book, transcript, handle }`: at most one per book by
  construction. `FinalizedAudio` loses `published`, `mark_published`, and
  `is_published`.
- **`FinalizedAudio::path` never changes again.** It is where
  `adapter-media` wrote the m4b. While the audio is in the library the
  local file is gone (publishing still moves, per architecture.md's
  "permanent home" decision), and `path` is where the file returns to if
  another transcript replaces it. The library's own handle lives on the
  `LibraryEntry`.
- **"Replace" must bring the previous audio home.** A finalized transcript
  cannot be rebuilt (its clips are deleted), and the user wants the
  replaced transcript to offer "Replace" itself. So replacing first copies
  the previous transcript's audio from the library back to its
  `FinalizedAudio::path`, and only then removes it from the library.
- **The port, settled.** `LibraryPublisher` keeps its name and has five
  methods:

  | Method | Does |
  |---|---|
  | `upload(audio, location) -> String` | today's `publish`, renamed; returns the library handle |
  | `download(published) -> String` | returns a handle this machine can read as a file |
  | `retrieve(published, destination)` | copies the library copy to a local destination |
  | `remove(published)` | deletes the library copy |
  | `discard(audio)` | unchanged: deletes a superseded local copy |

- **`download`'s return shape is a handle (a `String`), not bytes and not
  a stream.** It is the same convention as `ClipStore::get`: a handle that
  `adapter-http` reads as a local file path and serves with
  `tower_http`'s `ServeFile`, which keeps `Range` support. For
  `adapter-audiobookshelf` the library folder is mounted, so `download`
  returns the library path itself and copies nothing. A library reachable
  only over REST would fetch into a cache file and return that path. A
  stream was rejected: it would need `Range` plumbed through the port and
  a byte-stream type in `app`.
- **No new Audiobookshelf endpoint is used.** `upload` still calls
  `POST /api/libraries/{id}/scan`, verified in plan 007. Nothing here needs
  the library item id. Do not contact any Audiobookshelf server beyond
  what the existing tests already do, and never 192.168.0.206.
- **Replacing is explicit.** `POST /jobs` gains `"replace": true`. Without
  it, publishing while another transcript is in the library is a preflight
  problem (HTTP 400), so a stale page cannot replace by accident.
  Publishing the transcript that already is in the library is also a
  preflight problem. That removes plan 007's "publishing again only
  rescans" path; a failed rescan never records an entry, so "Send to
  library" is still the retry.
- **Existing data needs no migration.** Checked while planning:
  `forge-out/forge.db` has nine `finalized_audio` rows, none published,
  every book has one transcript, and `forge-out/library` is empty. A row
  with a leftover `"published": true` (only possible if the user publishes
  before this lands) loads as not in the library, with `path` pointing at
  the library file; "Send to library" then re-registers it without copying.
  Step 3 has a guard so such a row can never lose its only copy.
- **New port:** `LibraryEntryRepository` in `app::ports::persistence`
  (`save`, `get(book)`, `delete(book)`), implemented by `SqliteStore`.
  **Changed port:** `LibraryPublisher`, as above. No new dependency edge
  and no new external crate.

## Files to touch (and nothing else)

| Path | Layer | Change |
|---|---|---|
| `crates/domain/src/finalized_audio.rs` | domain | drop `published`, `mark_published`, `is_published`; `from_stored` back to 3 args |
| `crates/domain/src/publication.rs` | domain | `LibraryEntry`, `LibraryEntryError`; `PublishParams.replace`; two new `PublishProblem`s; `PublishPlan` reshaped; `plan_publication` takes the book's entry |
| `crates/app/src/ports/library.rs` | app | the five-method `LibraryPublisher` |
| `crates/app/src/ports/persistence.rs` | app | **new port** `LibraryEntryRepository` |
| `crates/app/src/testing.rs` | app | `InMemoryLibraryEntryRepository`; `FakeLibraryPublisher` for the new port |
| `crates/app/src/use_cases/jobs/publish_audiobook.rs` | app | replace flow; returns `LibraryEntry` |
| `crates/app/src/use_cases/audit.rs` | app | `GetLibraryEntry`, `LocateFinalizedAudio`; `DeleteTranscript` clears the entry |
| `crates/adapter-store/src/store.rs` | adapter | `library_entries` table |
| `crates/adapter-store/src/library_entry.rs` (new) | adapter | `LibraryEntryRepository for SqliteStore` |
| `crates/adapter-store/src/lib.rs` | adapter | `mod library_entry;`, doc list |
| `crates/adapter-store/src/finalized_audio.rs` | adapter | row loses `published` |
| `crates/adapter-store/tests/finalized_audio.rs` | adapter | drop the published round trip |
| `crates/adapter-store/tests/library_entry.rs` (new) | adapter | round trip |
| `crates/adapter-audiobookshelf/src/lib.rs` | adapter | `upload`, `download`, `retrieve`, `remove` |
| `crates/adapter-audiobookshelf/tests/publish.rs` | adapter | rename + new cases |
| `crates/adapter-audiobookshelf/tests/live.rs` | adapter | `.publish(` → `.upload(` only |
| `crates/adapter-http/src/dynports.rs` | adapter | shadows for both ports |
| `crates/adapter-http/src/state.rs` | adapter | `St` bound gains `LibraryEntryRepository`; doc counts |
| `crates/adapter-http/src/routes/audit.rs` | adapter | DTO `library`; download via `LocateFinalizedAudio`; `DeleteTranscript` args |
| `crates/adapter-http/src/routes/jobs.rs` | adapter | `replace`; new constructor args; error mapping |
| `crates/bin/tests/http_smoke.rs` | bin | new assertions and a replace scenario |
| `web/src/api/audit.rs`, `web/src/api/jobs.rs` | web | `LibraryState`; `replace` |
| `web/src/components/vocab.rs`, `web/src/components/mod.rs` | web | `LibraryBadge` replaces `PublishedBadge` |
| `web/src/pages/audit.rs` | web | the panel |
| `web/src/pages/styleguide.rs` | web | vocabulary rows, badge demo |
| `web/style.css` | web | two rules for a link badge (Step 8) |
| `docs/ui-styleguide.md` | docs | §6, §11 |
| `docs/architecture.md` | docs | Decisions, Ports, Domain model, open question #7 |

Must **not** be modified:

- `web/style.css` beyond the two rules in Step 8. In particular leave
  `.stack > .btn, .stack-tight > .btn { align-self: flex-start; }` as is.
- `web/src/pages/book_detail.rs` and every other page.
- `crates/bin/src/main.rs`, `xtask/`, `CLAUDE.md`, `.env`.
- `crates/adapter-media`, the `M4bWriter` port, the finalize use case and
  finalize UI code.
- `crates/app/src/ports/jobs.rs`, `crates/adapter-store/src/queue.rs`
  (they carry `PublishParams` by type and compile unchanged).

No new port other than `LibraryEntryRepository`. No new dependency edge,
external crate, HTTP endpoint, or icon.

## Steps

Work one layer at a time, in this order. Each step should compile before
the next starts, except that Steps 1–2 break callers the later steps fix;
the compiler lists them.

### Step 1 — `domain`

**`finalized_audio.rs`**

- Remove the `published` field, `mark_published`, and `is_published`.
- `from_stored(transcript, revision, path)` takes three arguments again.
  Remove "`published` as stored" from its doc.
- The error enum's doc says "returned by `FinalizedAudio::new` and
  `FinalizedAudio::mark_published`"; make it `new` and `from_stored`.
- Doctest: drop the trailing `false` from the `from_stored` call and delete
  everything from the `mark_published` comment down to (not including) the
  `# Ok::<…>` line.
- Module doc: replace the last sentence ("once published, it points at the
  library copy instead") with: "That stays true while the audio is in the
  audiobook library: the local file is then gone, and this is where it
  returns to if another transcript of the book replaces it (see
  `crate::publication::LibraryEntry`)."

**`publication.rs`**

Add, with doctests in the house style (`?` and `Ok::<(), E>(())`, not
`unwrap`):

```rust
/// Errors returned by [`LibraryEntry::new`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LibraryEntryError {
    /// The handle was empty after trimming.
    #[error("library handle must not be empty")]
    EmptyHandle,
}

/// The one transcript of a book whose finished audio is in the audiobook
/// library, and the library's handle for it. Stored per book, so a book
/// can never have two transcripts in the library.
///
/// `handle` is opaque, like `FinalizedAudio::path`: whatever the library
/// adapter returned from its upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryEntry { book: BookId, transcript: TranscriptId, handle: String }

impl LibraryEntry {
    /// # Errors
    /// [`LibraryEntryError::EmptyHandle`] if `handle` is empty after trimming.
    pub fn new(book: BookId, transcript: TranscriptId, handle: &str) -> Result<Self, LibraryEntryError>;
    pub const fn book(&self) -> BookId;
    pub const fn transcript(&self) -> TranscriptId;
    pub fn handle(&self) -> &str;
    /// Whether `transcript` is the one in the library.
    pub fn holds(&self, transcript: TranscriptId) -> bool;
}
```

`new` trims the handle. All accessors are `#[must_use]`. There is no
`from_stored`: `new` needs no live aggregate, so the store calls it too.

Change:

- `PublishParams` gains `pub replace: bool` ("Take the place of another
  transcript of the same book that is in the library.").
- `PublishProblem` gains, after `Stale`:
  ```rust
  /// This transcript is the one already in the library.
  #[error("this transcript is already in the library")]
  AlreadyInLibrary,
  /// Another transcript of the book is in the library and the request
  /// didn't ask to replace it.
  #[error("another transcript of this book ({0}) is in the library; ask to replace it")]
  OtherInLibrary(TranscriptId),
  ```
- `PublishPlan` becomes `{ audio, location, book: BookId, replaces:
  Option<LibraryEntry> }`. Keep `audio()` and `location()`. **Remove
  `into_parts`.** Add:
  ```rust
  /// The entry of another transcript that must leave the library first.
  pub const fn replaces(&self) -> Option<&LibraryEntry>;
  /// The entry to record once the audio is in the library at `handle`.
  ///
  /// # Errors
  /// [`LibraryEntryError::EmptyHandle`] if `handle` is empty after trimming.
  pub fn entry_at(&self, handle: &str) -> Result<LibraryEntry, LibraryEntryError>;
  ```
  `entry_at` builds from `self.book` and `self.audio.transcript()`.
- `plan_publication` gains a last parameter `entry: Option<&LibraryEntry>`,
  the book's current entry. Add a `debug_assert_eq!(e.book(), book.id())`
  beside the existing ones. Insert this between the `finalized` match and
  the series choice, so problems come out in the order audio, library,
  series:
  ```rust
  let replaces = match entry {
      None => None,
      Some(e) if e.holds(transcript.id()) => {
          problems.push(PublishProblem::AlreadyInLibrary);
          None
      }
      Some(e) if !params.replace => {
          problems.push(PublishProblem::OtherInLibrary(e.transcript()));
          None
      }
      Some(e) => Some(e.clone()),
  };
  ```
  `replace: true` with no entry is not a problem; it just publishes.
- Update the function's doc (`# Errors` lists the two new problems; one
  sentence on the library rule) and its doctest (`replace: false`, a
  trailing `None`, and one more block showing `replaces()` is `Some` when
  another transcript's entry is passed with `replace: true`).
- Unit tests: fix the existing calls (`replace: false`, trailing `None`),
  and add three: already in library; other in library without `replace`;
  other in library with `replace` (plan's `replaces()` is that entry and
  `entry_at("h")` holds this transcript).

### Step 2 — `app` ports and fakes

**`ports/library.rs`** — replace the trait and its `&T` forwarding impl:

```rust
/// Places finished audiobooks in the audiobook library a listener uses, and
/// gets them back out.
///
/// Two kinds of handle cross this port. A *local* handle is a
/// `FinalizedAudio::path`. A *library* handle is whatever [`Self::upload`]
/// returned; only this port's implementation knows what it means.
pub trait LibraryPublisher {
    /// Copies the local audio at `audio` into the library at `location`,
    /// makes it visible there only once complete, and asks the library to
    /// pick it up. Replaces whatever is already at `location`. Returns the
    /// library handle. Leaves `audio` in place; see [`Self::discard`].
    fn upload(&self, audio: &str, location: &ShelfLocation)
        -> impl Future<Output = Result<String, LibraryPublisherError>> + Send;

    /// Returns a handle this machine can read as a file for the library
    /// copy at `published`, without loading it into memory. An
    /// implementation whose library is a mounted folder returns the
    /// library's own path and copies nothing; one that reaches its library
    /// over a network API fetches into a local cache file and returns that.
    fn download(&self, published: &str)
        -> impl Future<Output = Result<String, LibraryPublisherError>> + Send;

    /// Copies the library copy at `published` to the local handle
    /// `destination`, which appears only once complete. Leaves the library
    /// copy in place; see [`Self::remove`].
    fn retrieve(&self, published: &str, destination: &str)
        -> impl Future<Output = Result<(), LibraryPublisherError>> + Send;

    /// Deletes the library copy at `published`. Deleting one that doesn't
    /// exist succeeds.
    fn remove(&self, published: &str)
        -> impl Future<Output = Result<(), LibraryPublisherError>> + Send;

    /// Deletes the local audio at `audio`, a copy [`Self::upload`] has
    /// superseded. Deleting audio that doesn't exist succeeds.
    fn discard(&self, audio: &str)
        -> impl Future<Output = Result<(), LibraryPublisherError>> + Send;
}
```

Give each method an `# Errors` section (`LibraryPublisherError`). The
sentence about `publish` being a no-op "if `audio` already *is* that
library copy" stays true for `upload`; keep it.

**`ports/persistence.rs`** — add, modelled exactly on
`FinalizedAudioRepository` (error newtype, trait, `&T` forwarding impl):

```rust
#[error("library entry repository error: {0}")]
pub struct LibraryEntryRepositoryError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Persists [`LibraryEntry`], keyed by book: saving replaces the book's
/// previous entry.
pub trait LibraryEntryRepository {
    fn save(&self, entry: &LibraryEntry) -> impl Future<Output = Result<(), LibraryEntryRepositoryError>> + Send;
    fn get(&self, book: BookId) -> impl Future<Output = Result<Option<LibraryEntry>, LibraryEntryRepositoryError>> + Send;
    /// A no-op if the book has no entry.
    fn delete(&self, book: BookId) -> impl Future<Output = Result<(), LibraryEntryRepositoryError>> + Send;
}
```

**`testing.rs`**

- `InMemoryLibraryEntryRepository`: `Mutex<BTreeMap<BookId, LibraryEntry>>`,
  a `seed(entry)` helper, and the trait impl. No `fail_next`.
- `FakeLibraryPublisher`:
  - `publish` → `upload`; same behaviour and same returned handle
    (`"library://{author}/{title}"`). Rename the accessor `published()` →
    `uploaded()`. `fail_next` still fails the next `upload`.
  - `download(published)` returns `format!("fetched:{published}")`.
  - `retrieve` records `(published, destination)`; accessor `retrieved()`.
  - `remove` records the handle; accessor `removed()`.
  - `discard` unchanged.
  - Update the type's doc comment to describe all five.

### Step 3 — `app` use cases

**`jobs/publish_audiobook.rs`**

- `preflight`, `StartPublishAudiobook`, and `RunPublishAudiobook` each gain
  a generic `E: LibraryEntryRepository` and a field/argument `entries`,
  placed right after `series`. New constructor orders:
  - `StartPublishAudiobook::new(transcripts, audio, books, series, entries, jobs, queue, ids)`
  - `RunPublishAudiobook::new(transcripts, audio, books, series, entries, publisher, jobs)`

  Add `#[allow(clippy::too_many_arguments)]` to `Start…::new` if clippy
  asks; that is the one `allow` this plan permits.
- `preflight` fetches `entries.get(book.id())` and passes
  `entry.as_ref()` to `plan_publication`.
- Errors:
  - `PublishPreflightError` gains `Entries(#[from] LibraryEntryRepositoryError)`.
  - `RunPublishAudiobookError`: remove the `FinalizedAudio(FinalizedAudioError)`
    variant; add `Entries(#[from] LibraryEntryRepositoryError)`,
    `Entry(#[from] LibraryEntryError)`, and
    ```rust
    /// The transcript being replaced has no local home for its audio, so
    /// taking it out of the library would destroy the only copy.
    #[error("the audio of transcript {0} exists only in the library and can't be moved out of it")]
    PreviousAudioNotRestorable(TranscriptId),
    ```
- `run` and `publish` return `Result<Option<LibraryEntry>, …>`.
- `publish`, in full (this order is load-bearing):
  ```rust
  let plan = preflight(&self.transcripts, &self.audio, &self.books, &self.series,
                       &self.entries, params).await?;

  if advance_progress(&self.jobs, job_id, Progress::new(0, 1)?).await?.is_none() {
      return Ok(None);
  }

  let local = plan.audio().path().to_owned();

  if let Some(previous) = plan.replaces() {
      // Bring the previous transcript's audio home before its library
      // copy goes: it can't be rebuilt.
      if let Some(theirs) = self.audio.get(previous.transcript()).await? {
          if theirs.path() == previous.handle() {
              return Err(RunPublishAudiobookError::PreviousAudioNotRestorable(
                  previous.transcript(),
              ));
          }
          self.publisher.retrieve(previous.handle(), theirs.path()).await?;
      }
      // Record first, then remove: a crash in between leaves a stray
      // library file nothing points at, never a record of a missing file.
      self.entries.delete(previous.book()).await?;
      self.publisher.remove(previous.handle()).await?;
  }

  let handle = self.publisher.upload(&local, plan.location()).await?;

  // If cancelled now, the library copy stays: nothing records it, and
  // sending again overwrites the same destination.
  if advance_progress(&self.jobs, job_id, Progress::new(1, 1)?).await?.is_none() {
      return Ok(None);
  }

  // The transcript may have been finalized again mid-publish.
  let current = self.audio.get(params.transcript).await?;
  if !current.as_ref().is_some_and(|c| {
      c.revision() == plan.audio().revision() && c.path() == local
  }) {
      return Err(RunPublishAudiobookError::AudioChanged(params.transcript));
  }

  let entry = plan.entry_at(&handle)?;
  self.entries.save(&entry).await?;

  if local != handle {
      // Best-effort: a local copy that won't delete is only wasted disk.
      let _ = self.publisher.discard(&local).await;
  }
  Ok(Some(entry))
  ```
  `self.audio.save` is no longer called: the `FinalizedAudio` does not
  change when it is published.
- Rewrite the module doc and `run`'s doc to describe this: publishing
  moves the m4b into the library and records the book's `LibraryEntry`;
  replacing first returns the previous transcript's audio to its local
  path. Delete the "publishing again is idempotent" sentences.
- Doctests: add `replace: false` to both `PublishParams`, the entries
  repository to both constructors, and in `Run`'s doctest assert the
  returned entry (`entry.handle() == "library://Author/Title"`,
  `entry.holds(transcript_id)`), that `entries.get(book_id)` returns it,
  that the stored `FinalizedAudio` still has `path() == "local.m4b"`, and
  the existing `discarded()` line.
- Unit tests. `World` gains `entries: InMemoryLibraryEntryRepository`.
  Add a helper that seeds a second transcript of `w.book_id` with its own
  `FinalizedAudio` path (the `world` helper builds one transcript; lift its
  transcript construction into a small `fn transcript(id, book)`).
  - Replace `republishing_an_already_published_book_discards_nothing` with
    `publishing_the_transcript_already_in_the_library_is_refused`: seed an
    entry holding the transcript; `Start` returns
    `Preflight(Plan([AlreadyInLibrary]))` and persists no job.
  - `another_transcript_in_the_library_needs_replace`: entry holds
    transcript A; `Start` for B with `replace: false` returns
    `Plan([OtherInLibrary(A)])`.
  - `replacing_brings_the_previous_audio_home`: A (`"a.m4b"`) is in the
    library at `"library://Author/Title"`; run B (`"b.m4b"`) with
    `replace: true`. Assert `retrieved() == [("library://Author/Title",
    "a.m4b")]`, `removed() == ["library://Author/Title"]`, the stored entry
    holds B, `discarded() == ["b.m4b"]`, job `Succeeded`.
  - `a_failed_upload_while_replacing_leaves_the_previous_audio_local`:
    same setup, `publisher.fail_next()`. Assert `Publisher(_)` error, job
    `Failed`, `entries.get(book)` is `None`, `retrieved()` has A's pair,
    `discarded()` is empty.
  - `a_previous_transcript_without_a_local_home_is_never_removed`: A's
    `FinalizedAudio` path equals its entry's handle. Assert
    `PreviousAudioNotRestorable(A)`, `retrieved()` and `removed()` empty,
    the entry still holds A.
  - `publisher_failure_…`: replace the `is_published` assertion with
    `entries.get(book)` being `None`; keep the rest.
  - Keep the cancellation, run-time-preflight, and explicit-series tests,
    adjusted for the new constructors and `uploaded()`.

**`audit.rs`**

- `GetLibraryEntry<R: LibraryEntryRepository>`: `run(book) ->
  Result<Option<LibraryEntry>, LibraryEntryRepositoryError>`. Same shape as
  `GetFinalizedAudio`, with a short doctest.
- `LocateFinalizedAudio<T, F, E, P>` over `transcripts`, `audio`,
  `entries`, and `publisher: Option<P>`:
  ```rust
  /// Errors returned by [`LocateFinalizedAudio::run`].
  pub enum LocateFinalizedAudioError {
      /// The audio is in the library but no library is configured.
      #[error("the audio of transcript {0} is in the audiobook library, and no library is configured")]
      NoLibraryConfigured(TranscriptId),
      Transcripts(#[from] TranscriptRepositoryError),
      Audio(#[from] FinalizedAudioRepositoryError),
      Entries(#[from] LibraryEntryRepositoryError),
      Publisher(#[from] LibraryPublisherError),
  }

  /// Returns a handle this machine can read as a file for `transcript`'s
  /// finished audio, wherever it lives: the local m4b, or the library's
  /// copy through [`LibraryPublisher::download`]. `None` if the transcript
  /// has no finished audio.
  pub async fn run(&self, transcript: TranscriptId)
      -> Result<Option<String>, LocateFinalizedAudioError>
  {
      let Some(audio) = self.audio.get(transcript).await? else { return Ok(None) };
      let entry = match self.transcripts.get(transcript).await? {
          Some(t) => self.entries.get(t.book()).await?,
          None => None,
      };
      match entry.filter(|e| e.holds(transcript)) {
          None => Ok(Some(audio.path().to_owned())),
          Some(e) => {
              let publisher = self.publisher.as_ref()
                  .ok_or(LocateFinalizedAudioError::NoLibraryConfigured(transcript))?;
              Ok(Some(publisher.download(e.handle()).await?))
          }
      }
  }
  ```
  Doctest: the local case. Unit tests: in the library returns
  `"fetched:<handle>"` (the fake's `download`); in the library with
  `publisher: None::<&FakeLibraryPublisher>` returns `NoLibraryConfigured`;
  another transcript in the library returns this one's local path.
- `DeleteTranscript` gains a fifth repository, `entries: E`, last in
  `new`, and `DeleteTranscriptError::Entries`. Before the existing four
  deletes:
  ```rust
  if let Some(t) = self.transcripts.get(transcript).await? {
      if self.entries.get(t.book()).await?.is_some_and(|e| e.holds(transcript)) {
          self.entries.delete(t.book()).await?;
      }
  }
  ```
  The library's file is left where it is, like the m4b and clips already
  are; say so in the type's doc. Extend the doctest to seed an entry for
  the transcript and assert it is gone, and add a unit test that an entry
  held by a *different* transcript of the same book survives.

### Step 4 — `adapter-store`

- `store.rs`: add `CREATE TABLE IF NOT EXISTS library_entries (id TEXT
  PRIMARY KEY, data TEXT NOT NULL);` to `SCHEMA`.
- `library_entry.rs`: copy `finalized_audio.rs`'s shape. Table
  `library_entries`, row id = the book id, row `{ book: String,
  transcript: String, handle: String }`, `rebuild` via `LibraryEntry::new`.
- `lib.rs`: `mod library_entry;` and add `LibraryEntry` to the doc list.
- `finalized_audio.rs`: remove `published` from the row, the `From`, and
  `rebuild`. Replace the `#[cfg(test)]` test with one that a row carrying a
  leftover `"published":true` still loads, with its `path` intact (serde
  ignores the unknown field; this test pins that nobody adds
  `deny_unknown_fields`).
- `tests/finalized_audio.rs`: delete the test that calls
  `mark_published`.
- `tests/library_entry.rs`: against `SqliteStore::open_in_memory`: save
  and get; a second save for the same book with another transcript
  replaces the first; `delete` then `get` is `None`; `delete` of an absent
  book succeeds.

### Step 5 — `adapter-audiobookshelf`

In `src/lib.rs`:

- Rename `publish_inner` → `upload_inner` and the trait method to
  `upload`. Behaviour unchanged.
- Add error variants:
  ```rust
  /// The library has no file at the handle.
  #[error("no audio in the library at {path}")]
  LibraryCopyMissing { path: String },
  /// A handle to remove is not inside the library folder.
  #[error("refusing to remove {path}: it is not inside the library folder")]
  OutsideLibrary { path: String },
  ```
- `download`: `tokio::fs::metadata(published)`; a regular file returns
  `published.to_owned()`; not found or not a file is `LibraryCopyMissing`;
  any other error is `Io`. Nothing is copied.
- `retrieve(published, destination)`:
  1. If the two paths are equal, return `Ok(())`.
  2. Read the library copy's size; not found is `LibraryCopyMissing`.
  3. `create_dir_all` the destination's parent.
  4. Copy to `format!("{destination}.part")`, compare sizes
     (`SizeMismatch`, removing the partial), rename onto `destination`
     (removing the partial if the rename fails).

  Steps 2–4 are what `upload_inner` already does for its copy; factor the
  copy-verify-rename into one private async fn that both use, rather than
  duplicating it.
- `remove(published)`:
  1. `let root = std::path::absolute(&self.library_dir)?;` If
     `!Path::new(published).starts_with(&root)`, return `OutsideLibrary`.
     (Lexical check; handles are the absolute paths `upload` returned.)
  2. `remove_file`; not found is success.
  3. `let _ = tokio::fs::remove_dir(parent).await;` on the file's parent.
     `remove_dir` refuses a non-empty folder, which is the check: a book
     folder holding anything else is left alone.

  `remove` does **not** call the scan endpoint. It only ever runs just
  before an `upload`, whose scan covers it.
- Module doc: retitle "The two-phase move" section's references from
  `publish` to `upload`; under "Handles", add that `download` returns the
  library path itself because the folder is mounted here, and that
  `retrieve`/`remove` are how a replaced book leaves the library.

In `tests/publish.rs`: rename `.publish(` → `.upload(`, then add (none of
these mount a scan mock; no HTTP call is made):

- `download_returns_the_library_path_without_copying` and
  `download_of_a_missing_copy_fails`;
- `retrieve_copies_the_library_copy_home`: upload, then retrieve into
  `<temp>/back/again/book.m4b` (parents don't exist yet); bytes equal the
  source, the library copy is still there, `no_part_files` on both dirs;
- `retrieve_of_a_missing_copy_fails`;
- `remove_deletes_the_copy_and_its_empty_folder`: after upload, remove;
  the file and its book folder are gone; removing again succeeds;
- `remove_leaves_a_folder_that_holds_something_else`: drop a
  `cover.jpg` beside the m4b first; the m4b goes, the folder and cover
  stay;
- `remove_refuses_a_path_outside_the_library`: `f.source` is refused and
  still exists.

`tests/live.rs`: change the one `.publish(` call to `.upload(`. Nothing
else. It is `#[ignore]`d/opt-in as before; do not run it.

### Step 6 — `adapter-http`

**`dynports.rs`**

- `DynStore`: add `save_library_entry`, `get_library_entry(book)`,
  `delete_library_entry(book)`; add `+ LibraryEntryRepository` to the
  blanket impl's bounds; implement `LibraryEntryRepository for
  StoreHandle`. Update the comments that say "eleven" to "twelve".
- `DynLibraryPublisher`: `upload_to_library`, `download_from_library`,
  `retrieve_from_library`, `remove_from_library`, `discard_audio`, with
  the blanket impl and `LibraryPublisherHandle` forwarding all five.

**`state.rs`**: add `+ LibraryEntryRepository` to `AppState::new`'s `St`
bound and import it. Nothing else changes; `SqliteStore` satisfies it.

**`routes/jobs.rs`**

- `CreateJobRequest::PublishAudiobook` gains `#[serde(default)] replace: bool`,
  passed into `PublishParams`.
- Both constructors get one more `state.store.clone()` in the `entries`
  position (Step 3's orders).
- `From<PublishPreflightError>`: `Entries(_)` joins the `internal` arm.
- The spawned task's `Ok(Some(_))` arm is unchanged.

**`routes/audit.rs`**

- DTO:
  ```rust
  /// Where the book's audio stands in the audiobook library, from this
  /// transcript's point of view.
  #[derive(Serialize)]
  #[serde(tag = "state", rename_all = "snake_case")]
  pub enum LibraryStateDto {
      NotInLibrary,
      InLibrary,
      /// Another transcript of the same book is the one in the library.
      OtherTranscript { transcript: String },
  }

  pub struct FinalizedAudioDto {
      pub transcript: String,
      pub revision: u64,
      pub path: String,
      pub library: LibraryStateDto,
      #[serde(rename = "_links")]
      pub links: Links,
  }
  ```
  `published` is removed. The `publish` link is present when a publisher
  is configured **and** the state is not `InLibrary`.
- `get_finalized_audio`: after loading the audio, load the transcript
  (`GetTranscript`), then `GetLibraryEntry::new(state.store.clone())
  .run(t.book())`; a missing transcript means no entry. Map: no entry →
  `NotInLibrary`; `entry.holds(id)` → `InLibrary`; otherwise
  `OtherTranscript { transcript: entry.transcript().to_string() }`.
- `get_finalized_audio_file`: replace the `GetFinalizedAudio` call with
  ```rust
  let handle = LocateFinalizedAudio::new(
      state.store.clone(), state.store.clone(), state.store.clone(),
      state.publisher.clone(),
  )
  .run(id)
  .await?
  .ok_or_else(|| ApiError::not_found(format!("transcript {id} has no finalized audio yet")))?;
  ```
  and serve `&handle`. Add `impl From<LocateFinalizedAudioError> for
  ApiError`: `NoLibraryConfigured` → `ApiError::conflict`, the rest →
  `internal`. The title lookup and `Content-Disposition` code stay as
  they are. Update `serve_audio_file`'s and the route's doc comments: the
  handle may be the library's copy.
- `delete_transcript`: pass a fifth `state.store.clone()`.

### Step 7 — `bin/tests/http_smoke.rs`

In `extract_generate_and_finalize_an_epub_over_http`. Lift "generate
narrator-only, then finalize, return the transcript id" into a local async
helper so it can run twice; the first run keeps its regenerate step.

1. After the first finalize: `audio["library"]["state"] ==
   "not_in_library"`, the `publish` link is present, and `"published"` is
   absent from the JSON.
2. Publish (no `replace`). Then for transcript A:
   - `library.state == "in_library"`, and no `publish` link;
   - `audio["path"]` is still `local_m4b`, and that file no longer exists;
   - exactly one `HTTP Smoke Test Book.m4b` exists under
     `temp/library` (walk the directory; add a small recursive helper);
   - `GET /transcripts/{A}/audio/file` is 200, and the `bytes=4-11`
     `Range` request still returns `b"ftypM4A "` (now served from the
     library).
3. Publishing A again is **400** (replaces the old "idempotent" block).
4. Generate and finalize transcript B of the same book. Its audio has
   `library == {"state":"other_transcript","transcript": A}` and a
   `publish` link.
5. Publish B without `replace`: 400. With `"replace": true`: succeeds.
   Then:
   - B: `in_library`; B's local m4b is gone;
   - A: `other_transcript` → B, `publish` link present, A's `local_m4b`
     exists again, and `GET /transcripts/{A}/audio/file` is 200;
   - still exactly one `HTTP Smoke Test Book.m4b` under `temp/library`.
6. `DELETE /transcripts/{B}` is 204; A's audio is then `not_in_library`.
7. Keep the unknown-transcript (404) and unknown-series (400) checks.

The mock's scan expectation stays `.expect(2)`: one per successful upload.

### Step 8 — `web`

Read `docs/ui-styleguide.md` first. `web/` is its own Cargo package
(edition 2021); the root checks don't cover it.

**`api/audit.rs`**

```rust
/// Mirrors `adapter_http`'s `LibraryStateDto`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LibraryState {
    /// Also what a backend older than this field reports.
    #[default]
    NotInLibrary,
    InLibrary,
    OtherTranscript { transcript: String },
}

pub struct FinalizedAudio {
    pub revision: u64,
    #[serde(default)]
    pub library: LibraryState,
    #[serde(default, rename = "_links")]
    pub links: Vec<Link>,
}
```

Remove `published` and `path` (nothing displays the path any more; a
field nobody reads is a `dead_code` warning). Keep `can_publish()`.

**`api/jobs.rs`**: `CreateJob::PublishAudiobook` gains `replace: bool`,
serialized always.

**`components/vocab.rs`**: delete `PublishedBadge`; add

```rust
/// Where a book's audio stands in the audiobook library, seen from one
/// transcript. `NotInLibrary` renders nothing: the "Send to library"
/// action is that state's indicator, and each state gets exactly one.
#[component]
pub fn LibraryBadge(library: LibraryState) -> impl IntoView {
    match library {
        LibraryState::NotInLibrary => ().into_any(),
        LibraryState::InLibrary => {
            badge_maybe_glyph(Tone::Success, Some(Glyph::Check), "In library".to_string())
        }
        LibraryState::OtherTranscript { transcript } => view! {
            <a class=Tone::Info.badge_class() href=format!("/transcripts/{transcript}")>
                <Icon glyph=Glyph::ArrowRight size=IconSize::Sm />
                "Other version in library"
            </a>
        }
        .into_any(),
    }
}
```

A plain `<a>` is right: the router intercepts in-app anchor clicks.
Import `Icon`/`IconSize` from `super::icon` and `LibraryState` from the
API module. In `components/mod.rs`, swap `PublishedBadge` for
`LibraryBadge` in the `pub use`.

**`style.css`**: directly after the `.badge-danger` rule, add exactly:

```css
/* A badge that links to related state elsewhere ("Other version in
   library"). Info is the only tone a link badge takes. It keeps the badge
   color instead of the link accent; the arrow glyph and the hover
   underline carry "this goes somewhere". */
a.badge-info {
  text-decoration: none;
}

a.badge-info:hover {
  color: var(--info);
  text-decoration: underline;
}
```

**`pages/audit.rs`** — the "Finalized audio" panel only.

- `run_publish` takes the flag: `let run_publish = move |replace: bool| {
  … CreateJob::PublishAudiobook { transcript: id, series, replace } … }`.
  Its body is otherwise unchanged. It captures only `Copy` things, so it
  can be called from two buttons as `on:click=move |_| run_publish(true)`.
- Header `.cluster`, replacing everything after `<FinalizedBadge … />`:
  ```rust
  {move || {
      finalized.get().map(|f| {
          // Offered only for a current m4b and a configured library.
          let offered = (f.can_publish() && f.revision == revision)
              || publish_pending.get();
          let needs_series = move || {
              book_series.with(Vec::len) >= 2 && publish_series.with(String::is_empty)
          };
          let action = move |replace: bool| {
              let (label, busy, glyph, title) = if replace {
                  ("Replace", "Replacing…", Glyph::Refresh,
                   "Puts this version in the library and moves the other one back here.")
              } else {
                  ("Send to library", "Sending…", Glyph::Upload,
                   "Moves the m4b into your audiobook library.")
              };
              view! {
                  <button
                      class="btn btn-sm"
                      title=title
                      on:click=move |_| run_publish(replace)
                      disabled=move || publish_pending.get() || needs_series()
                  >
                      {move || if publish_pending.get() {
                          view! { <Icon glyph=Glyph::Spinner size=IconSize::Sm /> {busy} }.into_any()
                      } else {
                          view! { <Icon glyph=glyph size=IconSize::Sm /> {label} }.into_any()
                      }}
                  </button>
              }
          };
          let library = match f.library.clone() {
              LibraryState::InLibrary => {
                  view! { <LibraryBadge library=LibraryState::InLibrary /> }.into_any()
              }
              LibraryState::NotInLibrary => offered.then(|| action(false)).into_any(),
              other @ LibraryState::OtherTranscript { .. } => view! {
                  <LibraryBadge library=other />
                  {offered.then(|| action(true))}
              }
              .into_any(),
          };
          view! {
              {library}
              <a
                  class="btn btn-icon btn-sm"
                  href=finalized_audio_url(&transcript_id())
                  download=""
                  aria-label="Download m4b"
              >
                  <Icon glyph=Glyph::Download size=IconSize::Sm />
              </a>
          }
      })
  }}
  ```
  The `match` is the point of revision 1: three arms, one indicator each.
  Don't add a fallback arm. The play button and its `.btn-group` wrapper
  are gone.
- Panel body: delete the whole `finalized.get().and_then(|f| { if
  f.published { … } else if … })` block (the "In your Audiobookshelf
  library at" hint, the explanatory hint, and the body button). In its
  place keep **only** the series picker, shown when it is needed:
  ```rust
  {move || {
      let needed = book_series.with(Vec::len) >= 2
          && finalized.get().is_some_and(|f| {
              f.library != LibraryState::InLibrary
                  && f.can_publish()
                  && f.revision == revision
          });
      needed.then(|| view! { <label> … the existing "Series folder" select … </label> })
  }}
  ```
  Move the existing `<label>…<select>…</label>` markup there unchanged.
  The header button stays disabled until a series is chosen. A book in
  several series is rare, and a `<select>` does not belong in a header;
  this is the one piece of the library control left in the body.
- Keep the publish `ProgressBar` (`<Show when=publish_pending>`) and the
  `publish_status` alert below it, unchanged.
- Whole-file playback is gone, so the sticky player only ever plays
  clips, and a finalized transcript has none: wrap the `.player-bar` div
  in `(!is_final).then(|| view! { … })`. Update the `now_playing` comment
  to say it holds a segment clip's URL.
- Imports: drop `PublishedBadge`, add `LibraryBadge` and `LibraryState`.
- **Do not touch** the finalize button, its hints, its progress bar, or
  its `Tone::Info` alert.

**`pages/styleguide.rs`**

- `StatusVocabulary` rows: replace the three `"Library"` rows with
  ```rust
  ("Library", "this transcript in library", "Success", "Check", "In library"),
  ("Library", "another transcript of the book in library", "Info", "ArrowRight",
   "Other version in library (a link) + Replace action"),
  ("Library", "nothing of the book in library", "—", "—",
   "no badge (Send to library action)"),
  ```
- Remove the two `<PublishedBadge … />` from the "Without glyphs"
  cluster. After that cluster add a `<h3 class="sg-group">"Library"</h3>`
  and a `.cluster` with `<LibraryBadge library=LibraryState::InLibrary />`
  and `<LibraryBadge library=LibraryState::OtherTranscript { transcript:
  "00000000-0000-0000-0000-000000000000".to_string() } />`.

### Step 9 — docs

**`docs/ui-styleguide.md`**

- §6 table: replace the three `Library` rows with the three above.
- Replace the sentence "Like an unreviewed segment, no library configured
  means no badge…" with: "The Library concept has no 'not in library'
  badge: the 'Send to library' action is that state's indicator, and each
  library state has exactly one. 'Other version in library' is the one
  badge that is a link (`a.badge-info`); it goes to the audit page of the
  transcript that is in the library."
- §11's `audit.rs` row: replace everything from "`PublishedBadge` and" to
  the end of the cell with "`LibraryBadge` and the 'Send to library' /
  'Replace' action in the Finalized audio panel header (series picker in
  the body only when the book is in several series); download only, no
  whole-file playback".
- Where the guide lists the vocab components (near "`JobBadge`,
  `ReviewBadge`, `AnalysisBadge`, `FinalizedBadge`"), add `LibraryBadge`.

**`docs/architecture.md`**

- Decisions, "The audiobook library is the permanent home…": replace the
  three sentences from "`FinalizedAudio` records a `published` flag" to
  "…offers 'Send to library' from it." with "Which transcript is in the
  library is recorded per book; see 'One library entry per book' below."
  In its Details list, delete the "Publishing again is idempotent" bullet,
  and in the first bullet change "`publish` (copy, verify, rename,
  rescan…)" to name the five methods of Step 2.
- Add a new Decisions entry at the end, **"One library entry per book;
  replacing swaps which transcript holds it."** Cover, in prose:
  `LibraryEntry { book, transcript, handle }` and why it is per book (the
  shared destination, the silent overwrite it fixes); `FinalizedAudio`
  lost `published` and its `path` is now permanent (the local home, absent
  while in the library); the replace sequence and its ordering (retrieve,
  delete the entry, remove, upload, save the entry, discard) with the
  crash reasoning; `replace` is explicit and both "already in library" and
  "another is in library" are preflight problems; `LibraryPublisher`'s
  five methods; `download` returns a locally readable handle, not bytes or
  a stream, and why; `GET /transcripts/{id}/audio/file` resolves through
  `LocateFinalizedAudio`, and answers 409 if the audio is in the library
  but `bin` has no library configured; `DeleteTranscript` clears the entry
  but leaves the library file; the UI's one-indicator-per-state rule and
  the removal of whole-file playback.
- Domain model: after the "Finalized audio" paragraph add a short
  **Library entry** **[done]** paragraph.
- Ports: add `LibraryEntry` to the repositories list.
- Open question #7: append "It also leaves the library's copy when the
  deleted transcript was the one in the library."

## Acceptance checks

The root `/check` suite is implied (`cargo fmt --all`, `cargo clippy
--workspace --all-targets` with zero warnings, `cargo test --workspace`,
`python3 -I scripts/check-deps.py`). If the user's dev server holds
`target/debug/bin.exe`, run `bin`'s tests with `CARGO_TARGET_DIR` set to
`C:/Users/RVANVO~1/AppData/Local/Temp/claude/fe5b0da8a434009a/46ce457b-af70-4403-ac0c-7add00fe284e/scratchpad/target`.
Never kill a user process. Beyond the suite:

1. `grep -rnE "mark_published|is_published|PublishedBadge|into_parts" crates web/src`
   finds nothing. `grep -rn "published" web/src` finds nothing.
2. `cargo test -p domain publication` and `cargo test -p domain --doc`
   pass, including the three new `plan_publication` tests.
3. `cargo test -p app publish_audiobook` and `cargo test -p app audit`
   pass, including every test named in Step 3.
4. `cargo test -p adapter-store` passes, including `tests/library_entry.rs`
   and the leftover-`published` row test.
5. `cargo test -p adapter-audiobookshelf --test publish` passes, including
   the seven new cases. `tests/live.rs` compiles; it is not run.
6. `cargo test -p bin --test http_smoke` passes 2/2 with Step 7's
   assertions.
7. **Web**, from `web/`, with the target dir under the scratchpad
   (`…/scratchpad/target-web`) so the user's `trunk serve` is undisturbed:
   - `cargo fmt --check` clean;
   - `cargo clippy --target wasm32-unknown-unknown`: zero warnings;
   - `trunk build --dist <scratchpad>/web-dist` succeeds.
8. `grep -n 'style=' web/src/pages/audit.rs` finds nothing. `git diff
   web/style.css` shows only the two `a.badge-info` rules added.
9. **Visual check: done by the verifier, not the implementer.** Needs the
   user's dev stack restarted on the new `bin`, with the test library from
   `.env`. Check in both themes: the three header states on a book with
   two finalized transcripts (send, in library, other version + Replace);
   the link badge navigates to the other transcript's audit page; no play
   button and no player bar on a finalized transcript; download works for
   a transcript in the library and for one that is not; `/styleguide`
   shows the new rows and both badges; with no library configured, a
   finalized transcript shows only the "Finalized" badge and download.

## Out of scope

- **Per-segment playback from the m4b** (playing a fixed time window of the
  finished file, segment by segment inside the chapter blocks). The user
  wants this in a later plan. Build nothing toward it here: no time-window
  parameters, no player changes beyond hiding the bar when there are no
  clips.
- A REST-based library adapter, looking up Audiobookshelf's library item
  id, or any new Audiobookshelf endpoint.
- A migration for previously published rows (none exist; see Context).
- `book_detail.rs`: no library badge or action there.
- Removing a book from the library without replacing it ("unpublish").
- Cleaning up the library file when a transcript is deleted, or sweeping
  orphaned files (open questions #1 and #7).
- Re-finalizing a transcript that is in the library. Finalized transcripts
  can't be finalized again, so this only concerns transcripts from before
  that rule; none are left in the dev database. Don't touch
  `RunFinalizeAudiobook`.
- Byte-level progress for the copy.

## Risks / notes for the implementer

- **The order inside `publish` is the design.** Retrieve before anything
  is deleted; delete the entry before removing the library file; save the
  new entry before discarding the local copy. If a test seems to need a
  different order, the test is wrong.
- **`PreviousAudioNotRestorable` must fire before `retrieve`.** It protects
  a leftover plan-008 row whose `path` is the library file itself. The
  adapter's `retrieve` treats equal paths as a no-op, so without the guard
  the following `remove` would delete the only copy.
- **Removing `into_parts` and adding parameters** breaks a known set of
  call sites: `publication.rs`'s own doctest and tests,
  `publish_audiobook.rs`, `routes/jobs.rs`, `routes/audit.rs`. The compiler
  lists them. Don't keep `into_parts` or add a second constructor to avoid
  the edits.
- **Path equality on Windows.** `upload` returns
  `std::path::absolute(..)` paths and `remove`'s `starts_with` check is
  lexical against the same `absolute(library_dir)`. Don't `canonicalize`
  either side: on a mapped drive it rewrites to `\\?\UNC\…` and the
  comparison fails (this is already noted in the adapter's module doc).
- **`tokio::fs::rename` onto an existing file** replaces it on Windows and
  Unix. `retrieve` relies on that when the destination already exists from
  an interrupted earlier attempt.
- **`DynStore`'s blanket impl** needs the new bound in three places that
  must agree: the `impl<T> DynStore for T where …`, `AppState::new`'s
  `St`, and the trait itself. A missing one shows up as "the trait bound
  `SqliteStore: DynStore` is not satisfied" in `bin`, far from the cause.
- **Leptos closures.** `run_publish` must stay `Copy` (it is called from
  the `action` closure, which is itself called in two `match` arms). If
  the compiler says it is moved, something non-`Copy` was captured; clone
  that value inside the closure instead of restructuring. `f` is not
  `Copy`: compute `offered` and clone `f.library` before the `view!`.
- **`().into_any()`** is how an empty view is spelled in Leptos 0.8 for
  the `NotInLibrary` arm. `offered.then(…).into_any()` works because
  `Option<impl IntoView>` is a view.
- **Internally tagged serde enums** (`tag = "state"`): the unit variants
  serialize as `{"state":"in_library"}`. The web enum must use the same
  `tag` and `rename_all`. A mismatch does not fall back to the
  `NotInLibrary` default (that only covers a missing field); it fails
  deserialization of the whole audio response, which the page shows as an
  error banner. If that banner appears, compare the two enums first.
- **Web clippy is default lints, zero warnings, no `#[allow]`.** Removing
  `path` from the web `FinalizedAudio` is what keeps `dead_code` quiet.
- **Don't run `trunk serve`, and don't use ports 3000 or 8080.** The
  user's dev stack is on them. If `trunk build` fails with a wasm-bindgen
  version mismatch, report it; don't change `web/Cargo.toml`.
- **No Audiobookshelf server is contacted** by anything in this plan
  except the `wiremock` stand-ins. Don't run `tests/live.rs`, don't read or
  print the `TEST_AUDIOBOOKSHELF_*` variables, and never use
  192.168.0.206.
- If something in this plan turns out not to match the code, stop and
  report the mismatch rather than improvising around it.

## Routing log

- **Implementer:** the `plan-implementer` agent (cheaper model), one
  dispatch, ~37 minutes, 105 tool calls.
- **Round-trips:** 0. No hand-fixes.
- **Diff audit.** Compared against a tree snapshot taken just before
  dispatch (the working tree already held earlier uncommitted work). 30
  files changed, all on the files table. `web/style.css` gained only the
  two `a.badge-info` rules; the `.stack > .btn` fix is untouched. No change
  to `book_detail.rs`, `bin/src/main.rs`, `xtask/`, `CLAUDE.md`,
  `adapter-media`, the finalize use case or its UI. No new dependency edge
  or crate; `check-deps.py` passes.
- **Load-bearing behaviour, checked by reading the code:**
  - **Domain:** `FinalizedAudio` has no published state left.
    `plan_publication` reports `AlreadyInLibrary` and `OtherInLibrary`
    between the audio and series problems, and only yields `replaces()`
    when `replace` was asked for.
  - **`RunPublishAudiobook::publish`** runs in the plan's order: the
    `PreviousAudioNotRestorable` guard, `retrieve`, delete the entry,
    `remove`, `upload`, the `AudioChanged` check, save the entry,
    `discard`. `FinalizedAudio` is never saved.
  - **Adapter:** `download` copies nothing; `retrieve` shares one
    copy-verify-rename helper with `upload`; `remove` refuses a path
    outside the library folder, tolerates a missing file, and only removes
    an empty book folder. No scan call was added.
  - **HTTP:** the `library` state is derived from the book's entry; the
    `publish` link is withheld when this transcript is in the library; the
    file route resolves through `LocateFinalizedAudio` and maps
    `NoLibraryConfigured` to 409.
  - **UI:** the header `match` has three arms and no fallback, one
    indicator each; the play button and the body block are gone; the
    series picker is the only library control left in the body; the player
    bar is hidden on a finalized transcript.
- **Deviations (accepted):**
  - `http_smoke.rs`: the first transcript's generate/finalize flow stayed
    inline; the new helper is used for the second transcript only.
  - `DeleteTranscript::run` uses a let-chain where the plan sketched nested
    `if`s (clippy's `collapsible_if`); same behaviour.
  - `#[allow(clippy::too_many_arguments)]` on `StartPublishAudiobook::new`,
    as the plan permitted. No other `allow` added.
- **Check suite, re-run independently** (scratch `CARGO_TARGET_DIR`; the
  user's `bin.exe` is running):
  - `cargo fmt --all -- --check` clean.
  - `cargo clippy --workspace --all-targets` zero warnings (only the
    upstream `esaxx-rs` note).
  - `cargo test --workspace` 309 passed, 0 failed, 1 ignored (`live.rs`).
  - `check-deps.py` "dependency direction OK".
- **Acceptance checks:**
  - 1 (greps empty), 2-6 (covered by the full test run), 7 (web
    `cargo fmt --check` clean, wasm clippy zero warnings, `trunk build` to
    a scratch `--dist` succeeded), and 8 (no `style=` in `audit.rs`) all
    passed on the verifier's own run.
  - **9 (visual): not done.** It needs the user's dev stack restarted on
    the new `bin`; the running one predates this change.
