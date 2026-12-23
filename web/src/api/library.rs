//! Mirrors `adapter_http::routes::library`'s DTOs and endpoints (books and
//! series).

use serde::{Deserialize, Serialize};

use super::{delete, get, get_optional, patch, post, put, ApiError, Collection, Link};

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Chapter {
    pub title: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Book {
    pub id: String,
    pub title: String,
    pub author: String,
    pub source: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub chapters: Vec<Chapter>,
    #[serde(rename = "_links")]
    pub links: Vec<Link>,
}

/// One transcript in a [`BookSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BookTranscript {
    pub id: String,
    pub revision: u64,
    /// Finalizing ended editing (the clips are gone).
    pub finalized: bool,
    /// The revision the m4b was written at; current when it equals
    /// `revision`.
    pub m4b_revision: Option<u64>,
    /// When it was generated, in milliseconds since the Unix epoch. `None`
    /// for one generated before the server recorded this.
    #[serde(default)]
    pub created_ms: Option<u64>,
}

impl BookTranscript {
    /// Whether this transcript has an m4b written at its current revision.
    #[must_use]
    pub fn has_current_m4b(&self) -> bool {
        self.m4b_revision == Some(self.revision)
    }
}

/// A `GET /books` item: identity, size, and pipeline facts. No chapter
/// bodies — `get_book` has those.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BookSummary {
    pub id: String,
    pub title: String,
    pub author: String,
    pub source: String,
    /// The book's tags, alphabetical. Empty from a backend older than tags.
    #[serde(default)]
    pub tags: Vec<String>,
    pub chapters: usize,
    pub words: usize,
    pub speakers_detected: bool,
    pub transcripts: Vec<BookTranscript>,
    /// `queued` or `running` while a job to generate an audiobook of the
    /// book, or to narrate its new chapters, is unfinished.
    #[serde(default)]
    pub narration_job: Option<String>,
    /// The transcript whose audio is in the audiobook library, only when
    /// the library itself confirms it.
    pub in_library: Option<String>,
    /// What the library says: `not_in_library`, `in_library`, `missing` or
    /// `unknown`. Empty from a backend older than this field.
    #[serde(default)]
    pub library: String,
    /// The transcript recorded as in the library, for `missing`/`unknown`.
    #[serde(default)]
    pub library_transcript: Option<String>,
    /// The audiobook library work this book was imported from (a
    /// `LibraryEbook::id`); its audio is published beside that work.
    #[serde(default)]
    pub library_work: Option<String>,
}

/// How far through the pipeline a book has got: whether narration is queued
/// or under way, else where its latest transcript ([`BookSummary::latest`])
/// stands. Declared in pipeline order,
/// so `Ord` compares progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BookStage {
    /// Extracted text only.
    Extracted,
    /// Speakers detected, nothing generated.
    SpeakersFound,
    /// A narration job is waiting its turn.
    Queued,
    /// A narration job is running.
    Generating,
    /// At least one transcript, no m4b.
    Generated,
    /// The only m4b(s) predate the transcript's latest edits.
    StaleM4b,
    /// A transcript has a current m4b.
    Finalized,
    /// Recorded as in the audiobook library, but the library reports no
    /// audio there.
    MissingFromLibrary,
    /// Recorded as in the audiobook library, and the library couldn't be
    /// asked.
    LibraryUnknown,
    /// The audiobook library confirms the book's audio.
    InLibrary,
}

impl BookStage {
    /// Every stage, in pipeline order.
    pub const ALL: [Self; 10] = [
        Self::Extracted,
        Self::SpeakersFound,
        Self::Queued,
        Self::Generating,
        Self::Generated,
        Self::StaleM4b,
        Self::Finalized,
        Self::MissingFromLibrary,
        Self::LibraryUnknown,
        Self::InLibrary,
    ];

    /// A stable key, for filter state.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Extracted => "extracted",
            Self::SpeakersFound => "speakers",
            Self::Queued => "queued",
            Self::Generating => "generating",
            Self::Generated => "generated",
            Self::StaleM4b => "stale",
            Self::Finalized => "finalized",
            Self::MissingFromLibrary => "missing",
            Self::LibraryUnknown => "library-unknown",
            Self::InLibrary => "library",
        }
    }
}

impl BookSummary {
    /// Whether the book carries `tag`, ignoring case.
    #[must_use]
    pub fn has_tag(&self, tag: &str) -> bool {
        let wanted = tag.to_lowercase();
        self.tags.iter().any(|t| t.to_lowercase() == wanted)
    }

    /// When the book's newest audiobook was generated, if any of its
    /// transcripts has a recorded time.
    #[must_use]
    pub fn generated_ms(&self) -> Option<u64> {
        self.transcripts.iter().filter_map(|t| t.created_ms).max()
    }

    /// The book's newest transcript, which the Library page summarizes:
    /// the one generated last, by `created_ms`. Transcripts generated
    /// before the server recorded times count as older than any dated one,
    /// and among equals the last listed wins. Earlier transcripts are
    /// acted on from the book page.
    #[must_use]
    pub fn latest(&self) -> Option<&BookTranscript> {
        // `max_by_key` returns the last of equal maxima.
        self.transcripts.iter().max_by_key(|t| t.created_ms)
    }

    /// What the library says about `transcript`'s audio, or `None` when it
    /// is not the transcript recorded as in the library.
    fn library_stage_of(&self, transcript: &str) -> Option<BookStage> {
        if self.in_library.as_deref() == Some(transcript) {
            return Some(BookStage::InLibrary);
        }
        if self.library_transcript.as_deref() != Some(transcript) {
            return None;
        }
        match self.library.as_str() {
            "unknown" => Some(BookStage::LibraryUnknown),
            "missing" => Some(BookStage::MissingFromLibrary),
            _ => None,
        }
    }

    /// Whether narration is queued or running for the book; if not, how far
    /// its [latest](Self::latest) transcript has got, or where the book
    /// stands if it has none.
    #[must_use]
    pub fn stage(&self) -> BookStage {
        match self.narration_job.as_deref() {
            Some("queued") => return BookStage::Queued,
            Some("running") => return BookStage::Generating,
            _ => {}
        }
        let Some(latest) = self.latest() else {
            return if self.speakers_detected {
                BookStage::SpeakersFound
            } else {
                BookStage::Extracted
            };
        };
        if let Some(stage) = self.library_stage_of(&latest.id) {
            stage
        } else if latest.has_current_m4b() {
            BookStage::Finalized
        } else if latest.m4b_revision.is_some() {
            BookStage::StaleM4b
        } else {
            BookStage::Generated
        }
    }

    /// The next step for the book's [latest](Self::latest) transcript, and
    /// that transcript's id. `can_publish`: the server has an audiobook
    /// library configured.
    ///
    /// Finalizing comes first whenever the m4b is missing or older than the
    /// transcript (it also updates the library copy, if this is it). Then,
    /// with a current m4b: send it to the library when nothing confirmed is
    /// there, or replace another transcript's confirmed audio. Nothing when
    /// this transcript is in the library, or when the library can't be
    /// asked (the server refuses to publish then).
    #[must_use]
    pub fn next_action(&self, can_publish: bool) -> Option<(&BookTranscript, BookAction)> {
        let latest = self.latest()?;
        if !latest.has_current_m4b() {
            return Some((latest, BookAction::Finalize));
        }
        if !can_publish {
            return None;
        }
        let action = match self.library_stage_of(&latest.id) {
            Some(BookStage::InLibrary | BookStage::LibraryUnknown) => return None,
            Some(_) => BookAction::Send,
            None if self.in_library.is_some() => BookAction::Replace,
            // Another transcript recorded but unconfirmed: publishing
            // refuses while the library can't be asked, and ignores a stale
            // (missing) record.
            None if self.library == "unknown" => return None,
            None => BookAction::Send,
        };
        Some((latest, action))
    }

    /// Whether `transcript` is the one whose audio the library confirms.
    #[must_use]
    pub fn holds_in_library(&self, transcript: &str) -> bool {
        self.in_library.as_deref() == Some(transcript)
    }
}

/// A step the Library page can start for a book's latest transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookAction {
    /// Write (or bring up to date) the m4b.
    Finalize,
    /// Publish to the library, where nothing confirmed is.
    Send,
    /// Publish, replacing another transcript's audio in the library.
    Replace,
}

/// The server's largest `GET /books` page.
const BOOKS_PER_PAGE: usize = 200;

/// Every book's summary, in title order, fetched a page at a time.
///
/// The Library page filters, counts and selects over the whole list in the
/// browser, so it needs all of it; each request is one bounded page of
/// summaries (no chapter text), and a summary is a few hundred bytes.
pub async fn list_books() -> Result<Vec<BookSummary>, ApiError> {
    let mut books = Vec::new();
    for page in 1.. {
        let fetched = get::<Collection<BookSummary>>(&format!(
            "/books?page={page}&per_page={BOOKS_PER_PAGE}"
        ))
        .await?;
        let done = fetched.data.len() < BOOKS_PER_PAGE;
        books.extend(fetched.data);
        if done || books.len() >= fetched.total {
            break;
        }
    }
    Ok(books)
}

pub async fn get_book(id: &str) -> Result<Book, ApiError> {
    get(&format!("/books/{id}")).await
}

#[derive(Serialize, Deserialize)]
struct Tags {
    tags: Vec<String>,
}

/// Replaces `book`'s tags with `tags`; returns the tags it now has, as the
/// server normalized them (trimmed, de-duplicated ignoring case, sorted).
pub async fn set_book_tags(book: &str, tags: &[String]) -> Result<Vec<String>, ApiError> {
    put::<_, Tags>(
        &format!("/books/{book}/tags"),
        &Tags {
            tags: tags.to_vec(),
        },
    )
    .await
    .map(|t| t.tags)
}

/// A chapter's position and title, without its body.
#[derive(Debug, Clone, Deserialize)]
pub struct ChapterTitle {
    pub index: u32,
    pub title: Option<String>,
}

pub async fn list_chapter_titles(book: &str) -> Result<Vec<ChapterTitle>, ApiError> {
    get::<Collection<ChapterTitle>>(&format!("/books/{book}/chapters"))
        .await
        .map(|c| c.data)
}

/// A book's link to the audiobook library work it is the same work as.
#[derive(Debug, Clone, Deserialize)]
struct LibraryLink {
    work: String,
}

#[derive(Serialize)]
struct LibraryLinkRequest<'a> {
    work: &'a str,
}

/// The library work `book` is linked to (a `LibraryEbook::id`), or `None`
/// when it has no link.
pub async fn get_library_link(book: &str) -> Result<Option<String>, ApiError> {
    get_optional::<LibraryLink>(&format!("/books/{book}/library-link"))
        .await
        .map(|link| link.map(|l| l.work))
}

/// Links `book` to the library work `work`, replacing any earlier link;
/// returns the saved work id.
pub async fn set_library_link(book: &str, work: &str) -> Result<String, ApiError> {
    put::<_, LibraryLink>(
        &format!("/books/{book}/library-link"),
        &LibraryLinkRequest { work },
    )
    .await
    .map(|l| l.work)
}

#[derive(Serialize)]
struct RenameChapterRequest<'a> {
    title: Option<&'a str>,
}

/// Renames a chapter; a blank or `None` title leaves it untitled.
pub async fn rename_chapter(
    book: &str,
    index: u32,
    title: Option<&str>,
) -> Result<ChapterTitle, ApiError> {
    put(
        &format!("/books/{book}/chapters/{index}"),
        &RenameChapterRequest { title },
    )
    .await
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Membership {
    Ordered { books: Vec<String> },
    Unordered { books: Vec<String> },
}

impl Membership {
    #[must_use]
    pub fn books(&self) -> &[String] {
        match self {
            Self::Ordered { books } | Self::Unordered { books } => books,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Series {
    pub id: String,
    pub name: String,
    pub members: Membership,
}

pub async fn list_series() -> Result<Vec<Series>, ApiError> {
    get::<Collection<Series>>("/series").await.map(|c| c.data)
}

pub async fn get_series(id: &str) -> Result<Series, ApiError> {
    get(&format!("/series/{id}")).await
}

#[derive(Serialize)]
struct CreateSeriesRequest<'a> {
    name: &'a str,
    members: Membership,
}

pub async fn create_series(name: &str, ordered: bool) -> Result<Series, ApiError> {
    let members = if ordered {
        Membership::Ordered { books: vec![] }
    } else {
        Membership::Unordered { books: vec![] }
    };
    post("/series", &CreateSeriesRequest { name, members }).await
}

#[derive(Serialize)]
struct RenameRequest<'a> {
    name: &'a str,
}

pub async fn rename_series(id: &str, name: &str) -> Result<Series, ApiError> {
    patch(&format!("/series/{id}"), &RenameRequest { name }).await
}

pub async fn delete_series(id: &str) -> Result<(), ApiError> {
    delete(&format!("/series/{id}")).await
}

#[derive(Serialize)]
struct AddBookRequest<'a> {
    id: &'a str,
}

pub async fn add_book_to_series(series_id: &str, book_id: &str) -> Result<Series, ApiError> {
    post(
        &format!("/series/{series_id}/books"),
        &AddBookRequest { id: book_id },
    )
    .await
}

#[derive(Serialize)]
struct ReorderRequest<'a> {
    order: &'a [String],
}

pub async fn reorder_series(id: &str, order: &[String]) -> Result<Series, ApiError> {
    put(&format!("/series/{id}/order"), &ReorderRequest { order }).await
}
