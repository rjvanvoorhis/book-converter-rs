---
name: domain-modeling
description: Use when adding or changing anything in the `domain` crate (entities, value objects, newtypes, state machines, pure logic, domain errors) in Audiobook Forge. Covers invariants, constructors, error types, and test style.
---

# Domain modeling in `domain`

`domain` is pure: no I/O, no async, no serde, no framework or engine syntax, no
clock/uuid generation. Its only external crates are `thiserror` and `uuid`
(types only). If you think you need another, stop and ask.

## Procedure

1. **Name the rule first.** Write the invariant or behavior as a failing
   **doctest** on the item that owns it (see skill `testing-patterns`), then add
   the types it needs. Fall back to `#[cfg(test)] mod tests` only for private
   logic or large scenarios that doctests can't reach.
2. **Choose the shape:**
   - Value with a constraint -> newtype with a private field and a
     `parse`/`new` returning `Result` (see `Term`, `Ipa`, `EngineId`).
   - Thing with identity -> struct with private fields, a validating
     constructor, and narrow mutation methods (see `Transcript`).
   - Thing that is one of several shapes, or has a lifecycle -> enum whose
     variants carry only the data valid in that state (see `DictContent`;
     `JobState` should follow suit). Never a status string plus nullable fields.
   - Plain bag of data with no invariants (e.g. `Rendered`) -> public fields are
     fine.
3. **Constructors enforce every invariant**, so an invalid value cannot exist.
   Mutation methods must preserve invariants and leave state unchanged on error
   (test that: see `failed_replace_does_not_bump_revision`).
4. **Errors:** one `thiserror` enum per module or type, with data in variants
   (`IdMismatch { index, found }`), derived `Debug, Clone, PartialEq, Eq` so
   tests can `assert_eq!` on them. Don't return `String` errors. Don't use
   `anyhow`.
5. **Return all problems when validating a plan** (`Result<_, Vec<Problem>>`),
   not just the first, so callers can show a complete report.
6. **Derive deliberately.** Ids and small values: `Debug, Clone, Copy (if cheap),
   PartialEq, Eq, Hash, PartialOrd, Ord`. Add `Ord` when a type is a `BTreeMap`
   key. Do not derive `Default` if the default would be an invalid value.
7. **Ids:** UUID-backed ids for entities we create (via `uuid_id!`); opaque
   string ids for things an external engine owns (`opaque_id!`). Never generate
   ids, timestamps, or randomness here; take them as parameters.
8. **Text offsets are bytes.** Spans are `Range<usize>` byte offsets and must be
   validated to lie on char boundaries. Build text and spans in a single pass so
   replacements cannot invalidate offsets.
9. **Time is integers.** Use `Millis(u64)`; derive positions (start times) by
   summing rather than storing them.

## Don'ts

- No `Serialize`/`Deserialize` derives, no `sqlx`/`axum` attributes.
- No `Arc`, `Mutex`, `async`, or traits that do I/O. Behavior behind a port
  belongs in `app`.
- No `unwrap`/`expect` outside tests unless guarding a documented invariant
  (and then prefer restructuring so the type system proves it).
- Don't add a field "just in case". Model what a behavior needs.

## Before finishing

`cargo test -p domain && cargo clippy -p domain --all-targets` must be clean,
and `python3 -I scripts/check-deps.py` must pass. If you made a design decision
that isn't obvious from the code, add it to `docs/architecture.md`.
