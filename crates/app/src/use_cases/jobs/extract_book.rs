//! `StartExtractBook` / `RunExtractBook`: text out of a book's source via
//! `BookExtractor`, persisted as a `Book`.

use domain::{
    book::{Book, BookError, Chapter, ChapterError},
    ids::{BookId, JobId},
    job::{Job, JobError, JobKind},
    markup::{Marks, MarkupError},
    text::{canonicalize, canonicalize_marked},
};

use crate::ports::{
    extraction::{BookExtractor, BookExtractorError, ExtractedChapter, ExtractionSource},
    jobs::{JobQueue, JobQueueError, JobRepository, JobRepositoryError, JobSubject},
    persistence::{BookRepository, BookRepositoryError},
    system::IdGenerator,
};

/// Errors returned by [`StartExtractBook::run`].
#[derive(Debug, thiserror::Error)]
pub enum StartExtractBookError {
    /// The job repository failed to persist the new job.
    #[error(transparent)]
    Jobs(#[from] JobRepositoryError),
    /// The queue failed to enqueue the extraction.
    #[error(transparent)]
    Queue(#[from] JobQueueError),
}

/// Preflights, persists, and enqueues an `ExtractBook` job.
pub struct StartExtractBook<J, Q, I> {
    jobs: J,
    queue: Q,
    ids: I,
}

impl<J: JobRepository, Q: JobQueue, I: IdGenerator> StartExtractBook<J, Q, I> {
    /// Creates the use case over `jobs`, `queue`, and `ids`.
    pub const fn new(jobs: J, queue: Q, ids: I) -> Self {
        Self { jobs, queue, ids }
    }

    /// Mints a new [`JobId`], persists a queued [`domain::job::Job`] of kind
    /// [`domain::job::JobKind::ExtractBook`], and enqueues `source` for the
    /// worker to extract. There's no pure preflight to run here (unlike
    /// `GenerateAudiobook`'s `plan_generation`) — nothing about `source` can
    /// be validated until extraction is actually attempted.
    ///
    /// # Errors
    /// See [`StartExtractBookError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::job::{JobKind, JobState};
    /// use app::ports::jobs::JobRepository;
    /// use app::ports::extraction::ExtractionSource;
    /// use app::testing::{InMemoryJobQueue, InMemoryJobRepository, SequentialIds};
    /// use app::use_cases::jobs::extract_book::StartExtractBook;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let jobs = InMemoryJobRepository::default();
    /// let queue = InMemoryJobQueue::default();
    /// let ids = SequentialIds::default();
    /// let source = ExtractionSource::Epub("/books/dune.epub".to_owned());
    ///
    /// let job_id = StartExtractBook::new(&jobs, &queue, &ids).run(source.clone()).await?;
    ///
    /// let job = jobs.get(job_id).await?.unwrap();
    /// assert_eq!(job.kind(), JobKind::ExtractBook);
    /// assert_eq!(job.state(), &JobState::Queued);
    /// assert_eq!(queue.extract_book_source(job_id), Some(source));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, source: ExtractionSource) -> Result<JobId, StartExtractBookError> {
        let id = self.ids.new_job_id();
        let job = Job::new(id, JobKind::ExtractBook);
        self.jobs.save(&job).await?;
        self.queue.enqueue_extract_book(id, source).await?;
        Ok(id)
    }
}

/// Errors returned by [`RunExtractBook::run`].
#[derive(Debug, thiserror::Error)]
pub enum RunExtractBookError {
    /// No job has the given id.
    #[error("no such job: {0}")]
    JobNotFound(JobId),
    /// The job wasn't in a state `RunExtractBook` could transition from.
    #[error(transparent)]
    Transition(#[from] JobError),
    /// The job repository failed to read or save the job.
    #[error(transparent)]
    Jobs(#[from] JobRepositoryError),
    /// The extractor failed to read or parse the source.
    #[error(transparent)]
    Extractor(#[from] BookExtractorError),
    /// An extracted chapter failed [`Chapter::new`]'s validation.
    #[error(transparent)]
    Chapter(#[from] ChapterError),
    /// An extracted chapter's formatting spans were invalid.
    #[error(transparent)]
    Markup(#[from] MarkupError),
    /// The extracted book failed [`Book::new`]'s validation.
    #[error(transparent)]
    Book(#[from] BookError),
    /// The book repository failed to save the extracted book.
    #[error(transparent)]
    Books(#[from] BookRepositoryError),
}

/// Extracts a book's text from its source and persists it.
pub struct RunExtractBook<E, B, J, I> {
    extractor: E,
    books: B,
    jobs: J,
    ids: I,
}

impl<E: BookExtractor, B: BookRepository, J: JobRepository, I: IdGenerator>
    RunExtractBook<E, B, J, I>
{
    /// Creates the use case over `extractor`, `books`, `jobs`, and `ids`.
    pub const fn new(extractor: E, books: B, jobs: J, ids: I) -> Self {
        Self {
            extractor,
            books,
            jobs,
            ids,
        }
    }

    /// Runs the `job` previously queued by [`StartExtractBook`]: extracts
    /// `source`, persists the resulting [`Book`], and transitions `job` to
    /// `Succeeded` or `Failed` accordingly.
    ///
    /// There's only one unit of work here (unlike `GenerateAudiobook`'s
    /// per-segment resumability), so a retry just starts over — there's no
    /// partial progress to resume, and no [`domain::job::Progress`] worth
    /// reporting beyond queued/running/finished.
    ///
    /// # Errors
    /// See [`RunExtractBookError`]. On any error after the job starts
    /// running, `job` is transitioned to `Failed` with the error's message
    /// before it's returned.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::job::{Job, JobKind, JobState};
    /// use app::ports::extraction::{ExtractedBook, ExtractedChapter, ExtractionSource};
    /// use app::ports::jobs::{JobRepository, JobSubject};
    /// use app::ports::persistence::BookRepository;
    /// use app::ports::system::IdGenerator;
    /// use app::testing::{FakeBookExtractor, InMemoryBookRepository, InMemoryJobRepository, SequentialIds};
    /// use app::use_cases::jobs::extract_book::RunExtractBook;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let jobs = InMemoryJobRepository::default();
    /// let books = InMemoryBookRepository::default();
    /// let ids = SequentialIds::default();
    /// let job_id = ids.new_job_id();
    /// jobs.save(&Job::new(job_id, JobKind::ExtractBook)).await?;
    ///
    /// let extractor = FakeBookExtractor::new(ExtractedBook {
    ///     title: "Dune".to_owned(),
    ///     author: "Frank Herbert".to_owned(),
    ///     tags: vec!["Dune Series".to_owned()],
    ///     chapters: vec![ExtractedChapter { title: Some("Chapter 1".to_owned()), body: "It began...".to_owned(), marks: Vec::new() }],
    /// });
    ///
    /// let book_id = RunExtractBook::new(&extractor, &books, &jobs, &ids)
    ///     .run(job_id, ExtractionSource::Epub("/books/dune.epub".to_owned()))
    ///     .await?;
    ///
    /// let book = books.get(book_id).await?.unwrap();
    /// assert_eq!(book.title(), "Dune");
    /// // What the source files the book under becomes its first tags.
    /// assert_eq!(book.tags(), ["Dune Series"]);
    /// assert_eq!(jobs.get(job_id).await?.unwrap().state(), &JobState::Succeeded);
    /// assert_eq!(jobs.subject(job_id), Some(JobSubject::Book(book_id)));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        job_id: JobId,
        source: ExtractionSource,
    ) -> Result<BookId, RunExtractBookError> {
        let mut job = self
            .jobs
            .get(job_id)
            .await?
            .ok_or(RunExtractBookError::JobNotFound(job_id))?;
        job.start()?;
        self.jobs.save(&job).await?;

        let result = self.extract_and_save(&source).await;

        match &result {
            Ok(book) => {
                job.succeed()?;
                // The job had no book to be about until now.
                self.jobs.save_about(&job, JobSubject::Book(*book)).await?;
            }
            Err(error) => {
                job.fail(error.to_string())?;
                self.jobs.save(&job).await?;
            }
        }

        result
    }

    async fn extract_and_save(
        &self,
        source: &ExtractionSource,
    ) -> Result<BookId, RunExtractBookError> {
        let extracted = self.extractor.extract(source).await?;
        // Canonicalize every extracted chapter's "smart" typography into
        // plain ASCII before anything downstream (pronunciation dict
        // matching, segmentation) sees it — see `domain::text::canonicalize`.
        // Applied once, here, so it covers every `BookExtractor` source
        // uniformly rather than relying on each adapter to do it itself.
        let chapters = canonical_chapters::<RunExtractBookError>(extracted.chapters)?;

        let id = self.ids.new_book_id();
        let mut book = Book::new(
            id,
            &canonicalize(&extracted.title),
            &canonicalize(&extracted.author),
            source.book_source(),
            chapters,
        )?;
        book.set_tags(extracted.tags.iter().map(|tag| canonicalize(tag)));
        self.books.save(&book).await?;
        Ok(id)
    }
}

/// Turns extracted chapters into validated [`Chapter`]s, canonicalizing each
/// one's title and text (and moving its formatting spans with the text).
/// Generic over the error so each caller reports a bad span as it always has.
pub(crate) fn canonical_chapters<E>(extracted: Vec<ExtractedChapter>) -> Result<Vec<Chapter>, E>
where
    E: From<MarkupError> + From<ChapterError>,
{
    extracted
        .into_iter()
        .map(|chapter| {
            let title = chapter.title.as_deref().map(canonicalize);
            let marks = Marks::new(chapter.marks)?;
            marks.fits(&chapter.body)?;
            let (body, marks) = canonicalize_marked(&chapter.body, &marks);
            Ok(Chapter::with_marks(title.as_deref(), body, marks)?)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use domain::{
        ids::JobId,
        job::{Job, JobKind},
        markup::{StyleSpan, TextStyle},
    };
    use uuid::Uuid;

    use super::{RunExtractBook, RunExtractBookError};
    use crate::{
        ports::{
            extraction::{ExtractedBook, ExtractionSource},
            jobs::JobRepository,
            persistence::BookRepository,
            system::IdGenerator,
        },
        testing::{
            FakeBookExtractor, InMemoryBookRepository, InMemoryJobRepository, SequentialIds,
        },
    };

    fn empty_extracted() -> ExtractedBook {
        ExtractedBook {
            title: "Title".to_owned(),
            author: "Author".to_owned(),
            tags: Vec::new(),
            chapters: vec![],
        }
    }

    #[tokio::test]
    async fn run_extract_book_not_found() {
        let extractor = FakeBookExtractor::new(empty_extracted());
        let books = InMemoryBookRepository::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();
        let missing = JobId::from_uuid(Uuid::nil());

        let err = RunExtractBook::new(&extractor, &books, &jobs, &ids)
            .run(missing, ExtractionSource::Epub("x".to_owned()))
            .await
            .unwrap_err();
        assert!(matches!(err, RunExtractBookError::JobNotFound(id) if id == missing));
    }

    #[tokio::test]
    async fn run_extract_book_fails_the_job_on_extractor_error() {
        let extractor = FakeBookExtractor::new(empty_extracted());
        extractor.fail_next();
        let books = InMemoryBookRepository::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();
        let job_id = ids.new_job_id();
        jobs.save(&Job::new(job_id, JobKind::ExtractBook))
            .await
            .unwrap();

        let err = RunExtractBook::new(&extractor, &books, &jobs, &ids)
            .run(job_id, ExtractionSource::Epub("x".to_owned()))
            .await
            .unwrap_err();
        assert!(matches!(err, RunExtractBookError::Extractor(_)));

        let job = jobs.get(job_id).await.unwrap().unwrap();
        assert!(matches!(job.state(), domain::job::JobState::Failed { .. }));
    }

    #[tokio::test]
    async fn run_extract_book_canonicalizes_smart_typography() {
        let extractor = FakeBookExtractor::new(ExtractedBook {
            title: "Caf\u{00e9}, a Novel".to_owned(),
            author: "Author".to_owned(),
            tags: Vec::new(),
            chapters: vec![crate::ports::extraction::ExtractedChapter {
                title: Some("Chapter \u{2014} One".to_owned()),
                body: "\u{201C}It\u{2019}s true\u{2026}\u{201D} she said.".to_owned(),
                marks: vec![StyleSpan {
                    range: 3..9,
                    style: TextStyle::Italic,
                }],
            }],
        });
        let books = InMemoryBookRepository::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();
        let job_id = ids.new_job_id();
        jobs.save(&Job::new(job_id, JobKind::ExtractBook))
            .await
            .unwrap();

        let book_id = RunExtractBook::new(&extractor, &books, &jobs, &ids)
            .run(job_id, ExtractionSource::Epub("x".to_owned()))
            .await
            .unwrap();

        let book = books.get(book_id).await.unwrap().unwrap();
        assert_eq!(book.chapters()[0].title(), Some("Chapter - One"));
        assert_eq!(book.chapters()[0].body(), "\"It's true...\" she said.");
        assert_eq!(
            book.chapters()[0].marks().spans(),
            [StyleSpan {
                range: 1..5,
                style: TextStyle::Italic
            }]
        );
        assert_eq!(&book.chapters()[0].body()[1..5], "It's");
    }

    #[tokio::test]
    async fn run_extract_book_fails_the_job_on_an_out_of_bounds_mark() {
        let extractor = FakeBookExtractor::new(ExtractedBook {
            title: "Title".to_owned(),
            author: "Author".to_owned(),
            tags: Vec::new(),
            chapters: vec![crate::ports::extraction::ExtractedChapter {
                title: None,
                body: "short".to_owned(),
                marks: vec![StyleSpan {
                    range: 0..99,
                    style: TextStyle::Bold,
                }],
            }],
        });
        let books = InMemoryBookRepository::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();
        let job_id = ids.new_job_id();
        jobs.save(&Job::new(job_id, JobKind::ExtractBook))
            .await
            .unwrap();

        let err = RunExtractBook::new(&extractor, &books, &jobs, &ids)
            .run(job_id, ExtractionSource::Epub("x".to_owned()))
            .await
            .unwrap_err();
        assert!(matches!(err, RunExtractBookError::Markup(_)));

        let job = jobs.get(job_id).await.unwrap().unwrap();
        assert!(matches!(job.state(), domain::job::JobState::Failed { .. }));
    }

    #[tokio::test]
    async fn run_extract_book_fails_the_job_when_the_book_has_no_chapters() {
        let extractor = FakeBookExtractor::new(empty_extracted());
        let books = InMemoryBookRepository::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();
        let job_id = ids.new_job_id();
        jobs.save(&Job::new(job_id, JobKind::ExtractBook))
            .await
            .unwrap();

        let err = RunExtractBook::new(&extractor, &books, &jobs, &ids)
            .run(job_id, ExtractionSource::Epub("x".to_owned()))
            .await
            .unwrap_err();
        assert!(matches!(err, RunExtractBookError::Book(_)));

        let job = jobs.get(job_id).await.unwrap().unwrap();
        assert!(matches!(job.state(), domain::job::JobState::Failed { .. }));
    }
}
