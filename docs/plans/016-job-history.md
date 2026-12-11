# Plan 016 — Job history: timestamps, filtering, and deleting finished jobs

Status: ready for implementation
Planned by: strong-model session, 2026-11-20.

## Context / why

The jobs page lists every job ever run (81 on the user's server: 31 voice
samples, 18 finalizes, 12 generations, ...) in no meaningful order, with no
way to narrow it or clear it out. The user wants to **filter old jobs and
delete them**.

Jobs record no times: `domain::job::Job` is `{ id, kind, state }`, and the
list's order is the store's, by random UUID. The user chose to **add
timestamps** so the page can sort newest first and filter by age.

### Decided while planning (with the user)

- **No `Clock` port, no timestamp newtype (YAGNI).** The *job store*
  records the time itself: when it first saves a job (`created`) and when it
  first saves that job in a finished state (`finished`). Time is read in the
  adapter (`std::time::SystemTime`), which the project's rule allows ("never
  inside domain or use-case logic"). Nothing varies that would justify a
  port, and the alternative (a `Clock` generic on every `Start*`/`Run*` use
  case, `Job::new(.., at)`, timed transitions) meant 60+ `Job::new` sites
  and ~50 transition sites for the same result. Times are plain `u64`
  milliseconds since the Unix epoch; a newtype would have one user.
- **`domain` is unchanged.** Timestamps are record metadata, carried beside
  the `Job` in a port-level `JobRecord`, like a database's default
  timestamp column.
- **Only finished jobs can be deleted** (`Succeeded`, `Failed`,
  `Cancelled`). Deleting a queued or running job would orphan work the
  worker is doing; cancel it first. Deleting a job removes only the job
  record. The book, transcript, or audio it produced is untouched.
- **Existing jobs have no times.** They load with `created`/`finished`
  absent, sort after every timed job, show "—", and match an age filter
  only when it is "Any". The user can delete them by status.
- **Filtering is client-side.** The list is small and already polled every
  2 s; the server returns all jobs, newest first.
- **Bulk delete is a loop of single deletes from the page.** One
  `DELETE /jobs/{id}` route; no batch endpoint for ~100 rows on a local
  server.

No new port and no new dependency. `JobRepository` gains `delete`; `list`
returns `JobRecord`s. New route `DELETE /jobs/{id}`.

## Files to touch (and nothing else)

| Path | Layer | Change |
|---|---|---|
| `crates/app/src/ports/jobs.rs` | app | `JobRecord`; `list -> Vec<JobRecord>`; `delete` |
| `crates/app/src/testing.rs` | app | `InMemoryJobRepository` stamps with a counter; `delete` |
| `crates/app/src/use_cases/job_control.rs` | app | `ListJobs` returns records newest first; `DeleteJob` |
| `crates/adapter-store/src/job.rs`, `src/store.rs` | adapter | timestamp columns, stamping upsert, migration, `delete` |
| `crates/adapter-store/tests/job.rs` (or the existing job test file) | adapter | stamping and delete tests |
| `crates/adapter-http/src/routes/jobs.rs`, `src/lib.rs`, `src/state.rs`, `src/dynports.rs` | adapter | DTO times, `DELETE /jobs/{id}`, `JobResults::remove`, shadow-trait method |
| `crates/bin/tests/http_smoke.rs` | bin | delete a finished job; refuse a running one if the flow allows |
| `web/src/api/jobs.rs` | web | `created_ms`/`finished_ms`; `delete_job` |
| `web/src/pages/jobs.rs` | web | filters, created column, row and bulk delete |
| `web/src/pages/styleguide.rs`, `docs/ui-styleguide.md`, `web/style.css` | web | only if a new class is needed (prefer existing `.inline-form`, `.cluster`, `.btn-*`) |
| `docs/architecture.md` | docs | Decisions entry; amend the `Clock` port Decision |

If the compiler reports another caller of `JobRepository::list` (e.g. a
test), update it to read `.job` and nothing else. Must **not** be modified:
`crates/domain`, every `Start*`/`Run*` use case, `bin/src/main.rs`, and
other plan files.

## Steps

### Step 1 — the port

`ports/jobs.rs`:

```rust
/// A stored job plus when the store recorded it. Times are milliseconds since
/// the Unix epoch, set by the repository, not by the job: `created` when the
/// job was first saved, `finished` when it was first saved in a finished state
/// (`Succeeded`, `Failed`, `Cancelled`). Both are `None` for jobs saved before
/// times were recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRecord {
    pub job: Job,
    pub created_ms: Option<u64>,
    pub finished_ms: Option<u64>,
}
```

`JobRepository`:
- `list` returns `Vec<JobRecord>` (order unspecified); update its doc.
- new `fn delete(&self, id: JobId) -> impl Future<Output = Result<(),
  JobRepositoryError>> + Send` ("Deleting a missing job succeeds."), plus
  the `&T` forwarding impl.
- `save`'s doc gains the stamping contract above.

### Step 2 — the fake

`InMemoryJobRepository` stores `(Job, Option<u64>, Option<u64>)` and a
`Mutex<u64>` counter that starts at 1 and increments on every `save`: a new
id gets `created = Some(tick)`; a save whose job is finished, where the stored
`finished` is `None`, sets `finished = Some(tick)`. `delete` removes. Keep
`fail_next` working for `save`. Update its doc.

### Step 3 — use cases (`job_control.rs`)

- `ListJobs::run -> Result<Vec<JobRecord>, JobRepositoryError>`, sorted by
  `created_ms` descending with `None` last, ties broken by job id, so the
  API order is deterministic. Update its doctest (two saves -> the second
  first).
- `DeleteJob<R: JobRepository>`:
  ```rust
  #[derive(Debug, thiserror::Error)]
  pub enum DeleteJobError {
      #[error("no such job: {0}")]
      NotFound(JobId),
      #[error("job {0} is still queued or running; cancel it first")]
      NotFinished(JobId),
      #[error(transparent)]
      Repository(#[from] JobRepositoryError),
  }
  pub async fn run(&self, id: JobId) -> Result<(), DeleteJobError>;
  ```
  It fetches the job: missing -> `NotFound`; `Queued`/`Running` ->
  `NotFinished`; otherwise `delete`. Doctest: a succeeded job deletes; a
  queued one is refused and still there; a missing id is `NotFound`.

### Step 4 — `adapter-store`

- Schema: the `jobs` table gains `created_at INTEGER` and `finished_at
  INTEGER`, both nullable. `CREATE TABLE IF NOT EXISTS` won't add columns to
  the user's existing `forge.db`, so after the schema batch, add each
  column only if `PRAGMA table_info(jobs)` lacks it (`ALTER TABLE jobs ADD
  COLUMN ...`). Make this idempotent and run it in the same place the schema
  is applied.
- `save` for jobs no longer uses the generic `save_row`. Write its own
  statement, in the same `spawn_blocking` style:
  ```sql
  INSERT INTO jobs (id, data, created_at, finished_at) VALUES (?1, ?2, ?3, ?4)
  ON CONFLICT(id) DO UPDATE SET
      data = excluded.data,
      finished_at = COALESCE(jobs.finished_at, excluded.finished_at)
  ```
  with `?3` = now and `?4` = now if the job is finished, else `NULL`.
  `created_at` is never updated. A legacy row (`created_at` `NULL`) stays
  `NULL`: don't backfill a time that would be wrong. "Now" is
  `SystemTime::now().duration_since(UNIX_EPOCH)` in ms, read on the async
  side before `spawn_blocking`. A clock before 1970 is mapped to an error,
  not a panic.
- `list` selects `data, created_at, finished_at` and builds `JobRecord`s.
  If no list helper fits, add a job-specific query in `job.rs`. `get` is
  unchanged.
- `delete` uses the existing `delete_row`.
- Tests: a saved queued job has `created` and no `finished`; saving it
  running and then succeeded sets `finished` once, and a later save doesn't
  move it; `created` is unchanged across saves; delete removes it, and
  deleting again succeeds; a row inserted the legacy way (only `id, data`,
  via raw SQL in the test if the crate exposes the connection, otherwise a
  `#[cfg(test)]` unit test in `job.rs`) lists with both times `None`; the
  migration runs twice without error (open the same file-backed DB twice
  in a temp dir).

### Step 5 — `adapter-http`

- `JobDto` gains `created_ms: Option<u64>` and `finished_ms: Option<u64>`,
  both `#[serde(skip_serializing_if = "Option::is_none")]`. `list_jobs`
  fills them from records. `GET /jobs/{id}` and `PATCH` (built from a bare
  `Job`) omit them; document that only the list carries times.
- `job_dto` adds a `delete` link (`DELETE`, the job's href) when the job is
  finished.
- `DELETE /jobs/{id}` (`routes::jobs::delete_job`): `DeleteJob`;
  `204 No Content`; `404` for `NotFound`; `409` for `NotFinished`; `500`
  otherwise. On success, also `state.results.remove(id)` (add `remove` to
  `JobResults`). Register it on the existing `/jobs/{id}` route.
- `dynports.rs`: `DynStore` gains the `delete` job method, and the list's
  new return type, wherever `JobRepository` is shadowed.
- `http_smoke.rs`: after a job succeeds, `GET /jobs` shows it with
  `created_ms` and `finished_ms`; `DELETE` it -> 204; `GET /jobs/{id}` ->
  404; `DELETE` again -> 404.

### Step 6 — web

Read `docs/ui-styleguide.md` first.

`api/jobs.rs`: `Job` gains `#[serde(default)] created_ms: Option<u64>` and
`finished_ms`; add `pub async fn delete_job(id: &str) -> Result<(),
ApiError>` (follow the existing request helpers; add a `delete` helper in
`api/mod.rs` if none exists, mirroring its `get`/`post`); add
`Job::is_finished()` (`Succeeded | Failed | Cancelled`).

`pages/jobs.rs`:
- A filter row (`.inline-form` or `.cluster`) above the table with three
  `select`s, each with a visible label:
  - **Kind**: "All kinds" plus each kind present in the list;
  - **Status**: All, Queued, Running, Succeeded, Failed, Cancelled;
  - **Finished**: "Any time", "More than a day ago", "More than a week
    ago", "More than 30 days ago". A non-"Any" choice matches only finished
    jobs with a `finished_ms` older than the cutoff, computed from
    `js_sys::Date::now()`.
- Filter state lives in `RwSignal`s so the 2 s poll keeps filters applied.
  The server's order is kept.
- A new **Created** column after Kind: local date and time
  (`js_sys::Date::new(&JsValue::from_f64(ms as f64)).to_locale_string("default", &JsValue::UNDEFINED)`),
  or "—" when absent. Control zone, tabular numerals, per the guide's
  table rules.
- Per row: for a finished job, a ghost icon button (`Glyph::Trash`,
  `aria-label=format!("Delete job {kind}")`) beside the existing cancel
  action; it calls `delete_job` and then `refresh()`.
- A **"Delete {n} finished"** button (danger style per the guide's button
  rules for irreversible actions) in the filter row, counting the finished
  jobs that match the filters, disabled at 0. It confirms with
  `window().confirm_with_message("Delete {n} finished jobs? This removes
  only the job records, not anything they produced.")`, then deletes them
  one at a time, then refreshes. While running it is disabled and shows the
  spinner and "Deleting…". It stops on the first error and shows it in the
  page's `ErrorBanner`.
- The empty state stays for "no jobs at all". When jobs exist but none
  match, show one hint line: "No jobs match these filters."
- The panel heading "All jobs" becomes "Jobs ({shown} of {total})".

If a new class is truly needed, add it to `style.css` with tokens only and
to `/styleguide`. Prefer existing ones.

### Step 7 — docs

`docs/architecture.md`:
- New Decision **"Job times are recorded by the job store, not the
  domain."** Cover: the user's need (filter and delete old jobs); the store
  stamps `created`/`finished` on save; no `Clock` port and no timestamp type
  (YAGNI, and the churn the alternative meant); `domain::job::Job`
  unchanged; legacy rows have no times; only finished jobs can be deleted,
  and deleting removes only the record; the list is newest first.
- The existing Decision "A `Clock` port, despite being named ... isn't built
  yet": add one sentence that job history didn't need one either, and why.

## Acceptance checks

The root `/check` suite is implied. Use `CARGO_TARGET_DIR=
C:/Users/RVANVO~1/AppData/Local/Temp/claude/fe5b0da8a434009a/f9ee3fee-3b98-4216-8292-c1ef8b634c72/scratchpad/target`
if `target/debug/bin.exe` is locked. Never kill a user process. Never open
or modify `forge-out/forge.db`; test migrations against temp files only.

1. `cargo test -p app job_control` passes, including the `DeleteJob` and
   ordering doctests.
2. `cargo test -p adapter-store` passes, including the stamping, delete,
   legacy-row and repeat-migration tests.
3. `cargo test -p bin --test http_smoke` passes with the new calls.
4. `git diff --stat -- crates/domain` shows nothing from this work (check
   by modification time; the tree holds earlier uncommitted work).
5. Web: `cargo fmt --check`, wasm32 clippy (zero warnings), and `trunk
   build --dist <scratch dir>` succeed; no `style=` added outside
   `styleguide.rs`.
6. **Done by the verifier:** copy `forge-out/forge.db` to the scratchpad,
   open the copy with the new `SqliteStore` from a scratch program, and
   confirm the migration adds the columns, all 81 existing jobs list with
   no times, and nothing else changes. The original file is never opened
   for writing.

## Out of scope

- Deleting what a job produced (books, transcripts, audio).
- Automatic pruning or retention policies.
- Times on `GET /jobs/{id}`, job durations, or showing `finished` in the
  table (only `Created` is a column; `finished` drives the age filter).
- Persisting filter choices across reloads.
- A batch delete endpoint.

## Risks / notes for the implementer

- **The migration runs against the user's real `forge.db`** the next time
  `bin` starts. It must be additive (`ADD COLUMN`, nullable) and idempotent.
  Never rewrite or drop the table.
- **`finished` is set once.** The `COALESCE` keeps the first finish time;
  don't overwrite it on later saves.
- **The `Run*` use cases save a job many times** (every progress tick).
  Only the first save sets `created`, so a busy job doesn't keep moving
  to the top.
- If something in this plan doesn't match the code, stop and report it.

## Routing log

- **Implementer:** the `plan-implementer` agent (cheaper model), one
  dispatch, ~16 minutes, 41 tool calls.
- **Round-trips:** 0. No hand-fixes.
- **Diff audit.** Changed files are the files table plus one
  compiler-forced extra: `jobs/finalize_audiobook.rs`'s test-only
  `RecordingJobRepository` (new `list` type, forwarding `delete`).
  `crates/domain` untouched. The migration is additive and guarded by
  `PRAGMA table_info`; the upsert never updates `created_at` and keeps the
  first `finished_at` via `COALESCE`; `now_ms` errors rather than panics;
  `ListJobs` sorts newest first with untimed last.
- **Deviations (accepted):** a `StoredJob` alias in `testing.rs` (clippy);
  the smoke test's delete steps sit in the epub flow, and the HTTP 409 path
  is covered by the `DeleteJob` doctest only; `std::thread::sleep` in the
  stamping test; `Job::result_link` in the web API now skips the new
  `delete` rel (it would otherwise show as a result).
- **Check suite, re-run independently** (scratch `CARGO_TARGET_DIR`):
  `cargo fmt --check` clean; clippy zero warnings (upstream `esaxx-rs` note
  only); `cargo test --workspace` 372 passed, 0 failed; `check-deps.py` OK.
  Web checks implementer-reported (fmt, wasm32 clippy, `trunk build`).
- **Acceptance check 6 (verifier):** `forge-out/forge.db` copied to the
  scratchpad and opened with the new `SqliteStore` from a scratch program.
  `jobs` gained `created_at`/`finished_at`; all 81 jobs list, none with
  times; every table's row count unchanged; reopening (migration again)
  succeeds. The original file was only read, to copy it.
