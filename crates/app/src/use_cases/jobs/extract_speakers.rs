//! `StartExtractSpeakers` / `RunExtractSpeakers`: dialogue attribution via
//! `SpeakerDetector`, persisted as an `Attribution`.

use domain::{
    attribution::{Attribution, AttributionError, ContentHash, DialogueSpan, SpeakerLabel},
    book::Book,
    ids::{BookId, JobId},
    job::{Job, JobError, JobKind},
};

use crate::ports::{
    extraction::{DetectedAttribution, SpeakerDetector, SpeakerDetectorError},
    jobs::{JobQueue, JobQueueError, JobRepository, JobRepositoryError, JobSubject},
    persistence::{
        AttributionRepository, AttributionRepositoryError, BookRepository, BookRepositoryError,
    },
    system::IdGenerator,
};

/// Errors returned by [`StartExtractSpeakers::run`].
#[derive(Debug, thiserror::Error)]
pub enum StartExtractSpeakersError {
    /// The job repository failed to persist the new job.
    #[error(transparent)]
    Jobs(#[from] JobRepositoryError),
    /// The queue failed to enqueue the detection.
    #[error(transparent)]
    Queue(#[from] JobQueueError),
}

/// Preflights, persists, and enqueues an `ExtractSpeakers` job.
pub struct StartExtractSpeakers<J, Q, I> {
    jobs: J,
    queue: Q,
    ids: I,
}

impl<J: JobRepository, Q: JobQueue, I: IdGenerator> StartExtractSpeakers<J, Q, I> {
    /// Creates the use case over `jobs`, `queue`, and `ids`.
    pub const fn new(jobs: J, queue: Q, ids: I) -> Self {
        Self { jobs, queue, ids }
    }

    /// Mints a new [`JobId`], persists a queued [`Job`] of kind
    /// [`JobKind::ExtractSpeakers`], and enqueues `book` for the worker to
    /// detect dialogue in. No pure preflight here either — same reasoning
    /// as `StartExtractBook`: nothing about `book` can be validated until
    /// detection is actually attempted (an unknown `book` id surfaces as a
    /// `RunExtractSpeakers` failure, not a `Start` one, since `Start` never
    /// touches `BookRepository`).
    ///
    /// # Errors
    /// See [`StartExtractSpeakersError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::BookId;
    /// use domain::job::{JobKind, JobState};
    /// use uuid::Uuid;
    /// use app::ports::jobs::{JobRepository, JobSubject};
    /// use app::testing::{InMemoryJobQueue, InMemoryJobRepository, SequentialIds};
    /// use app::use_cases::jobs::extract_speakers::StartExtractSpeakers;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let jobs = InMemoryJobRepository::default();
    /// let queue = InMemoryJobQueue::default();
    /// let ids = SequentialIds::default();
    /// let book = BookId::from_uuid(Uuid::nil());
    ///
    /// let job_id = StartExtractSpeakers::new(&jobs, &queue, &ids).run(book).await?;
    ///
    /// let job = jobs.get(job_id).await?.unwrap();
    /// assert_eq!(job.kind(), JobKind::ExtractSpeakers);
    /// assert_eq!(jobs.subject(job_id), Some(JobSubject::Book(book)));
    /// assert_eq!(job.state(), &JobState::Queued);
    /// assert_eq!(queue.extract_speakers_book(job_id), Some(book));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, book: BookId) -> Result<JobId, StartExtractSpeakersError> {
        let id = self.ids.new_job_id();
        let job = Job::new(id, JobKind::ExtractSpeakers);
        self.jobs.save_about(&job, JobSubject::Book(book)).await?;
        self.queue.enqueue_extract_speakers(id, book).await?;
        Ok(id)
    }
}

/// Errors returned by [`RunExtractSpeakers::run`].
#[derive(Debug, thiserror::Error)]
pub enum RunExtractSpeakersError {
    /// No job has the given id.
    #[error("no such job: {0}")]
    JobNotFound(JobId),
    /// No book has the given id.
    #[error("no such book: {0}")]
    BookNotFound(BookId),
    /// The job wasn't in a state `RunExtractSpeakers` could transition from.
    #[error(transparent)]
    Transition(#[from] JobError),
    /// The job repository failed to read or save the job.
    #[error(transparent)]
    Jobs(#[from] JobRepositoryError),
    /// The book repository failed to read the book.
    #[error(transparent)]
    Books(#[from] BookRepositoryError),
    /// The detector failed to analyze the book.
    #[error(transparent)]
    Detector(#[from] SpeakerDetectorError),
    /// The detected spans or content hash failed validation building the
    /// [`Attribution`].
    #[error(transparent)]
    Attribution(#[from] AttributionError),
    /// The attribution repository failed to save the result.
    #[error(transparent)]
    Attributions(#[from] AttributionRepositoryError),
}

/// Detects an already-extracted book's dialogue attribution and persists it.
pub struct RunExtractSpeakers<D, B, A, J> {
    detector: D,
    books: B,
    attributions: A,
    jobs: J,
}

impl<D: SpeakerDetector, B: BookRepository, A: AttributionRepository, J: JobRepository>
    RunExtractSpeakers<D, B, A, J>
{
    /// Creates the use case over `detector`, `books`, `attributions`, and
    /// `jobs`.
    pub const fn new(detector: D, books: B, attributions: A, jobs: J) -> Self {
        Self {
            detector,
            books,
            attributions,
            jobs,
        }
    }

    /// Runs the `job` previously queued by [`StartExtractSpeakers`]:
    /// detects `book`'s dialogue, builds and persists an [`Attribution`],
    /// and transitions `job` to `Succeeded` or `Failed` accordingly.
    ///
    /// Same shape as [`super::extract_book::RunExtractBook`]: one unit of
    /// work, no resumability or progress to report.
    ///
    /// # Errors
    /// See [`RunExtractSpeakersError`]. On any error after the job starts
    /// running, `job` is transitioned to `Failed` with the error's message
    /// before it's returned.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::ids::BookId;
    /// use domain::job::{Job, JobKind, JobState};
    /// use uuid::Uuid;
    /// use app::ports::extraction::{DetectedAttribution, DetectedSpan};
    /// use app::ports::jobs::JobRepository;
    /// use app::ports::persistence::{AttributionRepository, BookRepository};
    /// use app::ports::system::IdGenerator;
    /// use app::testing::{FakeSpeakerDetector, InMemoryAttributionRepository, InMemoryBookRepository, InMemoryJobRepository, SequentialIds};
    /// use app::use_cases::jobs::extract_speakers::RunExtractSpeakers;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let jobs = InMemoryJobRepository::default();
    /// let books = InMemoryBookRepository::default();
    /// let attributions = InMemoryAttributionRepository::default();
    /// let ids = SequentialIds::default();
    ///
    /// let book_id = ids.new_book_id();
    /// let dialogue = "Hello there.";
    /// let body = format!("Intro.\n\n{dialogue}");
    /// let start = body.find(dialogue).unwrap();
    /// books.seed(Book::new(book_id, "Title", "Author", BookSource::Epub, vec![Chapter::new(None, body)?])?);
    ///
    /// let job_id = ids.new_job_id();
    /// jobs.save(&Job::new(job_id, JobKind::ExtractSpeakers)).await?;
    ///
    /// let detector = FakeSpeakerDetector::new(DetectedAttribution {
    ///     content_hash: "hash-v1".to_owned(),
    ///     spans: vec![DetectedSpan {
    ///         chapter: domain::ids::ChapterIdx::new(0),
    ///         range: start..start + dialogue.len(),
    ///         label: "SHE".to_owned(),
    ///     }],
    /// });
    ///
    /// RunExtractSpeakers::new(&detector, &books, &attributions, &jobs)
    ///     .run(job_id, book_id)
    ///     .await?;
    ///
    /// let attribution = attributions.get(book_id).await?.unwrap();
    /// assert_eq!(attribution.spans().len(), 1);
    /// assert_eq!(jobs.get(job_id).await?.unwrap().state(), &JobState::Succeeded);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, job_id: JobId, book: BookId) -> Result<(), RunExtractSpeakersError> {
        let mut job = self
            .jobs
            .get(job_id)
            .await?
            .ok_or(RunExtractSpeakersError::JobNotFound(job_id))?;
        job.start()?;
        self.jobs.save(&job).await?;

        let result = self.detect_and_save(book).await;

        match &result {
            Ok(()) => job.succeed()?,
            Err(error) => job.fail(error.to_string())?,
        }
        self.jobs.save(&job).await?;

        result
    }

    async fn detect_and_save(&self, book_id: BookId) -> Result<(), RunExtractSpeakersError> {
        let book = self
            .books
            .get(book_id)
            .await?
            .ok_or(RunExtractSpeakersError::BookNotFound(book_id))?;
        let detected = self.detector.detect(&book).await?;
        let attribution = attribution_from_detection(&book, detected)?;

        self.attributions.save(&attribution).await?;
        Ok(())
    }
}

/// Validates a detector's raw output into an [`Attribution`] of `book`.
pub(crate) fn attribution_from_detection(
    book: &Book,
    detected: DetectedAttribution,
) -> Result<Attribution, AttributionError> {
    let spans = detected
        .spans
        .into_iter()
        .map(|span| {
            Ok(DialogueSpan {
                chapter: span.chapter,
                range: span.range,
                label: SpeakerLabel::parse(&span.label)?,
            })
        })
        .collect::<Result<Vec<_>, AttributionError>>()?;
    let content_hash = ContentHash::new(detected.content_hash)?;
    Attribution::new(book.id(), book.chapters(), content_hash, spans)
}

#[cfg(test)]
mod tests {
    use domain::{
        book::{Book, BookSource, Chapter},
        ids::{BookId, JobId},
        job::{Job, JobKind, JobState},
    };
    use uuid::Uuid;

    use super::{RunExtractSpeakers, RunExtractSpeakersError};
    use crate::{
        ports::{extraction::DetectedAttribution, jobs::JobRepository},
        testing::{
            FakeSpeakerDetector, InMemoryAttributionRepository, InMemoryBookRepository,
            InMemoryJobRepository,
        },
    };

    fn empty_detection() -> DetectedAttribution {
        DetectedAttribution {
            content_hash: "hash-v1".to_owned(),
            spans: vec![],
        }
    }

    #[tokio::test]
    async fn run_extract_speakers_job_not_found() {
        let detector = FakeSpeakerDetector::new(empty_detection());
        let books = InMemoryBookRepository::default();
        let attributions = InMemoryAttributionRepository::default();
        let jobs = InMemoryJobRepository::default();
        let missing = JobId::from_uuid(Uuid::nil());

        let err = RunExtractSpeakers::new(&detector, &books, &attributions, &jobs)
            .run(missing, BookId::from_uuid(Uuid::nil()))
            .await
            .unwrap_err();
        assert!(matches!(err, RunExtractSpeakersError::JobNotFound(id) if id == missing));
    }

    #[tokio::test]
    async fn run_extract_speakers_fails_the_job_when_book_is_missing() {
        let detector = FakeSpeakerDetector::new(empty_detection());
        let books = InMemoryBookRepository::default();
        let attributions = InMemoryAttributionRepository::default();
        let jobs = InMemoryJobRepository::default();
        let job_id = JobId::from_uuid(Uuid::nil());
        jobs.save(&Job::new(job_id, JobKind::ExtractSpeakers))
            .await
            .unwrap();
        let missing_book = BookId::from_uuid(Uuid::nil());

        let err = RunExtractSpeakers::new(&detector, &books, &attributions, &jobs)
            .run(job_id, missing_book)
            .await
            .unwrap_err();
        assert!(matches!(err, RunExtractSpeakersError::BookNotFound(id) if id == missing_book));
        assert!(matches!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            JobState::Failed { .. }
        ));
    }

    #[tokio::test]
    async fn run_extract_speakers_fails_the_job_on_invalid_label() {
        let detector = FakeSpeakerDetector::new(DetectedAttribution {
            content_hash: "hash-v1".to_owned(),
            spans: vec![crate::ports::extraction::DetectedSpan {
                chapter: domain::ids::ChapterIdx::new(0),
                range: 0..1,
                label: "   ".to_owned(),
            }],
        });
        let books = InMemoryBookRepository::default();
        let attributions = InMemoryAttributionRepository::default();
        let jobs = InMemoryJobRepository::default();
        let job_id = JobId::from_uuid(Uuid::nil());
        jobs.save(&Job::new(job_id, JobKind::ExtractSpeakers))
            .await
            .unwrap();
        let book_id = BookId::from_uuid(Uuid::nil());
        books.seed(
            Book::new(
                book_id,
                "Title",
                "Author",
                BookSource::Epub,
                vec![Chapter::new(None, "x".to_owned()).unwrap()],
            )
            .unwrap(),
        );

        let err = RunExtractSpeakers::new(&detector, &books, &attributions, &jobs)
            .run(job_id, book_id)
            .await
            .unwrap_err();
        assert!(matches!(err, RunExtractSpeakersError::Attribution(_)));
    }
}
