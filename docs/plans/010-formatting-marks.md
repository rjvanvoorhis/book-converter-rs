# Plan 010 — Formatting marks: italics and bold as spans, from extraction to the transcript

Status: ready for implementation
Planned by: strong-model session, 2026-11-19.

## Context / why

The user wants a generated epub for every book (a later plan, 011), built
from the **transcript's** text so it always matches the audio. That epub
should keep italics and bold. The user's decision: the transcript carries
formatting as marked spans. The spans are not sent to the TTS engine yet,
but they are what later features (emphasis, acting tags) will read.

This plan carries the marks end to end. It builds no epub.

Findings that shaped it (verified while planning; do not rediscover):

- **Markup already leaks into the stored text.** `adapter-extract` uses
  `html2text::from_read`, whose plain decorator writes markup as
  characters. Across the eleven books in `forge-out/forge.db` the bodies
  contain thousands of `*italic*` and `**bold**` runs (2,949 in one book),
  337 paragraphs starting `# ` (headings), 1,564 starting `* ` (list
  bullets), `[text][3]` link references, and 118 `[3]: http…` link
  definition paragraphs. All of that is sent to the TTS engine today.
  Example from a stored body: `their bodies * disintegrated, * turning to
  dust`.
- **The fix is a custom `html2text` decorator**, not the crate's `rich`
  mode. `RichDecorator` still writes `*` around strong text, a backtick
  around code, `# `, `> ` and `* ` prefixes. A decorator of our own writes
  nothing and tags italic, bold and strikethrough.
  `html2text` 0.12.6's `TextDecorator` trait and
  `config::with_decorator(d).lines_from_read(input, width)` are the API;
  the trait's method list is in Step 5.
- **Open question #8 in `docs/architecture.md` already names the shape**:
  byte-range spans kept beside the text, like `DialogueSpan` and
  `IpaSpan`. This plan follows it.
- **Segmentation moves text.** `segmentation::push_run` trims each
  paragraph and re-joins with `"\n\n"`, so a segment's text is not a plain
  slice of the chapter body. Marks are re-based per paragraph (Step 3).
  A mark never crosses a paragraph break or a speaker change afterwards;
  one that did is split.
- **`canonicalize` changes byte lengths** (a curly quote is three bytes,
  `"` is one). Marks are translated in the same pass (Step 2).
- **`Segment` has public fields**, so adding `marks` breaks every
  `Segment { … }` literal: about 55, in 20 files, almost all tests and
  doctests. They all get `marks: Marks::none()`. The compiler lists them.
- **Stored data loads unchanged.** Rows gain `#[serde(default)] marks`.
  Existing books and transcripts keep their text exactly as it is,
  asterisks included, and have no marks. Converting them is not part of
  this plan (see Out of scope).

No new port, dependency edge, or external crate. `domain` gains one
module and no dependency.

## Files to touch (and nothing else)

| Path | Layer | Change |
|---|---|---|
| `crates/domain/src/markup.rs` (new) | domain | `TextStyle`, `StyleSpan`, `Marks`, `MarkupError` |
| `crates/domain/src/lib.rs` | domain | `pub mod markup;` |
| `crates/domain/src/text.rs` | domain | `canonicalize_marked` |
| `crates/domain/src/book.rs` | domain | `Chapter` carries `Marks`; `Chapter::with_marks` |
| `crates/domain/src/segmentation.rs` | domain | `SegmentDraft.marks`; re-basing in `push_run` |
| `crates/domain/src/transcript.rs` | domain | `Segment.marks`; validation |
| `crates/app/src/ports/extraction.rs` | app | `ExtractedChapter.marks` |
| `crates/app/src/use_cases/jobs/extract_book.rs` | app | validate, canonicalize, `Chapter::with_marks` |
| `crates/app/src/use_cases/jobs/generate_audiobook.rs` | app | carry `draft.marks` into the `Segment` |
| `crates/adapter-store/src/markup.rs` (new) | adapter | `MarkRow`, shared by the two rows |
| `crates/adapter-store/src/lib.rs` | adapter | `mod markup;` |
| `crates/adapter-store/src/book.rs`, `src/transcript.rs` | adapter | rows gain `marks` |
| `crates/adapter-store/tests/book.rs`, `tests/transcript.rs` | adapter | round trips with marks |
| `crates/adapter-extract/src/epub.rs` | adapter | the decorator; text plus spans |
| `crates/adapter-extract/src/folder.rs` | adapter | `marks: Vec::new()` |
| `crates/adapter-extract/tests/epub.rs` | adapter | marks and clean text |
| `docs/architecture.md` | docs | Decisions; Domain model; open question #8 |
| **Any file with a `Segment { … }` or `ExtractedChapter { … }` literal** | all | add the new field, nothing else |

That last row covers, as of planning: `crates/domain/src/{analysis,
finalized_audio,m4b,publication,regeneration,review}.rs`;
`crates/app/src/use_cases/audit.rs`;
`crates/app/src/use_cases/jobs/{analyze_segments,finalize_audiobook,
publish_audiobook,regenerate_segments}.rs`;
`crates/adapter-store/tests/{analysis,finalized_audio,review}.rs`;
`crates/adapter-media/src/plan.rs`, `crates/adapter-media/tests/finalize.rs`.
In those files the **only** permitted edit is adding `marks: Marks::none()`
(or `marks: Vec::new()` for `ExtractedChapter`) and the import it needs.

Must **not** be modified: `web/`, `crates/adapter-http` (no DTO changes),
`crates/adapter-speakers`, `crates/adapter-audiobookshelf`,
`crates/bin/src`, `crates/domain/src/utterances.rs` and `lexicon.rs` (the
text sent to the engine is built from `Segment::text` exactly as before),
`docs/plans/006-append-chapters.md`.

## Steps

### Step 1 — `domain::markup`

```rust
//! Inline formatting kept beside text, as byte-range spans: the same shape
//! as `attribution::DialogueSpan` and `utterances::IpaSpan`. The text
//! itself stays plain, so nothing here reaches a TTS engine.

/// A kind of inline formatting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TextStyle { Italic, Bold, Strikethrough }

/// One styled stretch of text: a byte range and its style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleSpan { pub range: Range<usize>, pub style: TextStyle }

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MarkupError {
    #[error("formatting span at {start} is empty")]
    EmptySpan { start: usize },
    #[error("formatting span at {start} starts before the one preceding it")]
    Unordered { start: usize },
    #[error("formatting span at {start} overlaps an earlier span of the same style")]
    Overlap { start: usize },
    #[error("formatting span ends at {end}, past the text's {len} bytes")]
    OutOfBounds { end: usize, len: usize },
    #[error("formatting span boundary {offset} is not on a character boundary")]
    NotCharBoundary { offset: usize },
}

/// A text's formatting spans: sorted by start, none empty, and no two
/// spans of the same style overlapping. Spans of different styles may
/// overlap or nest (bold italic).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Marks(Vec<StyleSpan>);

impl Marks {
    pub const fn none() -> Self;
    /// # Errors: EmptySpan, Unordered, Overlap.
    pub fn new(spans: Vec<StyleSpan>) -> Result<Self, MarkupError>;
    /// Checks every span lies inside `text`, on character boundaries.
    /// # Errors: OutOfBounds, NotCharBoundary.
    pub fn fits(&self, text: &str) -> Result<(), MarkupError>;
    pub fn spans(&self) -> &[StyleSpan];
    pub fn is_empty(&self) -> bool;
    /// The spans inside `range`, clipped to it and re-based so that
    /// `range.start` becomes `at`. A span only touching `range` is left out.
    pub fn window(&self, range: Range<usize>, at: usize) -> Vec<StyleSpan>;
    /// For spans this crate derived from already-valid marks.
    pub(crate) fn from_trusted(spans: Vec<StyleSpan>) -> Self;
}
```

- `new`: walk in order; `start >= end` is `EmptySpan`; a start lower than
  the previous span's start is `Unordered`; keep the last end seen per
  style (three slots) and report `Overlap` when a span starts before it.
  Touching spans (`a.end == b.start`) are allowed.
- `window`: for each span, `s = max(span.start, range.start)`, `e =
  min(span.end, range.end)`; keep it when `s < e`, as `(s - range.start +
  at)..(e - range.start + at)`. Order is preserved.
- Doctests on `Marks` (house style: `?` and `Ok::<(), MarkupError>(())`):
  a valid nested bold-in-italic pair; each of the five errors; `window`
  clipping one span and dropping another.

### Step 2 — `domain::text::canonicalize_marked`

Refactor `canonicalize`'s `match` into a private `fn push_canonical(out:
&mut String, c: char)` and keep `canonicalize`'s signature and doctest
exactly. Add:

```rust
/// [`canonicalize`], carrying `marks` along: every span boundary moves to
/// where its character ended up. A span whose text canonicalizes to
/// nothing (it covered only a soft hyphen, say) is dropped.
///
/// `marks` must fit `raw` ([`Marks::fits`]).
#[must_use]
pub fn canonicalize_marked(raw: &str, marks: &Marks) -> (String, Marks) {
    let mut wanted: Vec<usize> = marks.spans().iter()
        .flat_map(|s| [s.range.start, s.range.end]).collect();
    wanted.sort_unstable();
    wanted.dedup();

    let mut out = String::with_capacity(raw.len());
    let mut moved = BTreeMap::new();
    let mut next = 0;
    for (at, c) in raw.char_indices() {
        while next < wanted.len() && wanted[next] <= at {
            moved.insert(wanted[next], out.len());
            next += 1;
        }
        push_canonical(&mut out, c);
    }
    for &offset in &wanted[next..] {
        moved.insert(offset, out.len());
    }

    let spans = marks.spans().iter().filter_map(|s| {
        let range = moved[&s.range.start]..moved[&s.range.end];
        (range.start < range.end).then_some(StyleSpan { range, style: s.style })
    }).collect();
    (out, Marks::from_trusted(spans))
}
```

Every wanted offset gets an entry (the trailing loop covers `raw.len()`
and any offset past the last character), so the indexing cannot panic.
Doctest: `"\u{201C}Hi\u{201D} there"` with italic over the quoted part
(bytes `0..8`) gives `"\"Hi\" there"` with italic `0..4`; a span over only
`"\u{00AD}"` disappears.

### Step 3 — `Chapter`, `SegmentDraft`, `segment`

**`book.rs`**

- `Chapter` gains a private `marks: Marks`. `Chapter::new(title, body)` is
  unchanged and sets `Marks::none()`; its 40 call sites stay as they are.
- Add `ChapterError::Markup(#[from] MarkupError)` and
  ```rust
  /// # Errors
  /// [`ChapterError::EmptyBody`]; [`ChapterError::Markup`] if `marks`
  /// doesn't fit `body`.
  pub fn with_marks(title: Option<&str>, body: String, marks: Marks) -> Result<Self, ChapterError>;
  pub const fn marks(&self) -> &Marks;
  ```
  Extend the type's doctest with one `with_marks` success and one
  out-of-bounds failure.

**`segmentation.rs`**

- `SegmentDraft` gains `pub marks: Marks` ("Formatting spans, as byte
  ranges into `text`.").
- `segment` passes each run's starting byte offset in the chapter body and
  the chapter's marks to `push_run`: the three calls become `push_run(&mut
  drafts, chapter_idx, None, &body[pos..span.range.start], pos,
  chapter.marks(), limits.target_chars)` and so on (`span.range.start` and
  `pos` for the other two). Add `#[allow(clippy::too_many_arguments)]`
  only if clippy asks.
- `push_run` keeps its packing rule exactly. What changes is that each
  paragraph remembers where it came from:
  ```rust
  // (offset of the trimmed paragraph in the chapter body, its text)
  let mut paragraphs = Vec::new();
  let mut offset = base;
  for part in text.split("\n\n") {
      let trimmed = part.trim();
      if !trimmed.is_empty() {
          let lead = part.len() - part.trim_start().len();
          paragraphs.push((offset + lead, trimmed));
      }
      offset += part.len() + 2;
  }
  ```
  and wherever a paragraph is appended to `current` (both branches), first
  take `let at = current.len();` *after* any `"\n\n"` has been pushed,
  then `spans.extend(marks.window(start..start + paragraph.len(), at));`.
  When a draft is emitted, `marks: Marks::from_trusted(std::mem::take(&mut
  spans))`.
- Extend the function's doctest: put italic marks on `"two"` in `"Intro
  two."` and on the dialogue, build the chapter with
  `Chapter::with_marks`, and assert the generous segmentation's first
  draft has the italic span at `"Intro one.\n\nIntro ".len()..+3` and the
  dialogue draft's span starts at 0. Add a `#[cfg(test)]` test that a mark
  spanning two paragraphs comes out as two spans, one per paragraph, and
  that leading whitespace trimmed from a paragraph shifts its span.

### Step 4 — `Segment` and `Transcript`

- `Segment` gains `pub marks: Marks` after `text` ("Formatting spans, as
  byte ranges into `text`. Never sent to a TTS engine.").
- Add `TranscriptError::Markup { segment: SegmentId, source: MarkupError }`
  (`#[error("segment {segment}: {source}")]`). `Transcript::new` and
  `from_stored` share their validation; add `segment.marks.fits(&segment.text)`
  there, mapped to that variant. `replace_render` is untouched.
- Add `marks: Marks::none()` to every `Segment { … }` literal the compiler
  reports, in every crate (see the files table). One doctest in
  `transcript.rs` gets a segment with a real mark, and one a mark that
  doesn't fit, to show the error.

### Step 5 — `app`

**`ports/extraction.rs`**: `ExtractedChapter` gains `pub marks:
Vec<StyleSpan>` ("Formatting spans, as byte ranges into `body`;
unvalidated, like the rest of this type."). It reuses
`domain::markup::StyleSpan` the way `AudioProcessor` reuses `Finding`.

**`jobs/extract_book.rs`**: the chapter mapping becomes

```rust
let title = chapter.title.as_deref().map(canonicalize);
let marks = Marks::new(chapter.marks)?;
marks.fits(&chapter.body)?;
let (body, marks) = canonicalize_marked(&chapter.body, &marks);
Chapter::with_marks(title.as_deref(), body, marks)
```

with `RunExtractBookError::Markup(#[from] MarkupError)` and the closure's
error type widened to `RunExtractBookError` (it currently collects
`Result<Vec<_>, ChapterError>`). Extend
`run_extract_book_canonicalizes_smart_typography`: give its chapter an
italic span over `It\u{2019}s` and assert the saved chapter's span covers
`It's`. Add a test that an out-of-bounds span fails the job with
`Markup`.

**`jobs/generate_audiobook.rs`**: `PreparedSegment` gains `marks: Marks`,
set from `draft.marks` in `prepare_segments`, and passed into the
`Segment` built after rendering. `plan.lexicon().apply(&draft.text)` is
unchanged: the utterance never sees marks. Add one assertion to an
existing happy-path test that a mark on the book's chapter arrives on the
transcript's segment.

### Step 6 — `adapter-store`

`src/markup.rs`:

```rust
#[derive(Serialize, Deserialize)]
pub(crate) enum StyleRow { Italic, Bold, Strikethrough }
#[derive(Serialize, Deserialize)]
pub(crate) struct MarkRow { start: usize, end: usize, style: StyleRow }
pub(crate) fn rows(marks: &Marks) -> Vec<MarkRow>;
pub(crate) fn rebuild(rows: Vec<MarkRow>) -> Result<Marks, MarkupError>;   // via Marks::new
```

`ChapterRow` and `SegmentRow` each gain `#[serde(default)] marks:
Vec<MarkRow>` with a doc comment ("Absent from rows saved before
formatting was recorded."). `book.rs` rebuilds with
`Chapter::with_marks`; `transcript.rs` sets `Segment::marks`. Map
`MarkupError` into each file's existing repository error with its `err`
helper.

Tests: `tests/book.rs` and `tests/transcript.rs` each round-trip a value
carrying one italic and one bold span. In `src/book.rs` add a
`#[cfg(test)]` test that a chapter row with no `marks` key deserializes to
an unmarked chapter.

### Step 7 — `adapter-extract`

`folder.rs`: `marks: Vec::new()`.

`epub.rs`: replace `to_plain_text` with `to_marked_text(xhtml) ->
Result<(String, Vec<StyleSpan>), BookExtractorError>`.

The decorator:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Tag { #[default] Plain, Italic, Bold, Strike }

/// Writes no markup characters at all; formatting is carried as tags.
struct MarkDecorator;

impl TextDecorator for MarkDecorator {
    type Annotation = Tag;
    fn decorate_link_start(&mut self, _: &str) -> (String, Tag) { (String::new(), Tag::Plain) }
    fn decorate_link_end(&mut self) -> String { String::new() }
    fn decorate_em_start(&self) -> (String, Tag) { (String::new(), Tag::Italic) }
    fn decorate_em_end(&self) -> String { String::new() }
    fn decorate_strong_start(&self) -> (String, Tag) { (String::new(), Tag::Bold) }
    fn decorate_strong_end(&self) -> String { String::new() }
    fn decorate_strikeout_start(&self) -> (String, Tag) { (String::new(), Tag::Strike) }
    fn decorate_strikeout_end(&self) -> String { String::new() }
    fn decorate_code_start(&self) -> (String, Tag) { (String::new(), Tag::Plain) }
    fn decorate_code_end(&self) -> String { String::new() }
    fn decorate_preformat_first(&self) -> Tag { Tag::Plain }
    fn decorate_preformat_cont(&self) -> Tag { Tag::Plain }
    fn decorate_image(&mut self, _src: &str, title: &str) -> (String, Tag) { (title.to_owned(), Tag::Plain) }
    fn header_prefix(&self, _: usize) -> String { String::new() }
    fn quote_prefix(&self) -> String { String::new() }
    fn unordered_item_prefix(&self) -> String { String::new() }
    fn ordered_item_prefix(&self, i: i64) -> String { format!("{i}. ") }
    fn make_subblock_decorator(&self) -> Self { Self }
    fn decorate_superscript_start(&self) -> (String, Tag) { (String::new(), Tag::Plain) }
    fn decorate_superscript_end(&self) -> String { String::new() }
    fn finalise(&mut self, _links: Vec<String>) -> Vec<TaggedLine<Tag>> { Vec::new() }
}
```

The imports are `html2text::render::text_renderer::{TaggedLine,
TextDecorator}`; check the exact path in the crate source if it doesn't
resolve. Leave the colour methods at their defaults.

Turning lines into text and spans:

1. `html2text::config::with_decorator(MarkDecorator)
   .lines_from_read(xhtml.as_bytes(), WRAP_WIDTH)`, mapping its error with
   `err`.
2. Each line's `tagged_strings()` yields `TaggedString { s, tag }` where
   `tag: Vec<Tag>` (outermost first). A string is italic if its tag list
   contains `Tag::Italic`, and likewise bold and strike.
3. Group lines into paragraphs: a line whose text is empty ends the
   current paragraph (this is what the old `split("\n\n")` did). Lines
   within a paragraph are joined with a single space.
4. For each paragraph build `Vec<(char, [bool; 3])>`, then collapse
   whitespace the way `split_whitespace().join(" ")` did: drop leading and
   trailing whitespace, turn each inner run into one `' '`. That space's
   flags are the AND of the flags of the characters on either side, so a
   span never starts or ends on a space.
5. Emit: paragraphs joined by `"\n\n"`; for each of the three styles, each
   maximal run of flagged characters within one paragraph becomes a
   `StyleSpan` in byte offsets of the final string. Sort the spans by
   `(start, style)`.

The resulting plain text must equal what the old function produced for
markup-free XHTML; the existing test's assertions on spine order, titles,
and paragraph boundaries must pass unchanged.

`extract` puts the spans in `ExtractedChapter::marks`. Update the module
doc: the paragraph about `html2text` now says markup is carried as tags.

Tests:

- `#[cfg(test)]` in `epub.rs`, on `to_marked_text` directly:
  - `<p>their bodies <em> disintegrated, </em> turning</p>` gives `their
    bodies disintegrated, turning` with italic exactly over
    `disintegrated,`;
  - `<p><strong>Bold <em>both</em></strong></p>` gives bold over `Bold
    both` and italic over `both`;
  - `<h2>Heading</h2><ul><li>item</li></ul><p>See <a
    href="http://x">this</a>.</p>` gives three paragraphs `Heading`,
    `item`, `See this.` and contains none of `#`, `*`, `[`, `]`, `http`;
  - a span's range is in bytes: a paragraph with `é` before an italic word.
- `tests/epub.rs`: add an `<em>` to the fixture's chapter XHTML and assert
  the extracted chapter's `marks` cover that word and the body has no `*`.

### Step 8 — docs

`docs/architecture.md`:

- Domain model: add a **Markup** **[done]** paragraph (the three styles,
  `Marks`' invariants, that `Chapter` and `Segment` carry them, that
  `Utterance` does not).
- Decisions: a new entry, **"Inline formatting is carried as spans beside
  the text, and never written into it."** Cover: the leak this fixes and
  its measured size; the custom decorator and why not `rich` mode; that
  headings, list bullets, block quotes, links, code, and superscripts now
  come through as plain paragraphs with no prefix and no mark, and ordered
  list numbers are kept; `canonicalize_marked`; marks are split at
  paragraph and speaker boundaries by segmentation; the TTS path is
  unchanged; existing rows load with no marks and keep their old text.
- Open question #8: replace with a short note that italics, bold, and
  strikethrough are now carried (pointing at the Decision), and that what
  remains open is block structure (headings, lists, quotes) and whether
  any engine should act on the marks.

## Acceptance checks

The root `/check` suite is implied. If `target/debug/bin.exe` is locked,
set `CARGO_TARGET_DIR` to
`C:/Users/RVANVO~1/AppData/Local/Temp/claude/fe5b0da8a434009a/46ce457b-af70-4403-ac0c-7add00fe284e/scratchpad/target`.
Never kill a user process. Beyond the suite:

1. `cargo test -p domain markup`, `cargo test -p domain text`, and
   `cargo test -p domain --doc` pass, including the new doctests.
2. `cargo test -p domain segmentation` passes, including the
   two-paragraph split test.
3. `cargo test -p app extract_book` and `cargo test -p app
   generate_audiobook` pass, including the new assertions.
4. `cargo test -p adapter-store` passes, including the mark round trips
   and the no-`marks`-key row test.
5. `cargo test -p adapter-extract` passes, including the four
   `to_marked_text` tests.
6. `grep -rn "from_read(" crates/adapter-extract/src` finds nothing.
7. `git diff --stat -- web crates/adapter-http crates/adapter-speakers
   crates/bin/src` shows no change from this work.
8. **Done by the verifier:** extract one real epub from
   `forge-out/uploads` through `FileBookExtractor` in a scratch test or
   example outside the repo tree, and confirm the bodies contain no
   `*word*` runs or `[n]:` paragraphs and the marks cover sensible words.
   Nothing is written to `forge-out`.

## Out of scope

- **The epub itself**, and anything about the audiobook library. Plan 011.
- **Converting existing books and transcripts.** Their text keeps its
  asterisks and they have no marks. Whether to convert them (turning
  stored `*word*` back into marks) is the user's decision and a separate
  plan.
- Showing italics in the web UI, or adding marks to any HTTP DTO.
- Sending marks to a TTS engine, or any emphasis/SSML support.
- Block structure: headings, lists, block quotes, scene breaks.
- Italics expressed only through CSS (`<span style="font-style:italic">`).
  `html2text` does not report them without its `css` feature; don't enable
  it.
- Plan 006 (append chapters) is not implemented yet. Don't touch it; it
  will need re-gating against the new `Chapter`.

## Risks / notes for the implementer

- **The plain text must not change for markup-free input.** Segmentation,
  speaker detection, and pronunciation all key off it. If an existing
  extraction test's body assertion fails, the paragraph grouping or
  whitespace collapse differs from the old `split("\n\n")` +
  `split_whitespace().join(" ")`; fix that, not the test.
- **Byte offsets, not char offsets,** everywhere. Build spans from
  `String::len()` as text is pushed.
- **`Marks::new` rejects unsorted input**, so the extractor must sort its
  spans by start before returning them. A bold span and an italic span may
  start at the same offset; that is valid in either order.
- **Don't validate inside `window` or `canonicalize_marked`.** Both derive
  from marks that are already valid; that is what `from_trusted` is for.
  Keep it `pub(crate)`.
- **The `Segment` literal sweep is mechanical.** In files outside the
  files table's named rows, add the field and its import and change
  nothing else, even if something nearby looks improvable.
- **`html2text`'s `Config` methods** take `self` by value and return
  `Result`. If `lines_from_read`'s signature differs from Step 7, read
  `html2text-0.12.6/src/lib.rs` in the cargo registry; don't change the
  crate version or enable features.
- **An image-only spine item** (a cover page) still yields its image's
  title text, as before. If such a chapter comes out empty, that is
  existing behaviour (`Chapter::new` rejects it); don't change how empty
  chapters are handled here.
- If something in this plan doesn't match the code, stop and report it.

## Routing log

- **Implementer:** the `plan-implementer` agent (cheaper model), two
  dispatches. The first stalled partway (domain, the extraction port and
  `extract_book.rs` done; tree not compiling). The second was told to
  review that work against the plan before continuing, and finished it:
  ~25 minutes, 43 tool calls.
- **Round-trips:** 0 follow-ups. One hand-fix by the verifier (below).
- **Diff audit.** Every file the stalled run wrote was reviewed here, not
  only the second run's. All changes are on the files table. The
  `Marks::none()` sweep files gained only the field and its import or path
  qualification. Nothing under `web/`, `adapter-http`, `adapter-speakers`,
  `adapter-audiobookshelf`, or `bin/src` changed after this plan was
  written (checked by modification time, since those paths already held
  earlier uncommitted work and `git diff` can't separate the two). No new
  dependency edge or crate.
- **Load-bearing behaviour, checked by reading the code:** `Marks::new`'s
  three checks and per-style overlap slots; `canonicalize_marked`'s
  boundary map covers every wanted offset; `push_run` records each trimmed
  paragraph's body offset and windows marks at `current.len()` after the
  separator; `Transcript` validation runs `fits` in the shared path;
  `RunExtractBook` validates, fits, then canonicalizes; store rows default
  `marks`; `to_marked_text` sorts spans by `(start, style)`.
- **Hand-fix (verifier):** in `to_marked_text`, the space joining two lines
  of one paragraph was pushed with all-false style flags, so an italic run
  crossing a wrapped line or a `<br>` came out as two spans. It is now
  pushed with neutral (all-true) flags, so `collapse` gives it only the
  styles both neighbours share. Added the test
  `emphasis_across_a_line_break_stays_one_span`.
- **Deviations (accepted):** `Marks::none()` path-qualified rather than
  imported in non-doc test code; a let-chain in `collapse`; acceptance
  check 6's grep matches `lines_from_read(` as a substring (no
  `html2text::from_read` call remains).
- **Check suite, re-run independently** (scratch `CARGO_TARGET_DIR`; the
  user's `bin.exe` is locked): `cargo fmt --check` clean; clippy zero
  warnings (only the upstream `esaxx-rs` note); `cargo test --workspace`
  319 passed, 0 failed; `check-deps.py` OK. After the hand-fix,
  `adapter-extract`'s tests and clippy re-run clean.
- **Acceptance check 8:** three real epubs from `forge-out/uploads`
  extracted through `FileBookExtractor` by a scratch program outside the
  repo. Zero `[n]:` link paragraphs; 64, 319 and 2,919 marks over sensible
  words and phrases. The remaining `*` characters are all source text
  (`* * *` scene breaks, an author's `*wipes sweat off brow*`), not leaked
  markup. Nothing written to `forge-out`.
