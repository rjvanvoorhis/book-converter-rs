---
name: ports-and-adapters
description: Use when adding a use case, a port trait, an adapter crate, or wiring in `bin` in Audiobook Forge. Covers where traits live, generics vs dyn, async traits, fakes for tests, error mapping, and dependency rules.
---

# Ports and adapters

```
bin -> adapter-* -> app -> domain
```

## Adding a port (trait in `app`)

1. Define the trait in `app`, expressed in domain types and a port-level error
   enum (`thiserror`). Ports describe what the application needs, not what a
   technology offers (`TranscriptRepository::save`, not `insert_row`).
2. Only create a port for something that varies or must be faked: persistence,
   time, id generation, TTS engines, audio processing, extraction, queue,
   speaker detection. Don't wrap `serde`, `tracing`, or std.
3. Large data crosses by handle: `ClipRef`, paths, streams. Not `Vec<u8>`.
4. Methods take `&self` and return owned domain values. Don't hold references
   into domain data across the boundary.
5. Transactions: pass an explicit transaction handle or expose a closure-based
   `in_transaction`. Do not port a Python/C# unit-of-work object.

## Generics vs `dyn`

- **Default: generics / `impl Trait`** in use cases. Zero-cost, trivially faked.
  ```rust
  pub struct PlaceOrder<R: OrderRepo, C: Clock> { repo: R, clock: C }
  ```
- **`dyn` only where selection is at runtime.** `EngineRegistry` maps
  `EngineId -> Arc<dyn TtsEngine>` because the engine comes from the request.
- Native `async fn` in traits is not dyn-compatible. Use `#[async_trait]` only on
  traits that must be `dyn` (the engine). If generics start leaking through many
  signatures, introduce a small concrete wrapper or `Arc<dyn ...>` at the edge
  rather than spreading bounds everywhere.
- Add `Send + Sync` bounds where the worker pool needs them.

## Writing a use case (`app`)

- A struct holding its ports (or a function taking `&impl Port`); one public
  method per use case. No base `UseCase<I, O>` trait.
- Split fast "Start" from long "Run" for job-backed behavior. `Start*` runs the
  pure preflight (`plan_generation`-style: gather inputs via ports, then call a
  pure function), persists a `Job`, enqueues, returns the `JobId`. `Run*` is
  called by the worker with a `CancellationToken`, reports progress through
  `ProgressSink`, persists each finished unit of work, and skips work already
  done (resumable).
- Keep decisions in `domain` pure functions; the use case only fetches, calls,
  persists. If a use case has an interesting `if`, ask whether it belongs in
  `domain`.
- Errors: a use-case error enum wrapping port errors and domain errors via
  `#[from]`; `?` does the layering.

## Writing an adapter (`adapter-*`)

- Depends on `app` and `domain` only, never on another adapter. Needs another
  adapter's capability? Add or reuse a port in `app`.
- Owns its own DTO/row types and maps to/from domain types. Domain types never
  gain serde derives or SQL attributes.
- Maps technology errors into the port's error enum (`impl From<sqlx::Error>`).
- Engine adapters own their markup: render `Utterance` IPA spans into SSML or
  the engine's own syntax *inside the adapter*.
- Name the crate `adapter-<name>` (the dependency check requires it). Add it to
  the workspace via `members = ["crates/*"]` (automatic) and wire it only in
  `bin`.

## Testing

- Use cases: hand-written in-memory fakes implementing the port traits, kept in
  a public `app::testing` module so doctests can use them. Happy path as a
  doctest on the use case; the error/cancel/resume matrix in `#[cfg(test)]`.
  Prefer fakes over `mockall`. See `testing-patterns`.
- Adapters: integration tests against the real thing (temp dirs, testcontainers,
  a recorded HTTP fixture), one test crate or `tests/` per adapter.
- Always cover: success, each port-error path, cancellation, and resume-after-
  partial-progress for job-backed use cases.

## Checklist

- [ ] Dependency check passes (`python3 -I scripts/check-deps.py`)
- [ ] No infrastructure crate in `app`'s `Cargo.toml`
- [ ] Wiring only in `bin`
- [ ] New port/edge/external crate called out in the summary
- [ ] `docs/architecture.md` updated if a port or use case was added
