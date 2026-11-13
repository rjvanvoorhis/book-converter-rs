---
name: rust-idioms
description: Use when writing or reviewing Rust in Audiobook Forge to keep it idiomatic rather than a transliteration of Python/C#. Covers ownership, API shape, iterators, errors, async, naming, and clippy pedantic expectations.
---

# Idiomatic Rust in this project

The author knows TypeScript, C#, and Python well, and Rust somewhat. Prefer
Rust's native answer to a pattern over importing the OOP one, and briefly say
*why* when you diverge from what a C#/Python port would do.

## Translating habits

| From C#/Python | In this project |
|---|---|
| Interface + DI container | Trait + generics; construct by hand in `bin` |
| Exceptions | `Result<T, E>` with `thiserror` enums; `?` to propagate |
| Nullable / `None` checks scattered | `Option` handled at the boundary; enums for states |
| Class hierarchy / base `UseCase` | Plain structs and functions; enums for closed sets |
| DTO validators | Parse into newtypes once ("parse, don't validate") |
| Mutable shared state | Ownership + messages; `Arc<Mutex<..>>` only when truly shared |
| Mocking framework | Hand-written fakes of port traits |
| Stringly-typed status/kind | `enum` with data per variant |

## Ownership and API shape

- Take the most general borrowed form: `&str` not `&String`, `&[T]` not `&Vec<T>`.
  Take `impl Into<String>` only when you will store it.
- Return owned values from constructors and repositories; return iterators or
  slices from accessors (`fn segments(&self) -> &[Segment]`,
  `fn timeline(&self) -> impl Iterator<Item = ..> + '_`).
- Private fields + accessors for types with invariants. Expose `&` access; add
  narrow `&mut self` methods that preserve invariants.
- Avoid `.clone()` to quiet the borrow checker; restructure first. Clone small
  values freely, large ones deliberately.
- Prefer `Copy` for small id/value types.
- `mem::replace`/`mem::take` to swap out a value and get the old one.

## Errors

- Library crates (`domain`, `app`, `adapter-*`): `thiserror`. `bin`: `anyhow`.
- Errors carry data (`IdMismatch { index, found }`), derive `PartialEq` so tests
  can compare them, and say what went wrong in `#[error("...")]`.
- Use `#[from]` for layering; map at crate boundaries, don't leak `sqlx::Error`
  through a port.
- No `unwrap`/`expect`/indexing panics in non-test code unless a documented
  invariant makes it impossible; prefer `get`, `ok_or`, `let ... else`.

## Iterators and control flow

- Prefer iterator adapters (`map`, `filter`, `scan`, `sum`) over index loops
  when it reads clearly; use a plain `for` when it reads better.
- `let ... else`, `matches!`, `Option::is_some_and`, `is_none_or` for flat code.
- Exhaustive `match` on enums, no wildcard arm when the enum is ours: adding a
  variant should break the build where it matters.

## Async

- Use cases are runtime-agnostic `async fn`; the runtime (`tokio`) belongs in
  `bin`/adapters. `app` may use `tokio-util` (`CancellationToken`) and `futures`.
- Bounded concurrency with `futures::stream::StreamExt::buffer_unordered(n)`.
- Never hold a `std::sync::Mutex` guard across `.await`.
- Check cancellation between units of work and `select!` around long awaits.

## Naming and docs

- Types `UpperCamel`, functions/modules `snake_case`, consts `SCREAMING_SNAKE`.
- Constructors: `new` (infallible), `parse`/`try_new` (fallible, returns
  `Result`), `from_*` (conversion). Getters have no `get_` prefix. Boolean
  queries read as predicates (`is_zero`).
- Doc comments on public items; `# Errors` section on fallible public fns
  (clippy pedantic requires it); `#[must_use]` on pure getters/constructors.

## Clippy and formatting

`clippy::pedantic` is a warning set. Keep it clean; fix the cause. A targeted
`#[allow(clippy::...)]` needs a one-line reason. `module_name_repetitions` is
already allowed workspace-wide. Run `cargo fmt --all` before finishing.

## When unsure

Say what the idiomatic option is, what the more "ported" option would be, and
the tradeoff, then pick the idiomatic one unless the user says otherwise.
