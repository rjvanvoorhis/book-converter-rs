//! `GetBook`, `ListBooks`, series CRUD, `AddToSeries`, `Reorder`. Round 2 of
//! the app-layer backlog.

use domain::{
    book::{Book, BookError},
    ids::{BookId, ChapterIdx, SeriesId, TranscriptId},
    publication::{LibraryLink, LibraryLinkError},
    series::{Membership, Series, SeriesError},
};

use super::library_state::standings_of_claims;
use crate::ports::{
    library::{LibraryPublisher, LibraryStanding},
    persistence::{
        BookOverview, BookOverviews, BookOverviewsError, BookRepository, BookRepositoryError,
        LibraryEntryRepository, LibraryEntryRepositoryError, Page, PageRequest, SeriesRepository,
        SeriesRepositoryError,
    },
    system::IdGenerator,
};

/// Returns a single already-extracted [`Book`].
pub struct GetBook<R> {
    repo: R,
}

impl<R: BookRepository> GetBook<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns the book with `id`, or `None` if there isn't one.
    ///
    /// # Errors
    /// [`BookRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::ids::BookId;
    /// use uuid::Uuid;
    /// use app::testing::InMemoryBookRepository;
    /// use app::use_cases::library::GetBook;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemoryBookRepository::default();
    /// let chapters = vec![Chapter::new(Some("Ch. 1"), "Once upon a time...".to_owned())?];
    /// let id = BookId::from_uuid(Uuid::nil());
    /// repo.seed(Book::new(id, "A Great Novel", "", BookSource::Epub, chapters)?);
    ///
    /// let book = GetBook::new(&repo).run(id).await?;
    /// assert_eq!(book.unwrap().title(), "A Great Novel");
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, id: BookId) -> Result<Option<Book>, BookRepositoryError> {
        self.repo.get(id).await
    }
}

/// Lists every already-extracted [`Book`].
pub struct ListBooks<R> {
    repo: R,
}

impl<R: BookRepository> ListBooks<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns every known book.
    ///
    /// # Errors
    /// [`BookRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::ids::BookId;
    /// use uuid::Uuid;
    /// use app::testing::InMemoryBookRepository;
    /// use app::use_cases::library::ListBooks;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemoryBookRepository::default();
    /// let chapters = vec![Chapter::new(None, "Once upon a time...".to_owned())?];
    /// repo.seed(Book::new(BookId::from_uuid(Uuid::nil()), "A Great Novel", "", BookSource::Epub, chapters)?);
    ///
    /// let books = ListBooks::new(&repo).run().await?;
    /// assert_eq!(books.len(), 1);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self) -> Result<Vec<Book>, BookRepositoryError> {
        self.repo.list().await
    }
}

/// A book in the listing, with its library state checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedBook {
    /// The book's recorded facts.
    pub overview: BookOverview,
    /// Where its audio stands in the library, as the library reports it.
    pub library: LibraryStanding,
}

/// Lists books as [`ListedBook`]s, a page at a time.
pub struct ListBookOverviews<O, P> {
    overviews: O,
    publisher: Option<P>,
}

impl<O: BookOverviews, P: LibraryPublisher> ListBookOverviews<O, P> {
    /// Creates the use case over `overviews` and, if a library is
    /// configured, `publisher`.
    pub const fn new(overviews: O, publisher: Option<P>) -> Self {
        Self {
            overviews,
            publisher,
        }
    }

    /// Returns `page` of the books listing, ordered by title. A page past
    /// the end is empty; `total` still reports the whole listing. Every
    /// recorded library claim on the page is checked with the library in one
    /// request; a library that can't be asked makes those books
    /// [`LibraryStanding::Unknown`], not an error.
    ///
    /// # Errors
    /// [`BookOverviewsError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::num::NonZeroU32;
    /// use domain::book::BookSource;
    /// use domain::ids::BookId;
    /// use uuid::Uuid;
    /// use app::ports::persistence::{BookOverview, PageRequest};
    /// use app::testing::{FakeLibraryPublisher, InMemoryBookOverviews};
    /// use app::use_cases::library::ListBookOverviews;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let overview = |n: u128, title: &str| BookOverview {
    ///     id: BookId::from_uuid(Uuid::from_u128(n)),
    ///     title: title.to_owned(),
    ///     author: String::new(),
    ///     source: BookSource::Epub,
    ///     tags: Vec::new(),
    ///     chapters: 1,
    ///     words: 4,
    ///     speakers_detected: false,
    ///     transcripts: Vec::new(),
    ///     narration_job: None,
    ///     library_claim: None,
    ///     library_work: None,
    /// };
    /// let overviews = InMemoryBookOverviews::new(vec![
    ///     overview(1, "zebra"),
    ///     overview(2, "Apple"),
    ///     overview(3, "Mango"),
    /// ]);
    /// let page = |number| PageRequest {
    ///     number: NonZeroU32::new(number).unwrap(),
    ///     size: NonZeroU32::new(2).unwrap(),
    /// };
    /// let list = ListBookOverviews::new(&overviews, None::<&FakeLibraryPublisher>);
    ///
    /// let first = list.run(page(1)).await?;
    /// assert_eq!(first.total, 3);
    /// let titles: Vec<&str> = first.items.iter().map(|o| o.overview.title.as_str()).collect();
    /// assert_eq!(titles, ["Apple", "Mango"]);
    ///
    /// let second = list.run(page(2)).await?;
    /// assert_eq!(second.items.len(), 1);
    /// assert_eq!(second.items[0].overview.title, "zebra");
    ///
    /// let past_the_end = list.run(page(3)).await?;
    /// assert!(past_the_end.items.is_empty());
    /// assert_eq!(past_the_end.total, 3);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, page: PageRequest) -> Result<Page<ListedBook>, BookOverviewsError> {
        let Page { items, total } = self.overviews.list(page).await?;
        let claims: Vec<Option<(TranscriptId, String)>> = items
            .iter()
            .map(|o| {
                o.library_claim
                    .as_ref()
                    .map(|c| (c.transcript, c.handle.clone()))
            })
            .collect();
        let standings = standings_of_claims(self.publisher.as_ref(), &claims).await;
        let items = items
            .into_iter()
            .zip(standings)
            .map(|(overview, library)| ListedBook { overview, library })
            .collect();
        Ok(Page { items, total })
    }
}

/// Creates a new, empty (or pre-populated) [`Series`].
pub struct CreateSeries<R, I> {
    repo: R,
    ids: I,
}

/// Errors returned by [`CreateSeries::run`].
#[derive(Debug, thiserror::Error)]
pub enum CreateSeriesError {
    /// `name` or `members` failed [`Series::new`]'s validation.
    #[error(transparent)]
    Series(#[from] SeriesError),
    /// The repository failed to save the new series.
    #[error(transparent)]
    Repository(#[from] SeriesRepositoryError),
}

impl<R: SeriesRepository, I: IdGenerator> CreateSeries<R, I> {
    /// Creates the use case over `repo` and `ids`.
    pub const fn new(repo: R, ids: I) -> Self {
        Self { repo, ids }
    }

    /// Mints a new [`SeriesId`], creates a [`Series`] named `name` with
    /// `members`, and persists it.
    ///
    /// # Errors
    /// See [`CreateSeriesError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeSet;
    /// use domain::series::Membership;
    /// use app::ports::persistence::SeriesRepository;
    /// use app::testing::{InMemorySeriesRepository, SequentialIds};
    /// use app::use_cases::library::CreateSeries;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemorySeriesRepository::default();
    /// let ids = SequentialIds::default();
    ///
    /// let id = CreateSeries::new(&repo, &ids)
    ///     .run("The Great Trilogy", Membership::Unordered(BTreeSet::new()))
    ///     .await?;
    /// assert_eq!(repo.get(id).await?.unwrap().name(), "The Great Trilogy");
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        name: &str,
        members: Membership,
    ) -> Result<SeriesId, CreateSeriesError> {
        let id = self.ids.new_series_id();
        let series = Series::new(id, name, members)?;
        self.repo.save(&series).await?;
        Ok(id)
    }
}

/// Returns a single [`Series`].
pub struct GetSeries<R> {
    repo: R,
}

impl<R: SeriesRepository> GetSeries<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns the series with `id`, or `None` if there isn't one.
    ///
    /// # Errors
    /// [`SeriesRepositoryError`] if the backing store fails.
    pub async fn run(&self, id: SeriesId) -> Result<Option<Series>, SeriesRepositoryError> {
        self.repo.get(id).await
    }
}

/// Lists every known [`Series`].
pub struct ListSeries<R> {
    repo: R,
}

impl<R: SeriesRepository> ListSeries<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns every known series.
    ///
    /// # Errors
    /// [`SeriesRepositoryError`] if the backing store fails.
    pub async fn run(&self) -> Result<Vec<Series>, SeriesRepositoryError> {
        self.repo.list().await
    }
}

/// Renames one chapter of an existing [`Book`].
pub struct RenameChapter<R> {
    repo: R,
}

/// Errors returned by [`RenameChapter::run`].
#[derive(Debug, thiserror::Error)]
pub enum RenameChapterError {
    /// No book has the given id.
    #[error("no such book: {0}")]
    NotFound(BookId),
    /// The book has no such chapter.
    #[error(transparent)]
    Rename(#[from] BookError),
    /// The repository failed to read or save the book.
    #[error(transparent)]
    Repository(#[from] BookRepositoryError),
}

impl<R: BookRepository> RenameChapter<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Renames `chapter` of the book with `book` to `title` (a blank or
    /// `None` title leaves it untitled).
    ///
    /// # Errors
    /// See [`RenameChapterError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::ids::{BookId, ChapterIdx};
    /// use uuid::Uuid;
    /// use app::ports::persistence::BookRepository;
    /// use app::testing::InMemoryBookRepository;
    /// use app::use_cases::library::{RenameChapter, RenameChapterError};
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemoryBookRepository::default();
    /// let id = BookId::from_uuid(Uuid::nil());
    /// let chapter = Chapter::new(None, "Once upon a time.".to_owned())?;
    /// repo.seed(Book::new(id, "A Tale", "", BookSource::Epub, vec![chapter])?);
    ///
    /// RenameChapter::new(&repo).run(id, ChapterIdx::new(0), Some("Prologue")).await?;
    /// let book = repo.get(id).await?.unwrap();
    /// assert_eq!(book.chapters()[0].title(), Some("Prologue"));
    ///
    /// let err = RenameChapter::new(&repo).run(id, ChapterIdx::new(4), Some("x")).await;
    /// assert!(matches!(err, Err(RenameChapterError::Rename(_))));
    ///
    /// let missing = BookId::from_uuid(Uuid::from_u128(9));
    /// let err = RenameChapter::new(&repo).run(missing, ChapterIdx::new(0), None).await;
    /// assert!(matches!(err, Err(RenameChapterError::NotFound(_))));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        book: BookId,
        chapter: ChapterIdx,
        title: Option<&str>,
    ) -> Result<(), RenameChapterError> {
        let mut record = self
            .repo
            .get(book)
            .await?
            .ok_or(RenameChapterError::NotFound(book))?;
        record.rename_chapter(chapter, title)?;
        self.repo.save(&record).await?;
        Ok(())
    }
}

/// Replaces an existing [`Book`]'s tags.
pub struct SetBookTags<R> {
    repo: R,
}

/// Errors returned by [`SetBookTags::run`].
#[derive(Debug, thiserror::Error)]
pub enum SetBookTagsError {
    /// No book has the given id.
    #[error("no such book: {0}")]
    NotFound(BookId),
    /// The repository failed to read or save the book.
    #[error(transparent)]
    Repository(#[from] BookRepositoryError),
}

impl<R: BookRepository> SetBookTags<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Replaces the tags of the book with `book` by `tags`, normalized as
    /// [`Book::set_tags`] describes, and returns the tags it now has.
    ///
    /// # Errors
    /// See [`SetBookTagsError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::ids::BookId;
    /// use uuid::Uuid;
    /// use app::ports::persistence::BookRepository;
    /// use app::testing::InMemoryBookRepository;
    /// use app::use_cases::library::{SetBookTags, SetBookTagsError};
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemoryBookRepository::default();
    /// let id = BookId::from_uuid(Uuid::nil());
    /// let chapter = Chapter::new(None, "Once upon a time.".to_owned())?;
    /// repo.seed(Book::new(id, "A Tale", "", BookSource::Epub, vec![chapter])?);
    ///
    /// let tags = vec![" travel ".to_owned(), "Star Trek".to_owned(), "Travel".to_owned()];
    /// let saved = SetBookTags::new(&repo).run(id, &tags).await?;
    /// assert_eq!(saved, ["Star Trek", "travel"]);
    /// assert_eq!(repo.get(id).await?.unwrap().tags(), ["Star Trek", "travel"]);
    ///
    /// let missing = BookId::from_uuid(Uuid::from_u128(9));
    /// let err = SetBookTags::new(&repo).run(missing, &tags).await;
    /// assert!(matches!(err, Err(SetBookTagsError::NotFound(_))));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        book: BookId,
        tags: &[String],
    ) -> Result<Vec<String>, SetBookTagsError> {
        let mut record = self
            .repo
            .get(book)
            .await?
            .ok_or(SetBookTagsError::NotFound(book))?;
        record.set_tags(tags);
        self.repo.save(&record).await?;
        Ok(record.tags().to_vec())
    }
}

/// Records that a book is the same work as one the audiobook library already
/// holds, so publishing puts its audio beside that work. Replaces any earlier
/// link.
pub struct LinkLibraryWork<B, E> {
    books: B,
    entries: E,
}

/// Errors returned by [`LinkLibraryWork::run`].
#[derive(Debug, thiserror::Error)]
pub enum LinkLibraryWorkError {
    /// No book has the given id.
    #[error("no such book: {0}")]
    BookNotFound(BookId),
    /// The work reference was rejected.
    #[error(transparent)]
    Link(#[from] LibraryLinkError),
    /// The book repository failed.
    #[error(transparent)]
    Books(#[from] BookRepositoryError),
    /// The library entry repository failed.
    #[error(transparent)]
    Entries(#[from] LibraryEntryRepositoryError),
}

impl<B: BookRepository, E: LibraryEntryRepository> LinkLibraryWork<B, E> {
    /// Creates the use case over `books` and `entries`.
    pub const fn new(books: B, entries: E) -> Self {
        Self { books, entries }
    }

    /// Links `book` to the library work `work`, replacing any earlier link,
    /// and returns the saved link. `work` is opaque and is not checked
    /// against the library.
    ///
    /// # Errors
    /// See [`LinkLibraryWorkError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::ids::BookId;
    /// use uuid::Uuid;
    /// use app::testing::{InMemoryBookRepository, InMemoryLibraryEntryRepository};
    /// use app::use_cases::library::{GetLibraryLink, LinkLibraryWork, LinkLibraryWorkError};
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let books = InMemoryBookRepository::default();
    /// let entries = InMemoryLibraryEntryRepository::default();
    /// let id = BookId::from_uuid(Uuid::nil());
    /// let chapter = Chapter::new(None, "Once upon a time.".to_owned())?;
    /// books.seed(Book::new(id, "A Tale", "", BookSource::Epub, vec![chapter])?);
    ///
    /// let link = LinkLibraryWork::new(&books, &entries).run(id, "work-1").await?;
    /// assert_eq!(link.work(), "work-1");
    /// let got = GetLibraryLink::new(&entries).run(id).await?;
    /// assert_eq!(got, Some(link));
    ///
    /// // Linking again replaces the earlier link.
    /// LinkLibraryWork::new(&books, &entries).run(id, "work-2").await?;
    /// let got = GetLibraryLink::new(&entries).run(id).await?.unwrap();
    /// assert_eq!(got.work(), "work-2");
    ///
    /// // An empty work reference is rejected.
    /// let err = LinkLibraryWork::new(&books, &entries).run(id, "  ").await;
    /// assert!(matches!(err, Err(LinkLibraryWorkError::Link(_))));
    ///
    /// // So is an unknown book.
    /// let missing = BookId::from_uuid(Uuid::from_u128(9));
    /// let err = LinkLibraryWork::new(&books, &entries).run(missing, "work-1").await;
    /// assert!(matches!(err, Err(LinkLibraryWorkError::BookNotFound(_))));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, book: BookId, work: &str) -> Result<LibraryLink, LinkLibraryWorkError> {
        if self.books.get(book).await?.is_none() {
            return Err(LinkLibraryWorkError::BookNotFound(book));
        }
        let link = LibraryLink::new(book, work)?;
        self.entries.save_link(&link).await?;
        Ok(link)
    }
}

/// Returns the library work a book is linked to, if any.
pub struct GetLibraryLink<E> {
    entries: E,
}

impl<E: LibraryEntryRepository> GetLibraryLink<E> {
    /// Creates the use case over `entries`.
    pub const fn new(entries: E) -> Self {
        Self { entries }
    }

    /// Returns `book`'s link, or `None` if it has none.
    ///
    /// # Errors
    /// [`LibraryEntryRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::BookId;
    /// use domain::publication::LibraryLink;
    /// use uuid::Uuid;
    /// use app::testing::InMemoryLibraryEntryRepository;
    /// use app::use_cases::library::GetLibraryLink;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let entries = InMemoryLibraryEntryRepository::default();
    /// let book = BookId::from_uuid(Uuid::nil());
    /// assert_eq!(GetLibraryLink::new(&entries).run(book).await?, None);
    ///
    /// entries.seed_link(LibraryLink::new(book, "work-1")?);
    /// let link = GetLibraryLink::new(&entries).run(book).await?.unwrap();
    /// assert_eq!(link.work(), "work-1");
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        book: BookId,
    ) -> Result<Option<LibraryLink>, LibraryEntryRepositoryError> {
        self.entries.get_link(book).await
    }
}

/// Renames an existing [`Series`].
pub struct RenameSeries<R> {
    repo: R,
}

/// Errors returned by [`RenameSeries::run`].
#[derive(Debug, thiserror::Error)]
pub enum RenameSeriesError {
    /// No series has the given id.
    #[error("no such series: {0}")]
    NotFound(SeriesId),
    /// `name` failed [`Series::rename`]'s validation.
    #[error(transparent)]
    Rename(#[from] SeriesError),
    /// The repository failed to read or save the series.
    #[error(transparent)]
    Repository(#[from] SeriesRepositoryError),
}

impl<R: SeriesRepository> RenameSeries<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Renames the series with `series` to `name`.
    ///
    /// # Errors
    /// See [`RenameSeriesError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeSet;
    /// use domain::ids::SeriesId;
    /// use domain::series::{Membership, Series};
    /// use uuid::Uuid;
    /// use app::ports::persistence::SeriesRepository;
    /// use app::testing::InMemorySeriesRepository;
    /// use app::use_cases::library::RenameSeries;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemorySeriesRepository::default();
    /// let id = SeriesId::from_uuid(Uuid::nil());
    /// repo.save(&Series::new(id, "Draft Title", Membership::Unordered(BTreeSet::new()))?)
    ///     .await?;
    ///
    /// RenameSeries::new(&repo).run(id, "The Great Trilogy").await?;
    /// assert_eq!(repo.get(id).await?.unwrap().name(), "The Great Trilogy");
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, series: SeriesId, name: &str) -> Result<(), RenameSeriesError> {
        let mut record = self
            .repo
            .get(series)
            .await?
            .ok_or(RenameSeriesError::NotFound(series))?;
        record.rename(name)?;
        self.repo.save(&record).await?;
        Ok(())
    }
}

/// Deletes a [`Series`].
pub struct DeleteSeries<R> {
    repo: R,
}

impl<R: SeriesRepository> DeleteSeries<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Removes the series with `id`, if one exists. A no-op if it doesn't —
    /// deleting something already gone isn't a failure.
    ///
    /// # Errors
    /// [`SeriesRepositoryError`] if the backing store fails.
    pub async fn run(&self, id: SeriesId) -> Result<(), SeriesRepositoryError> {
        self.repo.delete(id).await
    }
}

/// Adds a [`Book`] to an existing [`Series`].
pub struct AddToSeries<R> {
    repo: R,
}

/// Errors returned by [`AddToSeries::run`].
#[derive(Debug, thiserror::Error)]
pub enum AddToSeriesError {
    /// No series has the given id.
    #[error("no such series: {0}")]
    NotFound(SeriesId),
    /// `book` failed [`Series::add_book`]'s validation.
    #[error(transparent)]
    Add(#[from] SeriesError),
    /// The repository failed to read or save the series.
    #[error(transparent)]
    Repository(#[from] SeriesRepositoryError),
}

impl<R: SeriesRepository> AddToSeries<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Adds `book` to the series with `series`.
    ///
    /// # Errors
    /// See [`AddToSeriesError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeSet;
    /// use domain::ids::{BookId, SeriesId};
    /// use domain::series::{Membership, Series};
    /// use uuid::Uuid;
    /// use app::ports::persistence::SeriesRepository;
    /// use app::testing::InMemorySeriesRepository;
    /// use app::use_cases::library::AddToSeries;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemorySeriesRepository::default();
    /// let series_id = SeriesId::from_uuid(Uuid::nil());
    /// let book = BookId::from_uuid(Uuid::from_u128(1));
    /// repo.save(&Series::new(series_id, "Trilogy", Membership::Unordered(BTreeSet::new()))?)
    ///     .await?;
    ///
    /// AddToSeries::new(&repo).run(series_id, book).await?;
    ///
    /// let Membership::Unordered(members) = repo.get(series_id).await?.unwrap().members().clone() else {
    ///     unreachable!()
    /// };
    /// assert!(members.contains(&book));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, series: SeriesId, book: BookId) -> Result<(), AddToSeriesError> {
        let mut record = self
            .repo
            .get(series)
            .await?
            .ok_or(AddToSeriesError::NotFound(series))?;
        record.add_book(book)?;
        self.repo.save(&record).await?;
        Ok(())
    }
}

/// Replaces an ordered [`Series`]'s reading order.
pub struct Reorder<R> {
    repo: R,
}

/// Errors returned by [`Reorder::run`].
#[derive(Debug, thiserror::Error)]
pub enum ReorderError {
    /// No series has the given id.
    #[error("no such series: {0}")]
    NotFound(SeriesId),
    /// `order` failed [`Series::reorder`]'s validation.
    #[error(transparent)]
    Reorder(#[from] SeriesError),
    /// The repository failed to read or save the series.
    #[error(transparent)]
    Repository(#[from] SeriesRepositoryError),
}

impl<R: SeriesRepository> Reorder<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Replaces the series with `series`'s reading order with `order`, a
    /// permutation of its current books.
    ///
    /// # Errors
    /// See [`ReorderError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::{BookId, SeriesId};
    /// use domain::series::{Membership, Series};
    /// use uuid::Uuid;
    /// use app::ports::persistence::SeriesRepository;
    /// use app::testing::InMemorySeriesRepository;
    /// use app::use_cases::library::Reorder;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemorySeriesRepository::default();
    /// let id = SeriesId::from_uuid(Uuid::nil());
    /// let book_a = BookId::from_uuid(Uuid::from_u128(1));
    /// let book_b = BookId::from_uuid(Uuid::from_u128(2));
    /// repo.save(&Series::new(id, "Trilogy", Membership::Ordered(vec![book_a, book_b]))?)
    ///     .await?;
    ///
    /// Reorder::new(&repo).run(id, vec![book_b, book_a]).await?;
    /// assert_eq!(
    ///     repo.get(id).await?.unwrap().members(),
    ///     &Membership::Ordered(vec![book_b, book_a]),
    /// );
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, series: SeriesId, order: Vec<BookId>) -> Result<(), ReorderError> {
        let mut record = self
            .repo
            .get(series)
            .await?
            .ok_or(ReorderError::NotFound(series))?;
        record.reorder(order)?;
        self.repo.save(&record).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use domain::ids::{BookId, SeriesId};
    use domain::series::Membership;
    use uuid::Uuid;

    use std::num::NonZeroU32;

    use domain::book::BookSource;
    use domain::ids::TranscriptId;

    use super::{
        AddToSeries, AddToSeriesError, CreateSeries, CreateSeriesError, ListBookOverviews,
        RenameSeries, RenameSeriesError, Reorder, ReorderError,
    };
    use crate::ports::{
        library::LibraryStanding,
        persistence::{BookOverview, LibraryClaim, PageRequest},
    };
    use crate::testing::{
        FakeLibraryPublisher, InMemoryBookOverviews, InMemorySeriesRepository, SequentialIds,
    };

    #[tokio::test]
    async fn a_page_asks_the_library_once_and_marks_what_it_denies() {
        let overview = |n: u128, claim: Option<&str>| BookOverview {
            id: BookId::from_uuid(Uuid::from_u128(n)),
            title: format!("Book {n}"),
            author: String::new(),
            source: BookSource::Epub,
            tags: Vec::new(),
            chapters: 1,
            words: 1,
            speakers_detected: false,
            transcripts: Vec::new(),
            narration_job: None,
            library_claim: claim.map(|h| LibraryClaim {
                transcript: TranscriptId::from_uuid(Uuid::from_u128(n)),
                handle: h.to_owned(),
            }),
            library_work: None,
        };
        let overviews = InMemoryBookOverviews::new(vec![
            overview(1, Some("/lib/1.m4b")),
            overview(2, Some("/lib/2.m4b")),
            overview(3, None),
        ]);
        let publisher = FakeLibraryPublisher::default();
        publisher.mark_absent("/lib/2.m4b");

        let page = ListBookOverviews::new(&overviews, Some(&publisher))
            .run(PageRequest {
                number: NonZeroU32::new(1).unwrap(),
                size: NonZeroU32::new(10).unwrap(),
            })
            .await
            .unwrap();

        let t = |n: u128| TranscriptId::from_uuid(Uuid::from_u128(n));
        let standings: Vec<_> = page.items.iter().map(|b| b.library).collect();
        assert_eq!(
            standings,
            [
                LibraryStanding::InLibrary(t(1)),
                LibraryStanding::Missing(t(2)),
                LibraryStanding::NotInLibrary,
            ]
        );
        assert_eq!(publisher.presence_checks().len(), 1);
    }

    #[tokio::test]
    async fn create_series_rejects_empty_name() {
        let repo = InMemorySeriesRepository::default();
        let ids = SequentialIds::default();

        let err = CreateSeries::new(&repo, &ids)
            .run("   ", Membership::Unordered(BTreeSet::new()))
            .await
            .unwrap_err();
        assert!(matches!(err, CreateSeriesError::Series(_)));
    }

    #[tokio::test]
    async fn rename_series_not_found() {
        let repo = InMemorySeriesRepository::default();
        let missing = SeriesId::from_uuid(Uuid::nil());

        let err = RenameSeries::new(&repo)
            .run(missing, "New Name")
            .await
            .unwrap_err();
        assert!(matches!(err, RenameSeriesError::NotFound(id) if id == missing));
    }

    #[tokio::test]
    async fn add_to_series_rejects_duplicate_in_ordered_series() {
        let repo = InMemorySeriesRepository::default();
        let ids = SequentialIds::default();
        let book = BookId::from_uuid(Uuid::from_u128(1));

        let series_id = CreateSeries::new(&repo, &ids)
            .run("Trilogy", Membership::Ordered(vec![book]))
            .await
            .unwrap();

        let err = AddToSeries::new(&repo)
            .run(series_id, book)
            .await
            .unwrap_err();
        assert!(matches!(err, AddToSeriesError::Add(_)));
    }

    #[tokio::test]
    async fn reorder_rejects_dropped_book() {
        let repo = InMemorySeriesRepository::default();
        let ids = SequentialIds::default();
        let book_a = BookId::from_uuid(Uuid::from_u128(1));
        let book_b = BookId::from_uuid(Uuid::from_u128(2));

        let series_id = CreateSeries::new(&repo, &ids)
            .run("Trilogy", Membership::Ordered(vec![book_a, book_b]))
            .await
            .unwrap();

        let err = Reorder::new(&repo)
            .run(series_id, vec![book_a])
            .await
            .unwrap_err();
        assert!(matches!(err, ReorderError::Reorder(_)));
    }
}
