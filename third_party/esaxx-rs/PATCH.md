# Patch notes

Vendored from crates.io `esaxx-rs 0.1.10` (Apache-2.0).

Sole change: removed the two hard-coded `.static_crt(true)` calls in
`build.rs`, so the CRT follows the target like every other `cc`-built
dependency (the `cc` crate auto-detects the CRT mode from the target
features when `static_crt` is left unset).

Required because `ort`'s prebuilt `onnxruntime` binary (a transitive
dependency via `gline-rs`) is built against the dynamic CRT (`/MD`), and
the two CRTs can't mix in one link — forcing `esaxx-rs`'s C++ objects to
`/MT` produced `LNK2038`/`LNK2005` "already defined"/CRT-mismatch errors
when linking any binary or test that pulls in both (e.g.
`cargo test -p adapter-speakers`). See `docs/plans/002-adapter-speakers.md`
step 1b for the full root-cause writeup.

Everything else — including `LICENSE` and `README.md` — is byte-identical
to the published crate.
