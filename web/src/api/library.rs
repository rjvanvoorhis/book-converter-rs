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

/// How far through the pipeline a book has got, summarizing a
/// [`BookSummary`]'s facts as the furthest step any of its transcripts
/// reached. Declared in pipeline order, so `Ord` compares progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BookStage {
    /// Extracted text only.
    Extracted,
    /// Speakers detected, nothing generated.
    SpeakersFound,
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
    pub const ALL: [Self; 8] = [
        Self::Extracted,
        Self::SpeakersFound,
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

    /// The furthest stage this book has reached.
    #[must_use]
    pub fn stage(&self) -> BookStage {
        if self.in_library.is_some() {
            BookStage::InLibrary
        } else if self.library == "unknown" {
            BookStage::LibraryUnknown
        } else if self.library == "missing" {
            BookStage::MissingFromLibrary
        } else if self.transcripts.iter().any(BookTranscript::has_current_m4b) {
            BookStage::Finalized
        } else if self.transcripts.iter().any(|t| t.m4b_revision.is_some()) {
            BookStage::StaleM4b
        } else if !self.transcripts.is_empty() {
            BookStage::Generated
        } else if self.speakers_detected {
            BookStage::SpeakersFound
        } else {
            BookStage::Extracted
        }
    }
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
