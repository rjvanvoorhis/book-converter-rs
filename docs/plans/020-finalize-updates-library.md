# Plan 020 — Finalizing updates the library copy; link a book to its library work; no finalize before new chapters are narrated

Status: ready for implementation. Planned by: strong-model session,
2026-11-30, after the user tried plan 017/018's append flow on War Games.

## Context / why

Three problems the user hit while appending Chapter 49 to War Games:

1. **Finalizing a book that is in the library takes it out of the library**
   (plan 017's third decision), and the audit page says so in a notice:
   "Finalizing copies it back here first and takes the old version out of
   the library. Send it to the library again afterwards." The user found
   this unintuitive and chose (2026-11-30): **finalizing updates the library
   copy, in the same job**. One button, "Finalize and update library".
   This supersedes 017's third decision.
2. **The audit page offers Finalize before the new chapter is narrated.**
   After an update that trims chapters, the transcript is still
   `finalized: true` but its m4b is stale (revision moved), so plan 018's
   `!is_final || m4b_stale()` offers Finalize while the book has chapters
   the transcript doesn't cover. The user: "We shouldn't finalize before we
   do that." Finalize must not be offered while the book has chapters the
   transcript hasn't narrated.
3. **A book can't be linked to its library work.** Library links are only
   created by importing (architecture.md open question #9, first bullet).
   War Games was uploaded, not imported, so it has no link. Its ebook is in
   production Audiobookshelf as item `aaa49906-…` at
   `Lovely_Elbow_Leech/All's Fair/Vol 2 - War Games` (no audio, so it is in
   `GET /library/ebooks`), while its audio sits in a separate item
   `Lovely_Elbow_Leech/War Games`. The user just created an "All's Fair"
   series in Forge holding only War Games (Vol 1, "War Crimes", isn't in
   Forge), so without a link a republish would file it under
   `All's Fair/Vol 1 - War Games/`: wrong. With a link, `plan_publication`
   returns `Placement::Existing` and the audio lands in the ebook's folder.
   A direct database write was refused by the session's permission check,
   so the link needs a real action.

### Facts the implementer must not rediscover

- `RunFinalizeAudiobook::finalize` (`crates/app/src/use_cases/jobs/finalize_audiobook.rs`,
  ~lines 399–554): when the transcript's audio is in the library
  (`in_library = Some(entry)`), it `retrieve`s the library copy to
  `audio.path()` before appending; after saving it ends with
  `entries.delete(book)` then best-effort `publisher.remove(handle)`.
  That tail is what this plan replaces.
- `plan_publication(params, transcript, finalized, book, all_series, entry,
  link)` (domain) gives a `PublishPlan` with `placement()` and
  `entry_at(handle)`. Passing `entry = None` is how to plan a placement for
  a transcript whose own entry we are deliberately replacing (with the
  entry present it reports `AlreadyInLibrary`). `PublishParams { transcript,
  series: None, replace: false }`. With a link, series is ignored.
- `RunPublishAudiobook::publish` (`publish_audiobook.rs` ~484–559) is the
  ordering to copy: delete entry → `remove` old library copy → `upload` →
  save new entry → `discard` local copy if `local != handle`. Removing
  before uploading matters: `upload`'s rescan then sees both the removal and
  the new file (the library folder is a network mount; ABS only notices
  through a scan). `AudiobookshelfLibrary::remove` deletes the file and then
  its folder if empty. `upload` waits for the scan to list the audio.
- `LibraryEntryRepository` already has `save_link`/`get_link`/`list_links`
  (`crates/app/src/ports/persistence.rs`), implemented by `SqliteStore`
  and `InMemoryLibraryEntryRepository`. `domain::publication::LibraryLink::new(book, work)`
  validates. No new port and no new repository method is needed.
- `GET /books` items already carry `library_work` (`routes/library.rs`
  `BookSummaryDto`). `GET /library/ebooks` lists the library's ebooks with
  no audio (`web/src/api/library_ebooks.rs` `list_library_ebooks`, `None`
  when no library is configured → 409).
- Web: `web/src/api/library.rs` `list_chapter_titles(book)` fetches
  `GET /books/{id}/chapters` (index + title only, cheap). The audit page's
  finalize block is `web/src/pages/audit.rs` ~535–580.
- Smoke test `update_extend_and_append_over_http`
  (`crates/bin/tests/http_smoke.rs` ~1354) currently asserts step 5's
  finalize leaves the book `not_in_library`, then step 6 publishes again.
  `mount_abs(&abs, true, 2)` expects exactly 2 scans.

## Files to touch (and nothing else)

| Path | Layer | Change |
|---|---|---|
| `crates/app/src/use_cases/jobs/finalize_audiobook.rs` | app | update the library copy after appending; new generic `S: SeriesRepository`; new error variant; tests |
| `crates/app/src/use_cases/library.rs` | app | `LinkLibraryWork`, `GetLibraryLink` use cases with doctests |
| `crates/adapter-http/src/routes/jobs.rs` | adapter-http | pass the store as series repo to `RunFinalizeAudiobook::new` |
| `crates/adapter-http/src/routes/library.rs` | adapter-http | `GET`/`PUT /books/{id}/library-link` handlers + DTOs |
| `crates/adapter-http/src/lib.rs` | adapter-http | register the route |
| `crates/bin/tests/smoke.rs` | bin tests | `RunFinalizeAudiobook::new` call only |
| `crates/bin/tests/http_smoke.rs` | bin tests | step 5/6 of `update_extend_and_append_over_http`; link route check |
| `web/src/api/library.rs` | web | `get_library_link`, `set_library_link` |
| `web/src/pages/book_detail.rs` | web | library-work link control in the Extract panel |
| `web/src/pages/audit.rs` | web | no finalize while chapters are un-narrated; library wording |
| `docs/architecture.md` | docs | amend 017's entry; new Decisions bullet; open question #9 |
| `docs/ui-styleguide.md` | docs | §11 rows for the two pages |

**Must NOT be modified:** `crates/domain/**` (no domain change is needed),
`crates/app/src/ports/**`, `crates/app/src/testing.rs`, any adapter other
than `adapter-http`, `web/style.css`, `web/Cargo.toml`, every `Cargo.toml`.
No new port, no new dependency edge, no new crate. If a step seems to need
one, stop and report.

## Steps

### Step 1 — app: finalize updates the library copy

`RunFinalizeAudiobook` gains a series repository generic `S:
SeriesRepository` (placed after `E` in the type parameters; `new` takes
`series: S` right after `entries`). Update all call sites: the 11 in this
file's tests/doctests, `adapter-http/src/routes/jobs.rs` (pass
`state.store.clone()`; `DynStore` already implements `SeriesRepository`),
and `bin/tests/smoke.rs` (pass `&store`).

Replace the tail of `finalize` (from `if let Some(entry) = in_library {`)
with this, run **after** the transcript is marked finalized and saved and
the tail clips are deleted, as now:

```rust
if let Some(entry) = in_library {
    // Plan where the updated audio goes, ignoring the entry we are
    // replacing (with it, plan_publication reports AlreadyInLibrary).
    let all_series = self.series.list().await?;
    let link = self.entries.get_link(book.id()).await?;
    let params = PublishParams { transcript: transcript_id, series: None, replace: false };
    let plan = plan_publication(&params, &current, Some(&finalized), &book, &all_series, None, link.as_ref());
    // Record first, then remove, then upload: the same order as RunPublishAudiobook.
    self.entries.delete(entry.book()).await?;
    let publisher = self.publisher.as_ref().expect("in_library implies a publisher");  // see note
    let _ = publisher.remove(entry.handle()).await;
    let republished = match plan {
        Ok(plan) => match publisher.upload(finalized.path(), plan.placement()).await {
            Ok(handle) => Ok((plan, handle)),
            Err(e) => Err(e.to_string()),
        },
        Err(problems) => Err(join_problems(&problems)),
    };
    match republished {
        Ok((plan, handle)) => {
            self.entries.save(&plan.entry_at(&handle)?).await?;
            if finalized.path() != handle {
                let _ = publisher.discard(finalized.path()).await;
            }
        }
        Err(reason) => return Err(RunFinalizeAudiobookError::LibraryNotUpdated(transcript_id, reason)),
    }
}
```

Notes:
- Don't use `expect`: `in_library` is only `Some` when `self.publisher` was
  `Some` (the `NoLibraryConfigured` check earlier), so restructure to keep
  the publisher reference from that earlier block (e.g. store
  `in_library: Option<(LibraryEntry, &P)>`). No `unwrap`/`expect` outside
  tests (CLAUDE.md).
- `join_problems` is `super::join_problems` (already used by
  `PublishPreflightError::Plan`). Check its signature before calling.
- New variant:
  ```rust
  /// The new chapters were appended and the m4b is complete on local disk,
  /// but putting it back in the library failed. The old library copy is
  /// already gone; "Send to library" retries.
  #[error("the audiobook was finalized and is on local disk, but the library could not be updated ({1}); send it to the library again")]
  LibraryNotUpdated(TranscriptId, String),
  ```
  This fails the job (the `Run*` shape already does that for any `Err`).
  The transcript, its `FinalizedAudio` and the local m4b are already saved
  by then, so nothing is lost; the book reads `not_in_library` and the UI's
  existing "Send to library" is the retry.
- Progress: when the audio was in the library, `total` is segments + 2
  (one more unit for the library update), and the last tick happens after
  the upload. Decide `in_library` before computing `total` — that means
  moving the entry lookup (not the `retrieve`) above the first
  `advance_progress`. Otherwise keep the current counting.
- `retrieve` stays as it is (the base for the append must be local).
- Finalize still never calls `present`.
- Update the use case's doc comment and the doc for the `retrieve` path.

Tests (`#[cfg(test)]` in this file, using the existing fixture with
`FakeLibraryPublisher`):
- `finalizing_audio_in_the_library_puts_the_update_back`: entry present →
  after the run the entry exists with the publisher's upload handle and the
  same transcript; `retrieved()` has the old handle; `removed()` has the old
  handle; the upload happened after the remove (check the fake's call order
  if it records one; otherwise assert both lists); the local path was
  `discarded()`; job `Succeeded`.
- `a_failed_library_update_leaves_the_audio_local_and_fails_the_job`: make
  the fake's upload fail (use whatever failure switch `FakeLibraryPublisher`
  already has; if none exists for upload, stop and report — `testing.rs` is
  off-limits) → job `Failed` with `LibraryNotUpdated`, no entry, transcript
  finalized, `FinalizedAudio` saved, nothing discarded.
- Adjust the existing bring-home test (the one asserting `removed() ==
  ["library://x"]` and no entry afterwards) to the new end state.
- `a_linked_book_is_put_back_into_its_library_work`: seed a link → the
  upload's placement is `Placement::Existing { work, .. }` (assert via the
  fake's recorded uploads if it records placements; otherwise assert the
  handle the fake derives for a linked book, as
  `a_linked_book_is_uploaded_into_its_library_work` in
  `publish_audiobook.rs` does).

### Step 2 — app: link a book to a library work

In `crates/app/src/use_cases/library.rs`:

```rust
/// Records that `book` is the same work as `work` in the audiobook library,
/// so publishing puts its audio beside what the library already holds.
/// Replaces any earlier link.
pub struct LinkLibraryWork<B, E> { books: B, entries: E }
impl<B: BookRepository, E: LibraryEntryRepository> LinkLibraryWork<B, E> {
    pub const fn new(books: B, entries: E) -> Self;
    /// # Errors
    /// `BookNotFound`, an invalid (empty) `work` (`LibraryLinkError` from
    /// `LibraryLink::new`), or a repository failure.
    pub async fn run(&self, book: BookId, work: &str) -> Result<LibraryLink, LinkLibraryWorkError>;
}

/// The library work `book` is linked to, if any.
pub struct GetLibraryLink<E> { entries: E }
impl<E: LibraryEntryRepository> GetLibraryLink<E> {
    pub const fn new(entries: E) -> Self;
    pub async fn run(&self, book: BookId) -> Result<Option<LibraryLink>, LibraryEntryRepositoryError>;
}
```

`LinkLibraryWorkError` is a `thiserror` enum: `BookNotFound(BookId)`,
`Link(#[from] <LibraryLink::new's error type>)`, `Books(#[from]
BookRepositoryError)`, `Entries(#[from] LibraryEntryRepositoryError)`.
Check `domain::publication` for the link error type's real name.

Doctests (the repo's test style, `?` + `Ok::<(), _>(())` / `# Ok(())`):
link then get returns the link; linking again replaces it; an unknown book
is `BookNotFound`; an empty work is the link error. The work id is not
checked against the library (it is opaque; the UI only offers ids the
library listed).

### Step 3 — adapter-http: the link resource

`GET /books/{id}/library-link` → `200 {"work": "<id>", "_links": [...]}`,
or `404` when the book has no link (and `404` for an unknown book).
`PUT /books/{id}/library-link` with `{"work": "<id>"}` → `200` with the
same body; `404` unknown book; `400` empty `work` or a bad book id. Follow
the existing handlers in `routes/library.rs` for id parsing, `ApiError`
mapping and `_links` (a `self` link and an `up` link to the book). Register
the route in `lib.rs` next to the other `/books/{id}/...` routes.

### Step 4 — web: link control on the book page

`web/src/api/library.rs`: `get_library_link(book) -> Result<Option<String>,
ApiError>` (404 → `Ok(None)`; check how other helpers detect a 404, e.g.
`list_library_ebooks` detects 409) and `set_library_link(book, work) ->
Result<String, ApiError>` (PUT).

`web/src/pages/book_detail.rs`, Extract panel, below the `.panel-header`
(keep the header exactly as it is now: count, badge, button):

- Load `get_library_link` and `list_library_ebooks` with the book.
- If `list_library_ebooks` is `None` (no library configured), render
  nothing.
- Otherwise one `.cluster` line:
  - linked: `.hint` "Linked to a library work" plus, if the linked id is in
    the ebook list, " — {title}"; then a `.btn .btn-sm .btn-ghost` "Change".
  - not linked: `.hint` "Not linked to a library work. Linking puts the
    audiobook beside its ebook in the library."; then `.btn .btn-sm`
    "Link to library ebook".
- The button toggles a `.stacked-form` with a `<select>` of the library's
  ebooks (`"{title} — {author}"`, plus `" ({series})"` when present; books
  whose title equals this book's title, ignoring ASCII case, listed first),
  and "Save link" (`.btn`) / "Cancel" (`.btn .btn-ghost`). Save calls
  `set_library_link`, closes the form, reloads the link. Errors render as
  an `Alert` (`Tone::Danger`) under the form.
- Text before buttons, per the style guide's Panel rule. No new CSS.

### Step 5 — web: audit page finalize rules and wording

`web/src/pages/audit.rs`:

- Load the book's chapter count with `list_chapter_titles(book_id)` (book
  id from the transcript) as a `LocalResource` or alongside the existing
  loads. `let unnarrated = book_chapters.saturating_sub(t.chapters)` (0 if
  either is unknown or `t.chapters == 0`).
- When `unnarrated > 0`: do **not** render the Finalize button, the
  finalize hint or the library notice. Instead render an `Alert`
  (`Tone::Warning`, title "New chapters to narrate") with message
  "This book has {n} new chapter(s) this audiobook doesn't cover yet.
  Narrate them on the book page before finalizing." (proper "chapter" /
  "chapters"), plus an `<A>` link "Go to the book page" with
  `Glyph::ArrowRight` to `/books/{book_id}`. `finalize_pending` still shows
  the button's pending state if a finalize is already running.
- When the audio is `in_library` and Finalize is offered: replace the old
  notice with `Alert` (`Tone::Info`) "This audiobook is in your library.
  Finalizing updates the copy there." and label the button
  "Finalize and update library" (pending text unchanged: "Finalizing…").
- `run_finalize`'s confirm text for a transcript with sealed segments:
  "Finalize the changes to this audiobook? The new chapters' segment audio
  is deleted afterwards." stays; when in the library append " The copy in
  your library is replaced."
- After a finalize job fails with the `LibraryNotUpdated` reason, the
  existing failure `Alert` shows the reason; no special handling.

### Step 6 — bin tests

`http_smoke.rs` `update_extend_and_append_over_http`:
- Step 5 now asserts `audio["library"]["state"] == "in_library"`, no
  `publish` link, exactly one `HTTP Smoke Test Book.m4b` under
  `library_root`, and that `local_m4b` **no longer exists** (moved back to
  the library). Probe the library copy's chapters for the title/timing
  assertions instead of `local_m4b`.
- Delete step 6 (publish again). Scans stay at 2 (publish, then the
  finalize's re-upload), so `mount_abs(&abs, true, 2)` is unchanged.
- Add, in the same test before step 2: `GET /books/{id}/library-link` → 404;
  `PUT` with `{"work": "work-9"}` → 200 and `GET` returns `"work-9"`; `PUT`
  with `{"work": ""}` → 400. Then **remove** the link effect on placement
  concerns: since the mock's item list only lists the book's own folder and
  a linked placement would ask `GET /api/items/work-9`, do this link check
  on a **second, freshly extracted book** in the same test, not the one
  that gets published. (Or in `uploads_a_source_and_extracts_a_book_over_http`,
  which has a book and no library, if simpler.)

`smoke.rs`: only the `RunFinalizeAudiobook::new` call.

### Step 7 — docs

`docs/architecture.md`:
- In "Updating a book appends to its finished audiobook", amend the fourth
  decision: finalizing a book whose audio is in the library brings it home,
  appends, and puts it back in the same job (removing the old copy first,
  then uploading, like publishing's replace path); a failed re-upload fails
  the job with the m4b complete on local disk and "Send to library" as the
  retry. Say this replaced plan 017's "out of the library until re-sent".
- New Decisions bullet: "A book can be linked to a library work by hand"
  (`LinkLibraryWork`, `GET`/`PUT /books/{id}/library-link`, the book page's
  picker over the library's ebooks without audio; the work id is opaque
  and not verified).
- Open question #9: remove its first bullet (manual link action), which
  this answers; keep the rest. Add: no way to *remove* a link yet.
- Note under the 018 sentences: the audit page doesn't offer Finalize while
  the book has chapters the transcript doesn't cover.

`docs/ui-styleguide.md` §11: extend the `book_detail.rs` row (library-work
link line in the Extract panel) and the `audit.rs` row ("Finalize is
withheld while the book has un-narrated chapters; a Warning `Alert` links
to the book page").

## Acceptance checks

Full `/check` (`cargo fmt --all`, `cargo clippy --workspace --all-targets`,
`cargo test --workspace`, `python -I scripts/check-deps.py`) and, in `web/`,
`cargo fmt`, `cargo clippy --target wasm32-unknown-unknown` (zero
warnings), `trunk build`.

1. `git diff --stat` beyond the starting state lists only files from the
   table. `git diff crates/domain crates/app/src/ports crates/app/src/testing.rs web/style.css`
   shows nothing new.
2. New tests: app unit +3 (net, after adjusting the bring-home test), app
   doctests +2 or more (`LinkLibraryWork`, `GetLibraryLink`).
   `update_extend_and_append_over_http` passes with step 6 removed.
3. `grep -n "Send it to the library again afterwards" web/src` prints
   nothing.
4. Verifier only, against the real running stack: the War Games book page
   shows the link line; picking "War Games — Lovely_Elbow_Leech (All's Fair
   #2)" saves; `GET /books/75cd2d34-13bd-417e-8444-657e47d4aff8/library-link`
   returns `aaa49906-2bd5-4d44-9fb1-6313772255e6`. (The user may choose to
   do this click themselves.) The audit page of transcript
   `0a098c42-d69e-4174-85e7-334e5cdfeaaf` shows "New chapters to narrate"
   and no Finalize button while the book has 50 chapters and the transcript
   49.

## Out of scope

- Removing a link (API or UI).
- Verifying a work id against the library.
- Any change to publishing itself (`publish_audiobook.rs`), to
  `LibraryPublisher`, or to `adapter-audiobookshelf`.
- A server-side guard refusing finalize while chapters are un-narrated
  (the UI is the only client; record it as a possible follow-up only).
- Panels 2 and 3 of the book page.
- Importing War Crimes or reordering the series.

## Risks / notes for the implementer

- **Don't reorder finalize's existing saves.** The m4b, `FinalizedAudio`
  and the transcript's finalized flag are saved before anything touches the
  library; the library update is the last step, so its failure never loses
  audio.
- **`remove` before `upload` even when the destination is the same file.**
  `retrieve` already brought the audio home, so the local m4b is the only
  copy that matters; removing first keeps the scan consistent.
- **`FakeLibraryPublisher` already has what the tests need** (verified):
  `fail_next()` makes the next `upload` fail (only `upload` honors it, so
  `retrieve`/`remove` still succeed); `uploaded()` returns
  `Vec<(String, Placement)>`, so placements can be asserted directly;
  `retrieved()`, `removed()`, `discarded()` record the other calls. It does
  not record call order across methods; asserting each list is enough.
  `testing.rs` stays untouched.
- **Leptos resources:** the audit page already loads several resources;
  follow how `book_series` is loaded rather than inventing a new pattern.
- `python3` isn't on this machine; use `python -I`.

## Routing log

- **Implementer:** `plan-implementer` agent, one dispatch (~28 min, 68 tool
  uses). **Round-trips:** 0.
- **Deviations (accepted):**
  1. The audit page counts narrated chapters as the last segment's chapter
     + 1 (the server's `next_chapter()`), because the single-transcript web
     DTO has no `chapters` field and `web/src/api/audit.rs` wasn't in the
     table. Same answer for every transcript the app produces.
  2. Extra `RunFinalizeAudiobookError::Series` for the new generic.
  3. `entry_at` failing after a successful upload folds into
     `LibraryNotUpdated`.
  4. Cancel on the very last tick (after upload and entry save) leaves the
     job `Cancelled` with the library already updated; harmless.
  5. A `plan_publication` problem (e.g. `AmbiguousSeries`) is only reported
     after the entry is deleted and the old copy removed, so the book ends
     out of the library with the audio local; "Send to library" then shows
     the same problem. Acceptable: nothing is lost.
- **User-visible side effect during the run:** `trunk serve` hot-reloaded
  the half-edited `web/` (build failures), and the new UI called
  `PUT /books/{id}/library-link` against the old `bin` (404) until a restart.
  Worth telling the user before dispatching UI work while `cargo xtask` runs.
- **Checks (re-run by the verifier):** `cargo fmt --all --check` clean;
  workspace clippy and `web/` wasm clippy without warnings; `cargo test
  --workspace` all 46 suites ok; `check-deps` OK. `crates/domain`,
  `crates/app/src/ports`, `crates/app/src/testing.rs` and `web/style.css`
  diff byte-identical to the 017 verification snapshot. Reviewed the
  finalize tail: plan → delete entry → remove → upload → save entry →
  discard; finished audio saved before any library call.
- **Not yet done:** acceptance check 4 (live link + audit page) waits on the
  user restarting `cargo xtask`.
