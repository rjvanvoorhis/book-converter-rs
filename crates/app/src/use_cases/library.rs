//! `GetBook`, `ListBooks`, series CRUD, `AddToSeries`, `Reorder`. Round 2 of
//! the app-layer backlog.

use domain::{
    book::{Book, BookError},
    ids::{BookId, ChapterIdx, SeriesId},
    series::{Membership, Series, SeriesError},
};

use crate::ports::{
    persistence::{
        BookOverview, BookOverviews, BookOverviewsError, BookRepository, BookRepositoryError, Page,
        PageRequest, SeriesRepository, SeriesRepositoryError,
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

/// Lists books as [`BookOverview`]s, a page at a time.
pub struct ListBookOverviews<O> {
    overviews: O,
}

impl<O: BookOverviews> ListBookOverviews<O> {
    /// Creates the use case over `overviews`.
    pub const fn new(overviews: O) -> Self {
        Self { overviews }
    }

    /// Returns `page` of the books listing, ordered by title. A page past
    /// the end is empty; `total` still reports the whole listing.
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
    /// use app::testing::InMemoryBookOverviews;
    /// use app::use_cases::library::ListBookOverviews;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let overview = |n: u128, title: &str| BookOverview {
    ///     id: BookId::from_uuid(Uuid::from_u128(n)),
    ///     title: title.to_owned(),
    ///     author: String::new(),
    ///     source: BookSource::Epub,
    ///     chapters: 1,
    ///     words: 4,
    ///     speakers_detected: false,
    ///     transcripts: Vec::new(),
    ///     in_library: None,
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
    /// let list = ListBookOverviews::new(&overviews);
    ///
    /// let first = list.run(page(1)).await?;
    /// assert_eq!(first.total, 3);
    /// let titles: Vec<&str> = first.items.iter().map(|o| o.title.as_str()).collect();
    /// assert_eq!(titles, ["Apple", "Mango"]);
    ///
    /// let second = list.run(page(2)).await?;
    /// assert_eq!(second.items.len(), 1);
    /// assert_eq!(second.items[0].title, "zebra");
    ///
    /// let past_the_end = list.run(page(3)).await?;
    /// assert!(past_the_end.items.is_empty());
    /// assert_eq!(past_the_end.total, 3);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, page: PageRequest) -> Result<Page<BookOverview>, BookOverviewsError> {
        self.overviews.list(page).await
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

    use super::{
        AddToSeries, AddToSeriesError, CreateSeries, CreateSeriesError, RenameSeries,
        RenameSeriesError, Reorder, ReorderError,
    };
    use crate::testing::{InMemorySeriesRepository, SequentialIds};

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
