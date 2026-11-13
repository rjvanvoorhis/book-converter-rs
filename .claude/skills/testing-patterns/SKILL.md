---
name: testing-patterns
description: Use when writing or changing tests in Audiobook Forge. Doctests are the primary unit-test style so examples live next to the implementation; covers what goes in doctests, what doesn't, use-case fakes, and adapter integration tests.
---

# Testing patterns

**Preference: doctests first.** A test case should sit directly above the code
it exercises, double as documentation, and be impossible to drift out of date.
Write the example in the item's `///` comment; `cargo test` (and `cargo test
--doc`) runs it.

## What goes where

| Kind of test | Where | Notes |
|---|---|---|
| Behavior of a public fn/type/method in `domain` or `app` | **Doctest** on that item | Default. One example per distinct behavior, including the error path. |
| Invariant a caller must not be able to break | Doctest with `compile_fail` | e.g. private field, no public constructor. |
| Panic contract (rare; we avoid panics) | Doctest with `should_panic` | |
| Private helpers, `pub(crate)` items, invariants unreachable from outside | `#[cfg(test)] mod tests` in the same file | Doctests only see the public API. |
| Multi-step scenarios, large table-driven cases, property tests | `#[cfg(test)]` module or `tests/` | A doctest that needs 30 lines of setup is a sign to move it. |
| Use cases with fakes | Doctest for the happy path; `#[cfg(test)]` for the error/cancel/resume matrix | Fakes live in `app::testing` (public, behind a `testing` feature if needed). |
| Adapters against real infrastructure | `tests/` integration tests | Temp dirs, testcontainers, recorded fixtures. |

## Writing a good doctest

- Put it under a short summary, in an `# Examples` section. Cover success, then
  each documented failure in the `# Errors` section (clippy pedantic requires
  `# Errors` on fallible public fns anyway; put the failing example there).
- Assert the exact value or error variant, never just `is_ok()`:
  ```rust
  /// # Examples
  /// ```
  /// use domain::pronunciation::{Ipa, PronunciationError};
  ///
  /// assert_eq!(Ipa::parse("/ˈaɪroʊ/")?.as_str(), "ˈaɪroʊ");
  /// assert!(matches!(Ipa::parse("eye-row"), Err(PronunciationError::InvalidIpa(_))));
  /// # Ok::<(), PronunciationError>(())
  /// ```
  ```
- Hide boilerplate with a leading `# ` (imports, builders, the trailing
  `Ok::<(), E>(())`), but keep the line that demonstrates the behavior visible.
- Use `?` in examples (end with `# Ok::<(), E>(())`), not `unwrap()`, so the
  example models real usage.
- Show *state unchanged on error* for mutators: call the failing method, then
  assert the observable state is untouched.
- Use deterministic inputs only: fixed `Uuid::from_u128`, fixed `Millis`; no
  clock, randomness, or filesystem.
- Prefer small named helper constructors in the example over big literals; if
  the same hidden setup repeats across many items, expose a tiny public
  constructor for tests via `domain::testing` (feature `testing`) rather than
  copying it.
- Keep each example short enough to read in one glance. Prose first, then the
  example, then edge cases.

## Doctest limits to remember

- Each doctest compiles as a separate crate against the *public* API, so it
  can't touch private fields or `pub(crate)` items. If you want to test a
  private rule, test it through a public method or use `#[cfg(test)]`.
- They compile slower than unit tests. Group related assertions into one
  example instead of many tiny ones; don't make a doctest per assertion.
- A doctest shows up as `src/file.rs - Type::method (line N)`. Failures point at
  the doc line; read them like normal failures.
- Mark non-runnable illustrations `no_run` (compiles only) or `ignore` (last
  resort; explain why in prose).

## Fakes and mocks

- Hand-written in-memory fakes implementing the port traits, not `mockall`.
  Fakes are small, public in `app::testing`, and used by doctests, unit tests,
  and `bin`-level smoke tests.
- Reach for `mockall` only when asserting call patterns is the point.

## Running

```
cargo test --workspace            # unit tests + doctests
cargo test --doc -p domain        # only doctests for one crate
cargo test -p domain lexicon      # filter by path
```

## Existing code

`domain` was started with `#[cfg(test)]` modules. When you touch an item, move
its public-API cases into a doctest on that item and leave only private or
scenario tests in the test module. Do not mass-rewrite unrelated code; migrate
as you go, or when asked.
