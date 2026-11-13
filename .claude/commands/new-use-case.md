---
description: Add a use case to `app` test-first, with any new ports and in-memory fakes
argument-hint: <UseCaseName> [short description of the behavior]
---

Add the use case described by: $ARGUMENTS

Follow the `ports-and-adapters` and `testing-patterns` skills. Steps:

1. Read `docs/architecture.md` to see whether this use case already has a place
   in the model (job kind? sync? which ports?). If its behavior is ambiguous or
   would change a crate boundary or domain invariant, ask before building.
2. List the domain rules involved. Any decision logic goes into a **pure
   function in `domain`** first (test-first, per `domain-modeling`).
3. Identify the ports it needs. Reuse existing ones; add a new port to `app`
   only for something that varies or must be faked.
4. Write the failing tests first against in-memory fakes in `app::testing`: a
   doctest on the use case for the happy path, and `#[cfg(test)]` cases for each
   port-error path and (for job-backed work) cancellation and resume.
5. Implement the use case as a struct holding its ports (generics by default).
   For job-backed behavior, create the `Start*` (preflight, persist, enqueue)
   and `Run*` (worker-called, resumable) halves.
6. Run `/check`. Update `docs/architecture.md` (use-case table, ports list).
7. Summarize: files touched per layer, any new port or dependency edge, and any
   open questions you hit.

Do not add an adapter in this command; list which adapter work remains.
