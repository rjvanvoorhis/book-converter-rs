# Plan 012 — A generated epub for every transcript, sent to the library with the m4b

Status: ready for implementation **after plans 009 and 010 have landed**
(011 is independent, but its conversion should be applied before the
first epubs of older books are sent)
Planned by: strong-model session, 2026-11-19.

## Context / why

The user wants one consistent, good-looking epub per book regardless of
where the text came from, sent to the audiobook library together with the
m4b. Decisions the user made (do not revisit):

1. **The epub is built from the transcript's text and marks**, so it
   always matches the audio beside it. (Marks: plan 010.)
2. **One library action.** "Send to library" and "Replace" move the m4b
   and its generated epub together; the per-book `LibraryEntry` of plan
   009 covers both.
3. **A native epub is kept by default.** If the book's library folder
   already holds an epub this app did not put there, sending leaves it
   alone, and the panel shows a "Native epub" indicator with a "Replace
   epub" action.
4. **A replaced native epub is moved to local disk**, not deleted. There
   is no button to put it back yet.

Decided while planning:

- **The epub is never kept locally.** It can be rebuilt from the database
  at any time, so it is written on demand (for a download, or just before
  an upload) and the local file is discarded after an upload.
- **Paragraphs are recovered from the book.** Segmentation cuts a
  paragraph at every quote boundary, so `He said, "Hello," and left.` is
  three segments. A transcript alone cannot tell whether two consecutive
  segments were one paragraph. `EpubSpec::build` locates each segment in
  its chapter body and joins segments whose gap contains no line break.
  A segment that cannot be found starts its own paragraph.
- **The epub is hand-written, with the `zip` crate.** An EPUB 3 file is a
  zip of a few small XML files; this project already writes its own MP4
  container for the same reason (control over the output, no heavy
  dependency). **New external crate in `adapter-media`: `zip`** (MIT),
  already in `Cargo.lock` at 9.5.1 through `rbook`. `rbook` (Apache-2.0)
  is added to `adapter-media` as a **dev-dependency** to read the result
  back in tests.
- **New port: `EpubWriter`** in `app::ports::media`. **Changed port:
  `LibraryPublisher`** gains `ebook_beside`, `upload_ebook`, and
  `set_aside`.
- **Putting an epub beside an m4b that is already in the library is a
  plain request, not a job.** Building and copying a few megabytes takes
  about a second.

Verified against the local test Audiobookshelf while planning (a probe
book was created and removed; nothing else was touched):

- An `.epub` in the same folder as the `.m4b` becomes the item's ebook
  (`media.ebookFile`); the audio is unaffected.
- With two epubs in the folder, one is the ebook and the other is listed
  as a supplementary file. Which one wins is not by name. So the folder
  must hold **one** epub.
- Removing the primary epub and rescanning promotes the remaining one.
- `POST /api/libraries/{id}/scan` answers `200 OK` when called three
  times in a row, so a second scan right after an upload's scan is safe.

Do not contact any Audiobookshelf server while implementing, and never
192.168.0.206.

## Files to touch (and nothing else)

| Path | Layer | Change |
|---|---|---|
| `crates/domain/src/epub.rs` (new) | domain | `EpubSpec::build` |
| `crates/domain/src/lib.rs` | domain | `pub mod epub;` |
| `crates/domain/src/publication.rs` | domain | `LibraryEntry` ebook handle; `ShelfEbook` |
| `crates/app/src/ports/media.rs` | app | **new port** `EpubWriter` |
| `crates/app/src/ports/library.rs` | app | three ebook methods |
| `crates/app/src/testing.rs` | app | `FakeEpubWriter`; `FakeLibraryPublisher` ebook methods |
| `crates/app/src/use_cases/epub.rs` (new) | app | `BuildEpub`, `PlaceLibraryEbook`, `InspectLibraryEbook` |
| `crates/app/src/use_cases/mod.rs` | app | `pub mod epub;` |
| `crates/app/src/use_cases/jobs/publish_audiobook.rs` | app | the ebook step |
| `crates/adapter-media/Cargo.toml` | adapter | `zip`; dev-dep `rbook` |
| `crates/adapter-media/src/epub.rs` (new), `src/lib.rs` | adapter | `EpubFileWriter` |
| `crates/adapter-media/tests/epub.rs` (new) | adapter | round trip |
| `crates/adapter-store/src/library_entry.rs`, `tests/library_entry.rs` | adapter | row gains `ebook` |
| `crates/adapter-audiobookshelf/src/lib.rs`, `tests/publish.rs`, `tests/live.rs` | adapter | ebook methods; constructor argument |
| `crates/adapter-http/src/dynports.rs`, `src/state.rs`, `src/lib.rs` | adapter | shadows; `AppState` field; two routes |
| `crates/adapter-http/src/routes/audit.rs`, `src/routes/jobs.rs` | adapter | DTO, routes, constructor args |
| `crates/bin/src/main.rs`, `crates/bin/tests/http_smoke.rs` | bin | wiring; assertions |
| `web/src/api/audit.rs` | web | ebook state; two calls |
| `web/src/components/vocab.rs` | web | `LibraryBadge` shows a native epub |
| `web/src/pages/audit.rs`, `web/src/pages/styleguide.rs` | web | action, download, demo |
| `docs/ui-styleguide.md`, `docs/architecture.md`, `CLAUDE.md` | docs | see Step 9 |

Must **not** be modified: `web/style.css`, `web/src/pages/book_detail.rs`,
the finalize use case, `domain::markup`, `domain::segmentation`,
`adapter-extract`, `xtask/`, `.env`. No new job kind.

## Steps

### Step 1 — `domain`

**`epub.rs`**

```rust
/// What goes into a transcript's epub: metadata and, per chapter, its
/// paragraphs with their formatting. Pure; writing the file is
/// `EpubWriter`'s job.
pub struct EpubSpec { title: String, author: String, chapters: Vec<EpubChapter> }
pub struct EpubChapter { pub title: String, pub paragraphs: Vec<EpubParagraph> }
pub struct EpubParagraph { pub text: String, pub marks: Marks }

impl EpubSpec {
    #[must_use]
    pub fn build(book: &Book, transcript: &Transcript) -> Self;
    pub fn title(&self) -> &str;
    pub fn author(&self) -> &str;      // may be empty
    pub fn chapters(&self) -> &[EpubChapter];
}
```

`build`, per chapter index that has at least one segment with non-empty
text, in order:

- The chapter's title is the book chapter's title at that index, or
  `format!("Chapter {}", index + 1)` when the book has no chapter there or
  it has no title.
- Keep a cursor into the chapter body (0 at the start; a missing book
  chapter means "never found"). For each segment with non-empty text:
  - `body[cursor..].find(&segment.text)`.
  - **Found** at `start..end`: the gap is `body[cursor..start]`. If this
    is not the chapter's first placed segment, the previous segment was
    also found, and the gap is all whitespace with no `'\n'`, the segment
    **continues** the current paragraph: append one space if the gap is
    non-empty, then the text. Otherwise it starts a new paragraph. Set
    `cursor = end`.
  - **Not found**: it starts a new paragraph, and so does the next one.
  - A segment's own text may contain `"\n\n"`: each piece after the first
    starts a new paragraph.
  - Marks follow the text: each appended piece takes
    `segment.marks.window(piece_range, offset_in_paragraph)`. Build each
    paragraph's `Marks` with `Marks::new`; if that fails (it shouldn't),
    use `Marks::none()` for that paragraph rather than failing the build.
- `title` and `author` come from the book.

Doctest: a book with one chapter `He said, "Hello," and left.\n\nThen
nothing.` and a transcript of four segments (`He said,` / `"Hello,"` with
an italic mark on `Hello` / `and left.` / `Then nothing.`) builds one
chapter of two paragraphs, the first reading `He said, "Hello," and
left.` with the italic span moved to its place. Unit tests: a segment not
in the body gets its own paragraph and does not merge with its
neighbours; an empty-text segment is skipped; a chapter with no title
gets `Chapter N`; a transcript whose book has fewer chapters still
builds.

**`publication.rs`**

- `LibraryEntry` gains a private `ebook: Option<String>`: "the library
  handle of the epub **this app generated** for the transcript, if it put
  one there". `new` is unchanged and sets `None`. Add:
  ```rust
  /// # Errors: [`LibraryEntryError::EmptyHandle`] if `ebook` is empty after trimming.
  pub fn with_ebook(self, ebook: &str) -> Result<Self, LibraryEntryError>;
  #[must_use] pub fn without_ebook(self) -> Self;
  pub fn ebook(&self) -> Option<&str>;
  ```
- Add
  ```rust
  /// What ebook sits beside a book's audio in the library.
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum ShelfEbook {
      /// No ebook there.
      None,
      /// The one this app generated.
      Generated,
      /// One this app did not put there.
      Native,
  }

  impl LibraryEntry {
      /// Classifies `found`, the ebook handle currently beside the audio.
      pub fn shelf_ebook(&self, found: Option<&str>) -> ShelfEbook;
  }
  ```
  `found == None` is `None` even if an ebook is recorded (the file is
  gone); `found == self.ebook()` is `Generated`; anything else `Native`.
  Doctest all three.

### Step 2 — `app` ports and fakes

**`ports/media.rs`** (model the error type and `&T` forwarding on
`M4bWriter`'s):

```rust
/// Writes a transcript's epub.
pub trait EpubWriter {
    /// Writes `spec` as an epub for `transcript` and returns a handle to
    /// the file. Writing again for the same transcript replaces it.
    fn write(&self, transcript: TranscriptId, spec: &EpubSpec)
        -> impl Future<Output = Result<String, EpubWriterError>> + Send;
}
```

**`ports/library.rs`** — add to `LibraryPublisher` (and its `&T` impl):

```rust
/// The library handle of the ebook beside the audio at `published`, if
/// there is one. Does not say who put it there.
fn ebook_beside(&self, published: &str) -> … Result<Option<String>, LibraryPublisherError>;

/// Copies the local epub at `ebook` beside the audio at `published`,
/// visible only once complete, replacing an ebook this method put there
/// before, and asks the library to pick it up. Returns its library
/// handle. Leaves `ebook` in place; see `discard`.
fn upload_ebook(&self, ebook: &str, published: &str) -> … Result<String, LibraryPublisherError>;

/// Moves the library ebook at `published_ebook` out of the library to a
/// place this implementation keeps replaced originals, and returns a
/// handle to it there. Nothing is deleted.
fn set_aside(&self, published_ebook: &str) -> … Result<String, LibraryPublisherError>;
```

`remove` (plan 009) is also used for a generated ebook's handle; say so
in its doc.

**`testing.rs`**

- `FakeEpubWriter`: records `(transcript, chapter count)` per call
  (`written()`), returns `format!("epub://{transcript}")`.
- `FakeLibraryPublisher`: an `ebook: Mutex<Option<String>>` standing for
  the one folder it models, with `seed_ebook(handle)`. `ebook_beside`
  returns it. `upload_ebook` records `(ebook, published)`
  (`ebooks_uploaded()`), sets it to `format!("{published}.epub")`, and
  returns that. `set_aside` records the handle (`set_aside_calls()`),
  clears it, and returns `format!("kept:{handle}")`. `remove` of the
  current ebook handle clears it.

### Step 3 — `app` use cases

**`use_cases/epub.rs`**

- `BuildEpub<T, B, W>` (`TranscriptRepository`, `BookRepository`,
  `EpubWriter`): `run(transcript) -> Result<String, BuildEpubError>`.
  Loads the transcript and its book, `EpubSpec::build`, `writer.write`.
  Errors: `TranscriptNotFound`, `BookNotFound`, the two repositories,
  `Writer`. Expose the body as `pub(crate) async fn build_epub(&T, &B,
  &W, TranscriptId)` so `RunPublishAudiobook` can call it.
- `InspectLibraryEbook<P: LibraryPublisher>`: `run(&LibraryEntry) ->
  Result<ShelfEbook, LibraryPublisherError>`:
  `entry.shelf_ebook(publisher.ebook_beside(entry.handle()).await?.as_deref())`.
- `PlaceLibraryEbook<T, B, E, W, P>`: `run(transcript) ->
  Result<ShelfEbook, PlaceLibraryEbookError>`. Puts the generated epub
  beside a transcript that is already in the library:
  1. Load the transcript; `entries.get(book)`; if it doesn't hold this
     transcript: `NotInLibrary(transcript)`.
  2. `found = publisher.ebook_beside(entry.handle())`.
  3. If `entry.shelf_ebook(found) == ShelfEbook::Native`:
     `publisher.set_aside(found)`. (A generated one is simply
     overwritten in step 5.)
  4. `local = build_epub(…)`.
  5. `handle = publisher.upload_ebook(&local, entry.handle())`.
  6. `entries.save(&entry.with_ebook(&handle)?)`.
  7. `let _ = publisher.discard(&local).await;`
  Returns `ShelfEbook::Generated`.
  Tests: a native epub is set aside before the upload and the entry
  records the new handle; with no epub there nothing is set aside; a
  transcript that is not the one in the library is refused and nothing is
  called; an upload failure leaves the entry unchanged.

**`jobs/publish_audiobook.rs`** — `RunPublishAudiobook` gains a generic
`W: EpubWriter` and argument `writer`, placed right after `publisher`.
In `publish`:

- In the replace branch, after `self.publisher.remove(previous.handle())`:
  ```rust
  // The previous transcript's generated epub goes with it; it can be
  // rebuilt. A native epub is the book's, not the transcript's, and stays.
  if let Some(ebook) = previous.ebook() {
      self.publisher.remove(ebook).await?;
  }
  ```
- Replace `let entry = plan.entry_at(&handle)?; self.entries.save(&entry)`
  with:
  ```rust
  let mut entry = plan.entry_at(&handle)?;
  // The epub travels with the audio unless the book's folder already
  // holds one this app didn't generate.
  let found = self.publisher.ebook_beside(&handle).await?;
  if found.is_none() || found.as_deref() == plan.replaces().and_then(LibraryEntry::ebook) {
      let epub = build_epub(&self.transcripts, &self.books, &self.writer, params.transcript).await?;
      let ebook = self.publisher.upload_ebook(&epub, &handle).await?;
      let _ = self.publisher.discard(&epub).await;
      entry = entry.with_ebook(&ebook)?;
  }
  self.entries.save(&entry).await?;
  ```
  The `AudioChanged` check stays before this block. New error variants:
  `Epub(#[from] BuildEpubError)`.
- Tests: sending records an ebook handle and uploads exactly one epub; a
  seeded native epub is left alone, nothing is uploaded, and the entry
  has no ebook; replacing removes the previous entry's generated epub;
  an epub upload failure fails the job and saves no entry. Update the
  doctest's constructor and assert `entry.ebook().is_some()`.

### Step 4 — `adapter-media`: `EpubFileWriter`

`Cargo.toml`: `zip = { version = "9", default-features = false, features
= ["deflate"] }`; dev-dependency `rbook = { version = "0.7",
default-features = false }`. Check `zip` 9.5.1's API in the cargo
registry source before writing code (`ZipWriter`, `start_file`, its file
options type, `finish`); if the `deflate` feature name differs, use the
one that enables Deflate without pulling extra codecs.

`EpubFileWriter::new(output_dir)` writes `<output_dir>/<transcript>.epub`
(the same directory and naming as `FfmpegM4bWriter`) and returns that
path as the handle. Build the bytes in memory inside
`tokio::task::spawn_blocking`, write to `<name>.epub.part`, rename.

Archive contents, in this order:

1. `mimetype`, **stored (no compression), first entry**, exactly
   `application/epub+zip`.
2. `META-INF/container.xml` pointing at `OEBPS/content.opf`.
3. `OEBPS/content.opf`: EPUB 3 package. `dc:identifier`
   `urn:uuid:<transcript>`, `dc:title`, `dc:creator` (omitted when the
   author is empty), `dc:language` `en`, `<meta
   property="dcterms:modified">` in `YYYY-MM-DDThh:mm:ssZ`. Manifest:
   `nav.xhtml` (`properties="nav"`), `style.css`, `title.xhtml`, one
   `chNNNN.xhtml` per chapter. Spine: title page, then chapters.
4. `OEBPS/nav.xhtml`: `<nav epub:type="toc">` with one entry per chapter.
5. `OEBPS/style.css` (below).
6. `OEBPS/title.xhtml`: the title in an `<h1>`, the author under it.
7. `OEBPS/chNNNN.xhtml`: `<h2 class="chapter">` title, then one `<p>` per
   paragraph.

Rendering rules, as pure functions with unit tests:

- Escape `&`, `<`, `>` in text and also `"` in attributes.
- A paragraph consisting only of `*`, `~`, `-`, `#` and whitespace is a
  scene break: `<p class="break">` with its text.
- The first paragraph of a chapter and the paragraph after a scene break
  get `class="first"` (no indent).
- Marks: collect every span boundary in the paragraph, sorted and
  de-duplicated. Emit the text piece by piece between consecutive
  boundaries; each piece is wrapped in the tags of the styles covering
  it, always in the order `<strong>`, `<em>`, `<s>` (outermost first).
  Closing and reopening at every boundary keeps the XHTML well-formed
  whatever the overlap.

`style.css`:

```css
html { font-family: Georgia, "Iowan Old Style", "Palatino Linotype", serif; }
body { margin: 5%; line-height: 1.45; text-align: justify; hyphens: auto; }
h1 { font-size: 1.8em; text-align: center; margin: 30% 0 0.5em; line-height: 1.2; }
p.author { text-align: center; font-style: italic; margin: 0; text-indent: 0; }
h2.chapter { font-size: 1.3em; font-weight: normal; text-align: center;
  letter-spacing: 0.04em; margin: 3em 0 2em; page-break-before: always; }
p { margin: 0; text-indent: 1.4em; orphans: 2; widows: 2; }
p.first { text-indent: 0; }
p.break { text-indent: 0; text-align: center; margin: 1.2em 0; }
```

`dcterms:modified` needs the current UTC time. Reading the system clock
in an adapter is allowed; add no date crate. Convert
`SystemTime::now().duration_since(UNIX_EPOCH)` seconds with this (unit
test it against `0` → `1970-01-01T00:00:00Z` and `1_700_000_000` →
`2023-11-14T22:13:20Z`):

```rust
fn iso_utc(secs: u64) -> String {
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Civil-from-days (H. Hinnant), valid for all dates after 1970.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rem / 3_600, rem % 3_600 / 60, rem % 60)
}
```

`tests/epub.rs`: write a two-chapter spec (one paragraph with nested bold
and italic, one scene break, a title containing `&`) to a temp dir; open
it with `rbook`; assert the title and author metadata, two spine chapters
after the title page, the table of contents labels, and that the first
chapter's XHTML contains `<strong>` and `<em>` around the right words and
`&amp;` in the heading. Separately assert, by reading the zip with the
`zip` crate, that the first entry is `mimetype` and is stored.

### Step 5 — `adapter-store`

`LibraryEntryRow` gains `#[serde(default)] ebook: Option<String>`;
`rebuild` applies `with_ebook` when it is `Some`. Test: round trip with
and without an ebook; a row without the key loads with none.

### Step 6 — `adapter-audiobookshelf`

- `AudiobookshelfLibrary::new` gains a last argument `set_aside_dir:
  impl Into<PathBuf>` ("where replaced original ebooks are kept").
  Update the four call sites (`tests/publish.rs` fixture: a
  `set-aside` folder under the temp dir; `tests/live.rs` twice: a temp
  dir; `bin` and `http_smoke.rs` in Step 8).
- `ebook_beside(published)`: list the parent folder of `published`;
  return the path of the first entry (sorted by file name) whose
  extension is `epub`, case-insensitively; `None` if there is none or the
  folder doesn't exist.
- `upload_ebook(ebook, published)`: destination is `published` with its
  extension replaced by `epub` (`First Light.m4b` → `First Light.epub`).
  Copy with the existing `copy_verified`, then call the same scan request
  `upload` makes (factor that request into one private method both use).
  Return the destination.
- `set_aside(published_ebook)`: refuse a path outside the library folder
  (`OutsideLibrary`, as `remove` does). Destination:
  `<set_aside_dir>/<relative path under the library root>`; if that file
  already exists, append ` (2)`, ` (3)`, … before the extension until it
  doesn't. `copy_verified` to it, then `remove_file` the original (do
  not remove the folder). Return the destination.
- Module doc: a short "Ebooks" section with the three rules from this
  plan's Context (one epub per folder; generated vs native; set aside,
  never deleted).
- `tests/publish.rs`: `ebook_beside` finds an epub and ignores other
  files; `upload_ebook` lands as `<stem>.epub` and scans once;
  `set_aside` moves the file, keeps the relative path, and a second
  set-aside of a same-named file gets ` (2)`; `set_aside` refuses a path
  outside the library.

### Step 7 — `adapter-http`

- `dynports.rs`: `DynEpubWriter`/`EpubWriterHandle` (like `M4bWriter`'s);
  three more `DynLibraryPublisher` methods.
- `state.rs`: `AppState::new` gains a generic `Ep: EpubWriter + Send +
  Sync + 'static` and argument `epub_writer`, right after `writer`; field
  `pub epub_writer: EpubWriterHandle`.
- `routes/jobs.rs`: pass `state.epub_writer.clone()` to
  `RunPublishAudiobook::new`.
- `routes/audit.rs`:
  - `LibraryStateDto::InLibrary` becomes `InLibrary { ebook: &'static
    str }` with `"generated"`, `"native"`, or `"none"`. In
    `get_finalized_audio`, for an entry that holds this transcript: with
    a publisher configured use `InspectLibraryEbook`; without one, report
    `"generated"` if the entry records an ebook, else `"none"`. An error
    from the inspection is a 500. When a publisher is configured and the
    state is `InLibrary`, also add the `ebook` link described in Step 9.
  - `attachment_disposition` gains an `extension: &str` parameter
    (`"m4b"` at its existing call); update its three unit tests.
  - `GET /transcripts/{id}/epub/file` (`get_transcript_epub_file`):
    `BuildEpub`, then `serve_audio_file(&handle, "application/epub+zip",
    request)` with the attachment header named `<title>.epub`. A missing
    transcript is 404. (Rename `serve_audio_file` to `serve_file`; it has
    three callers.)
  - `POST /transcripts/{id}/library/ebook` (`place_library_ebook`):
    409 without a publisher; `PlaceLibraryEbook`; `NotInLibrary` → 409;
    success → 204.
- `lib.rs`: register both routes.

### Step 8 — `bin`

- `main.rs`: `EpubFileWriter::new(output_dir.join("audiobooks"))` into
  `AppState::new`; `AudiobookshelfLibrary::new(…,
  output_dir.join("replaced-ebooks"))`. One sentence in the module doc.
- `http_smoke.rs`: both `AppState::new` calls get an epub writer (the
  real `EpubFileWriter` in the main test, `FakeEpubWriter` in the uploads
  test); the publisher gets a set-aside dir under the temp dir. The scan
  mock's `.expect(n)` rises by one per upload that also sends an epub;
  recount it from the scenario below rather than guessing. Add:
  1. Before publishing: `GET /transcripts/{A}/epub/file` is 200 with
     `content-type: application/epub+zip` and a `.epub` attachment name.
  2. After the first publish: `library == {"state":"in_library",
     "ebook":"generated"}` and exactly one `.epub` under the temp
     library.
  3. After B replaces A: still exactly one `.epub` there, and B's state
     has `"ebook":"generated"`.
  4. A native epub: after step 3, delete the generated epub from the temp
     library folder and write a file `Original.epub` there by hand. B's
     audio now reports `"ebook":"native"`. `POST
     /transcripts/{B}/library/ebook` is 204; then `"ebook":"generated"`,
     exactly one `.epub` in the library folder, and `Original.epub`
     exists under the set-aside dir.
  5. `POST /transcripts/{A}/library/ebook` (not in the library) is 409.

### Step 9 — `web` and docs

Read `docs/ui-styleguide.md` first.

- `api/audit.rs`: `LibraryState::InLibrary` becomes `InLibrary {
  #[serde(default)] ebook: EbookState }` with
  ```rust
  #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
  #[serde(rename_all = "snake_case")]
  pub enum EbookState { #[default] Generated, Native, None }
  ```
  (the default is what a backend older than this field means: nothing to
  show). Add `transcript_epub_url(id)` and `place_library_ebook(id)`
  (a `POST` with an empty JSON body; follow how the module's other
  bodiless calls are written).
- `components/vocab.rs`: `LibraryBadge`'s `InLibrary` arm renders the "In
  library" badge, and for `EbookState::Native` a second badge after it:
  `Tone::Neutral`, `Glyph::Book`, label "Native epub". `Generated` and
  `None` add nothing.
- `pages/audit.rs`, in the panel header:
  - In the `InLibrary` arm, after the badge: for `Native`, a `btn btn-sm`
    "Replace epub" (`Glyph::Refresh`, title "Puts the generated epub in
    the library and moves the original to this machine."); for `None`,
    "Add epub" (`Glyph::Upload`). Both call `place_library_ebook` then
    `reload()`, with a pending signal that disables the button and shows
    `Glyph::Spinner` and "Replacing…" / "Adding…". Failures go to the
    existing `publish_status` alert with `Tone::Danger`.
  - Show either action only when the server offers it. The `publish`
    link is absent for a transcript in the library, so it can't be the
    signal. In Step 7's `finalized_audio_dto`, add a link
    `{"rel":"ebook","href":"/transcripts/{id}/library/ebook","method":"POST"}`
    when a publisher is configured and the state is `InLibrary`; on the
    web side add `FinalizedAudio::can_place_ebook()` beside
    `can_publish()` and gate both buttons on it.
  - Next to the m4b download button, always when the transcript is
    loaded (finalized or not): a second `btn btn-icon btn-sm` link to
    `transcript_epub_url`, `Glyph::Book`, `aria-label="Download epub"`,
    `title="Download epub"`. Give the m4b button a matching `title`.
- `pages/styleguide.rs`: add `InLibrary { ebook: EbookState::Native }` to
  the Library demo cluster; vocabulary rows:
  `("Library", "in library, native epub kept", "Neutral", "Book", "Native epub + Replace epub action")`
  and
  `("Library", "in library, no epub", "—", "—", "no badge (Add epub action)")`.
- `docs/ui-styleguide.md`: the same two rows in §6; extend §11's
  `audit.rs` cell with "epub download; 'Replace epub' / 'Add epub' for a
  book in the library".
- `docs/architecture.md`:
  - Decisions, new entry **"Every transcript has a generated epub; it
    travels with the m4b and is never kept locally."** Cover the
    decisions and findings in this plan's Context, `EpubSpec::build`'s
    paragraph recovery, the epub's layout, the three `ShelfEbook` states
    and what each action does, where set-aside originals go, and that the
    ebook request is synchronous.
  - Domain model: an **Epub spec** paragraph; extend **Library entry**.
  - Ports: add `EpubWriter`.
  - Open question #4 ("unified ebook format"): answered, EPUB 3 built
    from the transcript. Open question #2 (cover art): still open, now
    also for the epub.
- `CLAUDE.md`: in the "Built:" sentence, `adapter-media` becomes
  "(ffmpeg: m4b; epub)".

## Acceptance checks

The root `/check` suite is implied. If `target/debug/bin.exe` is locked,
set `CARGO_TARGET_DIR` to
`C:/Users/RVANVO~1/AppData/Local/Temp/claude/fe5b0da8a434009a/46ce457b-af70-4403-ac0c-7add00fe284e/scratchpad/target`.
Never kill a user process. Beyond the suite:

1. `cargo test -p domain epub` and `cargo test -p domain publication`
   pass, including the paragraph-merging doctest and `shelf_ebook`.
2. `cargo test -p app epub` and `cargo test -p app publish_audiobook`
   pass, including every test named in Step 3.
3. `cargo test -p adapter-media --test epub` passes; the `iso_utc` and
   rendering unit tests pass.
4. `cargo test -p adapter-audiobookshelf --test publish` passes with the
   new cases. `tests/live.rs` compiles and is not run.
5. `cargo test -p bin --test http_smoke` passes 2/2 with Step 8's
   scenario.
6. `python -I scripts/check-deps.py` passes; `cargo tree -p adapter-media
   -e normal` shows `zip` and no `rbook`.
7. Web, from `web/`, target dir `…/scratchpad/target-web`: `cargo fmt
   --check` clean; `cargo clippy --target wasm32-unknown-unknown` zero
   warnings; `trunk build --dist …/scratchpad/web-dist` succeeds.
8. `git diff web/style.css` shows no change from this work.
9. **Done by the verifier:** build an epub from a real transcript through
   the running API and open it in a reader (Calibre's viewer or a
   browser-based one): title page, table of contents, chapter headings,
   paragraph indents, italics, scene breaks. Then, with the user's dev
   stack restarted against the test library: send a book, confirm
   Audiobookshelf lists the ebook on the item; place a native epub by
   hand and check the "Native epub" badge and "Replace epub".

## Out of scope

- Cover art, series metadata, and language detection in the epub.
- Block structure (headings inside chapters, lists, block quotes): the
  text does not carry it.
- A table-of-contents NCX for EPUB 2 readers, and running `epubcheck`.
- Restoring a set-aside native epub, or listing them in the UI.
- Sending an epub for a transcript that is not finalized, or to a library
  without its m4b.
- Keeping epubs on local disk, or caching them between downloads.
- A job kind for the ebook request, and byte-level progress.
- `book_detail.rs`.

## Risks / notes for the implementer

- **`mimetype` first and stored.** Readers and Audiobookshelf reject or
  misdetect an epub otherwise. The zip-level test in Step 4 exists for
  this; keep it.
- **Well-formed XHTML.** One unescaped `&` breaks a whole chapter in
  strict readers. Escape every piece of text and every attribute; the
  test title contains `&` on purpose.
- **One epub per folder.** Every path that adds an epub either
  overwrites the generated one (same name) or sets the native one aside
  first. If you find a path that could leave two, stop and report.
- **Never delete a native epub.** `set_aside` copies, verifies, then
  removes the original. `remove` is only ever called with a handle this
  app recorded as its own.
- **`ebook_beside` is asked about a handle, not a location**, so it works
  for a transcript that is already in the library without re-deriving its
  series folder.
- **The ebook step sits before `entries.save`.** If it fails, the job
  fails with the audio in the library and nothing recorded, the same
  outcome as a failed scan; sending again recovers.
- **`AppState::new` and `AudiobookshelfLibrary::new` both gain an
  argument.** The compiler lists the call sites; they are all in the
  files table.
- **`zip`'s API at version 9** may name its options type differently from
  older examples online. Read the crate's source in the cargo registry;
  don't change the version.
- **Leptos:** the two new buttons follow the existing publish button's
  pattern in the same file. Zero warnings on web clippy, no `#[allow]`.
- Don't run `trunk serve`, don't use ports 3000 or 8080, don't read
  `.env` or any `TEST_AUDIOBOOKSHELF_*` variable.
- If plans 009 or 010 left a type different from what this plan assumes
  (`LibraryEntry`, `LibraryPublisher`, `Marks`, `Segment::marks`), stop
  and report.

## Routing log
