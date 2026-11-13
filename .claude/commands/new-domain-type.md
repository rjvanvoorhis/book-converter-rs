---
description: Add a type to `domain` test-first with its invariants enforced
argument-hint: <TypeName> [what it represents and its rules]
---

Add the domain type described by: $ARGUMENTS

Follow the `domain-modeling` and `testing-patterns` skills. Steps:

1. State the type's invariants in a sentence each. If any are unclear, ask.
2. Pick the shape (newtype / struct with identity / enum with per-variant data /
   plain data) and say why in one line.
3. Write the failing **doctests** first, on the constructor and each public
   method: valid construction, each invariant violation (assert the exact error
   variant, in the `# Errors` section), and for mutating methods "state
   unchanged on error". Add a `compile_fail` doctest where a private field or
   missing constructor is the invariant. Use `#[cfg(test)]` only for private
   logic doctests can't reach.
4. Implement: private fields, validating constructor (`new`/`parse`), narrow
   accessors, a `thiserror` error enum deriving `Debug, Clone, PartialEq, Eq`.
   No serde, no I/O, no async, no generated ids/time.
5. Register the module in `crates/domain/src/lib.rs`.
6. Run `/check`. Add a line to `docs/architecture.md` (Domain model, and
   Decisions if non-obvious).
7. Summarize: type, invariants, error variants, tests added.
