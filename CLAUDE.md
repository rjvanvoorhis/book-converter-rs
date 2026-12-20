# Audiobook Forge

A REST API (Rust port of a Python service) that converts books from disparate
sources (folder of text files, epub, URL) into a unified text format and into
audiobooks, with tools to audit and repair narration without regenerating the
whole book.

Architecture is **hexagonal**, expressed as a **Cargo workspace whose crate
dependencies only point inward**. The goal is clean, testable, *idiomatic* Rust.
We port the behaviors and the dependency direction, not Python/C# ceremony. If a
hexagonal convention fights idiomatic Rust, idiomatic Rust wins; say so and
explain the tradeoff.

Full model (use cases, domain types, ports, jobs, decisions, open questions):
@docs/architecture.md

## Crates and dependency direction

```
bin  ──►  adapter-*  ──►  app  ──►  domain
```

| Crate | Role | May depend on (workspace) |
|---|---|---|
| `domain` | Entities, value objects, invariants, pure logic. **No I/O, no async, no serde, no framework types.** | nothing |
| `app` | Use cases and port traits. Orchestration only. No infrastructure crates. | `domain` |
| `adapter-*` | One crate per technology cluster (db, filesystem, ffmpeg, each TTS engine, axum, worker). Implements ports or drives use cases. | `app`, `domain` (never another adapter) |
| `bin` | Composition root: constructs concrete adapters, wires them, starts the server and workers. | anything |

`web/` (a Leptos browser UI) is a deliberate exception to this table: it's a
separate, standalone Cargo package — not a workspace member, not scanned by
`check-deps.py` — because it isn't part of the hexagon at all. It's a pure
HTTP client of `adapter-http`'s REST API, the same relationship curl or a
mobile app would have to it. See `docs/architecture.md`'s Decisions.

Rules, enforced by `scripts/check-deps.py` (run via `/check`):
- Arrows only point inward. `domain` has no workspace dependencies and only
  `thiserror` + `uuid` externally. Adding an external dependency to `domain`
  needs an explicit discussion first.
- Adapters never depend on each other. Shared needs go into a port in `app`.
- Every crate must be named `domain`, `app`, `bin`, or `adapter-<name>`.
- Wiring happens only in `bin`. No DI container; construct by hand.

Built: `adapter-store` (SQLite repos + job queue + clip files), `adapter-extract`
(folder/epub/AO3 HTML), `adapter-media` (ffmpeg: m4b; clip analysis), `adapter-tts-pockettts`,
`adapter-http` (axum REST API; the worker is in-process per the one-process
decision, not a separate `adapter-worker` crate), `adapter-speakers`
(quote-attribution sieve + GLiNER NER), `adapter-audiobookshelf`
(`LibraryPublisher`: move the m4b into an Audiobookshelf library + rescan;
`LibraryCatalog`: list the library's epubs that have no audio and fetch one
for import).
Still planned: more `adapter-tts-<engine>` crates. Start with fewer crates and split when
dependencies diverge.

## Commands

```
cargo fmt --all
cargo clippy --workspace --all-targets      # pedantic is on; keep it clean
cargo test --workspace
python3 -I scripts/check-deps.py            # dependency-direction check
```

Slash commands: `/check` (all of the above), `/review-arch` (review a diff
against these rules), `/new-use-case`, `/new-domain-type`, `/write-plan` and
`/implement-plan` (model-routing workflow: a strong-model session authors a
plan in `docs/plans/`, the `plan-implementer` agent — a cheaper model —
executes it, and the strong model verifies and fills in the plan's routing
log).

**Before changing anything under `web/`, read @docs/ui-styleguide.md.** It is
the visual contract for the UI — design tokens, the icon set, the component
library, and the status vocabulary that maps a domain condition (job state,
review status, staleness) to a fixed tone/glyph/label. `web/style.css` is the
only place raw colors and sizes may appear; `/styleguide` renders every token
and component live, and anything added to `style.css` or `web/src/components/`
belongs on that page too.

The `web/` UI is a separate Cargo package with its own toolchain (not part of
the commands above):

```
cd web
cargo install trunk --locked --version 0.21.14   # once — latest trunk needs a newer rustc than this repo's toolchain
trunk serve                                       # dev server at http://127.0.0.1:8080, expects bin on :3000
trunk build                                       # production build to web/dist/
```

`cargo xtask` (see `xtask/src/main.rs`) runs `bin` (built `--release`: this
is the everyday way to start the app) and `trunk serve` together
(interleaved, prefixed output; Ctrl+C stops both):

```
cargo xtask [--engine-url URL] [--bind-addr ADDR] [--output-dir DIR] [--ner-model-dir DIR]
           [--library-dir DIR --abs-url URL --abs-library-id ID --abs-token TOKEN]
```

`--ner-model-dir` points `bin` at a GLiNER model directory (e.g.
`models/gliner_small-v2.1`) for NER-backed speaker detection; omitted,
`adapter-speakers` runs its heuristic-only fallback.

The four `--library-dir`/`--abs-*` flags go together (all or none; `bin`
checks) and enable publishing finished m4b files into an Audiobookshelf
library, and importing that library's epubs that have no audiobook yet: `--library-dir` is that library's folder as this machine sees it,
`--abs-token` an admin's API key. The token can instead come from the
`FORGE_ABS_TOKEN` env var, which keeps it out of shell history; `xtask`
passes it to `bin` only through that env var. `bin` takes the same flags.

Every `xtask` flag also reads a `FORGE_*` env var (`FORGE_ENGINE_URL`,
`FORGE_BIND_ADDR`, `FORGE_OUTPUT_DIR`, `FORGE_NER_MODEL_DIR`,
`FORGE_LIBRARY_DIR`, `FORGE_ABS_URL`, `FORGE_ABS_LIBRARY_ID`,
`FORGE_ABS_TOKEN`), and `xtask` loads those from a git-ignored `.env` at
the repo root first, so a bare `cargo xtask` gets local defaults —
including the Audiobookshelf API key. Precedence: flag, then real
environment, then `.env`. Never commit `.env`.

The web UI's API address is fixed when `trunk` builds it: `FORGE_API_BASE`
(default `http://127.0.0.1:3000`, `bin`'s own default), read with
`option_env!` in `web/src/api/mod.rs`. Set it to reach a `bin` on another
machine, e.g. `FORGE_API_BASE=http://192.168.0.200:3000 trunk serve`, or put
it in `.env` (xtask exports `.env` to `trunk`). `bin` must then listen on an
address that machine can reach (`--bind-addr 0.0.0.0:3000`).

It does *not* start `pocket-tts-adapter` (a separate sibling project) —
have that running first (default `http://localhost:8000`, overridable via
`--engine-url`); `bin` calls it once at startup and fails fast if it's
unreachable.

## Conventions (details in the skills)

- **Parse, don't validate.** Domain types enforce invariants in constructors;
  fields are private; an invalid value is unrepresentable. See skill
  `domain-modeling`.
- **Make illegal states unrepresentable** with enums that carry per-state data
  (job state, dict content, narration mode), not status strings with nullable
  fields.
- **Errors:** `thiserror` enums per layer; adapters map into port-level errors
  via `From`; `anyhow` only in `bin`. Never `unwrap`/`expect` outside tests
  except for a documented invariant.
- **Generics first, `dyn` where selection is at runtime.** Use cases take
  `impl Port`/generic parameters. `EngineRegistry` holds `Arc<dyn TtsEngine>`
  because the engine is chosen per request. See skill `ports-and-adapters`.
- **Ports only for things that vary or must be faked:** persistence, time, ids,
  engines, audio processing, extraction, queue. Do not wrap `serde`/`tracing`.
- **Tests: doctests first.** Test cases live in the `///` docs of the item they
  exercise (success example plus each error in `# Errors`), so they sit next to
  the implementation and can't drift. Use `#[cfg(test)]` only for what doctests
  can't reach (private/`pub(crate)` logic, big scenarios, table-driven cases).
  Use cases are tested against hand-written in-memory fakes of ports (no
  `mockall` unless asserting call patterns is the point). Real adapters get
  integration tests in `tests/` (testcontainers or temp dirs). See skill
  `testing-patterns`.
- **DTOs live at the edge.** No `Serialize`/`Deserialize` or framework
  attributes on domain types. Adapters define their own row/DTO types and map.
- **Large data by handle.** Audio and chapter text cross ports as handles,
  paths, or streams, not `Vec<u8>`.
- **Time/ids/randomness come in through ports**, never `Utc::now()` or
  `Uuid::new_v4()` inside domain or use-case logic.
- Edition 2024, resolver 3. `unsafe` is forbidden workspace-wide.
- See skill `rust-idioms` for ownership, iterator, naming, and API-shape
  guidance.

## Working agreement

- Start from behavior and tests: write the failing test for the rule, then the
  types it needs. Pure logic first, adapters last.
- Keep diffs small and one layer at a time. State which layer you are touching.
- If a change would add a dependency edge, a new external crate to `domain`/`app`,
  or a new port, call it out in the summary.
- Record durable design decisions in `docs/architecture.md` (Decisions section);
  record unresolved ones under Open questions. Don't leave them only in chat.
- Leave open questions open: ask rather than guessing when a decision changes a
  crate boundary or a domain invariant.
