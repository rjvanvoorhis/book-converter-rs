# Plan 008 — "Send to library" in the web UI, with a stored published state

Status: ready for implementation
Planned by: strong-model session, 2026-11-19.

## Context / why

Plan 007 built `PublishAudiobook`. `POST /jobs` with kind
`publish_audiobook` moves a finished m4b into the Audiobookshelf library.
The web UI has no way to start it, and nothing records that a book was
published. After publishing, the only trace is that `FinalizedAudio::path`
now points into the library folder.

This round adds both:

1. **A durable published state.** This is the user's decision:
   "record it in the domain". `FinalizedAudio` gets a `published` flag,
   set when publishing moves the file and stored in SQLite. Plan 007's
   generic `FinalizedAudio::relocate(path)` is **replaced** by
   `mark_published(path)`. Its only caller is `RunPublishAudiobook`, so
   moving the file and marking it published are one domain operation.
   - **Re-finalizing resets it with no extra code.** Re-finalizing is only
     possible for transcripts finalized before the "finalizing ends
     editing" change; it builds a fresh `FinalizedAudio::new`, whose
     `published` is `false`.
2. **A "Send to library" control on the audit page only** (user's
   decision), in the existing "Finalized audio" panel.

Facts the implementer must not re-derive:

- **How the UI learns publishing is available.** There is no new
  endpoint. `GET /transcripts/{id}/audio` (the `FinalizedAudioDto` in
  `crates/adapter-http/src/routes/audit.rs`) gains:
  - a `published: bool` field
  - a HATEOAS link `{"rel": "publish", "href": "/jobs", "method":
    "POST"}`, present **only when `bin` was started with a library
    configured** (`state.publisher.is_some()`)

  This mirrors how a job DTO carries a `cancel` link only when
  cancellable (`routes/jobs.rs`, `job_dto`). The route does not load the
  transcript, so the link does **not** account for staleness; the UI
  checks staleness itself, because it already has the transcript's
  revision.
- **Series choice.** `POST /jobs` takes an optional `"series": "<id>"`.
  The server rejects a book in two or more series with no `series` with
  HTTP 400 (plan 007, "Choosing the series"). So:
  - The UI asks for a choice **only** when the transcript's book is in
    ≥2 series.
  - With 0 or 1 series it sends no `series`, and the server decides.
  - Membership comes from the existing `list_series()` client
    (`web/src/api/library.rs`) via `Series::members.books()`.
- **Progress.** The publish job reports `Progress` 0/1 then 1/1, with no
  byte-level progress, and a copy over SMB can take tens of seconds.
  Show an **indeterminate** `ProgressBar` (`completed=0 total=0`) while
  it runs; don't plumb the job's counts.
- **Old backend safety.** The user often runs the UI (`trunk serve`)
  against an already-running `bin` built before this change. Every new
  field the web reads is `#[serde(default)]`, so an older backend just
  shows no publish control.
- **`web/` rules.** The UI must follow `docs/ui-styleguide.md`. Read it
  before Step 6. The rules that bite here:
  - at most one `.btn-primary`
  - a pending control is disabled with `Glyph::Spinner` and a present
    participle
  - don't render a control that can't do anything
  - a new status gets a row in §6 **and** in `/styleguide`'s
    `StatusVocabulary`
  - a new component in `web/src/components/` is rendered on
    `/styleguide`
  - no raw colors or sizes and no inline `style=`
  - sentence case; errors surface the server's reason
- **`web/` is a separate Cargo package** (edition 2021, not in the root
  workspace; see `CLAUDE.md`). Its checks are listed under Acceptance
  checks; the root `/check` suite does not cover it.

## Files to touch (and nothing else)

| Path | Layer | Change |
|---|---|---|
| `crates/domain/src/finalized_audio.rs` | domain | `published` field; `relocate` → `mark_published`; `is_published`; `from_stored` gains `published` |
| `crates/app/src/use_cases/jobs/publish_audiobook.rs` | app | call `mark_published`; assert the flag in tests |
| `crates/adapter-store/src/finalized_audio.rs` | adapter | row gains `#[serde(default)] published`; pass it to `from_stored`; `#[cfg(test)]` legacy-row test |
| `crates/adapter-store/tests/finalized_audio.rs` | adapter | round-trip a published record |
| `crates/adapter-http/src/routes/audit.rs` | adapter | `FinalizedAudioDto.published`; conditional `publish` link |
| `crates/bin/tests/http_smoke.rs` | bin | assert `published` false/true and the `publish` link |
| `web/src/api/audit.rs` | web | `FinalizedAudio.published`, `links`, `can_publish()` |
| `web/src/api/jobs.rs` | web | `CreateJob::PublishAudiobook` |
| `web/src/components/vocab.rs`, `web/src/components/mod.rs` | web | `PublishedBadge` |
| `web/src/pages/audit.rs` | web | the control |
| `web/src/pages/styleguide.rs` | web | vocabulary rows + `PublishedBadge` demo |
| `docs/ui-styleguide.md` | docs | §6 rows; §11 `audit.rs` line |
| `docs/architecture.md` | docs | update the "permanent home" Decisions entry |

Must **not** be modified:
- `web/style.css` (every class needed already exists: `.stack`,
  `.cluster`, `.field-hint`, `select`, `.btn*`, `.hint`)
- `web/src/pages/book_detail.rs` (the user chose the audit page only)
- any other page or use case
- `adapter-audiobookshelf`
- the `LibraryPublisher` port
- `crates/app/src/testing.rs` (its in-memory repository stores domain
  values as-is; nothing to change)

No new port, dependency edge, external crate, endpoint, or CSS class.

## Steps

### Step 1 — `domain`: published state on `FinalizedAudio`

In `crates/domain/src/finalized_audio.rs`:

- Add a private `published: bool` field. `new` sets it `false`.
- `from_stored(transcript, revision, path, published: bool)` gains the
  parameter. Update its doc: "`published` as stored".
- **Remove `relocate`.** Add:
  ```rust
  /// Records that the audio now lives in the audiobook library, at
  /// `path`. `revision` is unchanged: the audio itself didn't change.
  ///
  /// # Errors
  /// [`FinalizedAudioError::EmptyPath`] if `path` is empty after trimming;
  /// `self` is unchanged then.
  pub fn mark_published(&mut self, path: &str) -> Result<(), FinalizedAudioError>

  /// Returns `true` once [`Self::mark_published`] has recorded the audio
  /// in the audiobook library.
  #[must_use]
  pub const fn is_published(&self) -> bool
  ```
- Update the error enum's doc reference from `relocate` to
  `mark_published`.
- Update the type's doctest:
  - the `from_stored` call takes a 4th argument `false`
  - the two `relocate` blocks become `mark_published` blocks, and also
    assert `!finalized.is_published()` before, `moved.is_published()`
    after, and that the failed call leaves `is_published()` as it was
- The module doc says the record is "where adapter-media wrote the file".
  Extend it with one sentence: after publishing, it's the library copy.

### Step 2 — `app`

In `RunPublishAudiobook::publish`, replace `finalized.relocate(&new)?` with
`finalized.mark_published(&new)?`. Change nothing else in the flow. The
`AudioChanged` check still compares revision and path only.

Tests in the same file:
- In the happy-path doctest, add
  `assert!(audio.get(transcript_id).await?.unwrap().is_published());`.
  Adapt the variable names to the doctest's own.
- In the publisher-failure unit test, assert the stored record is
  **not** published.

`FinalizedAudio::new` is unchanged, so no other use case changes.

### Step 3 — `adapter-store`

`crates/adapter-store/src/finalized_audio.rs`:

```rust
#[derive(Serialize, Deserialize)]
struct FinalizedAudioRow {
    transcript: String,
    revision: u64,
    path: String,
    /// Absent from rows saved before publishing existed; those were all
    /// local, unpublished files.
    #[serde(default)]
    published: bool,
}
```

- Fill `published` from `audio.is_published()`, and pass `row.published`
  to `from_stored`.
- Add a `#[cfg(test)] mod tests` that deserializes the legacy JSON
  `{"transcript":"00000000-0000-0000-0000-000000000000","revision":3,"path":"/x.m4b"}`
  with `serde_json::from_str::<FinalizedAudioRow>` and asserts
  `!rebuild(&row)?.is_published()`.
  - `serde_json` is already a dependency of `adapter-store`. Check
    `crates/adapter-store/Cargo.toml` before assuming. If it isn't, stop
    and report; don't add it.

`crates/adapter-store/tests/finalized_audio.rs`: extend the existing test,
or add one next to it. Save a `FinalizedAudio` after `mark_published("/lib/x.m4b")`,
then `get` it back, and assert `is_published()` and the path.

### Step 4 — `adapter-http`

In `crates/adapter-http/src/routes/audit.rs`:

```rust
#[derive(Serialize)]
pub struct FinalizedAudioDto {
    pub transcript: String,
    pub revision: u64,
    pub path: String,
    /// Whether the m4b has been moved into the audiobook library.
    pub published: bool,
    #[serde(rename = "_links")]
    pub links: Links,
}

/// `can_publish`: a library is configured, so `POST /jobs` with kind
/// `publish_audiobook` can run. Advertised as a `publish` link.
fn finalized_audio_dto(audio: &FinalizedAudio, can_publish: bool) -> FinalizedAudioDto {
    let href = format!("/transcripts/{}/audio", audio.transcript());
    let mut links = vec![Link::get("self", href)];
    if can_publish {
        links.push(Link::new("publish", "/jobs", "POST"));
    }
    FinalizedAudioDto { ..., published: audio.is_published(), links: Links(links) }
}
```

- The one caller (`get_finalized_audio`) passes
  `state.publisher.is_some()`.
- Check how `Links` is constructed in `hal.rs` (`Links(vec)` is used by
  `job_dto` in `routes/jobs.rs`) and match it. `Links::just_self` was the
  previous call; keep the self link identical.

### Step 5 — `bin/tests/http_smoke.rs`

In the main test (`extract_generate_and_finalize_an_epub_over_http`):

1. Right after the existing finalize step reads `audio` (the `GET
   audio_href` response), assert:
   - `audio["published"] == false`
   - `audio["_links"]` contains an entry with `rel == "publish"`,
     `href == "/jobs"`, `method == "POST"`. The state is built
     `.with_publisher(...)`.
2. In the publish step, after the first successful publish, assert the
   re-fetched audio has `published == true`.

In the uploads test (no publisher configured), the state has no
publisher. It finalizes nothing, so there is nothing to fetch; **don't**
add a `GET /transcripts/…/audio` there.

### Step 6 — `web`: API client

`web/src/api/audit.rs`. The struct is currently annotated
`#[allow(dead_code)] pub path`; drop that `allow`, since `path` is now
displayed.

```rust
pub struct FinalizedAudio {
    pub revision: u64,
    pub path: String,
    /// `false` from a backend older than this field.
    #[serde(default)]
    pub published: bool,
    #[serde(default, rename = "_links")]
    pub links: Vec<Link>,
}

impl FinalizedAudio {
    /// Whether the server advertises publishing (a library is configured).
    #[must_use]
    pub fn can_publish(&self) -> bool {
        self.links.iter().any(|l| l.rel == "publish")
    }
}
```

- `Link` is `crate::api::Link`, in `web/src/api/mod.rs`.
- Keep the struct's existing derives. If it lacks `Clone`, add it: the
  page clones it out of a signal.

`web/src/api/jobs.rs`: add to `CreateJob`:

```rust
PublishAudiobook {
    transcript: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    series: Option<String>,
},
```

### Step 7 — `web`: `PublishedBadge`

`web/src/components/vocab.rs`, beside `FinalizedBadge`, with the same
doc-comment style:

```rust
/// Whether a finished m4b is in the audiobook library. Rendered only when
/// it is, or when a library is configured to send it to.
#[component]
pub fn PublishedBadge(published: bool) -> impl IntoView {
    if published {
        badge_maybe_glyph(Tone::Success, Some(Glyph::Check), "In library".to_string())
    } else {
        badge_maybe_glyph(Tone::Neutral, None, "Not in library".to_string())
    }
}
```

Export it from `web/src/components/mod.rs`, in the existing `pub use
vocab::{…}` list.

### Step 8 — `web`: the audit page control

All changes go in `web/src/pages/audit.rs`, in the existing "Finalized
audio" panel. **Do not restructure the finalize code.** It stays exactly
as is, including its use of `Tone::Info` for failures; this step uses
`Tone::Danger` for publish failures, which is the guide's rule, and
leaves finalize alone.

**New signals**, next to the finalize ones:

```rust
// Series that contain this transcript's book; a choice is needed only
// when there are two or more.
let book_series = RwSignal::new(Vec::<Series>::new());
let publish_series = RwSignal::new(String::new()); // chosen series id; "" = none yet
let publish_pending = RwSignal::new(false);
let publish_status = RwSignal::new(None::<(Tone, String)>);
```

**Loading.** In `reload`, inside the existing `get_transcript` task:
on `Ok(t)`, keep `let book = t.book.clone();` before
`transcript.set(Some(t))`. Then:

```rust
match list_series().await {
    Ok(all) => book_series.set(
        all.into_iter().filter(|s| s.members.books().contains(&book)).collect(),
    ),
    Err(e) => error.set(Some(e.to_string())),
}
```

Import `list_series` and `Series` from `crate::api::library`.

**Action.** `run_publish`, shaped like `run_finalize` but **without a
confirm dialog**. Publishing deletes only the local copy; the library
keeps the file.

```rust
let run_publish = move |_| {
    let id = transcript_id();
    let series = (book_series.with(Vec::len) >= 2).then(|| publish_series.get());
    publish_pending.set(true);
    publish_status.set(Some((Tone::Info, "Starting…".to_string())));
    spawn_local(async move {
        let job = match create_job(&CreateJob::PublishAudiobook { transcript: id, series }).await {
            Ok(job) => job,
            Err(e) => {
                publish_pending.set(false);
                publish_status.set(Some((Tone::Danger, format!("Failed to start: {e}"))));
                return;
            }
        };
        let outcome = await_job_with(&job.id, |status| match status {
            JobStatus::Queued => publish_status.set(Some((Tone::Info, "Queued…".to_string()))),
            JobStatus::Running { .. } => {
                publish_status.set(Some((Tone::Info, "Copying to the library…".to_string())));
            }
            _ => (),
        })
        .await;
        publish_pending.set(false);
        match outcome {
            Ok(finished) => match finished.status {
                JobStatus::Succeeded => {
                    publish_status.set(None);
                    reload();
                }
                JobStatus::Failed { reason } => {
                    publish_status.set(Some((Tone::Danger, format!("Failed: {reason}"))));
                }
                JobStatus::Cancelled => {
                    publish_status.set(Some((Tone::Info, "Cancelled.".to_string())));
                }
                JobStatus::Queued | JobStatus::Running { .. } => unreachable!(
                    "await_job_with only returns once the job leaves Queued/Running"
                ),
            },
            Err(e) => publish_status.set(Some((
                Tone::Danger,
                format!("Failed to check job status: {e}"),
            ))),
        }
    });
};
```

`Failed to start: {e}` carries the server's 400 message. Since the
previous round's fix, that is the readable problem sentence.

**Header badge.** In the panel header's `.cluster`, right after
`<FinalizedBadge … />`, render
`<PublishedBadge published=f.published />` when
`finalized.get()` is `Some(f)` **and** (`f.published ||
f.can_publish()`). Otherwise render nothing. With no library configured
and nothing published, the concept doesn't apply.

**Body.** Place it after the existing finalize `<Show>` button, still
inside the panel. Render reactively from `finalized.get()`:

- **`None`:** nothing.
- **`Some(f)` with `f.published`:**
  `<p class="hint">"In your Audiobookshelf library at " {f.path}</p>`.
  The path is plain text, not `.id` (it isn't an opaque id).
- **`Some(f)` with `!f.published && f.can_publish() && f.revision ==
  revision`, or `publish_pending.get()`:** render the form below.
  `revision` is the transcript revision already bound in the view. A
  stale m4b isn't offered: `FinalizedBadge` already says "Stale", and
  the server would refuse it anyway.
- **Anything else:** nothing.

The form:

```rust
view! {
    <div class="stack">
        <p class="hint">
            "Copies the m4b into your Audiobookshelf library, asks it to rescan, then deletes the copy here."
        </p>
        {move || (book_series.with(Vec::len) >= 2).then(|| view! {
            <label>
                "Series folder"
                <select
                    prop:value=move || publish_series.get()
                    on:change=move |ev| publish_series.set(event_target_value(&ev))
                    disabled=move || publish_pending.get()
                >
                    <option value="">"Choose a series…"</option>
                    {book_series.get().into_iter().map(|s| view! {
                        <option value=s.id.clone()>{s.name.clone()}</option>
                    }).collect_view()}
                </select>
                <span class="field-hint">
                    "This book is in several series — pick the one its library folder goes under."
                </span>
            </label>
        })}
        <button
            class=if is_final { "btn btn-primary" } else { "btn" }
            on:click=run_publish
            disabled=move || {
                publish_pending.get()
                    || (book_series.with(Vec::len) >= 2 && publish_series.with(String::is_empty))
            }
        >
            {move || if publish_pending.get() {
                view! { <Icon glyph=Glyph::Spinner size=IconSize::Sm /> "Sending…" }.into_any()
            } else {
                view! { <Icon glyph=Glyph::Upload size=IconSize::Sm /> "Send to library" }.into_any()
            }}
        </button>
    </div>
}
```

- **Why the button is primary only when `is_final`:** when the transcript
  isn't finalized, "Finalize audiobook" is the panel's `.btn-primary`,
  and there can be only one.
- **Why it's disabled until a series is chosen:** the request cannot
  succeed without a choice. That is a momentary block on an available
  action, which the guide allows, not a control that can never work.

Below the form (still inside the panel), add:

```rust
<Show when=move || publish_pending.get()>
    <ProgressBar completed=Signal::derive(|| 0) total=Signal::derive(|| 0) label="Sending to library" />
</Show>
{move || publish_status.get().map(|(tone, message)| view! { <Alert tone=tone message=message /> })}
```

Check `ProgressBar`'s prop types in `web/src/components/progress.rs`, and
match how the finalize bar passes `Signal::derive`.

Imports: add `PublishedBadge` to the `crate::components::{…}` list, and
`list_series`/`Series` as above. `event_target_value` comes from
`leptos::prelude::*`, which is already imported.

### Step 9 — `web`: `/styleguide`

In `web/src/pages/styleguide.rs`:

- In `StatusVocabulary`'s `rows` array, after the three `"Finalized"`
  rows, add:
  ```rust
  ("Library", "in library", "Success", "Check", "In library"),
  ("Library", "not in library, library configured", "Neutral", "—", "Not in library"),
  ("Library", "no library configured", "—", "—", "no badge"),
  ```
- Where the page demos status badges (the cluster around line 567 with
  "Not analyzed" / "Nothing flagged" / "3 flagged"), add
  `<PublishedBadge published=true />` and
  `<PublishedBadge published=false />`, rendered through the component
  itself. Import it.

### Step 10 — docs

- **`docs/ui-styleguide.md`.**
  - §6 table: after the `Finalized | absent` row, add the same three
    `Library` rows (Concept | Condition | Tone | Glyph | Label).
  - Add one sentence under the table: like an unreviewed segment, no
    library configured means no badge, because the concept doesn't apply.
  - §11's `audit.rs` row: append "; `PublishedBadge` and a "Send to
    library" control (series picker only when the book is in several
    series)".
- **`docs/architecture.md`.** In the Decisions entry "The audiobook
  library is the permanent home…", replace the sentence about
  `FinalizedAudio` gaining `relocate(path)` with this:
  `FinalizedAudio` records a `published` flag set by
  `mark_published(path)`, which also moves its handle to the library copy.
  The flag is stored (old rows default to unpublished) and reported by
  `GET /transcripts/{id}/audio` along with a `publish` link when a library
  is configured. The web UI's audit page offers "Send to library" from
  it. The entry's other details stay.

## Acceptance checks

The full root `/check` suite is implied. If the user's running dev server
locks `target/debug/bin.exe`, run `bin`'s tests with `CARGO_TARGET_DIR`
under the scratchpad (`C:/Users/RVANVO~1/AppData/Local/Temp/claude/fe5b0da8a434009a/88d83e91-eeba-43ff-ac1b-e10165728c73/scratchpad/target`).
Never kill a user process. Beyond the suite:

1. `grep -rn "relocate" crates docs/architecture.md` finds nothing.
2. `cargo test -p domain --doc finalized_audio` passes.
3. `cargo test -p adapter-store finalized_audio` passes, including the
   legacy-row unit test and the published round trip.
4. `cargo test -p app publish_audiobook` passes, including the new
   assertions.
5. `cargo test -p bin --test http_smoke` passes 2/2, including the
   `published` false→true and `publish`-link assertions.
6. **Web package**, from `web/`, with the target dir under the scratchpad
   (`.../scratchpad/target-web`) so the user's `trunk serve` isn't
   disturbed:
   - `cargo fmt --check`: clean.
   - `cargo clippy --target wasm32-unknown-unknown`: **zero warnings**.
     That is the baseline measured while planning; keep it.
   - `trunk build --dist <scratchpad>/web-dist`: succeeds.
7. `grep -n 'style=' web/src/pages/audit.rs` finds nothing new (there were
   none). No Unicode stands in for an icon.
8. **Visual check: done by the verifier, not the implementer.** It needs
   the user to restart their dev stack with a library configured
   (`cargo xtask --library-dir forge-out/library --abs-url
   http://localhost:13378 --abs-library-id <id> --abs-token …`).
   - Screenshot the audit page of a finalized transcript before and
     after "Send to library", and `/styleguide` in both themes.
   - Also check: no publish control or library badge when `bin` runs
     without library flags; the series picker appears only for a book in
     ≥2 series.

## Out of scope

- `book_detail.rs` badges (user chose the audit page only).
- Showing ABS-side details (item link, scan status), cover art, or tags.
- Any change to finalize's UI, including its `Tone::Info`-for-failure
  alert.
- A "send again"/rescan button for an already-published book. It is
  hidden by design; republishing does nothing visible.
- New CSS, new icons, new endpoints, and any change to the publish job or
  the `LibraryPublisher` port.
- Putting the staleness check into the `publish` link (the route doesn't
  load the transcript; the UI handles it).

## Risks / notes for the implementer

- **`from_stored`'s new parameter** breaks exactly two call sites: the
  domain doctest and `adapter-store/src/finalized_audio.rs`. The
  compiler lists them. Don't add a second constructor to avoid it.
- **`mark_published` on an already-published record** (the
  idempotent-republish path, where the new path equals the old) must
  succeed and leave it published. That falls out of the sketch; don't add
  a guard that errors.
- **Leptos `<select>`.** Bind with `prop:value` plus `on:change` reading
  `event_target_value(&ev)`, as sketched. `bind:value` on a `<select>`
  is unreliable across Leptos 0.8 point releases. If the selection
  doesn't stick, check that the `<option>`s render before `prop:value`
  applies; the placeholder option with `value=""` covers the initial
  state.
- **Signal closures capturing `f`.** `FinalizedAudio` isn't `Copy`.
  Clone what each `move ||` closure needs (`f.path.clone()`) rather than
  restructuring the panel.
- **Clippy on `web` uses default lints** (not pedantic). Zero warnings is
  the bar. Don't add `#[allow]`; `dead_code` on `path` goes away
  because the page now reads it.
- **Don't run `trunk serve` or touch ports 3000/8080.** The user's dev
  stack is on them. `trunk build` with a scratch `--dist` is enough to
  prove the UI compiles and bundles.
- If `trunk build` fails with a wasm-bindgen version mismatch, that is
  environmental (the guide pins trunk 0.21.14). Report it; don't change
  `web/Cargo.toml`.

## Routing log

- **Implementer:** the `plan-implementer` agent (cheaper model), one
  dispatch, ~16 minutes, 62 tool calls.
- **Round-trips:** 0. One hand-fix, found by check 8 (below).
- **Diff audit.** Compared against a tree snapshot taken just before
  dispatch. 14 files changed, all on the files table. No change to
  `web/style.css`, `book_detail.rs`, the finalize UI,
  `adapter-audiobookshelf`, the `LibraryPublisher` port, `testing.rs`, or
  `.env` (absent from both snapshots). No `#[allow]` added; one removed
  (`dead_code` on `FinalizedAudio::path`, as planned). No new dependency
  edge or crate.
- **Load-bearing behaviour, checked by reading the code:**
  - **Domain:** `mark_published` validates before mutating (an empty path
    leaves both `path` and `published` untouched; the doctest covers both
    the already-published and the never-published case), and an
    already-published record can be marked again.
  - **Store:** the row's `published` is `#[serde(default)]`, with a
    legacy-JSON unit test.
  - **HTTP:** the `publish` link appears only when
    `state.publisher.is_some()`, and the self link is unchanged.
  - **UI:**
    - The badge appears only when `published || can_publish()`.
    - The form is offered only for a non-stale, unpublished m4b (or while
      pending).
    - The series `<select>` appears only for ≥2 series, and the button
      waits for a choice.
    - `btn-primary` only when the transcript is finalized, so it never
      sits beside "Finalize audiobook".
    - Spinner + "Sending…" while pending; indeterminate bar.
    - Failures use `Tone::Danger` with the server's message. Finalize's
      own alert is untouched.
- **Deviations (accepted):**
  - `docs/architecture.md`'s Details bullet also said "relocated"; it now
    says "published", which acceptance check 1 required.
  - `cargo fmt` reflowed some edits.
- **Check suite, re-run independently:**
  - `cargo fmt --all -- --check` clean.
  - `cargo clippy --workspace --all-targets` zero warnings (only the
    upstream `esaxx-rs` note).
  - `check-deps.py` "dependency direction OK".
  - `cargo test --workspace --exclude bin` 278 passed / 0 failed.
  - `cargo test -p bin` (scratch target; the user's `bin.exe` is
    running): 5 + `http_smoke` 2 + `smoke` 1 passed.
- **Acceptance checks:**
  - 1 (`relocate` grep empty), 2–5 (via the full runs above), 6 (web
    `cargo fmt --check` clean, wasm clippy **zero** warnings, `trunk build`
    to a scratch `--dist` succeeded), and 7 (no `style=`, no icon-standing
    Unicode in `audit.rs`/`vocab.rs`) all passed.
  - **8 (visual)**, against the user's restarted `cargo xtask` (bin with
    `.env`'s test-library flags), headless Chrome, both themes:
    - Audit page of a finalized, unpublished transcript: "Finalized" and
      "Not in library" badges in the header, the hint, and the primary
      "Send to library" button with its Upload icon. Passed after one fix:
      the button rendered **full-bleed**, because it sits in a `.stack`
      (column flex, `align-items: stretch`). The plan kept `style.css`
      off-limits, and the implementer correctly didn't touch it. Hand-fixed
      with `.stack > .btn, .stack-tight > .btn { align-self: flex-start; }`
      beside the existing `.stack > .badge` rule (the same defect class the
      design-system round fixed for `.stacked-form`). The book page's
      wrapped button is unaffected.
    - `/styleguide`: the two Library rows in the vocabulary table and both
      `PublishedBadge` demos render (checked in the DOM).
    - The click itself, and the "In library" state after it, are left to the
      user: publishing moves a real m4b into the test library.
