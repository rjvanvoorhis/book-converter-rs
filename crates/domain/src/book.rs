//! A book and its chapters, as extracted from a source. "Already extracted
//! text" is just an existing [`Book`] — there's no separate concept for it.

use crate::ids::BookId;

/// Where a [`Book`]'s content came from.
///
/// Carries no payload: the real provenance (a path, a URL) is an
/// `adapter-extract` concern, not a domain one. This only records which kind
/// of source produced the book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookSource {
    /// A folder of text files.
    Folder,
    /// An EPUB file.
    Epub,
    /// A URL.
    Url,
}

/// Errors returned by [`Chapter::new`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChapterError {
    /// The chapter body was empty after trimming.
    #[error("chapter body must not be empty")]
    EmptyBody,
}

/// One chapter of a [`Book`]'s text.
///
/// # Examples
///
/// ```
/// use domain::book::{Chapter, ChapterError};
///
/// let chapter = Chapter::new(Some("Chapter 1"), "It was a dark and stormy night.".to_owned())?;
/// assert_eq!(chapter.title(), Some("Chapter 1"));
/// assert_eq!(chapter.body(), "It was a dark and stormy night.");
///
/// assert!(matches!(Chapter::new(None, "   ".to_owned()), Err(ChapterError::EmptyBody)));
/// # Ok::<(), ChapterError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    title: Option<String>,
    body: String,
}

impl Chapter {
    /// Creates a chapter with an optional `title` and `body` text.
    ///
    /// # Errors
    /// [`ChapterError::EmptyBody`] if `body` is empty after trimming.
    pub fn new(title: Option<&str>, body: String) -> Result<Self, ChapterError> {
        if body.trim().is_empty() {
            return Err(ChapterError::EmptyBody);
        }

        Ok(Self {
            title: title.map(ToOwned::to_owned),
            body,
        })
    }

    /// Returns the chapter's title, if it has one.
    #[must_use]
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// Returns the chapter's body text.
    #[must_use]
    pub fn body(&self) -> &str {
        &self.body
    }
}

/// Errors returned by [`Book::new`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BookError {
    /// The book title was empty after trimming.
    #[error("book title must not be empty")]
    EmptyTitle,
    /// The book had no chapters.
    #[error("a book needs at least one chapter")]
    NoChapters,
}

/// A book: its identity, provenance, and extracted chapters.
///
/// `author` is not required to be non-empty — many books have an unknown or
/// anonymous author.
///
/// # Examples
///
/// ```
/// use domain::book::{Book, BookError, BookSource, Chapter};
/// use domain::ids::BookId;
/// use uuid::Uuid;
///
/// let chapters = vec![Chapter::new(Some("Chapter 1"), "Once upon a time...".to_owned()).unwrap()];
/// let book = Book::new(
///     BookId::from_uuid(Uuid::nil()),
///     "A Great Novel",
///     "",
///     BookSource::Epub,
///     chapters,
/// )?;
///
/// assert_eq!(book.title(), "A Great Novel");
/// assert_eq!(book.author(), "");
/// assert_eq!(book.chapters().len(), 1);
///
/// assert!(matches!(
///     Book::new(BookId::from_uuid(Uuid::nil()), "", "", BookSource::Epub, vec![]),
///     Err(BookError::EmptyTitle)
/// ));
/// # Ok::<(), BookError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Book {
    id: BookId,
    title: String,
    author: String,
    source: BookSource,
    chapters: Vec<Chapter>,
}

impl Book {
    /// Creates a book with the given `id`, `title`, `author`, `source`, and
    /// `chapters`.
    ///
    /// # Errors
    /// - [`BookError::EmptyTitle`] if `title` is empty after trimming.
    /// - [`BookError::NoChapters`] if `chapters` is empty.
    pub fn new(
        id: BookId,
        title: &str,
        author: &str,
        source: BookSource,
        chapters: Vec<Chapter>,
    ) -> Result<Self, BookError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(BookError::EmptyTitle);
        }
        if chapters.is_empty() {
            return Err(BookError::NoChapters);
        }

        Ok(Self {
            id,
            title: title.to_owned(),
            author: author.to_owned(),
            source,
            chapters,
        })
    }

    /// Returns the book's identifier.
    #[must_use]
    pub const fn id(&self) -> BookId {
        self.id
    }

    /// Returns the book's title.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Returns the book's author.
    #[must_use]
    pub fn author(&self) -> &str {
        &self.author
    }

    /// Returns where the book's content came from.
    #[must_use]
    pub const fn source(&self) -> BookSource {
        self.source
    }

    /// Returns the book's chapters, in order.
    #[must_use]
    pub fn chapters(&self) -> &[Chapter] {
        &self.chapters
    }
}
