# Plan 004 — cure the app's amnesia: SQLite-back the seven remaining repositories

Status: ready for implementation
Planned by: strong-model session, 2026-11-13.

## Context / why

`adapter-http`'s `AppState` wires **seven** repositories with
`app::testing` in-memory fakes in production
(`crates/adapter-http/src/state.rs:27-31`, `:95-101`, `:160-169`):
`Series`, `Speaker`, `Attribution`, `Casting`, `PronunciationDict`,
`Analysis`, `Review`. Only `Book`/`Transcript`/`Job`/`FinalizedAudio` are
SQLite-backed.

Consequence today: every speaker you register, every alias you link, every
voice you cast, every review verdict you record, every detected attribution,
every analysis result, and **every pronunciation dict** (the thing plan 003
just built a whole grid editor for) is silently lost when `bin` restarts.
`architecture.md` documents this as a deliberate simplification scoped to
"the narrator-only happy path" — that scoping no longer holds: speaker
detection is real (`adapter-speakers`, plan 002) and the web UI exposes
dicts, casting, speakers, and review as first-class features.

This round makes all seven durable. It is **mechanical**: `adapter-store`
already has every generic helper needed.

Facts the implementer must not re-derive:

- **`SqliteStore` is a document store, and the row helpers already exist.**
  `crates/adapter-store/src/store.rs` provides `save_row`, `get_row`,
  `list_rows`, `delete_row` — all generic over `T: Serialize` /
  `T: DeserializeOwned`, all already running `rusqlite` on
  `tokio::task::spawn_blocking`. **No new SQL, no new helper, and no
  migration machinery is needed.** Each table is `(id TEXT PRIMARY KEY, data
  TEXT NOT NULL)` with the entity's JSON in `data`; the `SCHEMA` const uses
  `CREATE TABLE IF NOT EXISTS`, so adding seven statements to it upgrades an
  existing `forge-out/forge.db` on next open with zero extra work.
- **`crates/adapter-store/src/book.rs` is the canonical simple pattern**
  (`const TABLE`, `fn err`, `*Row` DTOs with hand-written `From`/`rebuild`,
  then the trait impl) and `transcript.rs` is the canonical *nested* one.
  Copy their shape exactly. Domain types never gain `serde` derives — DTOs
  live at the edge (CLAUDE.md).
- **Two domain types cannot be reconstructed from a row yet.**
  `Attribution::new(book, chapters, content_hash, spans)` needs a
  `&[Chapter]` to validate spans against, and `Review::set(transcript, ...)`
  needs a live `&Transcript`. A repository's `get()` has neither. This is
  *exactly* the situation `Analysis::from_stored`,
  `FinalizedAudio::from_stored`, and `Transcript::from_stored` already
  solve (see `architecture.md`'s Decisions: "`Analysis`/`FinalizedAudio`
  gained `from_stored`"). Step 1 adds the same escape hatch to these two.
  Do **not** work around it by having the adapter load the book/transcript
  to re-validate — that would make `get` fail when a book is deleted, and
  would duplicate validation the row already passed once on the way in.
  The other five types *are* fully reconstructible from their existing
  public API — verified:
  - `Series::new(id, name, members)` — complete.
  - `Speaker::new(id, name)` then `add_alias` per alias — `add_alias` only
    rejects empty/whitespace, so replaying stored aliases always succeeds.
  - `PronunciationDict::new(id, name, content)` — complete.
  - `Casting::new(engine)` then `assign(speaker, voice)` per pair —
    `assign` is infallible.
  - `Analysis::from_stored(transcript, revision, flagged)` — already exists.
- **`adapter-http` must not import `adapter-store`** (adapters never depend
  on each other). The existing mechanism is
  `crates/adapter-http/src/dynports.rs`: a `DynStore` `#[async_trait]`
  shadow trait, blanket-implemented for anything implementing the real
  ports, plus a local `StoreHandle(Arc<dyn DynStore>)` newtype that
  implements the real ports back. `DynStore` already shadows four
  repositories "combined — in practice all four are always implemented by
  the one `SqliteStore`". Step 3 extends that same trait to eleven. Read
  that module's doc comment before touching it: it explains precisely why a
  local newtype is required (orphan rules + `Sized`), and that reasoning is
  unchanged.
- **`bin` needs no wiring change.** `crates/bin/src/main.rs:113` already
  passes its one `SqliteStore` as `AppState::new`'s `store` argument; only
  the `St` generic bound widens. Same for
  `crates/bin/tests/http_smoke.rs:304` and `:441`. Only doc comments change.
- **`EngineId`/`VoiceId` are opaque string ids** (`EngineId::parse`,
  `.as_str()`); `BookId`/`SeriesId`/`SpeakerId`/`DictId`/`TranscriptId` are
  UUID ids (`from_uuid`, `Display`); `SegmentId`/`ChapterIdx` are `u32`
  (`::new`/`.get()`); `Millis` is `u64` (`Millis::new`/`.get()`). See
  `crates/domain/src/ids.rs` and how `transcript.rs` already maps each.
- **No new crate dependency anywhere.** `adapter-store` already has
  `serde`/`serde_json`/`rusqlite`/`tokio`/`uuid`. `domain` gains two pure
  functions and no dependency. `scripts/check-deps.py` must stay green.

## Files to touch (and nothing else)

| Path | Crate / layer | Change |
|---|---|---|
| `crates/domain/src/attribution.rs` | domain | add `Attribution::from_stored` + doctest |
| `crates/domain/src/review.rs` | domain | add `Review::from_stored` + doctest |
| `crates/adapter-store/src/store.rs` | adapter | 7 new `CREATE TABLE IF NOT EXISTS` lines in `SCHEMA` |
| `crates/adapter-store/src/series.rs` | adapter | **new** |
| `crates/adapter-store/src/speaker.rs` | adapter | **new** |
| `crates/adapter-store/src/pronunciation_dict.rs` | adapter | **new** |
| `crates/adapter-store/src/casting.rs` | adapter | **new** |
| `crates/adapter-store/src/attribution.rs` | adapter | **new** |
| `crates/adapter-store/src/analysis.rs` | adapter | **new** |
| `crates/adapter-store/src/review.rs` | adapter | **new** |
| `crates/adapter-store/src/lib.rs` | adapter | declare the 7 modules; update the crate doc comment |
| `crates/adapter-store/tests/series.rs` … `review.rs` | adapter | **new** — 7 integration tests |
| `crates/adapter-http/src/dynports.rs` | adapter | extend `DynStore` + blanket impl + `StoreHandle` impls |
| `crates/adapter-http/src/state.rs` | adapter | drop 7 fields, widen `St` bound, update docs |
| `crates/adapter-http/src/routes/library.rs` | adapter | call-site swap only |
| `crates/adapter-http/src/routes/speakers.rs` | adapter | call-site swap only |
| `crates/adapter-http/src/routes/narration.rs` | adapter | call-site swap only |
| `crates/adapter-http/src/routes/audit.rs` | adapter | call-site swap only |
| `crates/adapter-http/src/routes/jobs.rs` | adapter | call-site swap only |
| `crates/bin/src/main.rs` | bin | **doc comment only** (lines 10–19) |
| `docs/architecture.md` | docs | one Decisions entry |

**Must NOT be modified:** `crates/app/**` (no port changes — every trait
being implemented already exists, unchanged); `crates/domain/**` beyond the
two `from_stored` additions; `crates/adapter-store/src/{book,transcript,
job,finalized_audio,clip,queue,voice_sample}.rs`; `crates/adapter-extract`,
`crates/adapter-media`, `crates/adapter-speakers`,
`crates/adapter-tts-pockettts`; `web/**`; any `Cargo.toml`;
`scripts/check-deps.py`; `crates/bin/tests/*.rs` (they must compile
untouched — if one doesn't, something in step 3/4 is wrong).

**New ports:** none. **New dependency edges:** none. **New external
crates:** none. If you find yourself wanting any of the three, stop and
report instead of improvising.

## Steps

### Step 1 — `domain`: two `from_stored` constructors

Follow `Analysis::from_stored`
(`crates/domain/src/analysis.rs:205-225`) verbatim for tone and shape:
`#[must_use] pub const fn`, a doc comment saying it exists for a repository
adapter's load path, that it trusts the row was validated once by `new`
before being saved, and that everything else should use `new`. Add a
doctest to each (`Transcript::from_stored` has one — match that style; per
this repo's doctest convention use `?` with a trailing
`# Ok::<(), Box<dyn std::error::Error>>(())`, never `.unwrap()`).

```rust
// crates/domain/src/attribution.rs, in `impl Attribution`
pub const fn from_stored(
    book: BookId,
    content_hash: ContentHash,
    spans: Vec<DialogueSpan>,
) -> Self { Self { book, content_hash, spans } }

// crates/domain/src/review.rs, in `impl Review`
pub const fn from_stored(
    transcript: TranscriptId,
    entries: BTreeMap<SegmentId, SegmentReview>,
) -> Self { Self { transcript, entries } }
```

Nothing else in `domain` changes. No new imports beyond what each file
already has.

### Step 2 — `adapter-store`: seven repositories

First add to `SCHEMA` in `store.rs` (keep the existing four, keep the
formatting):

```
    CREATE TABLE IF NOT EXISTS series (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS speakers (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS pronunciation_dicts (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS castings (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS attributions (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS analyses (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS reviews (id TEXT PRIMARY KEY, data TEXT NOT NULL);
```

Then one module per repository. **Every module** opens with a `//!` line
matching `book.rs`, declares `const TABLE: &str`, and defines its own local

```rust
fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> XRepositoryError {
    XRepositoryError(Box::new(e))
}
```

Register all seven in `lib.rs`'s `mod` list (alphabetical, alongside the
existing ones). They export nothing new — the impls are on `SqliteStore`.
Replace `lib.rs`'s second doc paragraph (the one saying these seven "can be
added the same way once a caller needs them") with a sentence saying every
repository port in `app::ports::persistence` is now SQLite-backed.

The exact row shapes — **use these, do not invent others**. The rule behind
them: a JSON object key must be a string, so any domain `BTreeMap` whose key
is not already a `String` newtype becomes either a `BTreeMap<String, String>`
(when the value is also a string) or a `Vec` of structs (when it isn't).

**`series.rs`** — table `series`, key `series.id().to_string()`, implements
`SeriesRepository` (`save`/`get`/`list`/`delete`):

```rust
#[derive(Serialize, Deserialize)]
enum MembershipRow { Ordered(Vec<String>), Unordered(Vec<String>) }

#[derive(Serialize, Deserialize)]
struct SeriesRow { id: String, name: String, members: MembershipRow }
```

`rebuild` parses each book UUID into a `BookId`, builds
`Membership::Ordered(Vec<BookId>)` or
`Membership::Unordered(BTreeSet<BookId>)` (collect into the set), then calls
`Series::new(id, &row.name, members)`.

**`speaker.rs`** — table `speakers`, key `speaker.id().to_string()`,
implements `SpeakerRepository` (`save`/`get`/`list`/`delete`):

```rust
#[derive(Serialize, Deserialize)]
struct SpeakerRow { id: String, name: String, aliases: Vec<String> }
```

`rebuild`: `let mut speaker = Speaker::new(id, &row.name).map_err(err)?;`
then `for alias in &row.aliases { speaker.add_alias(alias).map_err(err)?; }`.
`Speaker::aliases()` returns `&BTreeSet<String>` — collect it to a `Vec` on
save; its order is already deterministic.

**`pronunciation_dict.rs`** — table `pronunciation_dicts`, key
`dict.id().to_string()`, implements `PronunciationDictRepository`
(`save`/`get`/`list`/`delete`):

```rust
#[derive(Serialize, Deserialize)]
enum DictContentRow {
    Respelling(BTreeMap<String, String>),
    Ipa(BTreeMap<String, String>),
}

#[derive(Serialize, Deserialize)]
struct DictRow { id: String, name: String, content: DictContentRow }
```

Map with `Term::as_str`/`Respelling::as_str`/`Ipa::as_str` on the way out
and `Term::parse`/`Respelling::parse`/`Ipa::parse` on the way back, then
`PronunciationDict::new(id, &row.name, content)`.

**`casting.rs`** — table `castings`, key
`casting.engine().as_str().to_owned()` (an `EngineId` is an opaque string,
not a UUID), implements `CastingRepository` (`save`/`get`/`reassign` — this
port has no `list`/`delete`):

```rust
#[derive(Serialize, Deserialize)]
struct CastingRow { engine: String, assignments: BTreeMap<String, String> }
```

(speaker UUID string → voice id string, from `Casting::assignments()`.)
`rebuild`: `Casting::new(EngineId::parse(row.engine).map_err(err)?)` then
`assign` per pair.

`reassign` is the one method with real behaviour. Implement it as:
`list_rows::<CastingRow>(TABLE)` → `rebuild` each → call
`Casting::reassign(old, new)` on each → `save_row` each back.

**Do not** rewrite the assignment map directly in the row.
`Casting::reassign` carries a deliberate rule — if `new` already has a
voice, `old`'s assignment is dropped rather than overriding it
(`architecture.md`'s Decisions) — and re-implementing that in the adapter is
exactly the duplication this codebase avoids. Re-saving every row (not just
changed ones) is fine; there are two engines in practice. This is not
transactional across rows, matching the in-memory fake
(`crates/app/src/testing.rs:422-430`) — fine for a single-process app, and
worth a one-line comment saying so.

**`attribution.rs`** — table `attributions`, key
`attribution.book().to_string()`, implements `AttributionRepository`
(`save`/`get` only):

```rust
#[derive(Serialize, Deserialize)]
struct DialogueSpanRow { chapter: u32, start: usize, end: usize, label: String }

#[derive(Serialize, Deserialize)]
struct AttributionRow { book: String, content_hash: String, spans: Vec<DialogueSpanRow> }
```

`DialogueSpan` is a plain public-field struct: `chapter: ChapterIdx`
(`.get()`/`ChapterIdx::new`), `range: Range<usize>`, `label: SpeakerLabel`
(`.as_str()`/`SpeakerLabel::parse`). `rebuild` ends at
`Attribution::from_stored(book, ContentHash::new(row.content_hash).map_err(err)?, spans)`
— that call is **infallible**, so no `?` on it.

**`analysis.rs`** — table `analyses`, key
`analysis.transcript().to_string()`, implements `AnalysisRepository`
(`save`/`get`/`delete`):

```rust
#[derive(Serialize, Deserialize)]
enum IssueKindRow { DeadAir, NoiseArtifact }

#[derive(Serialize, Deserialize)]
struct FindingRow { start_ms: u64, end_ms: u64, kind: IssueKindRow }

#[derive(Serialize, Deserialize)]
struct SegmentAnalysisRow { segment: u32, findings: Vec<FindingRow> }

#[derive(Serialize, Deserialize)]
struct AnalysisRow { transcript: String, revision: u64, flagged: Vec<SegmentAnalysisRow> }
```

`Finding.range` is a `Range<Millis>` — `Millis::get()` out, `Millis::new()`
back. `rebuild` ends at
`Analysis::from_stored(transcript, row.revision, flagged)` (already exists,
infallible). The only fallible part is parsing the transcript UUID.

**`review.rs`** — table `reviews`, key `review.transcript().to_string()`,
implements `ReviewRepository` (`save`/`get`/`delete`):

```rust
#[derive(Serialize, Deserialize)]
enum ReviewStatusRow { Ok, Flagged, Fixed }

#[derive(Serialize, Deserialize)]
struct SegmentReviewRow { segment: u32, status: ReviewStatusRow, note: Option<String> }

#[derive(Serialize, Deserialize)]
struct ReviewRow { transcript: String, entries: Vec<SegmentReviewRow> }
```

`Review::entries()` is a `&BTreeMap<SegmentId, SegmentReview>` — flatten to
the `Vec` on save, collect back into a `BTreeMap` for
`Review::from_stored(transcript, entries)`. Always write
`ReviewStatusRow::Ok` fully qualified in match arms so it is never confused
with `Result::Ok`.

### Step 3 — `adapter-http`: extend `DynStore`, then drop the seven fields

**3a.** In `dynports.rs`, add the seven ports to `DynStore`'s three places:
the trait declaration, the `impl<T> DynStore for T where T: ...` blanket
impl (add the seven traits to the `where` clause), and a new
`impl XRepository for StoreHandle` block per port. Method names, chosen to
stay unique across the whole trait:

| Port | `DynStore` methods |
|---|---|
| `SeriesRepository` | `save_series`, `get_series`, `list_series`, `delete_series` |
| `SpeakerRepository` | `save_speaker`, `get_speaker`, `list_speakers`, `delete_speaker` |
| `PronunciationDictRepository` | `save_dict`, `get_dict`, `list_dicts`, `delete_dict` |
| `CastingRepository` | `save_casting`, `get_casting`, `reassign_casting` |
| `AttributionRepository` | `save_attribution`, `get_attribution` |
| `AnalysisRepository` | `save_analysis`, `get_analysis`, `delete_analysis` |
| `ReviewRepository` | `save_review`, `get_review`, `delete_review` |

Each blanket-impl body is a one-liner in the existing style, e.g.
`SeriesRepository::save(self, series).await` (fully qualified — required,
since `self` implements many traits with a `save` method). Each
`StoreHandle` body is `self.0.save_series(series).await`. Extend the module
doc's first sentence and `DynStore`'s own doc comment to say eleven
repositories rather than four; the newtype/orphan-rule paragraph stands as
written. Add the new imports to the existing `app::ports::persistence::{…}`
and `domain::{…}` use lists.

**3b.** In `state.rs`:

- Delete these seven `AppState` fields: `series`, `speakers`,
  `attributions`, `castings`, `dicts`, `analyses`, `reviews` — and their
  seven initializers in `AppState::new`.
- Narrow the `app::testing` import to
  `{FakeAudioProcessor, InMemoryEngineRegistry, InMemoryJobQueue, InMemoryVoiceCatalog}`.
- Widen `AppState::new`'s `St` bound to all eleven repository traits:
  ```rust
  St: BookRepository + TranscriptRepository + JobRepository
      + FinalizedAudioRepository + SeriesRepository + SpeakerRepository
      + PronunciationDictRepository + CastingRepository
      + AttributionRepository + AnalysisRepository + ReviewRepository
      + Send + Sync + 'static,
  ```
  with the matching `use app::ports::persistence::{…}` additions.
- Update the module doc (lines 9–11) and `AppState::new`'s doc (the
  "Everything else — Series/Speaker/… — starts out backed by a fresh,
  empty, never-persisted `app::testing` fake" sentence): the only remaining
  fakes are `processor` (`FakeAudioProcessor`, because no real
  `AudioProcessor` adapter exists yet) and `queue` (`InMemoryJobQueue`,
  in-memory by the one-process design), plus `engines`/`voices`, which are
  deliberate process-local caches, not simplifications.

**3c.** In the five route modules, replace every one of these reads with
`state.store.clone()`:

`&*state.series`, `&*state.speakers`, `&*state.attributions`,
`&*state.castings`, `&*state.dicts`, `&*state.analyses`, `&*state.reviews`

`StoreHandle` is `Clone` (one `Arc` bump) and `state.store.clone()` is
already the surrounding style at these exact call sites — e.g.
`crates/adapter-http/src/routes/audit.rs:447` reads
`SetReviewStatus::new(state.store.clone(), &*state.reviews)`, which becomes
`SetReviewStatus::new(state.store.clone(), state.store.clone())`. Passing an
owned clone rather than a borrow also keeps the `tokio::spawn`ed job tasks
in `routes/jobs.rs` borrow-checking cleanly. There are roughly 45 such
sites; the compiler will list every one you miss.

**Already handled — do not "fix":** `&*state.queue`, `&*state.processor`,
`&*state.engines`, `&*state.voices`, and `&state.ids` stay exactly as they
are. Use-case construction order and arguments do not change — you are only
swapping which value is passed.

### Step 4 — `bin` and docs

`crates/bin/src/main.rs`: **doc comment only**, lines 10–19. The
"deliberately scoped to the narrator-only happy path … casting and
pronunciation dicts are not wired up for real" paragraph is now false.
Replace it with: every repository is SQLite-backed in `forge.db`; the
remaining in-memory pieces are the job queue (one-process design) and
`EngineRegistry`/`VoiceCatalog` (deliberate startup-rebuilt caches), and
audio analysis still runs against `FakeAudioProcessor` because no real
`AudioProcessor` adapter exists yet. Keep the paragraph about
`QuoteSpeakerDetector` and the 4th positional arg unchanged. **No code in
`bin` changes** — `AppState::new(store, …)` at line 113 already passes the
`SqliteStore`.

`docs/architecture.md`: add one entry to Decisions, in the established
voice, recording that all eleven repository ports are now SQLite-backed by
the one `SqliteStore`; that `Attribution`/`Review` gained `from_stored` for
the same reason `Analysis`/`FinalizedAudio`/`Transcript` did (their only
other constructors need a live aggregate the load path doesn't have); that
`DynStore` grew from four repositories to eleven rather than gaining a
second handle, since one `SqliteStore` implements them all; and that the
remaining production fakes are `FakeAudioProcessor` and `InMemoryJobQueue`
only. Also update the earlier `adapter-store` Decisions entry's
parenthetical claiming only four repositories are implemented, so the two
entries don't contradict each other.

## Acceptance checks

The full `/check` suite is implied and must be green:

```
cargo fmt --all
cargo clippy --workspace --all-targets     # pedantic; zero warnings
cargo test --workspace
python3 -I scripts/check-deps.py           # must still print its OK result
```

Beyond it:

1. **Seven new integration tests**, one per repository, in
   `crates/adapter-store/tests/` (`series.rs`, `speaker.rs`,
   `pronunciation_dict.rs`, `casting.rs`, `attribution.rs`, `analysis.rs`,
   `review.rs`), each `#[tokio::test]` against `SqliteStore::open_in_memory()`
   and written in `tests/book.rs`'s style (`.unwrap()` is correct in tests).
   Each must assert a **real round-trip**, `assert_eq!(reloaded, original)`
   — every one of the seven domain types derives `PartialEq + Debug` — plus:
   - `series.rs`: both `Membership::Ordered` (order preserved) and
     `Membership::Unordered`; `list` and `delete`.
   - `speaker.rs`: a speaker with at least two aliases; `list` and `delete`.
   - `pronunciation_dict.rs`: one `DictContent::Respelling` dict **and** one
     `DictContent::Ipa` dict (the kind must survive the round trip); `list`
     and `delete`.
   - `casting.rs`: two engines each with assignments, then one
     `reassign(old, new)` call, asserting afterwards that **both** engines'
     stored castings moved `old`'s voice to `new` — and include one engine
     where `new` already had a voice, asserting that voice was *not*
     clobbered (the `Casting::reassign` rule).
   - `attribution.rs`: at least two `DialogueSpan`s across two chapters,
     built through `Attribution::new` with real `Chapter`s so the saved
     value is genuinely valid; assert `content_hash` and every span survive.
   - `analysis.rs`: a `SegmentAnalysis` with two `Finding`s covering *both*
     `IssueKind` variants; assert `revision` survives (that is the whole
     point of `from_stored`) and that `delete` works.
   - `review.rs`: entries for two segments covering at least two
     `ReviewStatus` variants, one with a note and one without; `delete`.
2. **Two new domain doctests** — `cargo test -p domain --doc` count goes up
   by exactly 2 (41 → 43).
3. **`crates/bin/tests/{smoke,http_smoke}.rs` must pass untouched.** If
   either needs editing, step 3 went wrong.
4. **Durability check against the real stack** (the thing this round exists
   for). With `pocket-tts-adapter` running:
   ```
   cargo run -p bin -- http://localhost:8000
   # in another shell:
   curl -s -X POST localhost:3000/speakers -H 'content-type: application/json' \
        -d '{"name":"Gandalf"}'
   curl -s -X POST localhost:3000/dicts -H 'content-type: application/json' \
        -d '{"name":"test","content":{"type":"respelling","entries":{"Ruby":"ROO-by"}}}'
   # Ctrl+C bin, restart it with the same output dir, then:
   curl -s localhost:3000/speakers
   curl -s localhost:3000/dicts
   ```
   Both must still list what was created — today both come back empty.
   Confirm the request bodies against the live route handlers in
   `crates/adapter-http/src/routes/` before running, rather than trusting
   the shapes above.

## Out of scope

- **A real `AudioProcessor`.** `FakeAudioProcessor` stays wired. Building
  the `DeadAir`/`NoiseArtifact` detectors is its own round.
- **`RegenerateSegments` / `CleanSegments`.** Still stubs; leave them.
- **A durable `JobQueue`.** It is in-memory by the one-process decision.
- **Any `app` port change.** No method is added to any port in this round.
- **Deleting `app::testing`'s in-memory repositories.** They are still the
  fakes every `app` test and doctest uses. Only the *production wiring*
  stops using them.
- **Cascading deletes, indexes, foreign keys, or a normalized schema.**
  This is a document store by an explicit, recorded decision.
- **Reclaiming orphaned rows or clip files.** `DeleteTranscript`'s existing
  cascade behaviour is unchanged.
- **`web/`.** The REST API's shape does not change.

## Risks / notes for the implementer

- **The biggest trap is `Casting::reassign`.** Rebuild the domain `Casting`
  and call its own method; do not edit the stored map directly. The test in
  acceptance check 1 is designed specifically to catch that.
- **Fully qualify trait methods in the `DynStore` blanket impl.** `self`
  implements eleven traits that each have `save`/`get`; a bare
  `self.save(..)` is ambiguous and will not compile. Write
  `SeriesRepository::save(self, series).await`.
- **`async_trait` lifetimes**: `DynStore` methods taking `&Speaker`,
  `&Series`, etc. are fine — the four existing ones already do exactly this.
  If you hit a lifetime error, compare against `save_book` before changing
  signatures.
- **If `cargo clippy` flags `too_many_lines` on `dynports.rs`**, note that
  the lint applies to functions, not impl blocks, so it should not fire; do
  not pre-emptively add `#[allow]`s. Add one only if a specific warning
  actually appears, and say so in your report.
- **Serialization sharp edge**: JSON object keys must be strings. That is
  why `Review`'s entries and `Analysis`'s flagged segments are `Vec`s of
  structs and not maps keyed by `SegmentId`. Do not "simplify" them back
  into `BTreeMap<SegmentId, _>` — `SegmentId` has no `Serialize`, and giving
  it one would put `serde` in `domain`, which is forbidden.
- **A stale `forge-out/forge.db` is not a bug.** `CREATE TABLE IF NOT
  EXISTS` adds the new tables to an existing file on open; they simply start
  empty. You do not need to delete the database — but if you see unexpected
  old data during manual checks, that is why.
- **If the seven `AppState` fields appear to be used anywhere outside
  `crates/adapter-http/src/routes/`**, stop and report — the investigation
  behind this plan found no such use, so a hit means something changed.
- Report anything you touched that is not in the files table above,
  including files a step's prose authorized but the table omitted.

## Routing log

- **Implementer:** Sonnet, via the `plan-implementer` agent type.
- **Round-trips:** 0 — the initial run was accepted as-is.
- **Verification method:** this repo has **no commits yet** (everything is
  untracked), so `git diff` has no baseline. Before dispatching, `crates/`,
  `docs/architecture.md`, and the root `Cargo.toml` were snapshotted to a
  scratchpad directory and the agent's work was diffed against that
  file-by-file. Worth remembering for the next routed round: until there is
  an initial commit, snapshot first or verification is blind.
- **Diff audit:** 12 files modified + 14 added, matching the plan's files
  table **exactly** — nothing under `crates/app/`, no `Cargo.toml` touched
  anywhere, `crates/bin/tests/*` untouched, `crates/bin/src/main.rs` doc
  comment only (confirmed: every changed line in it starts `//!`).
  Layer discipline re-checked directly rather than inferred: `crates/domain/
  src` still contains zero occurrences of `serde`/`tokio`/`async fn`/
  `reqwest`, and `domain/Cargo.toml` still lists only `thiserror` + `uuid`.
- **Both named risks held**, verified by reading the code, not the report:
  `casting.rs`'s `reassign` rebuilds the domain `Casting` from each stored
  row and calls `Casting::reassign` on it (never edits the stored map), and
  every `DynStore` blanket-impl body is fully qualified
  (`SeriesRepository::save(self, series).await`). The casting integration
  test genuinely exercises both halves of the rule — the move case *and* a
  second engine where `new` already had a voice that must not be clobbered
  — so a direct-map-edit implementation would have failed it rather than
  passing quietly.
- **Check suite, re-run independently at this model:** `cargo fmt --all --
  --check` clean; `cargo clippy --workspace --all-targets` zero warnings
  (the only output is the pre-existing upstream `esaxx-rs` C++ build-script
  note); `cargo test --workspace` **0 failures**; `python3 -I
  scripts/check-deps.py` → "checked 9 crate(s) … dependency direction OK".
  Acceptance counts confirmed by targeted runs: `domain` doctests 41 → **43**
  (+2, exactly as specified); all **7** new `adapter-store` integration
  tests pass; `bin`'s `smoke.rs` (1) and `http_smoke.rs` (2) pass **unedited**.
- **Live durability check (acceptance check #4), run at verification:** the
  real `bin` binary against the live `pocket-tts-adapter`, pointed at an
  isolated output dir and port (`127.0.0.1:3100`) so the real
  `forge-out/forge.db` was never written to. `POST /speakers` ("Gandalf")
  and `POST /dicts` ("durability-check", one respelling entry), then the
  process was killed and restarted against the same `forge.db`: both came
  back with their original ids and content intact (`total: 1` each) — the
  exact scenario that returned empty before this round. The resulting
  database holds all eleven tables, with `speakers` and
  `pronunciation_dicts` at 1 row each. **This is the check that proves the
  amnesia is actually cured rather than merely compiling**, and it is the
  one the implementer could not run.
- **Deviations found:** one, and it is benign — `rebuild_span`
  (`attribution.rs`) and `rebuild` (`speaker.rs`) take `&Row` rather than
  `Row` by value, to satisfy clippy pedantic's `needless_pass_by_value`,
  which the plan's sketch didn't anticipate. No `#[allow]` was added
  anywhere, matching the plan's guidance. No scope creep, no unauthorized
  files, no new ports/dependencies/`app` changes.
- **Cosmetic nit, left alone:** `Review::from_stored`'s doctest carries a
  trailing `# Ok::<(), Box<dyn std::error::Error>>(())` without using `?` in
  its body. It compiles and passes; smaller than a round-trip.
- **Verdict:** the routing paid off here. The work was genuinely mechanical
  (seven near-identical row mappers plus a 23-method shadow-trait
  extension), which is exactly the shape a cheap model executes well when
  the plan pins the row shapes and method names in advance. The judgement
  calls that would have been expensive to get wrong — the two `from_stored`
  additions, `reassign`'s delegation to the domain rule, extending
  `DynStore` instead of adding a second handle — were settled in the plan,
  not in the implementer's lap.
