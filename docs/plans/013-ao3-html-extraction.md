# Plan 013 — Extract AO3 HTML downloads

Status: ready for implementation
Planned by: strong-model session, 2026-11-20. Requires plan 010 (formatting
marks), which is implemented and verified.

## Context / why

Archive of Our Own (AO3) is this project's main source of books. After a
major outage it came back with reduced features: work downloads are now
**HTML only** (no epub). The user wants an uploaded AO3 HTML download to
extract into a `Book` the same way an epub does, through the web UI's
"New audiobook" form.

Five real downloads are in `docs/sample-book-formats/` (all multi-chapter,
16–33 chapters, 340–760 KB). The format, verified across all five (do not
rediscover):

```html
<div id="preface">
  <h2 class="toc-heading">Preface</h2>
  <p class="message"><b>Title</b><br />Posted originally on the <a ...>Archive of Our Own</a> ...</p>
  <div class="meta">
    <dl class="tags"> <dt>Rating:</dt><dd>...</dd> ... <dt>Stats:</dt><dd>...</dd> </dl>
    <h1>Second Chances</h1>
    <div class="byline">by <a rel="author" href="...">Iberiss</a></div>
    <p>Summary</p>
    <blockquote class="userstuff"><p>...</p></blockquote>
    <p>Notes</p>
    <blockquote class="userstuff"><p>...</p></blockquote>
  </div>
</div>

<div id="chapters" class="userstuff">
  <div class="meta group">
    <h2 class="heading">
        Chapter 2: Punishment
    </h2>
    <p>Chapter Notes</p>                        <!-- optional -->
    <div class="endnote-link">See the end of the chapter for <a href="#endnotes2">notes</a></div>
  </div>
  <!--chapter content-->
  <div class="userstuff"> <p>...</p><p>...<em>...</em>...</p> </div>
  <!--/chapter content-->
  <div class="meta" id="endnotes2">             <!-- optional -->
    <p>Chapter End Notes</p>
    <blockquote class="userstuff">...</blockquote>
  </div>
  ... next chapter's "meta group", "userstuff", "meta" ...
</div>

<div id="afterword"> <h2 class="toc-heading">Afterword</h2> ... "End Notes", "drop by the Archive and comment" ... </div>
```

- The chapter heading is `Chapter N` or `Chapter N: Title`, padded with
  whitespace and newlines.
- Chapter bodies use `<em>` heavily (1,380 across the samples), some
  `<b>`/`<strong>`, `<br>` (~600), `<hr>`, `<span>` without attributes, and
  `----` paragraphs as scene breaks.
- `Lost_and_Found.html` names a second `rel="author"` user in the
  afterword (a related work). Only the **byline's** authors are the work's.

**The user's decision on what gets narrated:** the chapter text, plus the
**work summary** as an opening chapter titled `Summary`. Not narrated: work
notes, end notes, chapter notes, chapter end notes, chapter summaries, the
tag list, stats, and the AO3 boilerplate (`p.message`, afterword).

Design:

- **A new source kind, end to end**: `ExtractionSource::Ao3(path)` and
  `BookSource::Ao3`. The parser is AO3-specific (it depends on `#chapters`,
  `.meta.group`, `h2.heading`), so naming it a generic "HTML" source would
  promise something it doesn't do.
- **`scraper`** (ISC) parses the document and selects the parts. It is a
  new external crate for `adapter-extract` only. `html2text` cannot select
  elements; `scraper` builds on the same `html5ever` parser.
- **Each chapter body goes through plan 010's `to_marked_text`**, so AO3's
  italics become marks and the text gets exactly the epub path's paragraph
  and whitespace rules. That function moves out of `epub.rs` into a shared
  `html.rs`, unchanged.

Dependency edges: none new between workspace crates. New external crate:
`scraper` in `adapter-extract`. `domain` gains one enum variant and no
dependency. No new port.

## Files to touch (and nothing else)

| Path | Layer | Change |
|---|---|---|
| `crates/domain/src/book.rs` | domain | `BookSource::Ao3` |
| `crates/app/src/ports/extraction.rs` | app | `ExtractionSource::Ao3(String)`; `book_source` arm |
| `crates/adapter-extract/Cargo.toml` | adapter | `scraper` dependency |
| `crates/adapter-extract/src/html.rs` (new) | adapter | moved from `epub.rs`: decorator, `to_marked_text`, helpers, their tests |
| `crates/adapter-extract/src/epub.rs` | adapter | use `crate::html`; nothing else |
| `crates/adapter-extract/src/ao3.rs` (new) | adapter | the AO3 extractor |
| `crates/adapter-extract/src/lib.rs` | adapter | modules; dispatch `Ao3`; module doc |
| `crates/adapter-extract/tests/ao3.rs` (new) | adapter | integration tests |
| `crates/adapter-store/src/book.rs` | adapter | `BookSourceRow::Ao3` |
| `crates/adapter-http/src/routes/jobs.rs` | adapter | `ExtractionSourceRequest::Ao3` |
| `crates/adapter-http/src/routes/library.rs` | adapter | `"ao3"` in `book_source_str` |
| `crates/adapter-http/src/routes/uploads.rs` | adapter | accept upload kind `"ao3"` |
| `web/src/api/jobs.rs` | web | `ExtractionSource::Ao3` |
| `web/src/api/uploads.rs` | web | `upload_epub` → `upload_file(file, kind)` |
| `web/src/pages/library.rs` | web | the source option and file input |
| `web/src/pages/styleguide.rs` | web | the mock form's option and empty-state text, kept in sync |
| `CLAUDE.md` | docs | `adapter-extract (folder/epub/AO3 HTML)` |
| `docs/architecture.md` | docs | Decisions entry; `BookSource` mention |

If the compiler reports another exhaustive `match` on `BookSource` or
`ExtractionSource` elsewhere, add the `Ao3` arm there and nothing else, and
list the file in your report.

Must **not** be modified: `crates/adapter-extract/src/folder.rs`, the
`to_marked_text` logic itself, `web/style.css`, `web/src/components/`,
anything under `crates/domain` other than `book.rs`, and every other plan
file.

## Steps

### Step 1 — `domain` and `app`

`book.rs`: add to `BookSource`, after `Epub`:

```rust
/// An Archive of Our Own work, from its HTML download.
Ao3,
```

`ports/extraction.rs`: add to `ExtractionSource`, after `Epub`:

```rust
/// An Archive of Our Own HTML download, at this path.
Ao3(String),
```

and `Self::Ao3(_) => BookSource::Ao3` in `book_source`.

### Step 2 — split `html.rs` out of `epub.rs`

Move, verbatim, from `epub.rs` into a new `crates/adapter-extract/src/html.rs`:
`WRAP_WIDTH`, `Tag`, `MarkDecorator` and its impl, `Flags`, `STYLES`,
`flags_of`, `to_marked_text`, `collapse`, `and`, and the whole
`#[cfg(test)] mod tests` (all five tests exercise `to_marked_text`). Give
`html.rs` its own private `err` helper (copy `epub.rs`'s). Make
`to_marked_text` `pub(crate)`. Module doc: "Turning an HTML fragment into
plain paragraph text plus formatting spans, shared by the epub and AO3
extractors." Move the `html2text`/decorator sentence of `epub.rs`'s module
doc here.

`epub.rs` keeps `titles_by_path`, `extract`, and its own `err`, and calls
`crate::html::to_marked_text`. Its `tests` module is gone (moved). Remove
imports it no longer uses. No logic changes in either file.

### Step 3 — `ao3.rs`

`Cargo.toml`: `scraper = { version = "0.20", default-features = false }`.
If 0.20 does not build on this toolchain (rustc 1.89), stop and report; do
not try other versions.

```rust
//! `BookExtractor` support for Archive of Our Own HTML downloads: one
//! `.html` file per work, laid out as `#preface` (tags, title, byline,
//! summary, notes), `#chapters` (per chapter: a `.meta.group` heading block,
//! a `.userstuff` body, an optional `.meta` end-notes block), and
//! `#afterword`. Only the title, the byline's authors, the work summary, and
//! the chapter bodies are kept; see `docs/architecture.md`.

/// Errors specific to reading an AO3 download.
#[derive(Debug, thiserror::Error)]
enum Ao3Error {
    #[error("not an AO3 HTML download: it has no #chapters element")]
    NoChapters,
}

pub fn extract(path: &str) -> Result<ExtractedBook, BookExtractorError>;
fn parse(html: &str) -> Result<ExtractedBook, BookExtractorError>;
```

`extract` reads the file with `std::fs::read_to_string` (mapped with `err`)
and calls `parse`. Document it as blocking, like `epub::extract`.

`parse(html)`, with `let doc = scraper::Html::parse_document(html);`:

1. **Title**: the first `#preface h1`, its text collapsed (see helper
   below). Missing or empty → `"Untitled"` (same fallback as epub).
2. **Author**: inside the first `#preface .byline`, the texts of every
   `a[rel="author"]`, collapsed, joined with `", "`. If the byline has no
   such link (an anonymous or orphaned work), the byline's whole collapsed
   text with a leading `"by "` stripped. No byline → `""`.
3. **Summary**: among the element children of the first `#preface .meta`,
   find a `p` whose collapsed text is exactly `Summary`; the next element
   sibling, if it is a `blockquote`, is the summary. Run its `inner_html()`
   through `to_marked_text`; if the body is non-empty, push
   `ExtractedChapter { title: Some("Summary"), body, marks }` first.
4. **Chapters**: take the first `#chapters`; none → `Ao3Error::NoChapters`
   (wrapped with `err`). Walk its **direct element children** in order
   (`children()` filtered through `ElementRef::wrap`), keeping
   `pending_title: Option<String>`:
   - a `div` with classes `meta` and `group`: set `pending_title` to the
     collapsed text of its first `h2.heading` descendant (`None` if absent
     or empty);
   - a `div` with class `userstuff`: `to_marked_text(&child.inner_html())`;
     if the body is non-empty push `ExtractedChapter { title:
     pending_title.take(), body, marks }`, otherwise just clear
     `pending_title` (an image-only chapter is dropped, not an error);
   - anything else (the `.meta` end-notes divs, comments, text) is skipped.
5. **Single-chapter fallback**: if step 4 found no direct `div.userstuff`
   child at all, treat the `#chapters` element itself as one untitled
   chapter: `to_marked_text(&chapters.inner_html())`, pushed if non-empty.
   (The samples are all multi-chapter; AO3's one-chapter downloads may put
   the text directly in `#chapters`.)

Check classes with `element.value().classes().any(|c| c == "...")` and
names with `element.value().name()`. Build selectors with
`Selector::parse(...)`; a parse failure of a constant selector is an
invariant violation — map it with `err` rather than `expect`.

Helper: `fn collapsed(element: ElementRef) -> String` =
`element.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")`.

`#[cfg(test)]` unit tests on `parse`:
- two `a[rel="author"]` links in the byline → `"A, B"`;
- byline `<div class="byline">by Anonymous</div>` → `"Anonymous"`;
- a `rel="author"` link outside the byline (in `#afterword`) is ignored.

### Step 4 — `lib.rs`

`mod ao3; mod html;`. Add the match arm, mirroring `Epub`:

```rust
ExtractionSource::Ao3(path) => {
    let path = path.clone();
    tokio::task::spawn_blocking(move || ao3::extract(&path))
        .await
        .map_err(|e| BookExtractorError(Box::new(e)))?
}
```

Update the crate doc's first line to mention AO3 HTML downloads.

### Step 5 — `tests/ao3.rs`

Write fixtures at test time into a `tempfile` dir (as `tests/epub.rs` does),
going through `FileBookExtractor` and `ExtractionSource::Ao3`. Do **not**
read from `docs/sample-book-formats/`.

1. `extracts_title_author_summary_and_chapters`: an AO3-shaped document
   following the structure in Context, with: a `dl.tags` containing the
   word `TAGWORD`; `<h1>The Work</h1>`; byline author `Writer`; a summary
   `<p>A <em>short</em> summary.</p>`; a work `Notes` blockquote containing
   `WORKNOTE`; chapter 1 with heading `Chapter 1`, a `Chapter Notes` block
   containing `CHAPNOTE` plus the `endnote-link`, body
   `<p>First <em>words</em> here.</p><p>Second paragraph.</p>`, and an
   end-notes `.meta` containing `ENDNOTE`; chapter 2 with heading
   `\n      Chapter 2: The Middle\n  ` and body `<p>More text.</p>`; chapter
   3 with heading `Chapter 3` and body `<p><img src="art.png" /></p>`
   (no alt text); an afterword containing `AFTERWORD`. Assert:
   - title `The Work`, author `Writer`;
   - chapter titles `[Some("Summary"), Some("Chapter 1"), Some("Chapter 2: The Middle")]`
     (chapter 3 dropped);
   - chapter 1 body is exactly `"First words here.\n\nSecond paragraph."`
     with one italic mark covering `words`; the summary's mark covers
     `short`;
   - no body contains `TAGWORD`, `WORKNOTE`, `CHAPNOTE`, `ENDNOTE`,
     `AFTERWORD`, `Chapter Notes`, `See the end`, or `Archive of Our Own`.
2. `single_chapter_work_without_headings`: `#chapters` holding `<p>Only
   chapter.</p>` directly, no summary → one chapter, title `None`, body
   `Only chapter.`
3. `rejects_html_without_chapters`: `<html><body><p>Hi</p></body></html>`
   → `Err`.

### Step 6 — store and HTTP

- `adapter-store/src/book.rs`: `BookSourceRow::Ao3` and both `From` arms.
- `adapter-http/src/routes/jobs.rs`: `Ao3 { path: String }` in
  `ExtractionSourceRequest` (serde tag `"ao3"` via the existing
  `snake_case`), and its `From` arm.
- `adapter-http/src/routes/library.rs`: `BookSource::Ao3 => "ao3"`.
- `adapter-http/src/routes/uploads.rs`: the `"epub"` arm becomes
  `"epub" | "ao3"` (both are one uploaded file written as-is). Rename the
  local `epub_file` to `single_file`, change its "no epub file uploaded"
  message to "no file uploaded", and update the module doc, `UploadDto`'s
  doc, and `create_upload`'s doc to say `kind` is `"epub"`, `"ao3"`, or
  `"folder"`.

### Step 7 — web UI

Read `docs/ui-styleguide.md` first. This step adds no component, token, or
style; it reuses the form's existing `<select>`, `<label>`, and file input.

- `api/jobs.rs`: `Ao3 { path: String }` in `ExtractionSource`.
- `api/uploads.rs`: replace `upload_epub(file)` with
  `pub async fn upload_file(file: &File, kind: &str) -> Result<String, ApiError>`
  (same body, `kind` instead of the literal `"epub"`). Doc: "Uploads one
  file (an `.epub`, or an AO3 `.html` download) as upload `kind`, returning
  the server-side path to pass into `ExtractionSource::Epub`/`Ao3`."
- `pages/library.rs`:
  - rename `on_pick_epub` to `on_pick_file`; it calls
    `upload_file(&file, &source_type.get_untracked())`;
  - add `<option value="ao3">"AO3 HTML download"</option>` after the epub
    option;
  - in the source-type `match`, add an `"ao3"` arm rendering
    `<label>"AO3 HTML file" <input type="file" accept=".html,.htm" on:change=on_pick_file /></label>`;
    the epub arm uses `on_pick_file` too;
  - in `start_extraction`, `"ao3" => ExtractionSource::Ao3 { path: path.get() }`;
  - the empty state's body becomes "Add an epub, an AO3 HTML download, or
    a folder of text files to extract your first book."
- `pages/styleguide.rs`: add `<option>"AO3 HTML download"</option>` after
  `"epub"` in the mock form's select, and change its copy of the empty-state
  body to the same new sentence.

### Step 8 — docs

- `CLAUDE.md`, the "Built:" paragraph: `adapter-extract` (folder/epub/AO3
  HTML).
- `docs/architecture.md`:
  - in the `BookSource` Decision ("`BookSource` carries no payload ..."),
    nothing changes; in the Domain model's **Book** line, list the variants
    as `Folder | Epub | Ao3 | Url`;
  - a new Decisions entry, **"AO3 HTML downloads are a source of their
    own."** Cover: why (AO3's outage left HTML as its only download
    format); `ExtractionSource::Ao3`/`BookSource::Ao3` rather than a generic
    HTML source, since the parser depends on AO3's layout; what is kept
    (title, the byline's authors, the work summary as a `Summary` chapter,
    chapter bodies titled by their headings) and what is dropped (tags,
    stats, every kind of author note, chapter summaries, AO3 boilerplate) —
    the user's choice; `scraper` for selection, with bodies through the
    shared `html::to_marked_text` so italics become marks and paragraphs
    follow the epub rules; image-only chapters are dropped rather than
    failing the extraction (unlike epub, where an empty spine item still
    fails it); the single-chapter fallback is unverified against a real
    one-chapter download; `----` scene-break paragraphs pass through as
    text, as `* * *` does from epubs.

## Acceptance checks

The root `/check` suite is implied. If `target/debug/bin.exe` is locked,
set `CARGO_TARGET_DIR` to
`C:/Users/RVANVO~1/AppData/Local/Temp/claude/fe5b0da8a434009a/f9ee3fee-3b98-4216-8292-c1ef8b634c72/scratchpad/target`.
Never kill a user process. Beyond the suite:

1. `cargo test -p adapter-extract` passes: the five moved `html` tests, the
   three `ao3` unit tests, the three `tests/ao3.rs` tests, and the
   unchanged epub and folder tests.
2. `git diff -- crates/adapter-extract/src/epub.rs` shows only the move
   (removed items, changed imports, the `crate::html::` call); diffing the
   moved items against their old text shows no logic change.
3. `cargo tree -p adapter-extract -e normal | grep -c html5ever` — report
   the count (1 means `scraper` shares `html2text`'s parser; 2 is
   acceptable, but say so).
4. Web: `cd web && cargo fmt --check`, `cargo clippy --target
   wasm32-unknown-unknown` with zero warnings, and `trunk build --dist
   <scratch dir>` succeed.
5. **Done by the verifier:** run all five files in
   `docs/sample-book-formats/` through `FileBookExtractor` with
   `ExtractionSource::Ao3`, from a scratch program outside the repo.
   Expected chapter counts (summary + chapters): How_to_Save_a_Life_Book
   34, Lost_and_Found 21, Second_Chances 17, Sleeping_With_Ghosts 27,
   Small_Fish_in_a_Big 25 (fewer only if a chapter is image-only — check
   which). Titles and authors match each file's `<h1>` and byline;
   Lost_and_Found's author is `Katkastrofa` alone. No body contains
   `Chapter End Notes`, `See the end of the chapter`, `archiveofourown`, or
   `Archive Warning`. Marks are present and cover sensible words.
6. **Done by the verifier, if the user's dev stack is running the new
   `bin`:** upload one sample through the UI and confirm the extracted
   book appears with source `ao3`. Otherwise report it as not done.

## Out of scope

- Fetching works from AO3 by URL (`ExtractionSource::Url` stays
  unsupported).
- Narrating author notes, chapter summaries, or tags; storing AO3 metadata
  (fandom, rating, tags, series) anywhere. AO3 series membership is not
  mapped to `Series`.
- Converting `----`/`* * *` scene-break paragraphs into pauses.
- Epub behaviour changes, including how empty spine items are handled.
- Re-extracting books already in the library.

## Risks / notes for the implementer

- **The move in Step 2 must be a pure move.** Plan 010's verifier
  hand-fixed `to_marked_text` (the neutral-flags join space); keep that
  exactly as it is.
- **Direct children only** in Step 4. `#chapters` itself has class
  `userstuff`, and so do the end-notes blockquotes; a descendant selector
  like `#chapters .userstuff` would pick up notes and nested bodies.
- **The `.meta.group` heading block must not leak into a body.** It is a
  sibling of the body `div.userstuff`, not inside it; only `userstuff`
  divs' inner HTML goes to `to_marked_text`.
- **Summary lookup is by the label text `Summary`**, which AO3 does not
  mark with a class. Match the collapsed text exactly, so `Notes` and a
  paragraph that merely contains the word don't match.
- `scraper`'s `Html::parse_document` never fails; malformed input just
  yields fewer elements. The `NoChapters` error is the only "not AO3"
  signal.
- If anything in this plan doesn't match the code, stop and report it.

## Routing log

- **Implementer:** the `plan-implementer` agent (cheaper model), one
  dispatch, ~19 minutes, 26 tool calls.
- **Round-trips:** 0. No hand-fixes.
- **Diff audit.** Files modified after this plan was written are exactly
  the files table (18 files), nothing else. `html.rs` keeps plan 010's
  neutral-flags join space. `ao3.rs` walks `#chapters`' direct element
  children only, takes headings from `.meta.group`, bodies from `userstuff`
  divs, the summary by exact label match, and authors from the byline only.
  Web: one `<option>`, one file-input arm, `upload_epub` generalised to
  `upload_file(file, kind)`; no style or component changes.
- **Deviations (accepted):** two small helpers (`selector`, `has_class`) in
  `ao3.rs`; a `match` on `strip_prefix` for the anonymous byline; `ao3.rs`
  unit tests use a minimal `doc()` stub.
- **Check suite, re-run independently** (scratch `CARGO_TARGET_DIR`):
  `cargo fmt --check` clean; clippy zero warnings (upstream `esaxx-rs` note
  only); `cargo test --workspace` 326 passed, 0 failed; `check-deps.py` OK.
- **Acceptance checks:** 1 passed in the full run. 2: the move was checked
  by reading `html.rs`/`epub.rs` (a `git diff` can't isolate it from plan
  010's uncommitted work). 3: `html5ever` appears twice (`scraper` 0.20
  pulls its own copy), accepted. 4: implementer-reported (web fmt, wasm
  clippy, `trunk build`), not re-run by the verifier.
  5 (verifier): all five samples extracted through `FileBookExtractor` with
  `ExtractionSource::Ao3`. Chapter counts 34/21/17/27/25 as expected; every
  chapter titled; titles and authors match (Lost_and_Found's is
  `Katkastrofa` alone); no body contains chapter/end notes, "See the end
  of the chapter", tag labels, or AO3 boilerplate; mark counts equal each
  file's `<em>` count where checked (33, 15). 6 (UI upload): **not done**;
  the user's running `bin` predates this change.
