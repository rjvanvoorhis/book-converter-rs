# Plan 022 — Drop the library's leftover item when published audio moves to another folder

Status: ready for implementation. Planned by: strong-model session,
2026-11-30. Touches `app` (one port method, two use cases, the fake),
`adapter-audiobookshelf`, and `adapter-http`'s shadow trait.

## Context / why

War Games' audio lived in its own Audiobookshelf (ABS) item,
`Lovely_Elbow_Leech/War Games`. After linking the book to its ebook's item
(`Lovely_Elbow_Leech/All's Fair/Vol 2 - War Games`, plan 020) and
re-publishing, the m4b now sits beside the ebook and plays. But the old
item stayed in ABS, marked `isMissing: true` (its file and folder were
deleted by `remove`), and playing it gave "path not found on server". ABS
never deletes a missing item on its own; it waits for a person to remove it.
The verifier deleted that one record by hand on 2026-11-30
(`DELETE /api/items/49cb387b-…`, which removes only the database record;
`?hard=1` would also delete files). The user chose to automate this.

The constraint that shapes the design: **when the audio stays in the same
folder** (re-finalizing a book that is already in the library, plan 020;
replacing a transcript of an unlinked book whose shelf location didn't
change), the item must survive. Its id carries the listener's progress and
bookmarks. `remove` runs *before* `upload` in both flows, and `remove`
deletes the folder when it ends up empty, so at `remove` time the adapter
can't tell a move from an in-place replacement. Only the use case, after
`upload`, knows both the old and the new handle. Hence a port method called
after a successful upload.

### Facts the implementer must not rediscover

- `LibraryPublisher` (`crates/app/src/ports/library.rs`) has six methods
  and a forwarding `impl<T: LibraryPublisher + Sync> LibraryPublisher for &T`.
  Every port method is declared `fn …(&self, …) -> impl Future<Output = …> + Send`
  (architecture.md Decisions). `LibraryPublisherError` is the port's opaque
  error.
- Call sites that replace a library copy and then upload:
  - `RunPublishAudiobook::publish` (`crates/app/src/use_cases/jobs/publish_audiobook.rs`
    ~509–558): `previous.handle()` is removed, then `upload` returns
    `handle`.
  - `RunFinalizeAudiobook::finalize` (`finalize_audiobook.rs` ~583–641, plan
    020): `entry.handle()` is removed, then `upload` returns `handle`.
- `FakeLibraryPublisher` (`crates/app/src/testing.rs`) records calls in
  `Mutex<Vec<…>>` fields with accessor methods (`uploaded()`, `removed()`,
  `discarded()` …); follow that pattern.
- `adapter-http/src/dynports.rs` has the shadow trait `DynLibraryPublisher`
  (~835–890, methods suffixed like `remove_from_library`, `discard_audio`),
  its blanket impl for `T: LibraryPublisher`, and `LibraryPublisherHandle`
  implementing `LibraryPublisher` by forwarding (~903–945). A new port
  method needs all three.
- `adapter-audiobookshelf/src/lib.rs`: `items()` (~497) lists items
  (`ItemDto { id, rel_path, is_missing, media }`, 5 s timeout);
  `rel_dir(root, published)` (~680) gives a handle's library-relative folder
  exactly as ABS writes `relPath`; `self.library_dir` is the mounted
  library folder; the client already sends the bearer token for other calls
  (follow `scan`'s request building).
- ABS API (verified live on the production server 2026-11-30): `DELETE
  /api/items/{id}` → 200 and the item is gone (GET then 404); no files are
  touched without `?hard=1`. Never send `hard`.
- The upload's own scan (it waits for the new audio to be listed) runs after
  `remove`, so by the time the use case calls the new method, ABS has
  already marked the old item missing if its folder is gone.

## Files to touch (and nothing else)

| Path | Layer | Change |
|---|---|---|
| `crates/app/src/ports/library.rs` | app | **new port method** `LibraryPublisher::moved` + `&T` forward |
| `crates/app/src/testing.rs` | app | `FakeLibraryPublisher::moved` records calls; `moved_calls()` accessor |
| `crates/app/src/use_cases/jobs/publish_audiobook.rs` | app | call `moved(previous, new)` best-effort after a replacing upload; test |
| `crates/app/src/use_cases/jobs/finalize_audiobook.rs` | app | call `moved(old, new)` best-effort after the library update; test |
| `crates/adapter-audiobookshelf/src/lib.rs` | adapter | implement `moved` |
| `crates/adapter-audiobookshelf/tests/publish.rs` | adapter tests | wiremock tests for `moved` |
| `crates/adapter-http/src/dynports.rs` | adapter-http | shadow method, blanket impl, handle forward |
| `docs/architecture.md` | docs | Decisions bullet; port list text |

**New port method: yes (`LibraryPublisher::moved`), authorized by this
plan.** No new dependency edge, no new crate, no `Cargo.toml` change. Must
NOT be modified: `crates/domain/**`, `web/**`, other adapters,
`crates/bin/**` (if a bin test breaks, stop and report).

## Steps

### Step 1 — the port

In `LibraryPublisher`, after `present`:

```rust
/// Tells the library that the audio it held at `old` has been removed and
/// now lives at `new`, so it can drop whatever record it kept for `old`'s
/// place if that place is now empty. Does nothing when both are in the same
/// place: a work replaced in place keeps its identity (and a listener's
/// progress). A library with nothing to drop succeeds.
///
/// Called after a successful [`Self::upload`], best-effort: a failure
/// leaves a stale record in the library, never lost audio.
///
/// # Errors
/// [`LibraryPublisherError`] if the library can't be asked or updated.
fn moved(
    &self,
    old: &str,
    new: &str,
) -> impl Future<Output = Result<(), LibraryPublisherError>> + Send;
```

Add the forward in `impl<T: LibraryPublisher + Sync> LibraryPublisher for &T`.

`FakeLibraryPublisher`: a `moved: Mutex<Vec<(String, String)>>` field,
`moved()` pushes `(old, new)` and returns `Ok(())`; accessor
`pub fn moved_calls(&self) -> Vec<(String, String)>` (doc comment like the
others).

### Step 2 — the two callers (app)

`RunPublishAudiobook::publish`: keep `previous`'s handle (from
`plan.replaces()`) in a local before the replace block. After
`self.entries.save(&entry)` and the `discard`, if there was a previous
entry: `let _ = self.publisher.moved(&previous_handle, &handle).await;`
with a comment ("Best-effort: a stale library record is cosmetic.").

`RunFinalizeAudiobook::finalize`: in the `Ok((new_entry, handle))` arm,
after the entry save and `discard`:
`let _ = publisher.moved(entry.handle(), &handle).await;`.

Not on the failure paths (no upload, so nothing moved).

Tests (`#[cfg(test)]`):
- publish: in the existing `replacing_brings_the_previous_audio_home` test
  (or a new one beside it), assert `publisher.moved_calls() ==
  [(previous_handle, new_handle)]`; in a plain first publish (no previous),
  assert `moved_calls()` is empty.
- finalize: in `finalizing_audio_in_the_library_puts_the_update_back`,
  assert one `moved` call `(old handle, upload handle)`; in
  `a_failed_library_update_leaves_the_audio_local_and_fails_the_job`,
  assert none.

### Step 3 — the adapter

`impl LibraryPublisher for AudiobookshelfLibrary`: `moved` →
`moved_inner(old, new)`, mapping errors like the other methods.

```rust
async fn moved_inner(&self, old: &str, new: &str) -> Result<(), AudiobookshelfError> {
    let root = std::path::absolute(&self.library_dir)?;
    let Some(old_dir) = rel_dir(&root, old) else { return Ok(()) };   // not ours
    if rel_dir(&root, new).as_deref() == Some(old_dir.as_str()) {
        return Ok(());                                                 // replaced in place
    }
    if tokio::fs::try_exists(Path::new(old).parent().unwrap_or(&root)).await? {
        return Ok(());   // the folder still holds something (an ebook, say): the item is still real
    }
    let items = self.items().await?;
    for item in items.iter().filter(|i| i.rel_path.as_deref() == Some(old_dir.as_str()) && i.is_missing == Some(true)) {
        // DELETE /api/items/{id}, bearer token, no `hard` parameter.
        // A 404 counts as success (someone already removed it).
    }
    Ok(())
}
```

Notes:
- Only an item that ABS itself reports **missing**, at exactly the old
  folder, whose folder is gone on disk, is deleted. Never delete by title,
  never anything not missing, never with `hard`.
- Use `rel_dir` for both handles; never compare raw strings or rewrite
  separators.
- Don't use `unwrap`/`expect`; the `parent()` fallback above is a sketch,
  write it without panicking.
- Update the crate's `//!` docs where they describe the publisher's methods.

Tests in `tests/publish.rs` (wiremock, temp library dir, like the existing
ones; assert request counts with `.expect(n)`):
1. `moved_drops_the_missing_item_left_behind`: old handle
   `<lib>/A/Old/X.m4b` (folder doesn't exist), new `<lib>/A/New/X.m4b`;
   items list has `{id: "li-old", relPath: "A/Old", isMissing: true}` →
   exactly one `DELETE /api/items/li-old` with the bearer token and no query
   string.
2. `moved_in_place_asks_nothing`: same folder for both → zero requests
   (mount the items route with `.expect(0)`).
3. `moved_keeps_an_item_whose_folder_still_exists`: create `<lib>/A/Old`
   with an `X.epub` in it → zero DELETEs.
4. `moved_keeps_an_item_the_library_does_not_report_missing`: folder gone
   but item `isMissing: false` → zero DELETEs.
5. `moved_outside_the_library_is_a_no_op`: old handle outside the library
   dir → zero requests.

### Step 4 — adapter-http shadow

`DynLibraryPublisher`: `async fn moved_in_library(&self, old: &str, new:
&str) -> Result<(), LibraryPublisherError>;`, the blanket impl forwarding to
`LibraryPublisher::moved`, and `LibraryPublisherHandle`'s `moved`
forwarding to `self.0.moved_in_library(old, new)`.

### Step 5 — docs

`docs/architecture.md`:
- Ports section text that lists `LibraryPublisher`'s methods (search for
  "six methods"): now seven, add `moved`.
- New Decisions bullet "Publishing drops the library's leftover record when
  audio moves": the War Games case; why it is a port method called after
  upload (in-place replacement must keep the item: progress lives on its
  id); the adapter deletes only an item ABS reports missing at exactly the
  old folder, whose folder is gone, never with `hard`; best-effort; the
  failure path (`LibraryNotUpdated`, plan 020) does not call it, so a
  missing item can remain there.

## Acceptance checks

Full `/check`. Specifically:
1. adapter-audiobookshelf `tests/publish.rs`: +5 tests, all pass.
2. app unit tests: the publish and finalize assertions above pass (net +1
   or +2 tests depending on whether you add or extend).
3. `cargo test -p bin` passes unchanged (`http_smoke`'s replace-in-place
   finalize must make **no** extra ABS requests; its mock has no DELETE
   route, so an unexpected DELETE would 404 and be swallowed — check by
   reading the flow, and say so in the report).
4. `git diff --stat` beyond the starting state lists only the table's files.

## Out of scope

- Cleaning up items left missing by earlier runs, or any sweep of missing
  items.
- The `LibraryNotUpdated` failure path.
- `DeleteTranscript` and library copies.
- Any UI.

## Risks / notes for the implementer

- **Never send `hard=1`.** It deletes files on the NAS.
- **Never delete an item that isn't reported missing.** If the NAS drops
  out, ABS can report many items missing at once; this method only ever
  looks at the one folder the app itself just emptied.
- **Tests never touch a real ABS.** wiremock only.
- The upload already waited for the scan; don't add another scan or wait in
  `moved`.
- `python3` isn't on this machine; use `python -I`.

## Routing log

- **Implementer:** `plan-implementer` agent, one dispatch (~20 min, 22 tool
  uses), run concurrently with plan 021's implementer (disjoint files).
  **Round-trips:** 0.
- **Deviations (accepted):** a local `AudiobookshelfError::DeleteRejected`
  for a non-2xx, non-404 delete; the app tests extend existing tests rather
  than adding new ones (net app count unchanged); `check_item_id` validates
  the id before it goes into the URL (good).
- **Side effect of running concurrently:** plan 021's implementer couldn't
  run the root workspace checks while 022 had the port half-added (E0046).
  Running two implementers at once works only when one of them can skip the
  root checks; the verifier re-ran them after both finished.
- **Checks (re-run by the verifier, covering 021 too):** `cargo fmt --all
  --check` clean; workspace clippy no warnings; `cargo test --workspace` all
  46 suites ok; `check-deps` OK. Read `moved_inner`: same-folder → no
  request; old folder still on disk → no request; deletes only items ABS
  reports missing at exactly the old `relPath`; no `hard`; 404 is success.
- **Not exercised live:** no publish has moved a book's folder since; the
  War Games leftover was removed by hand before this landed.
