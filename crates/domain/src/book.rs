//! A book and its chapters, as extracted from a source. "Already extracted
//! text" is just an existing [`Book`] — there's no separate concept for it.

use crate::ids::{BookId, ChapterIdx};
use crate::markup::{Marks, MarkupError};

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
    /// An Archive of Our Own work, from its HTML download.
    Ao3,
    /// A URL.
    Url,
}

/// Errors returned by [`Chapter::new`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChapterError {
    /// The chapter body was empty after trimming.
    #[error("chapter body must not be empty")]
    EmptyBody,
    /// The chapter's formatting spans don't fit its body.
    #[error(transparent)]
    Markup(#[from] MarkupError),
}

/// One chapter of a [`Book`]'s text.
///
/// # Examples
///
/// ```
/// use domain::book::{Chapter, ChapterError};
/// use domain::markup::{Marks, MarkupError, StyleSpan, TextStyle};
///
/// let chapter = Chapter::new(Some("Chapter 1"), "It was a dark and stormy night.".to_owned())?;
/// assert_eq!(chapter.title(), Some("Chapter 1"));
/// assert_eq!(chapter.body(), "It was a dark and stormy night.");
///
/// assert!(matches!(Chapter::new(None, "   ".to_owned()), Err(ChapterError::EmptyBody)));
///
/// let marks = Marks::new(vec![StyleSpan { range: 7..12, style: TextStyle::Italic }]).unwrap();
/// let marked = Chapter::with_marks(None, "It was dark.".to_owned(), marks.clone())?;
/// assert_eq!(marked.marks(), &marks);
///
/// let too_long = Marks::new(vec![StyleSpan { range: 0..99, style: TextStyle::Bold }]).unwrap();
/// assert!(matches!(
///     Chapter::with_marks(None, "short".to_owned(), too_long),
///     Err(ChapterError::Markup(MarkupError::OutOfBounds { .. }))
/// ));
/// # Ok::<(), ChapterError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    title: Option<String>,
    body: String,
    marks: Marks,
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
            marks: Marks::none(),
        })
    }

    /// Creates a chapter like [`Chapter::new`], with formatting `marks` over
    /// `body`.
    ///
    /// # Errors
    /// [`ChapterError::EmptyBody`]; [`ChapterError::Markup`] if `marks`
    /// doesn't fit `body`.
    pub fn with_marks(
        title: Option<&str>,
        body: String,
        marks: Marks,
    ) -> Result<Self, ChapterError> {
        marks.fits(&body)?;
        let mut chapter = Self::new(title, body)?;
        chapter.marks = marks;
        Ok(chapter)
    }

    /// Returns the chapter's title, if it has one.
    #[must_use]
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    fn set_title(&mut self, title: Option<&str>) {
        self.title = title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(ToOwned::to_owned);
    }

    /// Returns the chapter's body text.
    #[must_use]
    pub fn body(&self) -> &str {
        &self.body
    }

    /// Returns how many words the body holds: its whitespace-separated runs.
    ///
    /// This walks the whole body. A book's text doesn't change after
    /// extraction, so anything that shows the count repeatedly should store
    /// it when the book is saved, not call this per request.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::book::Chapter;
    ///
    /// let chapter = Chapter::new(None, "Once  upon a\ntime.".to_owned())?;
    /// assert_eq!(chapter.word_count(), 4);
    /// # Ok::<(), domain::book::ChapterError>(())
    /// ```
    #[must_use]
    pub fn word_count(&self) -> usize {
        self.body.split_whitespace().count()
    }

    /// Returns the chapter's formatting spans, as byte ranges into
    /// [`Chapter::body`].
    #[must_use]
    pub const fn marks(&self) -> &Marks {
        &self.marks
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
    /// A chapter index that isn't in the book.
    #[error("no such chapter: {0}")]
    UnknownChapter(ChapterIdx),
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
/// use domain::ids::{BookId, ChapterIdx};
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
///
/// // Chapters can be renamed; a blank title leaves the chapter untitled.
/// let mut book = book;
/// book.rename_chapter(ChapterIdx::new(0), Some("  The Beginning "))?;
/// assert_eq!(book.chapters()[0].title(), Some("The Beginning"));
/// book.rename_chapter(ChapterIdx::new(0), Some("   "))?;
/// assert_eq!(book.chapters()[0].title(), None);
/// assert_eq!(
///     book.rename_chapter(ChapterIdx::new(5), Some("x")),
///     Err(BookError::UnknownChapter(ChapterIdx::new(5)))
/// );
/// # Ok::<(), BookError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Book {
    id: BookId,
    title: String,
    author: String,
    source: BookSource,
    chapters: Vec<Chapter>,
    tags: Vec<String>,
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
            tags: Vec::new(),
        })
    }

    /// Returns the book's tags: free-text labels for grouping books, in
    /// alphabetical order (ignoring case). A new book has none.
    #[must_use]
    pub fn tags(&self) -> &[String] {
        &self.tags
    }

    /// Replaces the book's tags with `tags`, normalized rather than
    /// rejected: each is trimmed and its inner whitespace collapsed, blank
    /// ones are dropped, a tag equal to an earlier one ignoring case is
    /// dropped (the first spelling wins), and the result is sorted ignoring
    /// case.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::ids::BookId;
    /// use uuid::Uuid;
    ///
    /// let chapter = Chapter::new(None, "Once upon a time.".to_owned())?;
    /// let mut book = Book::new(BookId::from_uuid(Uuid::nil()), "A Tale", "", BookSource::Ao3, vec![chapter])?;
    /// assert!(book.tags().is_empty());
    ///
    /// book.set_tags(["  Star   Trek ", "comfort read", "", "star trek", "Comfort Read"]);
    /// assert_eq!(book.tags(), ["comfort read", "Star Trek"]);
    ///
    /// book.set_tags(Vec::<String>::new());
    /// assert!(book.tags().is_empty());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn set_tags<I, S>(&mut self, tags: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut kept: Vec<(String, String)> = Vec::new();
        for tag in tags {
            let tag = tag
                .as_ref()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let key = tag.to_lowercase();
            if !tag.is_empty() && !kept.iter().any(|(k, _)| *k == key) {
                kept.push((key, tag));
            }
        }
        kept.sort();
        self.tags = kept.into_iter().map(|(_, tag)| tag).collect();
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

    /// Returns how many words the book's chapter bodies hold in total
    /// (titles aren't counted). Walks every body; see
    /// [`Chapter::word_count`] on storing it.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::ids::BookId;
    /// use uuid::Uuid;
    ///
    /// let book = Book::new(
    ///     BookId::from_uuid(Uuid::nil()),
    ///     "Two Chapters",
    ///     "",
    ///     BookSource::Epub,
    ///     vec![
    ///         Chapter::new(Some("One"), "Once upon a time.".to_owned())?,
    ///         Chapter::new(None, "The end.".to_owned())?,
    ///     ],
    /// )?;
    /// assert_eq!(book.word_count(), 6);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn word_count(&self) -> usize {
        self.chapters.iter().map(Chapter::word_count).sum()
    }

    /// Renames the chapter at `chapter`. `title` is trimmed; a blank or `None`
    /// title leaves the chapter untitled.
    ///
    /// # Errors
    /// [`BookError::UnknownChapter`] if there is no such chapter.
    pub fn rename_chapter(
        &mut self,
        chapter: ChapterIdx,
        title: Option<&str>,
    ) -> Result<(), BookError> {
        let target = usize::try_from(chapter.get())
            .ok()
            .and_then(|i| self.chapters.get_mut(i))
            .ok_or(BookError::UnknownChapter(chapter))?;
        target.set_title(title);
        Ok(())
    }

    /// Keeps the first `kept` chapters exactly as they are and replaces the
    /// rest with `added`.
    ///
    /// # Errors
    /// [`BookError::UnknownChapter`] if `kept` is past the end;
    /// [`BookError::NoChapters`] if nothing would be left. Unchanged on error.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::book::{Book, BookError, BookSource, Chapter};
    /// use domain::ids::{BookId, ChapterIdx};
    /// use uuid::Uuid;
    ///
    /// let chapter = |title: &str, body: &str| Chapter::new(Some(title), body.to_owned()).unwrap();
    /// let mut book = Book::new(
    ///     BookId::from_uuid(Uuid::nil()),
    ///     "A Tale",
    ///     "",
    ///     BookSource::Epub,
    ///     vec![chapter("One", "first"), chapter("Two", "second"), chapter("Notes", "n")],
    /// )?;
    ///
    /// book.replace_tail(2, vec![chapter("Three", "third"), chapter("Four", "fourth")])?;
    /// let titles: Vec<_> = book.chapters().iter().map(|c| c.title().unwrap()).collect();
    /// assert_eq!(titles, ["One", "Two", "Three", "Four"]);
    /// assert_eq!(book.chapters()[1].body(), "second");
    ///
    /// let before = book.clone();
    /// assert_eq!(
    ///     book.replace_tail(9, vec![]),
    ///     Err(BookError::UnknownChapter(ChapterIdx::new(9)))
    /// );
    /// assert_eq!(book.replace_tail(0, vec![]), Err(BookError::NoChapters));
    /// assert_eq!(book, before);
    /// # Ok::<(), BookError>(())
    /// ```
    pub fn replace_tail(&mut self, kept: usize, added: Vec<Chapter>) -> Result<(), BookError> {
        if kept > self.chapters.len() {
            return Err(BookError::UnknownChapter(ChapterIdx::new(
                u32::try_from(kept).unwrap_or(u32::MAX),
            )));
        }
        if kept == 0 && added.is_empty() {
            return Err(BookError::NoChapters);
        }
        self.chapters.truncate(kept);
        self.chapters.extend(added);
        Ok(())
    }
}

/// How an updated chapter list lines up with a book's current one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterDiff {
    /// How many of the old chapters stay: `old[..kept]`.
    pub kept: usize,
    /// Where the chapters to add start in the new list: `new[added_from..]`.
    pub added_from: usize,
    /// The kept old chapters (indices into `old`) whose counterpart in the
    /// new list differs in title or body.
    pub edited: Vec<usize>,
}

/// How many leading chapters of either list may be front matter that lines up
/// with nothing in the other.
const FRONT_MATTER: usize = 3;

/// Lines `new` up against `old`. `None` if they share no leading chapter.
///
/// The rule:
///
/// 1. Two chapters *correspond* if their titles are equal **or** their
///    bodies are equal. (Two untitled chapters therefore always correspond.)
///    Titles agree across sources (`Chapter 1`) while bodies don't (an epub's
///    include chapter notes an HTML download drops), and a retitled chapter
///    usually keeps its body, so either one is enough.
/// 2. **Anchor.** Front matter differs between sources, so the lists may be
///    offset. Find the first pair `(i, j)` with `i < 3`, `j < 3`, both in
///    range, where `old[i]` corresponds to `new[j]`, trying pairs in order of
///    increasing `i + j`, then increasing `i`. No such pair: `None`.
/// 3. **Walk.** Let `span = min(old.len() - i, new.len() - j)`. Let `last` be
///    the **largest** `k < span` where `old[i + k]` corresponds to
///    `new[j + k]` (`k = 0` always does). Positions before `last` that don't
///    correspond are still kept: across sources bodies never match, so one
///    retitled chapter must not drop everything after it.
/// 4. `kept = i + last + 1` and `added_from = j + last + 1`. `edited` is
///    every `i + k` for `k` in `0..=last` whose pair differs in title or in
///    body.
///
/// Comparison is exact: it expects canonicalized text. The known blind spot:
/// a chapter inserted mid-book among chapters titled only `Chapter N` is
/// invisible, since every title still lines up.
///
/// # Examples
///
/// ```
/// use domain::book::{diff_chapters, Chapter, ChapterDiff};
///
/// let chapters = |list: &[(&str, &str)]| -> Vec<Chapter> {
///     list.iter()
///         .map(|(title, body)| Chapter::new(Some(title), (*body).to_owned()).unwrap())
///         .collect()
/// };
///
/// // Across sources: front matter and bodies differ, titles line up.
/// let old = chapters(&[
///     ("Title page", "a"),
///     ("Chapter 1", "b"),
///     ("Chapter 2", "c"),
///     ("Notes", "d"),
///     ("Work details", "e"),
/// ]);
/// let new = chapters(&[
///     ("Summary", "s"),
///     ("Chapter 1", "b2"),
///     ("Chapter 2", "c2"),
///     ("Chapter 3", "f"),
/// ]);
/// assert_eq!(
///     diff_chapters(&old, &new),
///     Some(ChapterDiff { kept: 3, added_from: 3, edited: vec![1, 2] })
/// );
///
/// // The same source, one chapter longer.
/// let old = chapters(&[("Summary", "s"), ("Chapter 1", "b")]);
/// let new = chapters(&[("Summary", "s"), ("Chapter 1", "b"), ("Chapter 2", "c")]);
/// assert_eq!(
///     diff_chapters(&old, &new),
///     Some(ChapterDiff { kept: 2, added_from: 2, edited: vec![] })
/// );
///
/// // A retitled middle chapter with a different body is kept, and reported.
/// let old = chapters(&[("A", "a"), ("B", "b"), ("C", "c")]);
/// let new = chapters(&[("A", "a"), ("B2", "b2"), ("C", "c"), ("D", "d")]);
/// assert_eq!(
///     diff_chapters(&old, &new),
///     Some(ChapterDiff { kept: 3, added_from: 3, edited: vec![1] })
/// );
///
/// // Nothing in common.
/// let other = chapters(&[("X", "x"), ("Y", "y")]);
/// assert_eq!(diff_chapters(&old, &other), None);
/// ```
#[must_use]
pub fn diff_chapters(old: &[Chapter], new: &[Chapter]) -> Option<ChapterDiff> {
    let corresponds = |a: &Chapter, b: &Chapter| a.title == b.title || a.body == b.body;
    let identical = |a: &Chapter, b: &Chapter| a.title == b.title && a.body == b.body;

    let limit_i = old.len().min(FRONT_MATTER);
    let limit_j = new.len().min(FRONT_MATTER);
    let (i, j) = (0..=(limit_i + limit_j))
        .flat_map(|sum| (0..=sum).map(move |i| (i, sum - i)))
        .find(|&(i, j)| i < limit_i && j < limit_j && corresponds(&old[i], &new[j]))?;

    let span = (old.len() - i).min(new.len() - j);
    let last = (0..span)
        .rev()
        .find(|&k| corresponds(&old[i + k], &new[j + k]))?;

    Some(ChapterDiff {
        kept: i + last + 1,
        added_from: j + last + 1,
        edited: (0..=last)
            .filter(|&k| !identical(&old[i + k], &new[j + k]))
            .map(|k| i + k)
            .collect(),
    })
}
