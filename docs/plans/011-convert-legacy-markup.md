# Plan 011 — Convert the markup characters in existing books and transcripts into formatting marks

Status: ready for implementation **after plan 010 has landed**
Planned by: strong-model session, 2026-11-19.

## Context / why

Plan 010 makes new extractions carry italics and bold as `Marks` beside
clean text. Everything extracted before it still has the markup written
into the text as characters (`*word*`, `**word**`, `# Heading`, `* item`,
`[text][3]`, `[3]: http…`), because the old extractor used `html2text`'s
plain decorator. The user's decision: convert the existing books and
transcripts, so their epubs (plan 012) come out clean and any future
narration of those books does not read the characters aloud.

This plan adds a one-time, dry-run-by-default `bin convert-markup`
command. It rewrites book chapter bodies, the transcripts' segment text,
and the dialogue spans of stored attributions. Audio is never touched: a
transcript's revision, renders, and finalized flag stay exactly as they
are.

Measured on `forge-out/forge.db` while planning (eleven books, 61,136
paragraphs, 13,613 transcript segments). Do not rediscover:

| Paragraph pattern | Count | What the conversion does |
|---|---|---|
| balanced `*`/`**` markers | 7,726 | lift into marks |
| only asterisks and spaces (`* * *`, `* *`) | 1,168 | leave alone: a scene break |
| starts `* ` | 412 | 405 are italics with a leading space; 7 are real bullets |
| starts `#`…`# ` | 337 | strip the prefix |
| contains `[text][n]` | 243 | keep `text` |
| is only `[n]: url` definitions | 118 | remove the paragraph |
| unbalanced markers (`*~*~*~*`) | 47 | leave alone |
| a run of 4 asterisks (`**name****:**`) | 20 | bold closing then bold opening |

Three findings that shape the design:

- **Markers balance per paragraph, not per segment.** 960 segments have an
  odd number of asterisks, because segmentation cuts a paragraph at every
  quote boundary and an italic run can straddle one. So a transcript
  cannot be converted segment by segment. Instead each segment's text is
  located in its (old) chapter body and its new text and marks are read
  off the converted chapter.
- **`html2text`'s plain output is faithful** (checked by running 0.12.6 on
  samples): `<em>X</em>, y` gives `*X*, y`; `<em> X </em>` gives `* X *`;
  `<strong>a</strong><strong>:</strong>` gives `**a****:**`; `<h2>` gives
  `## `; `<li>` gives `* `; a link gives `[text][n]` plus a trailing
  `[n]: url` paragraph. Removing the characters therefore recovers the
  original text.
- **One book has a stored attribution** (399 dialogue spans, byte ranges
  into chapter bodies). Its spans must move with the text, or the next
  generation would slice chapters at the wrong offsets.

The conversion is pattern-based. A genuine pair of asterisks in prose
would be read as italics. That is why it is a manual command, defaults to
a dry run that prints what it would change, backs the database up before
writing, and skips any book that already has marks.

No new port, dependency edge, or external crate.

## Files to touch (and nothing else)

| Path | Layer | Change |
|---|---|---|
| `crates/domain/src/legacy_markup.rs` (new) | domain | `lift`, `Lifted` |
| `crates/domain/src/lib.rs` | domain | `pub mod legacy_markup;` |
| `crates/app/src/use_cases/maintenance.rs` (new) | app | `ConvertLegacyMarkup`, its report and error |
| `crates/app/src/use_cases/mod.rs` | app | `pub mod maintenance;` |
| `crates/bin/src/main.rs` | bin | `convert-markup` subcommand |
| `docs/architecture.md` | docs | Decisions entry |
| `CLAUDE.md` | docs | one sentence under Commands naming the subcommand |

Must **not** be modified: anything in `adapter-*`, `web/`, `xtask/`,
`domain::markup` (use it as plan 010 left it), `domain::text`,
`domain::segmentation`, the repository ports. If a needed accessor is
missing from a domain type, stop and report; don't add one.

## Steps

### Step 1 — `domain::legacy_markup`

```rust
//! Recovers formatting from text written by this project's first epub
//! extractor, which rendered markup as characters. Only the one-time
//! conversion of previously stored books uses this; new text never
//! contains these characters (see `markup`).

/// A converted text: the clean text, its marks, and where every byte of
/// the original went.
pub struct Lifted { text: String, marks: Marks, moved: Vec<usize> }

impl Lifted {
    pub fn text(&self) -> &str;
    pub const fn marks(&self) -> &Marks;
    /// Where `old`, a byte offset into the original, now is. A removed
    /// byte maps to the next byte that was kept. `old` past the end maps
    /// to the new text's length.
    pub fn map(&self, old: usize) -> usize;
    /// Whether anything changed.
    pub fn changed(&self, original: &str) -> bool;
    pub fn into_parts(self) -> (String, Marks);
}

#[must_use]
pub fn lift(original: &str) -> Lifted;
```

`moved` has `original.len() + 1` entries.

`lift` works one paragraph at a time (`original.split("\n\n")`, tracking
each paragraph's byte offset as `segmentation::push_run` does in plan
010). For each paragraph, in this order:

1. **Link definitions.** If the whole paragraph is one or more
   `[digits]: non-space-run` items separated by whitespace, remove the
   paragraph and one adjacent `"\n\n"` separator.
2. **Scene break.** If the paragraph consists only of `*` and whitespace,
   copy it unchanged.
3. **Heading.** If it starts with one to six `#` followed by a space,
   drop that prefix.
4. **Markers.** Scan for runs of `*`. A run of 1 toggles italic, 2 toggles
   bold, 3 toggles both, 4 toggles bold twice (close then open, or open
   then close: no visible effect on state, but the characters are
   removed). A run of 5 or more makes the paragraph **unparseable**.
   The paragraph **parses** if italic and bold are both off at its end.
   - Try the paragraph as is. If it parses, use that.
   - Otherwise, if it starts with `"* "`, try the rest after dropping
     those two characters (a list bullet). If that parses, use it.
   - Otherwise copy the paragraph unchanged, undoing step 3 too. An
     unparseable paragraph is left exactly as it was.
5. **Link references.** In a paragraph that parsed, replace each
   `[text][digits]` with `text` (`text` contains no `]`). Other brackets
   are left alone.
6. **Whitespace.** Removing characters can leave doubled or edge spaces.
   Drop leading and trailing whitespace of the paragraph and collapse
   each inner run to one space. A space is styled only if the characters
   on both sides of it are, so no span starts or ends on a space.
7. If the paragraph is now empty, copy the original unchanged instead.

Implement steps 3–6 by building, per paragraph, a `Vec` of kept
characters, each with its original byte offset and its `(italic, bold)`
state, then emitting from that: the output text, `moved` (every original
byte up to and including a kept character's offset maps to that
character's output position, filled in as you go), and one `StyleSpan`
per maximal run of each style. Sort the paragraph's spans by start before
appending. Build the result with `Marks::new` and `expect` with a message
stating why it cannot fail (runs of one style never overlap and are
emitted in order); this is the documented-invariant case CLAUDE.md
allows.

`map` is `self.moved.get(old).copied().unwrap_or(self.text.len())`.

Doctest on `lift` showing: `"their bodies * disintegrated, * turning"`
→ `"their bodies disintegrated, turning"` with italic over
`disintegrated,`; `"**Prologue**"` → bold over all of `Prologue`;
`"* * *"` unchanged; and `map` of an offset after a removed marker.

`#[cfg(test)]` table test, one case per row of the Context table, plus:
`"**name****:** hi"` → `"name: hi"` with bold over `name` and over `:`;
`"*~*~*~*"` unchanged; a real bullet `"* item with *em*"` → `"item with
em"`, italic over `em`; `"* Zuko * . His"` → `"Zuko . His"`, italic over
`Zuko`; `"## Chapter 3"` → `"Chapter 3"`; `"See [notes][1]"` → `"See
notes"`; a three-paragraph text whose middle paragraph is `"[1]:
http://x"` → two paragraphs joined by one `"\n\n"`; `"[PODFIC
AVAILABLE]"` unchanged; lifting already-lifted text changes nothing; and
`map` is non-decreasing over every offset of a mixed sample.

### Step 2 — `app::use_cases::maintenance`

```rust
/// What one run found or changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConversionReport { pub books: Vec<BookConversion> }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookConversion {
    pub book: BookId,
    pub title: String,
    pub outcome: BookOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BookOutcome {
    /// Already has marks, or nothing to convert.
    Skipped { reason: SkipReason },
    Converted {
        chapters_changed: usize,
        marks: usize,
        /// Segments whose new text came from the converted chapter.
        segments_mapped: usize,
        /// Segments not found in their chapter and left as they were.
        segments_left: usize,
        /// Segments that were only link definitions; their text is now empty.
        segments_emptied: usize,
        attribution_spans_moved: usize,
        attribution_spans_dropped: usize,
    },
    /// Converting this book would produce invalid data; nothing was written.
    Failed { reason: String },
}

pub enum SkipReason { AlreadyHasMarks, NothingToConvert }

pub struct ConvertLegacyMarkup<B, T, A> { books: B, transcripts: T, attributions: A }

/// `apply == false` computes the report and writes nothing.
pub async fn run(&self, apply: bool) -> Result<ConversionReport, ConvertLegacyMarkupError>;
```

`ConvertLegacyMarkupError` wraps the three repository errors only. A
problem with one book's data is a `Failed` outcome for that book, not an
`Err`: the other books still convert.

For each book from `books.list()`:

1. If any chapter has non-empty `marks()`: `Skipped(AlreadyHasMarks)`.
2. `lift` every chapter body. A chapter whose lifted text is empty keeps
   its original body and no marks (chapter indices must not move). If no
   chapter changed: `Skipped(NothingToConvert)`.
3. Build the new chapters with `Chapter::with_marks` and the new `Book`
   with `Book::new` (same id, title, author, source).
4. **Attribution.** If `attributions.get(book)` is `Some`: map each span's
   `range` through its chapter's `Lifted::map`; drop a span whose range
   became empty; rebuild with `Attribution::new(book, &new_chapters,
   old.content_hash().clone(), spans)`. If that fails, the book is
   `Failed`.
5. **Transcripts.** For each transcript from
   `transcripts.find_by_book(book)`, keep one cursor per chapter into the
   **old** body, starting at 0. For each segment in order:
   - `old_body[cursor..].find(&segment.text)`. Not found: leave the
     segment unchanged and count it in `segments_left`.
   - Found at `start..end` (absolute): `cursor = end`. The new range is
     `lifted.map(start)..lifted.map(end)`. Shrink it past any whitespace
     at either end of `new_body[range]`. The segment's new `text` is that
     slice and its `marks` are
     `Marks::new(new_chapter.marks().window(range, 0))`.
   - An empty slice means the segment was only link definitions: set
     `text` to `""`, no marks, count it in `segments_emptied`.
   - A chapter that kept its original body (step 2) leaves its segments
     unchanged.
   Rebuild with `Transcript::from_stored(id, book, engine, dicts,
   segments, revision)` and call `mark_finalized()` if the original was
   finalized, as `adapter-store`'s `transcript.rs` does. Every segment's
   `id`, `chapter`, `speaker`, and `render` are copied untouched. If the
   rebuild fails, the book is `Failed`.
6. If `apply`: save every transcript, then the attribution, then the book
   **last**. The book gaining marks is what makes a later run skip it, so
   an interrupted run redoes this book rather than half-skipping it.

Tests (in-memory fakes from `app::testing`):

- a book whose paragraph has an italic run straddling a dialogue quote,
  with a transcript whose two segments split that paragraph: after
  `run(true)` both segments are clean, the italic span is split across
  them, and the revision and finalized flag are unchanged;
- `run(false)` returns the same report and leaves all three repositories
  untouched (compare before and after);
- an attribution span after a removed marker moves left by the removed
  bytes and still covers the same words;
- a second `run(true)` reports `AlreadyHasMarks` and changes nothing;
- a segment whose text is not in its chapter is counted in
  `segments_left` and unchanged;
- a segment that is only a link definition ends with empty text.

A doctest on `run` shows the simplest case: one book, one chapter
`"It was *very* cold."`, no transcript.

### Step 3 — `bin`

`Cli` gains `#[command(subcommand)] command: Option<Command>` with

```rust
#[derive(clap::Subcommand)]
enum Command {
    /// Convert markup characters stored in older books and transcripts
    /// into formatting marks. Prints what would change; pass --apply to
    /// write.
    ConvertMarkup {
        /// Back up forge.db, then write the changes.
        #[arg(long)]
        apply: bool,
    },
}
```

In `main`, right after `output_dir` is known and **before** anything
contacts the TTS engine, handle `Some(Command::ConvertMarkup { apply })`
in its own async fn and return:

1. The database path is `output_dir.join("forge.db")`. If it doesn't
   exist, `bail!`.
2. If `apply`: the backup path is `forge.db.before-markup-conversion` in
   the same directory. If it already exists, `bail!` with a message
   saying a conversion was already applied and that the file must be
   moved away to run again. Otherwise `std::fs::copy` the database to it
   **before opening the store**.
3. Open `SqliteStore`, run `ConvertLegacyMarkup::new(&store, &store,
   &store).run(apply)`.
4. Print one line per book (title, outcome and its counts), then a total,
   then either "Dry run: nothing was written. Re-run with --apply." or
   "Applied. Backup: <path>".

With no subcommand, `main` behaves exactly as today. `--output-dir`
already exists as a top-level flag and applies to the subcommand
(`bin --output-dir forge-out convert-markup`). Make it `global = true`
if clap needs that for the flag to be accepted after the subcommand
name.

Update the module doc with a short paragraph on the subcommand.

### Step 4 — docs

- `docs/architecture.md`, Decisions: a new entry, **"Markup characters in
  pre-existing text were converted once, by a manual command."** Cover:
  why (plan 010's finding); the rules of `lift` and that unparseable
  paragraphs and scene breaks are left alone; transcripts are converted
  by locating each segment in its chapter, and why; attribution spans
  move with the text and the stored content hash is kept; audio,
  revision, and the finalized flag are untouched; segments that were only
  link definitions end with empty text while their audio stays in the
  m4b; the safeguards (dry run by default, backup file that also blocks
  a second apply, books with marks are skipped).
- `CLAUDE.md`, under Commands: one sentence that `bin convert-markup`
  (dry run; `--apply` to write) converts markup characters in books
  extracted before formatting marks existed, and should be run once with
  the server stopped.

## Acceptance checks

The root `/check` suite is implied. If `target/debug/bin.exe` is locked,
set `CARGO_TARGET_DIR` to
`C:/Users/RVANVO~1/AppData/Local/Temp/claude/fe5b0da8a434009a/46ce457b-af70-4403-ac0c-7add00fe284e/scratchpad/target`.
Never kill a user process. **Never run the command against
`forge-out`.** Beyond the suite:

1. `cargo test -p domain legacy_markup` and `cargo test -p domain --doc`
   pass, including every table case in Step 1.
2. `cargo test -p app maintenance` passes, including the six tests in
   Step 2.
3. `cargo test -p bin` passes; the existing `LibraryArgs` tests are
   unchanged.
4. `bin --help` lists `convert-markup`, and `bin convert-markup --help`
   shows `--apply`.
5. **Done by the verifier, on a copy.** Copy `forge-out/forge.db` into a
   scratch directory and run `bin --output-dir <scratch> convert-markup`
   there:
   - the dry run prints eleven books and writes nothing (file unchanged);
   - with `--apply`: the backup appears; no book is `Failed`; total
     `segments_left` is zero or explained; afterwards the bodies contain
     no `*word*` runs, no `# ` prefixes, no `[n]: ` paragraphs, and the
     scene-break paragraphs are intact; the one attribution's 399 spans
     still validate and still begin and end on quote marks; every
     transcript's revision, finalized flag, and segment count are
     unchanged;
   - a second `--apply` refuses because the backup exists.

## Out of scope

- Running the conversion on the user's real data. The user does that,
  with the server stopped, after reading the dry run.
- Block structure. A stripped heading or bullet becomes a plain
  paragraph; nothing records that it was one.
- `^{…}` superscripts and backticks (five paragraphs in the database):
  left as they are.
- Rewriting `render.utterance` on any segment. It records what was sent
  to the engine and stays.
- Re-rendering audio for segments whose text changed. The m4b files
  still contain whatever was narrated.
- Recomputing an attribution's content hash.
- The epub and the library (plan 012).

## Risks / notes for the implementer

- **This rewrites user data that cannot be regenerated** (finalized
  transcripts have no clips). Correctness beats cleverness: when a
  paragraph or a segment doesn't fit a rule, leave it exactly as it was
  and count it.
- **`map` must be non-decreasing and total.** Attribution ranges and
  segment ranges both go through it. The table test in Step 1 checks
  monotonicity; keep that test.
- **Segments are found in the old body, ranges are applied to the new
  one.** Mixing them up produces plausible-looking wrong text.
- **A segment's text is trimmed paragraphs joined by `"\n\n"`**, and
  chapter bodies are already in that shape, so `find` normally succeeds.
  It fails when a dialogue span cut mid-paragraph and trimming removed a
  space at the cut; that is what the cursor and `segments_left` are for.
  Don't add fuzzy matching.
- **Byte offsets and char boundaries.** `moved` values are positions in
  the output where a kept character starts, so they are always
  boundaries. Shrinking a range past whitespace must step by characters.
- **`Transcript` may reject empty segment text.** Plan 010 did not add
  such a rule and none existed before; if a rebuild fails for that
  reason, stop and report rather than inventing placeholder text.
- **Don't open the store before copying the backup,** and don't hold it
  open while copying.
- **The subcommand must not reach `RefreshVoices`.** It has to work with
  the TTS service down.
- If plan 010's `Marks`, `Chapter::with_marks`, or `Segment::marks`
  differ from what this plan assumes, stop and report.

## Routing log
