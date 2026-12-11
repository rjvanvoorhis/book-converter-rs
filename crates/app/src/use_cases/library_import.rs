//! `ListLibraryEbooks` / `StartImportLibraryEbook`: find the audiobook
//! library's ebooks that have no audiobook yet, and bring one in as a book.
//!
//! Importing is a fetch followed by an ordinary `ExtractBook` job, plus one
//! record: a [`LibraryLink`] from the new book to the library work it came
//! from, so its audio is later published beside that ebook.

use domain::{
    ids::{BookId, JobId},
    publication::{LibraryLink, LibraryLinkError},
};

use crate::{
    ports::{
        extraction::{BookExtractor, ExtractionSource},
        jobs::{JobQueue, JobRepository},
        library::{LibraryCatalog, LibraryCatalogError, LibraryEbook},
        persistence::{BookRepository, LibraryEntryRepository, LibraryEntryRepositoryError},
        system::IdGenerator,
    },
    use_cases::jobs::extract_book::{
        RunExtractBook, RunExtractBookError, StartExtractBook, StartExtractBookError,
    },
};

/// Lists the audiobook library's ebooks that have no audio.
pub struct ListLibraryEbooks<C> {
    catalog: C,
}

impl<C: LibraryCatalog> ListLibraryEbooks<C> {
    /// Creates the use case over `catalog`.
    pub const fn new(catalog: C) -> Self {
        Self { catalog }
    }

    /// Returns the library's works that have an epub and no audio, as the
    /// library describes them. Whether one was already imported is not
    /// decided here: nothing records which library work a book came from.
    ///
    /// # Errors
    /// [`LibraryCatalogError`] if the library can't be read.
    ///
    /// # Examples
    ///
    /// ```
    /// use app::ports::library::LibraryEbook;
    /// use app::testing::FakeLibraryCatalog;
    /// use app::use_cases::library_import::ListLibraryEbooks;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let ebook = LibraryEbook {
    ///     id: "item-1".to_owned(),
    ///     title: "First Light".to_owned(),
    ///     author: "Jane Doe".to_owned(),
    ///     series: None,
    /// };
    /// let catalog = FakeLibraryCatalog::new(vec![ebook.clone()]);
    ///
    /// assert_eq!(ListLibraryEbooks::new(&catalog).run().await?, vec![ebook]);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self) -> Result<Vec<LibraryEbook>, LibraryCatalogError> {
        self.catalog.ebooks_without_audio().await
    }
}

/// Errors returned by [`StartImportLibraryEbook::run`].
#[derive(Debug, thiserror::Error)]
pub enum StartImportLibraryEbookError {
    /// The library couldn't supply the ebook.
    #[error(transparent)]
    Catalog(#[from] LibraryCatalogError),
    /// The extraction job couldn't be started.
    #[error(transparent)]
    Extract(#[from] StartExtractBookError),
}

/// Fetches an ebook out of the audiobook library and queues its extraction.
pub struct StartImportLibraryEbook<C, J, Q, I> {
    catalog: C,
    extract: StartExtractBook<J, Q, I>,
}

impl<C: LibraryCatalog, J: JobRepository, Q: JobQueue, I: IdGenerator>
    StartImportLibraryEbook<C, J, Q, I>
{
    /// Creates the use case over `catalog`, `jobs`, `queue`, and `ids`.
    pub const fn new(catalog: C, jobs: J, queue: Q, ids: I) -> Self {
        Self {
            catalog,
            extract: StartExtractBook::new(jobs, queue, ids),
        }
    }

    /// Fetches the library work `item`'s epub to the local path
    /// `destination`, then queues an `ExtractBook` job over
    /// [`ExtractionSource::Epub`]`(destination)` and returns its id. The
    /// fetch runs before any job exists, so a work the library can't supply
    /// fails here and leaves no job behind.
    ///
    /// # Errors
    /// See [`StartImportLibraryEbookError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use app::ports::extraction::ExtractionSource;
    /// use app::ports::jobs::JobRepository;
    /// use app::ports::library::LibraryEbook;
    /// use app::testing::{
    ///     FakeLibraryCatalog, InMemoryJobQueue, InMemoryJobRepository, SequentialIds,
    /// };
    /// use app::use_cases::library_import::{
    ///     StartImportLibraryEbook, StartImportLibraryEbookError,
    /// };
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let catalog = FakeLibraryCatalog::new(vec![LibraryEbook {
    ///     id: "item-1".to_owned(),
    ///     title: "First Light".to_owned(),
    ///     author: "Jane Doe".to_owned(),
    ///     series: None,
    /// }]);
    /// let jobs = InMemoryJobRepository::default();
    /// let queue = InMemoryJobQueue::default();
    /// let ids = SequentialIds::default();
    /// let import = StartImportLibraryEbook::new(&catalog, &jobs, &queue, &ids);
    ///
    /// let job_id = import.run("item-1", "/uploads/a/book.epub").await?;
    ///
    /// assert_eq!(
    ///     catalog.fetched(),
    ///     vec![("item-1".to_owned(), "/uploads/a/book.epub".to_owned())]
    /// );
    /// assert_eq!(
    ///     queue.extract_book_source(job_id),
    ///     Some(ExtractionSource::Epub("/uploads/a/book.epub".to_owned()))
    /// );
    ///
    /// // A work the library can't supply: an error, and no job.
    /// let missing = import.run("nope", "/uploads/b/book.epub").await;
    /// assert!(matches!(missing, Err(StartImportLibraryEbookError::Catalog(_))));
    /// assert_eq!(jobs.list().await?.len(), 1);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        item: &str,
        destination: &str,
    ) -> Result<JobId, StartImportLibraryEbookError> {
        self.catalog.fetch_ebook(item, destination).await?;
        Ok(self
            .extract
            .run(ExtractionSource::Epub(destination.to_owned()))
            .await?)
    }
}

/// Errors returned by [`RunImportLibraryEbook::run`].
#[derive(Debug, thiserror::Error)]
pub enum RunImportLibraryEbookError {
    /// The work reference failed [`LibraryLink::new`]'s validation.
    #[error(transparent)]
    Link(#[from] LibraryLinkError),
    /// The extraction failed; the job records why.
    #[error(transparent)]
    Extract(#[from] RunExtractBookError),
    /// The book was extracted, but its link couldn't be saved.
    #[error("the book was imported but could not be linked to its library work: {0}")]
    Links(#[from] LibraryEntryRepositoryError),
}

/// Runs the extraction [`StartImportLibraryEbook`] queued and links the new
/// book to the library work it came from.
pub struct RunImportLibraryEbook<E, B, J, I, L> {
    extract: RunExtractBook<E, B, J, I>,
    links: L,
}

impl<E, B, J, I, L> RunImportLibraryEbook<E, B, J, I, L>
where
    E: BookExtractor,
    B: BookRepository,
    J: JobRepository,
    I: IdGenerator,
    L: LibraryEntryRepository,
{
    /// Creates the use case over `extractor`, `books`, `jobs`, `ids`, and
    /// `links`.
    pub const fn new(extractor: E, books: B, jobs: J, ids: I, links: L) -> Self {
        Self {
            extract: RunExtractBook::new(extractor, books, jobs, ids),
            links,
        }
    }

    /// Runs `job` as [`RunExtractBook`] does over `source`, then saves a
    /// [`LibraryLink`] from the new book to `work` (the
    /// [`LibraryEbook::id`] it was fetched by). An empty `work` is refused
    /// before anything runs.
    ///
    /// The link is saved after the job has been marked succeeded, so a
    /// failure to save it leaves an extracted, unlinked book and a
    /// succeeded job; this returns the error rather than hiding it.
    ///
    /// # Errors
    /// See [`RunImportLibraryEbookError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::job::{Job, JobKind};
    /// use app::ports::extraction::{ExtractedBook, ExtractedChapter, ExtractionSource};
    /// use app::ports::jobs::JobRepository;
    /// use app::ports::persistence::LibraryEntryRepository;
    /// use app::ports::system::IdGenerator;
    /// use app::testing::{
    ///     FakeBookExtractor, InMemoryBookRepository, InMemoryJobRepository,
    ///     InMemoryLibraryEntryRepository, SequentialIds,
    /// };
    /// use app::use_cases::library_import::RunImportLibraryEbook;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let jobs = InMemoryJobRepository::default();
    /// let books = InMemoryBookRepository::default();
    /// let links = InMemoryLibraryEntryRepository::default();
    /// let ids = SequentialIds::default();
    /// let job_id = ids.new_job_id();
    /// jobs.save(&Job::new(job_id, JobKind::ExtractBook)).await?;
    /// let extractor = FakeBookExtractor::new(ExtractedBook {
    ///     title: "First Light".to_owned(),
    ///     author: "Jane Doe".to_owned(),
    ///     tags: Vec::new(),
    ///     chapters: vec![ExtractedChapter { title: None, body: "Once.".to_owned(), marks: Vec::new() }],
    /// });
    /// let source = ExtractionSource::Epub("/uploads/a/book.epub".to_owned());
    ///
    /// let book_id = RunImportLibraryEbook::new(&extractor, &books, &jobs, &ids, &links)
    ///     .run(job_id, source, "item-1")
    ///     .await?;
    ///
    /// let link = links.get_link(book_id).await?.unwrap();
    /// assert_eq!(link.work(), "item-1");
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        job: JobId,
        source: ExtractionSource,
        work: &str,
    ) -> Result<BookId, RunImportLibraryEbookError> {
        if work.trim().is_empty() {
            return Err(LibraryLinkError::EmptyWork.into());
        }
        let book = self.extract.run(job, source).await?;
        self.links.save_link(&LibraryLink::new(book, work)?).await?;
        Ok(book)
    }
}
