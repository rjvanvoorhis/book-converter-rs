# Plan 001 — two pocket-tts engines: `pocket-tts-fast` (18M) and `pocket-tts-quality` (100M)

Status: ready for implementation
Planned by: strong-model session, 2026-11-12.

## Context / why

The sibling `pocket-tts-adapter` Python service
(`C:\Users\rvanvoorhis\projects\misc\pocket-tts-adapter`) now loads **two
model tiers at startup** and selects between them **per `/synthesize`
request**: a "fast" tier (the distilled 18M-parameter model, ~2.5x the
throughput but audibly worse prosody) and a "quality" tier (the 100M model,
better prosody, right choice for overnight audiobook renders). This workspace
should expose that choice the way its architecture already models engine
choice: as **two registered engines** — `pocket-tts-fast` and
`pocket-tts-quality` — selected per generation job via the existing
`GenerateParams.engine`, voice catalogs, and castings. No new concept is
needed; the `EngineRegistry` (`EngineId -> Arc<dyn TtsEngine>`) exists for
exactly this.

Facts about the updated service, verified against its source
(`src/pocket_tts_adapter/app.py`) and README — do not re-derive:

- `POST /synthesize` body is now `{"text", "voice", "model"}` where `model`
  is `"fast"` (the default when omitted) or `"quality"` (anything else →
  422). Response is unchanged: WAV body + `X-Duration-Ms` header.
- `GET /health` now returns, alongside the backward-compatible top-level
  `status`/`language`/`workers` (which describe the **fast** tier only):

  ```json
  "models": {
    "fast":    {"language": "english_18m_2026-10", "model_key": "english_18m_2026-10", "workers": {"total": 8, "busy": 0}},
    "quality": {"language": "english",             "model_key": "english",             "workers": {"total": 8, "busy": 0}}
  }
  ```

  Each tier has its **own worker pool** of `POCKET_TTS_WORKERS` replicas, so
  per-tier `models.<tier>.workers.total` is the right `max_concurrency`
  source — the current code's top-level `workers.total` would report the
  fast pool's size for the quality engine.
- `GET /voices` entries are now
  `{"id": ..., "source": ..., "models": ["<model_key>", ...]}` — the model
  keys this voice has a derived state for. Built-in voices list **every**
  loaded model key (they're model-agnostic audio prompts). Cloned voices are
  eagerly derived for all loaded models at upload time, but a
  **legacy-migrated** voice (pre-tiering flat file) exists only in the fast
  bucket — so a voice can genuinely be renderable on one tier and not the
  other. Synthesizing a cloned voice on a tier it has no state for returns
  400 naming the models it *is* available for.
- In single-model mode (`--language X` / `POCKET_TTS_LANGUAGE`), both tiers
  alias to the one loaded model: `models` still contains both `fast` and
  `quality` keys (same `model_key`, same pool). So the shapes above hold in
  every mode; this adapter version simply **requires** the tiered service
  version (the old flat `/health`/`/voices` shapes are not supported — both
  projects are this user's and move together).

Facts about this workspace:

- The engine id `pocket-tts` is hard-coded in exactly one production place:
  `crates/bin/src/main.rs:45` (`const ENGINE_ID`). The strings in
  `crates/app/src/use_cases/jobs/generate_sample.rs` are doctest/test data
  only — leave them alone.
- The web UI is fully dynamic: it populates engine dropdowns from
  `GET /engines` and defaults to the **first** entry
  (`web/src/pages/book_detail.rs:158`, `web/src/pages/narration.rs:107`).
  `InMemoryEngineRegistry` stores engines in a `BTreeMap`
  (`crates/app/src/testing.rs:531`), so `pocket-tts-fast` sorts before
  `pocket-tts-quality` and the UI defaults to fast — matching the service's
  own default tier. **No web/ changes are needed.**
- `reqwest::Client` is an `Arc` around a connection pool; cloning it is cheap
  and shares the pool — `PocketTtsEngine::new`'s doc already says callers
  share one client across engines. Clone it, don't build two.

## Files to touch (and nothing else)

| File | Crate / layer |
|---|---|
| `crates/adapter-tts-pockettts/src/lib.rs` | adapter |
| `crates/adapter-tts-pockettts/tests/pocket_tts_engine.rs` | adapter integration tests |
| `crates/bin/src/main.rs` | composition root |
| `docs/architecture.md` | docs (Decisions entry, step 4) |

Do **NOT** modify: anything in `crates/domain`, `crates/app`,
`crates/adapter-http`, `crates/adapter-store`, `crates/adapter-extract`,
`crates/adapter-media`, `crates/bin/tests/` (both smoke tests wire their own
`SilentTtsEngine` and are unaffected), anything under `web/`, `xtask/`,
`scripts/`, or anything in the `pocket-tts-adapter` project.

No new ports, no new workspace dependency edges, no new external crates
anywhere. The `TtsEngine` trait and every `app` signature stay exactly as
they are — the tier is a constructor parameter of the one adapter, invisible
above the port.

## Steps

### 1. `crates/adapter-tts-pockettts/src/lib.rs` — tier-aware engine

One layer: adapter only.

1. Add a public tier enum (the only new public API besides the changed
   constructor):

   ```rust
   /// Which of the service's two model tiers this engine renders with.
   ///
   /// One `pocket-tts-adapter` instance serves both tiers; register two
   /// [`PocketTtsEngine`]s against the same base URL, one per tier, to
   /// expose both as separate engines.
   #[derive(Debug, Clone, Copy, PartialEq, Eq)]
   pub enum Tier {
       /// The distilled 18M-parameter model: ~2.5x the throughput, weaker
       /// prosody.
       Fast,
       /// The 100M-parameter model: better prosody, slower.
       Quality,
   }

   impl Tier {
       /// The wire name the service uses for this tier.
       #[must_use]
       pub const fn as_str(self) -> &'static str {
           match self {
               Self::Fast => "fast",
               Self::Quality => "quality",
           }
       }
   }
   ```

2. `PocketTtsEngine` gains a `tier: Tier` field;
   `PocketTtsEngine::new(http, base_url, tier)` takes it as a third
   parameter. Update the constructor's doctest (` ```no_run `) to pass
   `adapter_tts_pockettts::Tier::Fast`, and extend its doc comment with a
   sentence saying two engines against one URL share the client.

3. `SynthesizeRequest` gains `model: &'static str`; `render` fills it with
   `self.tier.as_str()`.

4. Reshape the `/health` DTOs and add a private helper both `max_concurrency`
   and `list_voices` use:

   ```rust
   #[derive(Deserialize)]
   struct HealthResponse {
       models: std::collections::HashMap<String, ModelInfo>,
   }

   #[derive(Deserialize)]
   struct ModelInfo {
       model_key: String,
       workers: WorkersInfo,
   }
   ```

   (`WorkersInfo` is unchanged. The old top-level `workers` field is simply
   no longer deserialized — serde ignores unknown fields by default.)

   ```rust
   /// `GET /health`, returning this engine's tier entry.
   async fn tier_info(&self) -> Result<ModelInfo, PocketTtsError> { ... }
   ```

   A `models` map missing this tier's key is a malformed response (the real
   service always emits both tiers); surface it as a new error variant:

   ```rust
   #[error("pocket-tts-adapter /health has no \"{0}\" tier entry")]
   MissingTier(&'static str),
   ```

5. `max_concurrency` becomes `tier_info()` + the existing
   `NonZeroUsize::new(info.workers.total)` ending. Keep the existing
   zero-means-`None` comment.

6. `list_voices` filters to this tier: `VoiceEntry` gains
   `models: Vec<String>`; the method first calls `tier_info()` for this
   tier's `model_key`, then keeps only entries whose `models` contains it
   before parsing ids. This matters for correctness, not cosmetics: the
   `VoiceCatalog` built from this list is what `plan_generation` validates
   castings against, so listing a voice the tier can't render would let
   preflight pass and the job fail mid-render.

7. Update the module-level `//!` docs: `list_voices` now uses both
   `GET /health` and `GET /voices`; note the tier concept and that this
   adapter requires the tiered service version.

Already handled, do not fix: IPA rejection, URL trailing-slash stripping,
error detail extraction (`into_success`), the write-to-destination logic —
all unchanged.

### 2. `crates/adapter-tts-pockettts/tests/pocket_tts_engine.rs` — update and extend

All existing tests construct engines with the two-argument `new`; give them
`Tier::Fast` unless stated otherwise. Specific changes:

- `reports_max_concurrency_from_the_services_worker_count` and
  `max_concurrency_is_none_when_the_service_reports_zero_workers`: replace
  the mocked body with the new shape (top-level fields may stay — they're
  ignored — but `models` with both tier entries must be present). Make the
  two tiers report **different** `workers.total` values and assert a
  `Tier::Fast` engine and a `Tier::Quality` engine each read their own.
  The zero-workers test keeps its meaning with the zero in the engine's own
  tier entry.
- New test: `max_concurrency` (or `list_voices`) against a `models` map
  missing the engine's tier errors with a message containing the tier name.
- `lists_voices_reported_by_the_service`: the mock now needs a `/health`
  mock too (for `tier_info`) and per-voice `models` arrays. Extend it to
  prove filtering: e.g. builtin `alba` with both model keys, cloned `ryan`
  with only the fast key → the fast engine lists both, a quality engine
  lists only `alba`.
- `renders_an_utterance_to_the_destination_path`: add
  `wiremock::matchers::body_partial_json(serde_json::json!({"model": "fast"}))`
  to the mock's matchers so the test fails if the model field is missing or
  wrong. Add a sibling assertion (a second test or a parameterized pair)
  that a `Tier::Quality` engine sends `"model": "quality"`.
- The IPA-rejection and error-detail tests just need the constructor
  updated.

### 3. `crates/bin/src/main.rs` — register both engines

Replace the single `ENGINE_ID`/engine/refresh block (lines 45, 71–82) with:

```rust
const FAST_ENGINE_ID: &str = "pocket-tts-fast";
const QUALITY_ENGINE_ID: &str = "pocket-tts-quality";
```

```rust
let http = reqwest::Client::new();
let engines = InMemoryEngineRegistry::default();
let voices = InMemoryVoiceCatalog::default();
for (id, tier) in [(FAST_ENGINE_ID, Tier::Fast), (QUALITY_ENGINE_ID, Tier::Quality)] {
    let engine_id = EngineId::parse(id).expect("non-empty literal");
    engines.register(
        engine_id.clone(),
        Arc::new(PocketTtsEngine::new(
            http.clone(),
            engine_base_url.clone(),
            tier,
        )),
    );
    RefreshVoices::new(&engines, &voices)
        .run(engine_id)
        .await
        .with_context(|| format!("refreshing {id}'s voice list"))?;
}
```

Imports: `adapter_tts_pockettts::{PocketTtsEngine, Tier}`. The
startup-fails-fast behavior is preserved automatically: `RefreshVoices`
against an unreachable service still errors out of `main`.

### 4. `docs/architecture.md` — record the decision

Append this entry to the Decisions section verbatim (adjust only if
surrounding prose makes a phrase redundant):

> - **The one `pocket-tts-adapter` service is registered as two engines**,
>   `pocket-tts-fast` (the distilled 18M model) and `pocket-tts-quality`
>   (the 100M model), matching the service's own per-request `model` tier
>   selection on `POST /synthesize`. The tier is a constructor parameter of
>   `PocketTtsEngine` — invisible above the `TtsEngine` port, so choosing a
>   tier is just choosing an engine, reusing `EngineRegistry`/castings/
>   voice catalogs with no new concept. Per-tier correctness is real, not
>   cosmetic: each tier has its own worker pool (`max_concurrency` reads
>   `models.<tier>.workers.total` from `GET /health`, not the
>   backward-compat top-level count, which describes the fast pool only),
>   and `list_voices` filters `GET /voices` by the tier's `model_key`, since
>   a legacy-migrated cloned voice can have a derived state for one model
>   and not the other. The adapter now requires the tiered service version;
>   the pre-tiering response shapes are not supported.

## Acceptance checks

The full `/check` suite (fmt, clippy pedantic, workspace tests,
`python3 -I scripts/check-deps.py`) is implied. Beyond it:

1. `cargo test -p adapter-tts-pockettts` — all updated/new wiremock tests
   pass, including: per-tier `max_concurrency` reads differ, quality renders
   send `"model": "quality"`, voice filtering by tier, missing-tier error.
2. Live stack check (requires the sibling `pocket-tts-adapter` running:
   `uv run pocket-tts-adapter` in its own repo — both models are already
   downloaded on this box; `--workers 2` keeps startup light):
   - `cargo run -p bin -- http://localhost:8000` starts cleanly (two voice
     refreshes happen at startup).
   - `curl http://127.0.0.1:3000/engines` → both `pocket-tts-fast` and
     `pocket-tts-quality` listed, fast first.
   - `curl http://127.0.0.1:3000/engines/pocket-tts-quality/voices` → 200
     with the same builtin ids as the fast engine's list.
3. `crates/bin/tests/smoke.rs` and `http_smoke.rs` still pass **unmodified**
   (they never touch this adapter). If either needs editing, the change is
   wrong — stop and report.

## Out of scope

- Any change in the `pocket-tts-adapter` Python project (its tiering is
  done — plan 002 in *that* repo).
- Migrating existing persisted data: transcripts/castings in an existing
  `forge-out/forge.db` reference the retired engine id `pocket-tts` and will
  show as an unknown engine. That's accepted dev-data loss; deleting
  `forge-out/` is the user's call, not the implementer's.
- Web UI work of any kind — the engine dropdowns pick the new engines up
  from `GET /engines` automatically.
- Per-tier capability differences (both report no capabilities), exposing
  tier metadata (model names, speeds) through `adapter-http`, or a
  "recommended tier" concept.
- Supporting the pre-tiering service's response shapes.

## Risks / notes for the implementer

- **If a wiremock test fails after your changes, fix the mock's response
  shape, not the production parsing** — the new shapes in Context are
  verified against the live service's source; the old test bodies mock the
  retired shapes.
- `Tier` must derive `Copy` and `as_str` must be `const fn` + `#[must_use]`
  or clippy pedantic will complain; same for keeping the enum's variants
  documented (`missing_docs_in_private_items` is not on, but public items
  need docs for the doc tests to build cleanly).
- `body_partial_json` is in `wiremock::matchers` — no new dev-dependency
  needed (`serde_json` is already a dev-dependency of the adapter's tests).
- `list_voices` making two HTTP calls (health, then voices) is deliberate —
  don't cache `model_key` on the struct; it's only knowable from the live
  service and `list_voices` runs rarely (startup + explicit refresh).
- `EngineId::parse(...).expect("non-empty literal")` in `bin` follows the
  existing documented-invariant pattern already on `main.rs:71` — keep it.
- If the live check's `GET /engines` shows only one engine, check the
  registration loop actually ran both iterations before suspecting the
  registry: `RefreshVoices` failing on the second engine aborts startup
  with a context naming which engine's refresh failed.

## Routing log

- **Implementer:** Sonnet, via the `plan-implementer` agent type (first use of
  the named agent in this repo — plan 002 in the sibling `pocket-tts-adapter`
  repo had to inline the contract into a `general-purpose` agent).
- **Round-trips:** 0 follow-ups — the initial run was accepted as-is.
- **Verification (strong model):** the repo has no commits, so review was by
  re-reading all four touched files rather than `git diff` (same caveat as
  the sibling repo's plan 002). Every hunk matched its plan step; nothing
  outside "Files to touch" changed; no new dependency edges
  (`check-deps.py`: 8 crates, direction OK). Full suite re-run
  independently: fmt clean, clippy pedantic zero warnings, 162 workspace
  tests + doctests all pass, both `bin` smoke tests unmodified and passing.
- **Live check (run at verification, skipped by the implementer because the
  service was down):** started `pocket-tts-adapter --workers 2` + `bin`
  against it. `GET /engines` → `pocket-tts-fast`, `pocket-tts-quality` (fast
  first, so the web UI defaults to it). Voice filtering proven against real
  data, not just wiremock: the service's startup migrated two legacy cloned
  voices (`simon-small`, `simon-large`) into the fast bucket only, and the
  fast engine listed 29 voices while the quality engine listed exactly the
  27 builtins.
- **Deviations found:** none beyond the two the implementer itself reported,
  both correct: adding the now-required `/health` mock to a pre-existing
  `list_voices` error test (forced by the production change, follows the
  plan's own risk note), and implementing the plan's "one test, A or B"
  instruction as literally one test.
- **Verdict:** routing paid off cleanly — a fully-specified plan produced a
  zero-round-trip implementation; the expensive model's time went to
  investigation (verifying the service's new wire shapes against its source)
  and verification, not mechanical edits.