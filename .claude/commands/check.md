---
description: Format, lint, test, and verify crate dependency direction
allowed-tools: Bash(cargo fmt:*), Bash(cargo clippy:*), Bash(cargo test:*), Bash(python3 -I scripts/check-deps.py)
---

Run the full project check and report the result concisely.

1. `cargo fmt --all`
2. `cargo clippy --workspace --all-targets` (pedantic is on; zero warnings expected)
3. `cargo test --workspace`
4. `python3 -I scripts/check-deps.py`

If anything fails, fix the cause (don't silence lints without a one-line
reason, don't weaken the dependency rules) and rerun. Finish with one line per
step: pass/fail, plus the test count. If a dependency-direction violation
reveals a design problem (e.g. an adapter needs another adapter), say so and
propose a port in `app` instead of editing the rules.
