---
description: Review the current changes (or a given path/ref) against the architecture rules
argument-hint: [path or git ref, default: uncommitted changes]
allowed-tools: Bash(git diff:*), Bash(git status:*), Bash(git log:*), Bash(python3 -I scripts/check-deps.py), Read, Grep, Glob
---

Review `$ARGUMENTS` (if empty, the uncommitted diff: `git diff` and `git status`)
against `CLAUDE.md`, `docs/architecture.md`, and the skills `domain-modeling`,
`ports-and-adapters`, and `rust-idioms`.

Run `python3 -I scripts/check-deps.py` first. Then check, in order:

1. **Dependency direction:** new `Cargo.toml` edges, new external crates in
   `domain`/`app`, adapter-to-adapter use, wiring outside `bin`.
2. **Layer purity:** I/O, async, serde, clock/uuid generation, or engine markup
   in `domain`; infrastructure types in `app`; business rules living in an
   adapter or use case that could be a pure `domain` function.
3. **Invariants:** public fields on types with invariants, constructors that
   don't validate, mutation methods that can leave bad state, `Default` that
   yields an invalid value, status strings or nullable-field state machines.
4. **Ports:** ports for things that don't vary, large data passed as `Vec<u8>`,
   `dyn` where generics suffice (or the reverse), missing fakes/tests.
5. **Idioms:** `unwrap`/`expect`/panicking index in non-test code, stringly
   errors, needless clones, C#/Python-isms (see `rust-idioms`).
6. **Tests:** is each new public behavior covered by a doctest on the item
   (success, each error in `# Errors`, and "state unchanged on error" for
   mutators)? Is `#[cfg(test)]` used only for what doctests can't reach? See
   `testing-patterns`.
7. **Docs:** does `docs/architecture.md` need a Decisions/Open-questions update?

Report findings grouped by severity (must fix / should fix / nit), each with
`file:line` and a concrete suggestion. If there are no findings in a category,
say so in a few words. Do not edit files unless asked.
