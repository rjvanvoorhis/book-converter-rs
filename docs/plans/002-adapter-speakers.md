# Plan 002 — `adapter-speakers`: sieve + GLiNER speaker detection, replacing the no-op stub

Status: ready for implementation (v2 — supersedes the earlier no-external-deps
draft after a user steer; see Context)
Planned by: strong-model session, 2026-11-12.

## Context / why

`ExtractSpeakers` runs end to end today, but against
`NoOpSpeakerDetector` in `crates/adapter-http/src/state.rs:49` — every run
persists an empty `Attribution`, so `Narration::Cast` always silently falls
back to narrator-only and the whole speakers/casting feature chain
(registered speakers, aliases, per-engine castings, the web UI's speaker
pages) has nothing real to work on.

User constraints (do not revisit):

- **No cloud LLMs, no GPU-dependent models.** CPU-only.
- **External dependencies ARE allowed — this is an adapter.** ML frameworks
  with CPU workloads are explicitly acceptable; the user asked for existing
  crates that are good at this rather than hand-rolled-everything.
- **Quote-only spans**: a `DialogueSpan` covers exactly the quoted text
  (quote marks included); attribution tags and action beats ("he said,
  shrugging") stay narrator. With per-character casting, whole-paragraph
  spans would make a character speak their own "he said" tag.

What the ecosystem actually offers (verified 2026-11-12, do not re-derive):

- **No Rust crate performs quote/speaker attribution itself** — it's a
  research-level task (cf. Muzny et al.'s two-stage *sieve* approach,
  https://nlp.stanford.edu/pubs/muzny2017twostage.pdf; BookNLP is Python).
  The attribution pipeline (quote pairing, tag patterns, alternation) is
  ours to implement.
- **NER is well served**: [`gline-rs`](https://crates.io/crates/gline-rs)
  (Apache-2.0, v1.x, "production-grade" per its 1.0.0 release) runs
  [GLiNER](https://github.com/urchade/GLiNER) zero-shot NER models over ONNX
  Runtime (`ort`), CPU-first (its own benchmark: ~4x faster on CPU than the
  Python original). Zero-shot means we ask it for `"person"` entities with
  no fine-tuning, and it can surface both proper names and (often) nominal
  mentions ("the old man"). This replaces the weakest part of a pure
  heuristic design — guessing names from capitalization.
- `gline-rs` API (from its README): `GLiNER::<SpanMode>::new(Parameters::default(),
  RuntimeParameters::default(), "<dir>/tokenizer.json", "<dir>/onnx/model.onnx")`,
  then `model.inference(TextInput::from_str(&[texts...], &["person"])?)` —
  output entities carry sequence index, entity text, label, and probability
  (threshold defaults to 0.5 inside `Parameters`). Recommended span-mode
  model: `gliner_small-v2.1`, ONNX files from
  https://huggingface.co/onnx-community/gliner_small-v2.1 (layout above).
  The predecessor project's own LM Studio usage shows this user runs local
  models comfortably; a one-time HF download is acceptable.
- ONNX Runtime binaries: `ort`'s default feature downloads prebuilt
  platform binaries at **build** time (first `cargo build` of the crate
  needs network); `load-dynamic` is only needed if we wanted a
  user-supplied `onnxruntime.dll` — we don't, use the default.

Facts about this repo the implementer must not re-derive:

- **The port contract** (`crates/app/src/ports/extraction.rs:122`):
  `SpeakerDetector::detect(&self, book: &Book) -> DetectedAttribution
  { content_hash: String, spans: Vec<DetectedSpan { chapter: ChapterIdx,
  range: Range<usize>, label: String } > }`. Spans are **byte** ranges into
  `Chapter::body()`. Labels are raw strings — resolution to registered
  speakers happens at plan time via exact, case-sensitive name/alias match
  (`docs/architecture.md`, Decisions). The port returns raw, unvalidated
  data; `RunExtractSpeakers` validates via `SpeakerLabel::parse` /
  `ContentHash::new` / `Attribution::new`.
- **`Attribution::new`'s validation** (`crates/domain/src/attribution.rs:205`):
  spans must be in non-decreasing `(chapter, start)` order, non-overlapping
  within a chapter, non-empty, in bounds, and on char boundaries.
- **Chapter bodies are already canonicalized**: `RunExtractBook` runs
  `domain::text::canonicalize` on every body, which maps all curly double
  quotes to ASCII `"` (`crates/domain/src/text.rs:35`). `"` is the **only**
  dialogue delimiter to handle. Bodies are paragraph-per-line with blank
  lines between paragraphs.
- **The detector computes the content hash itself** (architecture.md
  decision). It needs stability across runs and sensitivity to any body
  change — equality comparison only.
- **`ChapterIdx::new` takes `u32`** (`crates/domain/src/ids.rs:132`);
  `Book::chapters() -> &[Chapter]`, `Chapter::body() -> &str`,
  `Book::id()` (`crates/domain/src/book.rs:162`).
- **Wiring pattern**: `adapter-http` never imports adapter crates; real
  adapters reach `AppState` via `crates/adapter-http/src/dynports.rs`'s
  shadow-trait + newtype-handle pattern — `DynBookExtractor`/
  `BookExtractorHandle` (`dynports.rs:379-410`) is the template.
  `AppState::new` is called at `crates/bin/src/main.rs:94` and
  `crates/bin/tests/http_smoke.rs:303`/`:439`.
- The workspace member list is the glob `crates/*`; `scripts/check-deps.py`
  allows any `adapter-<name>` crate depending only on `app`/`domain`
  workspace-internally (external crates are unrestricted for adapters).
- **A prior implementation attempt of this plan's v1 was interrupted
  mid-run.** The working tree may already contain partial versions of
  exactly the files below (an `adapter-speakers` crate without NER, edits
  to `dynports.rs`/`state.rs`/`main.rs`/`http_smoke.rs`/docs). There are no
  git commits to diff against. Treat any such content as raw material at
  best: verify every file against THIS plan and rewrite what doesn't
  match — especially `Cargo.toml` (v1 forbade external dependencies; v2
  requires them) and anything referencing a "no external crates" rule.

## Files to touch (and nothing else)

| File | Crate / layer |
|---|---|
| `crates/adapter-speakers/Cargo.toml` | new adapter crate |
| `crates/adapter-speakers/src/lib.rs` | new adapter crate |
| `crates/adapter-speakers/src/quotes.rs` | new adapter crate |
| `crates/adapter-speakers/src/attribute.rs` | new adapter crate |
| `crates/adapter-speakers/src/mentions.rs` | new adapter crate (NER + heuristic mention finding) |
| `crates/adapter-speakers/tests/detector.rs` | adapter integration tests |
| `crates/adapter-http/src/dynports.rs` | adapter-http |
| `crates/adapter-http/src/state.rs` | adapter-http |
| `crates/bin/Cargo.toml` | bin |
| `crates/bin/src/main.rs` | bin |
| `crates/bin/tests/http_smoke.rs` | bin tests (signature fix only) |
| `third_party/esaxx-rs/` | vendored dependency patch (step 1b — new top-level dir, NOT under `crates/`) |
| `Cargo.toml` (workspace root) | `[patch.crates-io]` section only (step 1b) |
| `CLAUDE.md` | docs (step 8) |
| `docs/architecture.md` | docs (Decisions entry, step 8) |

Do **NOT** modify: anything in `crates/domain` or `crates/app`,
`crates/adapter-store`, `crates/adapter-extract`, `crates/adapter-media`,
`crates/adapter-tts-pockettts`, `crates/adapter-http/src/routes/`
(jobs.rs:401 already passes `&state.detector`), `crates/bin/tests/smoke.rs`,
anything under `web/`, `xtask/`, or `scripts/`.

**Dependency edges** (exactly these, no others):
- `adapter-speakers` production deps: `app`, `domain`, `gline-rs = "1"`,
  `thiserror` (workspace), `tokio = { version = "1", features = ["rt"] }`
  (for `spawn_blocking` — NER inference is seconds-to-minutes of CPU work,
  same reasoning as `adapter-extract`'s epub path).
- `adapter-speakers` dev-deps: `tokio` with `rt` + `macros` (async tests),
  `uuid` (workspace, to build `Book`s in tests).
- `bin` gains a dependency on `adapter-speakers`.
- `adapter-http` gains none.

## Steps

### 1. `crates/adapter-speakers/Cargo.toml`

```toml
[package]
name = "adapter-speakers"
description = "SpeakerDetector: quote-attribution sieve with GLiNER (ONNX, CPU) person-mention recognition"
edition.workspace = true
version.workspace = true
license.workspace = true

[dependencies]
app.workspace = true
domain.workspace = true
thiserror.workspace = true
gline-rs = "1"
tokio = { version = "1", features = ["rt"] }

[dev-dependencies]
tokio = { version = "1", features = ["rt", "macros"] }
uuid.workspace = true

[lints]
workspace = true
```

(Match the key layout of `crates/adapter-extract/Cargo.toml`. Check how that
crate spells its `tokio` dependency and mirror it.)

### 1b. Vendor-patch `esaxx-rs` (Windows CRT conflict — fix verified, do not re-derive)

Without this, `cargo test -p adapter-speakers --no-run` fails on Windows
with dozens of `LNK2005 … already defined` errors (`msvcprt.lib` vs
`libcpmt.lib`) and `LNK4098: defaultlib 'LIBCMT' conflicts`. Root cause,
established by inspection — trust it, don't re-debug:

- `ort-sys 2.0.0-rc.9`'s downloaded prebuilt `onnxruntime` is compiled
  against the **dynamic** CRT (`/MD`; its objects reference
  `__imp__localtime64_s` etc. — proven by relinking under `+crt-static`,
  which fails the opposite way with 37 unresolved `__imp_*` externals, so
  do NOT try `-C target-feature=+crt-static`).
- `esaxx-rs 0.1.10` (← `tokenizers` ← `gline-rs`) hard-codes
  `.static_crt(true)` **twice** in its `build.rs`, forcing `/MT` objects
  into the same link. 0.1.10 is the newest release (2023); there is no
  fixed version upstream.

The fix (verified to link cleanly on this machine, 2026-11-13):

1. Copy the crate from the local registry into the repo:
   `cp -r ~/.cargo/registry/src/index.crates.io-*/esaxx-rs-0.1.10 third_party/esaxx-rs`
2. In the copy: delete `.cargo-checksum.json`, and delete the two
   `.static_crt(true)` lines from `build.rs` (the `cc` crate auto-detects
   the CRT mode from the target features when `static_crt` is unset, which
   is the behavior upstream should have had). Keep everything else —
   LICENSE and README included — byte-identical.
3. Add a short `PATCH.md` in `third_party/esaxx-rs/` stating: vendored from
   crates.io `esaxx-rs 0.1.10`, sole change is removing the two hard-coded
   `.static_crt(true)` calls so the CRT follows the target like every other
   `cc`-built dependency; required because ort's prebuilt onnxruntime is
   `/MD` and the two CRTs can't mix in one link.
4. Append to the **workspace root** `Cargo.toml`:

```toml
[patch.crates-io]
esaxx-rs = { path = "third_party/esaxx-rs" }
```

`Cargo.lock` will record the patch — expected, not a problem.
`third_party/` deliberately sits outside `crates/` so the workspace member
glob and `scripts/check-deps.py`'s naming rules never see it.

### 2. `crates/adapter-speakers/src/quotes.rs` — quote-span extraction (pure)

Works on one paragraph at a time. Define:

```rust
/// One quoted span inside a paragraph, byte offsets relative to the
/// paragraph (the caller adds the paragraph's offset within the chapter).
/// `range` includes both quote marks. `unclosed` means the paragraph ended
/// before a closing quote — the fiction convention for a quotation that
/// continues into the next paragraph (which re-opens with its own `"`).
pub(crate) struct QuoteSpan {
    pub range: core::ops::Range<usize>,
    pub unclosed: bool,
}

pub(crate) fn quote_spans(paragraph: &str) -> Vec<QuoteSpan>
```

Algorithm: walk `paragraph.char_indices()`; the first `"` opens a span, the
next `"` closes it (range = open byte index .. close byte index + 1),
alternating. A dangling opener at paragraph end yields a span to
`paragraph.len()` with `unclosed: true`. **Qualify** each span: keep it only
if the text strictly between the quote marks contains at least one
alphabetic char — drops empty/punctuation-only quotes. (Single-word scare
quotes — `the so-called "fix"` — pass this filter but are neutralized by
step 4's rule that only labeled paragraphs emit spans; document that in a
comment.)

Since `"` is one byte and ranges come from `char_indices`, ranges are
automatically non-empty and on char boundaries — the properties
`Attribution::new` checks.

Also here:

```rust
/// Splits a chapter body into paragraphs with their byte offsets:
/// (offset_of_first_byte, paragraph_text), skipping blank paragraphs.
pub(crate) fn paragraphs(body: &str) -> Vec<(usize, &str)>
```

Scan `body.split("\n\n")` with a running offset (`+= part.len() + 2`); skip
empty/whitespace-only parts but still advance the offset; never trim kept
parts (offsets must index the original body exactly); the last paragraph has
no trailing separator.

Unit-test with `#[cfg(test)]`: pairing, dangling opener, qualification
filter, offset correctness across multiple paragraphs including a multi-byte
UTF-8 char before a quote.

### 3. `crates/adapter-speakers/src/mentions.rs` — person-mention finding

The sieve needs to know where person mentions sit inside a narration gap.
Two implementations behind one small internal abstraction:

```rust
/// A person mention found in a narration gap: byte range within the gap
/// text, plus the mention text as the label to emit.
pub(crate) struct Mention {
    pub range: core::ops::Range<usize>,
    pub text: String,
}

pub(crate) enum MentionFinder {
    /// Capitalization heuristic — used when no NER model is configured.
    Heuristic,
    /// GLiNER zero-shot NER, label "person".
    Ner(NerMentions),
}

impl MentionFinder {
    /// Finds person mentions in each gap text. One call per chapter, all of
    /// that chapter's gaps batched together (NER inference is per-batch).
    pub(crate) fn find(&self, gaps: &[&str]) -> Result<Vec<Vec<Mention>>, DetectError>;
}
```

**Heuristic variant** (port of the classical rule, used model-free): a
mention is an optional honorific (`Mr.`, `Mrs.`, `Ms.`, `Miss`, `Dr.`,
`Sir`, `Lady`, `Lord`, `Professor`, `Captain`, `Aunt`, `Uncle` — compare
before punctuation-stripping so `Mr.` keeps its dot) followed by 1–3
consecutive Name tokens (first char uppercase-alphabetic; remaining chars
alphabetic, `'`, or `-`), or 1–3 Name tokens alone. **A Name token must
additionally not be in a `NON_NAME_WORDS` stoplist** — capitalized
pronouns and common sentence-opener function words pass the shape check
but are never names, and without this the heuristic tags `He said, "…"`
with the label `He` and `But Marius said` with `But Marius` (both found
during verification of the first implementation round). Stoplist
(case-sensitive, matched on the stripped token): `He`, `She`, `It`, `I`,
`We`, `They`, `You`, `Him`, `Her`, `His`, `Hers`, `Its`, `Their`,
`Theirs`, `Them`, `Us`, `Me`, `My`, `Your`, `Our`, `Who`, `Whom`,
`Whose`, `The`, `A`, `An`, `And`, `But`, `Or`, `Nor`, `So`, `Yet`, `If`,
`As`, `At`, `By`, `In`, `On`, `Of`, `To`, `Then`, `There`, `This`,
`That`, `These`, `Those`, `When`, `While`, `Where`, `Why`, `How`, `What`,
`Which`, `Not`, `Now`, `Well`, `Yes`, `No`, `Oh`, `Ah`, `All`, `Some`,
`Any`, `Each`, `Every`, `Both`, `Once`, `Again`, `Here`, `Never`,
`Always`, `Soon`, `Perhaps`, `Maybe`, `Suddenly`, `Finally`, `Instead`,
`However`, `Although`, `Though`, `Because`, `Since`, `Until`, `Before`,
`After`, `Still`, `Just`, `Even`, `Only`. Deliberately NOT stoplisted:
auxiliary-shaped real names (`Will`, `May`, `Grace`, `Rose`) — favoring
recall of real names over the rare false positive, since mid-sentence
auxiliaries are lowercase anyway. The stoplist applies to every token of
a name phrase (so `But Marius said` yields the mention `Marius`, the
scan simply skipping `But`). Tokens are
whitespace-split; strip leading/trailing non-alphanumerics for
classification but compute `range` from the original gap text; the label
joins the matched tokens (honorific verbatim, names punctuation-stripped)
with single spaces.

**NER variant**: holds `gliner::GLiNER<SpanMode>` (verify the exact type
path and `SpanMode` name against the vendored crate — read
`examples/span-mode.rs` in the `gline-rs` source after `cargo fetch`;
the README's quick-start shows `TokenMode`, span-mode models like
`gliner_small-v2.1` use the span variant). Constructed from a model
directory:

```rust
pub(crate) struct NerMentions { /* model */ }
impl NerMentions {
    /// Loads `<dir>/tokenizer.json` + `<dir>/onnx/model.onnx`.
    pub(crate) fn load(dir: &std::path::Path) -> Result<Self, DetectError>;
}
```

`find` runs `model.inference(TextInput::from_str(&gaps, &["person"])?)` and
maps each returned entity back to its gap by the entity's sequence index;
the entity's byte `range` within the gap: use the offsets the output
exposes if present, otherwise locate the entity text in the gap with
`gap.find(&entity_text)` (gaps are short; first match is fine; skip an
entity whose text can't be found). Keep entities at the crate's default
probability threshold (`Parameters::default()`). The mention `text` is the
entity text exactly as returned (GLiNER may return nominal mentions like
`the old man` — keep them; they're legitimate labels the user can alias).

If `GLiNER` turns out not to be `Send + Sync` (ort sessions are, so it
should be), wrap it in a `std::sync::Mutex` and serialize inference rather
than redesigning — note it in the summary if so.

`DetectError` is this crate's `thiserror` enum (model-load failure,
inference failure, tokenizer missing, …), wrapped into the port's
`SpeakerDetectorError(Box<dyn Error>)` at the boundary — same pattern as
every other adapter error.

### 4. `crates/adapter-speakers/src/attribute.rs` — the sieve (pure given mentions)

**Speech-verb lexicon** (a `const` slice, lowercase):

```rust
const SPEECH_VERBS: &[&str] = &[
    "said", "says", "asked", "asks", "replied", "replies", "answered",
    "whispered", "shouted", "cried", "called", "muttered", "murmured",
    "exclaimed", "demanded", "added", "continued", "began", "observed",
    "remarked", "repeated", "inquired", "insisted", "protested", "snapped",
    "growled", "sighed", "laughed", "agreed", "admitted", "suggested",
    "warned", "yelled", "screamed", "hissed", "stammered", "retorted",
    "responded", "declared", "announced", "interrupted", "urged", "pleaded",
    "groaned", "grumbled", "mused", "noted", "offered", "scoffed", "sneered",
    "sobbed", "wondered", "ventured", "echoed", "drawled", "croaked",
];
```

**Explicit-tag detection**, per paragraph: the "gaps" are the narration
stretches adjacent to each qualified quote — text after a closing mark up
to the next quote (or paragraph end), and text before an opening mark back
to the previous quote's end (or paragraph start). For each gap (these are
the texts handed to `MentionFinder`, batched per chapter):

- Find a speech verb: a whitespace token whose punctuation-stripped,
  lowercased form is in `SPEECH_VERBS`, within the first 8 tokens
  (post-quote gap) / last 8 tokens (pre-quote gap).
- The tag's name is a `Mention` adjacent to that verb: the mention's range
  begins at most 2 bytes after the verb token's end (`VERB NAME`: covers
  `said Marius`, `said Mr. Darcy`), or the mention's range ends at most 2
  bytes before the verb token's start (`NAME VERB`: `Marius said`,
  `Elizabeth asked`). (The 2-byte slack absorbs a single space or comma;
  byte distance is computed within the gap text.)
- A pronoun + verb (`he said`) is deliberately NOT a tag — the heuristic
  finder never yields pronouns, and GLiNER tags persons, not pronouns;
  either way those quotes fall through to alternation.

The paragraph's speaker is the first tag found, scanning the paragraph's
quotes in order and, per quote, the post-quote gap before the pre-quote gap
(post-tags dominate fiction). One speaker per paragraph — standard
typography; all qualified quotes in the paragraph get that label.

```rust
pub(crate) struct ParaRecord {
    pub offset: usize,                 // paragraph start within the chapter body
    pub spans: Vec<quotes::QuoteSpan>, // qualified quote spans, paragraph-relative
    pub explicit: Option<String>,      // explicit label, if any
    pub opens_as_continuation: bool,   // previous dialogue paragraph ended unclosed
}

/// Fills unlabeled dialogue paragraphs by two-party alternation; returns
/// each paragraph's final label (index-aligned with the input).
pub(crate) fn resolve_labels(paras: &[ParaRecord]) -> Vec<Option<String>>
```

**Alternation**: a *dialogue run* is a maximal sequence of consecutive
`ParaRecord`s (adjacent in the full paragraph list) with non-empty `spans`.
Within a run:

- `opens_as_continuation: true` → take the previous paragraph's resolved
  label (same utterance continuing); does not flip alternation.
- Exactly **two** distinct explicit labels in the run (case-sensitive) →
  walk in order: explicit paragraphs keep their label; an unlabeled,
  non-continuation paragraph gets whichever of the two its predecessor
  didn't resolve to; paragraphs before the first resolved one stay `None`
  (forward-only, no back-fill).
- 0, 1, or ≥3 distinct labels → only explicit and continuation paragraphs
  resolve; the rest stay `None`. An unattributed quote is read by the
  narrator — safe, never a wrong voice.

Unit-test with `#[cfg(test)]` (drive with `MentionFinder::Heuristic` so no
model is needed): both tag orders, honorific names, pronoun tags not
resolving, alternation filling an untagged middle paragraph, a three-speaker
run leaving untagged paragraphs unresolved, continuation inheriting without
flipping.

### 5. `crates/adapter-speakers/src/lib.rs` — the detector + hash

Module docs: the sieve (quote pairing → speech-verb tags with
NER-or-heuristic mentions → two-party alternation), what it deliberately
doesn't do (no pronoun/coreference resolution, no single-quote dialect, no
cloud LLM, no GPU — per the user's constraints), the quote-only span
decision, and the reliance on `domain::text::canonicalize` having
normalized quotes.

```rust
/// Quote-attribution [`SpeakerDetector`]: a classical sieve over quote
/// pairing, speech-verb tags, and two-party alternation, with person
/// mentions found by GLiNER zero-shot NER (ONNX, CPU) when a model is
/// configured, or a capitalization heuristic otherwise.
pub struct QuoteSpeakerDetector {
    finder: MentionFinder,
}

impl QuoteSpeakerDetector {
    /// Heuristic mentions only — no model files needed.
    #[must_use]
    pub fn new() -> Self { ... }                    // + impl Default

    /// GLiNER-backed mentions; loads `<dir>/tokenizer.json` and
    /// `<dir>/onnx/model.onnx` (the HF `onnx-community/gliner_small-v2.1`
    /// layout).
    ///
    /// # Errors
    /// [`SpeakerDetectorError`] if the model files are missing or fail to
    /// load.
    pub fn with_ner(model_dir: impl AsRef<std::path::Path>) -> Result<Self, SpeakerDetectorError>
}

impl SpeakerDetector for QuoteSpeakerDetector {
    async fn detect(&self, book: &Book) -> Result<DetectedAttribution, SpeakerDetectorError> {
        // CPU-heavy (NER inference can be minutes for a novel): run the
        // whole scan on the blocking pool, per adapter-extract's precedent.
        // spawn_blocking needs 'static: wrap the detector's innards in Arc
        // (hold `finder: Arc<MentionFinder>`) and clone the Arc + the
        // book's data needed into the closure, or restructure detect to
        // collect owned inputs first. Pick the Arc field — simplest.
    }
}
```

`detect`'s pure core, per `(idx, chapter)` in
`book.chapters().iter().enumerate()`:

1. `paragraphs(chapter.body())` → `quote_spans(...)` per paragraph → gap
   extraction → batch all the chapter's gaps through one
   `MentionFinder::find` call → explicit-tag detection → `ParaRecord`s
   (tracking `opens_as_continuation` from the previous paragraph's last
   span's `unclosed`).
2. `resolve_labels(...)`; for every labeled paragraph, emit one
   `DetectedSpan` per qualified quote with
   `chapter: ChapterIdx::new(...)` (convert `idx` with
   `u32::try_from(idx)`, `let Ok(..) = .. else { continue }` + a comment —
   no `expect` outside tests per CLAUDE.md), range = paragraph offset +
   span range. Scan order satisfies `Attribution::new`'s ordering by
   construction — do not add a sort.
3. Content hash — FNV-1a 64 over every chapter body in order with a `0xFF`
   separator byte between chapters (0xFF never occurs in valid UTF-8, so
   chapter-boundary shifts always change the hash); constants: offset basis
   `0xcbf2_9ce4_8422_2325`, prime `0x0000_0100_0000_01b3`, output
   `format!("{hash:016x}")`.

Public-API doctest on `QuoteSpeakerDetector::new` (heuristic variant — a
doctest must not need model files): build a small `Book` (via
`domain::book::{Book, Chapter}`, `BookId::from_uuid(uuid::Uuid::nil())`),
run `detect` under `#[tokio::main(flavor = "current_thread")]` in the
doctest (shape of `crates/app/src/use_cases/jobs/extract_speakers.rs:64`'s),
assert a tagged quote's label and byte range.

### 6. `crates/adapter-http/src/dynports.rs` + `state.rs` — real wiring

- `dynports.rs`: add `DynSpeakerDetector` + blanket impl +
  `SpeakerDetectorHandle`, copying the `DynBookExtractor` block
  (`dynports.rs:379-410`) in shape; update the module doc's "four ports"
  phrasing to five.
- `state.rs`: delete `NoOpSpeakerDetector` entirely (grep the workspace
  first; expected references are only `state.rs` itself and historical
  `docs/architecture.md` prose, which stays — the doc is a decision log).
  Field becomes `pub detector: SpeakerDetectorHandle`; `AppState::new`
  gains a `De: SpeakerDetector + Send + Sync + 'static` generic +
  parameter right after `extractor`, erased via
  `SpeakerDetectorHandle(Arc::new(detector))`. Update the module doc and
  `new`'s doc (the detector leaves the "fakes" list).

### 7. `crates/bin` — construct it

- `Cargo.toml`: add `adapter-speakers = { path = "../adapter-speakers" }`.
- `main.rs`: a new **optional 4th positional arg** `[ner-model-dir]`
  (usage line becomes `bin <pocket-tts-adapter-base-url> [bind-addr]
  [output-dir] [ner-model-dir]`). When present:
  `QuoteSpeakerDetector::with_ner(dir)` — a load failure is a startup
  error via `anyhow` context (fail fast, same posture as the TTS
  reachability check). When absent: `QuoteSpeakerDetector::new()` plus a
  `println!` noting speaker detection is running heuristic-only and naming
  the flag to enable NER. Pass it to `AppState::new` in the new position.
  Update main.rs's module doc: speaker detection is now real
  (`adapter-speakers`); casting/dict repositories remain in-memory.
- `tests/http_smoke.rs`: pass `QuoteSpeakerDetector::new()` (heuristic —
  tests must not need model files) at both `AppState::new` call sites
  (`:303`, `:439`). No other changes.

### 8. Docs

- `CLAUDE.md`: in the "Built:" paragraph add `adapter-speakers`
  (quote-attribution sieve + GLiNER NER); delete the "Still planned:
  `adapter-speakers` … no-op stub" clause (keep "more
  `adapter-tts-<engine>` crates" as planned).
- `docs/architecture.md`: append to Decisions, verbatim:

> - **`adapter-speakers` is built: a quote-attribution sieve with
>   GLiNER-backed person mentions, CPU-only** (`QuoteSpeakerDetector`),
>   replacing `adapter-http`'s `NoOpSpeakerDetector` stub (now deleted;
>   `AppState` holds the detector behind the same `dynports` handle
>   pattern as the other real adapters, and `bin` constructs it, with an
>   optional `ner-model-dir` arg). Cloud LLMs and GPU-dependent models
>   were explicitly ruled out by the user; CPU ML is in. No Rust crate
>   does quote attribution itself (it's research-grade NLP — cf. the
>   two-stage sieve literature), so the pipeline is ours: straight-quote
>   pairing per paragraph (safe because `RunExtractBook` already
>   canonicalizes curly quotes), the dangling-opener convention for
>   quotes continuing across paragraphs, explicit speech-verb tags in
>   both orders against a fixed lexicon, one speaker per paragraph, and
>   two-party alternation within an unbroken dialogue run showing exactly
>   two explicit labels. What a crate *does* provide is mention
>   recognition: `gline-rs` (Apache-2.0) runs GLiNER zero-shot NER over
>   ONNX Runtime asking for `"person"` entities, which beats
>   capitalization-guessing and can surface nominal mentions ("the old
>   man") as labels; with no model configured the detector degrades to
>   the capitalization heuristic, so tests and model-less installs still
>   work. Spans cover the quote only (marks included) — attribution tags
>   and action beats stay narrator, matching audiobook convention under
>   per-character casting (the predecessor's whole-paragraph spans fit
>   its single-dialogue-voice model instead). Deliberately unresolved:
>   pronoun-only tags, coreference, single-quote dialects — an
>   unattributed quote is read by the narrator, which is always safe,
>   never a wrong voice. The detector computes the `ContentHash` as
>   FNV-1a 64 over chapter bodies (0xFF separators), per the existing
>   detector-computes-the-hash decision. One build-system consequence:
>   `esaxx-rs` (a `tokenizers` transitive dep) hard-codes the static MSVC
>   CRT while ort's prebuilt onnxruntime uses the dynamic CRT, which
>   cannot share one link — so the workspace carries a vendored,
>   two-line-patched copy at `third_party/esaxx-rs/` wired via
>   `[patch.crates-io]` (see its `PATCH.md`), deliberately outside
>   `crates/` so the hexagon's member glob and `check-deps.py` never see
>   it.

## Acceptance checks

The full `/check` suite is implied (`cargo fmt --all`, `cargo clippy
--workspace --all-targets` clean under pedantic, `cargo test --workspace`,
`python3 -I scripts/check-deps.py` — must report 9 crates, direction OK).
Note the first build of `adapter-speakers` downloads ONNX Runtime binaries
(network needed once).

`crates/adapter-speakers/tests/detector.rs`, heuristic variant
(`QuoteSpeakerDetector::new()`, `#[tokio::test]`, no model files):

1. **Explicit post-tag**: `"Hello," said Marius.` → one span labeled
   `Marius`, range covering `"Hello,"` (both quote marks), byte-exact.
2. **Explicit pre-tag with honorific**: `Mr. Darcy replied, "Indeed."` →
   label `Mr. Darcy`.
3. **Two-party alternation**: a 4-paragraph exchange, paragraphs 1–2 tagged
   (`Marius`, `Cosette`), 3–4 bare quotes → 3 alternates to `Marius`, 4
   back to `Cosette`.
4. **Unattributed stays narrator**: a lone untagged quote paragraph
   produces no span; `He called it a "fix" and moved on.` produces no span
   (the stoplist keeps sentence-initial `He` from becoming a mention
   adjacent to `called`); `He said, "Fine."` produces no span for the
   same reason.
5. **Multi-paragraph quote**: paragraph ends unclosed, tagged `Marius`;
   next re-opens and closes → both spans `Marius`; a following untagged
   reply still alternates correctly.
6. **Pronoun tag not resolved**: `"Fine," he said.` alone → no span.
7. **Hash stability**: same book twice → equal `content_hash`; one-char
   body change → different; 16 lowercase hex chars.
8. **Domain acceptance**: feed `detect`'s output through
   `Attribution::new(book.id(), book.chapters(), ContentHash::new(...)?, …)`
   on a multi-chapter fixture with a multi-byte UTF-8 char (e.g. `é`)
   before a quote → validates cleanly.

NER variant, model-gated: one `#[tokio::test]` that reads
`ADAPTER_SPEAKERS_GLINER_DIR` from the environment and returns early
(printing a skip note) when unset; when set, builds
`QuoteSpeakerDetector::with_ner(dir)` and asserts check 1's book still
attributes `Marius`. To actually run it, download the model once:

```
hf download onnx-community/gliner_small-v2.1 tokenizer.json onnx/model.onnx --local-dir models/gliner_small-v2.1
```

(or fetch those two files from
https://huggingface.co/onnx-community/gliner_small-v2.1 by any means into
that layout), then
`ADAPTER_SPEAKERS_GLINER_DIR=models/gliner_small-v2.1 cargo test -p
adapter-speakers -- --nocapture`. If the download isn't possible in your
environment, implement the test, state clearly in your report that it was
not executed, and leave verification to the verifier.

And one wiring check: `cargo test -p bin` (http_smoke passes with the
heuristic detector in place).

## Out of scope

- Pronoun/coreference resolution, nominal-subject *tag* patterns beyond
  what GLiNER returns, single-quote (British) dialogue, em-dash dialogue,
  nested quotes.
- Any cloud LLM or GPU-dependent integration (explicitly rejected).
- Auto-downloading models at runtime; model management UI; a `--quantized`
  switch (the user can point `ner-model-dir` at any GLiNER span-mode ONNX
  layout, which already covers quantized files via symlink/rename —
  actually no: the path is fixed to `onnx/model.onnx`; if a quantized file
  is wanted the user renames it; do not build an option for it).
- SQLite persistence for `AttributionRepository` (still in-memory).
- Web UI changes; `xtask`/`dev.py` plumbing for the new arg.
- Tuning `segment()` or voice-switching around the new spans.
- Confidence scores or a review workflow for detected spans.

## Risks / notes for the implementer

- **Clean up the interrupted v1 attempt first.** Diff every file in "Files
  to touch" against this plan before building on it; delete
  `crates/adapter-speakers` wholesale and start it fresh if in doubt (it
  was mid-edit when stopped and clippy was failing).
- **Offset arithmetic is the likely bug source.** Every emitted range must
  index the original `Chapter::body()`: paragraph offset + span range,
  never offsets into trimmed/joined copies. Check 8 is the guard; if it
  fails with `NotCharBoundary`/`OutOfBounds`, fix the bookkeeping, not the
  domain validator.
- `paragraphs()` must advance its offset for skipped blank parts; the last
  paragraph has no trailing `\n\n`.
- **gline-rs API drift**: the README example uses `TokenMode`;
  `gliner_small-v2.1` is a span-mode model. Read the crate's
  `examples/span-mode.rs` (vendored source under
  `~/.cargo/registry/src/.../gline-rs-*/examples/`) for the exact type and
  output-iteration API before writing `mentions.rs` — don't guess
  accessor names from this plan.
- The first `cargo build` downloads ONNX Runtime via `ort`'s default
  binary-download feature; if the build fails offline, that's why — it is
  not a code problem. Do not switch to `load-dynamic` to work around it.
- If `GLiNER` isn't `Send + Sync`, wrap it in a `Mutex` (step 3) and say so
  in the report — don't redesign the port or the struct.
- Clippy pedantic will push on `too_many_lines` (the module split is the
  lint-friendly shape), `#[must_use]`, and doc backticks.
- If the two `http_smoke.rs` call sites don't compile after the `AppState`
  change, your parameter position differs from the plan's (after
  `extractor`); fix the position, update both sites identically.
- Do not add `regex` — the token-level matching is deliberate; the only
  authorized new external deps are the ones in "Dependency edges".

## Routing log

- **Implementer:** Sonnet, via the `plan-implementer` agent type.
- **Plan churn before completion:** the plan itself was rewritten once
  mid-flight (v1 "no external deps" → v2 "sieve + GLiNER") after a user
  steer arrived while the v1 implementation was already running; that run
  was stopped and its partial tree handed to the v2 run as explicitly
  disposable raw material. The v2 agent handled the leftovers correctly —
  kept what matched (quotes.rs, alternation logic, dynports/state wiring),
  rewrote what didn't.
- **Round-trips:** 2 beyond the initial v2 run.
  1. *Unblock (planner-diagnosed):* the agent stalled on a Windows linker
     failure. The planner diagnosed it (esaxx-rs hard-codes `/MT`, ort's
     prebuilt onnxruntime is `/MD`, both CRTs in one link), verified the
     vendored-patch fix by actually building with it, wrote it into the
     plan as step 1b, and resumed the same agent with instructions —
     cheaper than letting the cheap model grind on a build-system dead end.
  2. *Verification fix:* the heuristic's Name-token shape check accepted
     capitalized pronouns/function words (`He said, "…"` → label `He`;
     `But Marius said` → `But Marius`). The agent had itself flagged the
     plan's self-contradiction here (deviation, not improvisation — the
     right behavior) but the plan-level fix was the planner's:
     `NON_NAME_WORDS` stoplist specced into step 3, applied by the agent
     in one round with new unit/integration tests.
- **Verification:** all hunks re-read against plan steps (no commits exist,
  so by re-reading files, as with plans 001/002-sibling); no scope creep
  found; dependency edges exactly as authorized (`gline-rs`, `tokio`,
  `thiserror` in the new crate; `bin → adapter-speakers`; the clever bit —
  avoiding an `orp` edge by type-inferring `RuntimeParameters::default()` —
  was the agent's, and correct). Full suite re-run independently: fmt
  clean, clippy pedantic zero warnings, 30 workspace test blocks green,
  check-deps 9 crates OK. The NER-gated test was run for real against the
  downloaded `gliner_small-v2.1` model (≈2s inference) in both rounds.
- **Notable implementer judgment calls, all verified correct:** confirmed
  GLiNER output offsets are byte offsets by reading the crate's source
  rather than trusting them; `Box`ed the NER enum variant for
  `large_enum_variant`; found `GLiNER<SpanMode>` is `Send + Sync` so the
  plan's `Mutex` contingency was unnecessary.
- **Verdict:** routing worked, with a caveat: this task needed the strong
  model twice mid-flight (build-system diagnosis, heuristic-quality
  judgment) — the cheap model executed faithfully but both blockers would
  have cost it many wasted rounds. The pattern held *because* verification
  was adversarial and the agent reported contradictions instead of
  papering over them.