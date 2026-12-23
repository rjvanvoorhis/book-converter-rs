//! `StartUpdateBook` / `RunUpdateBook`: re-imports an updated copy of a book's
//! source and lines its chapters up with the book's existing ones.
//!
//! The matching rule lives in [`domain::book::diff_chapters`]. Chapters that
//! line up are **kept exactly as they are** in the book (title, text, marks),
//! so a chapter rename, or the text its audio was narrated from, is never
//! overwritten by the new source. The book's title and author stay as they
//! are too. Old chapters after the last one that lines up are dropped, and
//! the new source's chapters after it are added. An earlier chapter whose
//! text differs in the new source is only *reported*: audio already in a
//! finished m4b is final.
//!
//! Applying an update removes the dropped chapters' segments from every
//! transcript of the book (deleting their clips if the segments weren't
//! sealed yet, and pruning their review entries), which can't be undone.
//! Because a book's chapters change in place, an attribution left over from
//! before the update could index the wrong bodies, so a book that has one gets
//! speaker detection re-run before anything is saved. A dry run reports what
//! would happen and saves nothing.

use domain::{
    attribution::AttributionError,
    book::{BookError, Chapter, ChapterError, diff_chapters},
    ids::{BookId, ChapterIdx, JobId},
    job::{Job, JobError, JobKind},
    markup::MarkupError,
    review::Review,
    transcript::TranscriptError,
};

use super::{extract_book::canonical_chapters, extract_speakers::attribution_from_detection};
use crate::ports::{
    extraction::{
        BookExtractor, BookExtractorError, ExtractionSource, SpeakerDetector, SpeakerDetectorError,
    },
    jobs::{JobQueue, JobQueueError, JobRepository, JobRepositoryError, JobSubject},
    media::ClipStore,
    persistence::{
        AttributionRepository, AttributionRepositoryError, BookRepository, BookRepositoryError,
        ReviewRepository, ReviewRepositoryError, TranscriptRepository, TranscriptRepositoryError,
    },
    system::IdGenerator,
};

/// One chapter named in a [`BookUpdateReport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterSummary {
    /// Its position in the book: after the update for `edited` and `added`,
    /// before it for `dropped`.
    pub index: ChapterIdx,
    /// Its title, if it has one.
    pub title: Option<String>,
}

/// What an update changes, for the user to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookUpdateReport {
    /// The book that was (or would be) updated.
    pub book: BookId,
    /// `false` for a dry run: nothing was saved.
    pub applied: bool,
    /// How many leading chapters stay as they are.
    pub kept: usize,
    /// Kept chapters that differ from the new source (titles as the book has
    /// them).
    pub edited: Vec<ChapterSummary>,
    /// Old chapters after the kept ones; their segments leave every
    /// transcript.
    pub dropped: Vec<ChapterSummary>,
    /// New chapters placed after the kept ones.
    pub added: Vec<ChapterSummary>,
    /// How many of the book's transcripts lose segments (counted in a dry
    /// run too).
    pub transcripts_trimmed: usize,
}

/// Errors returned by [`StartUpdateBook::run`].
#[derive(Debug, thiserror::Error)]
pub enum StartUpdateBookError {
    /// No book has the given id.
    #[error("no such book: {0}")]
    BookNotFound(BookId),
    /// The book repository failed to read the book.
    #[error(transparent)]
    Books(#[from] BookRepositoryError),
    /// The job repository failed to persist the new job.
    #[error(transparent)]
    Jobs(#[from] JobRepositoryError),
    /// The queue failed to enqueue the update.
    #[error(transparent)]
    Queue(#[from] JobQueueError),
}

/// Preflights, persists, and enqueues an `UpdateBook` job.
pub struct StartUpdateBook<B, J, Q, I> {
    books: B,
    jobs: J,
    queue: Q,
    ids: I,
}

impl<B: BookRepository, J: JobRepository, Q: JobQueue, I: IdGenerator> StartUpdateBook<B, J, Q, I> {
    /// Creates the use case over `books`, `jobs`, `queue`, and `ids`.
    pub const fn new(books: B, jobs: J, queue: Q, ids: I) -> Self {
        Self {
            books,
            jobs,
            queue,
            ids,
        }
    }

    /// Checks that `book` exists, then mints a [`JobId`], persists a queued
    /// [`Job`] of kind [`JobKind::UpdateBook`], and enqueues `book`,
    /// `source` and `dry_run` for the worker. Nothing is persisted if the
    /// book doesn't exist.
    ///
    /// # Errors
    /// See [`StartUpdateBookError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::job::{JobKind, JobState};
    /// use app::ports::extraction::ExtractionSource;
    /// use app::ports::jobs::{JobRepository, JobSubject};
    /// use app::ports::system::IdGenerator;
    /// use app::testing::{InMemoryBookRepository, InMemoryJobQueue, InMemoryJobRepository, SequentialIds};
    /// use app::use_cases::jobs::update_book::StartUpdateBook;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let books = InMemoryBookRepository::default();
    /// let jobs = InMemoryJobRepository::default();
    /// let queue = InMemoryJobQueue::default();
    /// let ids = SequentialIds::default();
    ///
    /// let book = ids.new_book_id();
    /// books.seed(Book::new(book, "Title", "Author", BookSource::Epub, vec![Chapter::new(None, "Body.".to_owned())?])?);
    /// let source = ExtractionSource::Epub("/books/new.epub".to_owned());
    ///
    /// let job_id = StartUpdateBook::new(&books, &jobs, &queue, &ids)
    ///     .run(book, source.clone(), true)
    ///     .await?;
    ///
    /// let job = jobs.get(job_id).await?.unwrap();
    /// assert_eq!(job.kind(), JobKind::UpdateBook);
    /// assert_eq!(jobs.subject(job_id), Some(JobSubject::Book(book)));
    /// assert_eq!(job.state(), &JobState::Queued);
    /// assert_eq!(queue.update_book_params(job_id), Some((book, source, true)));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        book: BookId,
        source: ExtractionSource,
        dry_run: bool,
    ) -> Result<JobId, StartUpdateBookError> {
        if self.books.get(book).await?.is_none() {
            return Err(StartUpdateBookError::BookNotFound(book));
        }
        let id = self.ids.new_job_id();
        let job = Job::new(id, JobKind::UpdateBook);
        self.jobs.save_about(&job, JobSubject::Book(book)).await?;
        self.queue
            .enqueue_update_book(id, book, source, dry_run)
            .await?;
        Ok(id)
    }
}

/// Errors returned by [`RunUpdateBook::run`].
#[derive(Debug, thiserror::Error)]
pub enum RunUpdateBookError {
    /// No job has the given id.
    #[error("no such job: {0}")]
    JobNotFound(JobId),
    /// No book has the given id.
    #[error("no such book: {0}")]
    BookNotFound(BookId),
    /// The new source lines up with none of the book's leading chapters.
    #[error(
        "the new source shares no leading chapter with book {0}; extract it as a new book instead"
    )]
    NothingInCommon(BookId),
    /// The job wasn't in a state `RunUpdateBook` could transition from.
    #[error(transparent)]
    Transition(#[from] JobError),
    /// The job repository failed to read or save the job.
    #[error(transparent)]
    Jobs(#[from] JobRepositoryError),
    /// The extractor failed to read or parse the source.
    #[error(transparent)]
    Extractor(#[from] BookExtractorError),
    /// The speaker detector failed.
    #[error(transparent)]
    Detector(#[from] SpeakerDetectorError),
    /// An extracted chapter failed validation.
    #[error(transparent)]
    Chapter(#[from] ChapterError),
    /// An extracted chapter's formatting spans were invalid.
    #[error(transparent)]
    Markup(#[from] MarkupError),
    /// The updated book failed validation.
    #[error(transparent)]
    Book(#[from] BookError),
    /// The re-detected attribution failed validation.
    #[error(transparent)]
    Attribution(#[from] AttributionError),
    /// A transcript couldn't be trimmed.
    #[error(transparent)]
    Transcript(#[from] TranscriptError),
    /// The book repository failed.
    #[error(transparent)]
    Books(#[from] BookRepositoryError),
    /// The transcript repository failed.
    #[error(transparent)]
    Transcripts(#[from] TranscriptRepositoryError),
    /// The review repository failed.
    #[error(transparent)]
    Reviews(#[from] ReviewRepositoryError),
    /// The attribution repository failed.
    #[error(transparent)]
    Attributions(#[from] AttributionRepositoryError),
}

/// Re-imports a book's source and brings the book and its transcripts in
/// line with it.
pub struct RunUpdateBook<E, B, T, V, A, D, L, J> {
    extractor: E,
    books: B,
    transcripts: T,
    reviews: V,
    attributions: A,
    detector: D,
    clips: L,
    jobs: J,
}

fn chapter_idx(index: usize) -> ChapterIdx {
    ChapterIdx::new(u32::try_from(index).expect("a book has far fewer than u32::MAX chapters"))
}

fn summary(index: usize, chapter: &Chapter) -> ChapterSummary {
    ChapterSummary {
        index: chapter_idx(index),
        title: chapter.title().map(ToOwned::to_owned),
    }
}

impl<E, B, T, V, A, D, L, J> RunUpdateBook<E, B, T, V, A, D, L, J>
where
    E: BookExtractor,
    B: BookRepository,
    T: TranscriptRepository,
    V: ReviewRepository,
    A: AttributionRepository,
    D: SpeakerDetector,
    L: ClipStore,
    J: JobRepository,
{
    /// Creates the use case over every port an update touches.
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        extractor: E,
        books: B,
        transcripts: T,
        reviews: V,
        attributions: A,
        detector: D,
        clips: L,
        jobs: J,
    ) -> Self {
        Self {
            extractor,
            books,
            transcripts,
            reviews,
            attributions,
            detector,
            clips,
            jobs,
        }
    }

    /// Runs the `job` previously queued by [`StartUpdateBook`]: extracts
    /// `source`, lines it up against `book`'s chapters, and unless `dry_run`
    /// applies the result. Returns a report of what changed (or, for a dry
    /// run, would).
    ///
    /// # Errors
    /// See [`RunUpdateBookError`]. On any error after the job starts
    /// running, `job` is transitioned to `Failed` with the error's message
    /// before it's returned.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::duration::Millis;
    /// use domain::ids::{ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
    /// use domain::job::{Job, JobKind, JobState};
    /// use domain::markup::Marks;
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use app::ports::extraction::{DetectedAttribution, ExtractedBook, ExtractedChapter, ExtractionSource};
    /// use app::ports::jobs::JobRepository;
    /// use app::ports::persistence::{BookRepository, TranscriptRepository};
    /// use app::ports::system::IdGenerator;
    /// use app::testing::{
    ///     FakeBookExtractor, FakeSpeakerDetector, InMemoryAttributionRepository,
    ///     InMemoryBookRepository, InMemoryClipStore, InMemoryJobRepository,
    ///     InMemoryReviewRepository, InMemoryTranscriptRepository, SequentialIds,
    /// };
    /// use app::use_cases::jobs::update_book::RunUpdateBook;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let books = InMemoryBookRepository::default();
    /// let transcripts = InMemoryTranscriptRepository::default();
    /// let jobs = InMemoryJobRepository::default();
    /// let ids = SequentialIds::default();
    ///
    /// // A book of [Title page, Chapter 1, Notes], narrated and finalized.
    /// let book_id = ids.new_book_id();
    /// books.seed(Book::new(
    ///     book_id,
    ///     "Title",
    ///     "Author",
    ///     BookSource::Epub,
    ///     vec![
    ///         Chapter::new(Some("Title page"), "Front.".to_owned())?,
    ///         Chapter::new(Some("Chapter 1"), "Old body.".to_owned())?,
    ///         Chapter::new(Some("Notes"), "Notes.".to_owned())?,
    ///     ],
    /// )?);
    /// let segment = |id: u32| Segment {
    ///     id: SegmentId::new(id),
    ///     chapter: ChapterIdx::new(id),
    ///     speaker: SpeakerRef::Narrator,
    ///     text: "Text.".to_owned(),
    ///     marks: Marks::none(),
    ///     spoken: None,
    ///     render: Rendered {
    ///         voice: VoiceId::parse("en-US-Jenny").unwrap(),
    ///         utterance: Utterance::plain("Text."),
    ///         clip: ClipRef::from_uuid(uuid::Uuid::nil()),
    ///         duration: Millis::new(1000),
    ///     },
    /// };
    /// let transcript_id = ids.new_transcript_id();
    /// let mut transcript = Transcript::new(
    ///     transcript_id,
    ///     book_id,
    ///     EngineId::parse("azure-tts")?,
    ///     vec![],
    ///     vec![segment(0), segment(1), segment(2)],
    /// )?;
    /// transcript.mark_finalized();
    /// transcripts.seed(transcript);
    ///
    /// // The story was updated: a different front page and chapter 1 text,
    /// // a new chapter 2, and no notes.
    /// let chapter = |title: &str, body: &str| ExtractedChapter {
    ///     title: Some(title.to_owned()),
    ///     body: body.to_owned(),
    ///     marks: Vec::new(),
    /// };
    /// let extractor = FakeBookExtractor::new(ExtractedBook {
    ///     title: "Title".to_owned(),
    ///     author: "Author".to_owned(),
    ///     tags: Vec::new(),
    ///     chapters: vec![
    ///         chapter("Summary", "A summary."),
    ///         chapter("Chapter 1", "New body."),
    ///         chapter("Chapter 2", "Two."),
    ///     ],
    /// });
    /// let detector = FakeSpeakerDetector::new(DetectedAttribution { content_hash: "h".to_owned(), spans: vec![] });
    ///
    /// let job_id = ids.new_job_id();
    /// jobs.save(&Job::new(job_id, JobKind::UpdateBook)).await?;
    /// let reviews = InMemoryReviewRepository::default();
    /// let attributions = InMemoryAttributionRepository::default();
    /// let clips = InMemoryClipStore::default();
    /// let report = RunUpdateBook::new(&extractor, &books, &transcripts, &reviews, &attributions, &detector, &clips, &jobs)
    ///     .run(job_id, book_id, ExtractionSource::Epub("/books/new.epub".to_owned()), false)
    ///     .await?;
    ///
    /// assert!(report.applied);
    /// assert_eq!(report.kept, 2);
    /// let titles = |list: &[app::use_cases::jobs::update_book::ChapterSummary]| {
    ///     list.iter().map(|c| c.title.clone().unwrap()).collect::<Vec<_>>()
    /// };
    /// assert_eq!(titles(&report.edited), ["Chapter 1"]);
    /// assert_eq!(titles(&report.dropped), ["Notes"]);
    /// assert_eq!(titles(&report.added), ["Chapter 2"]);
    /// assert_eq!(report.transcripts_trimmed, 1);
    ///
    /// // Kept chapters are untouched; the book gained the new chapter.
    /// let book = books.get(book_id).await?.unwrap();
    /// assert_eq!(book.chapters().len(), 3);
    /// assert_eq!(book.chapters()[0].title(), Some("Title page"));
    /// assert_eq!(book.chapters()[1].body(), "Old body.");
    /// assert_eq!(book.chapters()[2].title(), Some("Chapter 2"));
    ///
    /// // The transcript lost the dropped chapter's segment, and is still sealed.
    /// let transcript = transcripts.get(transcript_id).await?.unwrap();
    /// assert_eq!(transcript.segments().len(), 2);
    /// assert!(transcript.is_finalized());
    /// assert_eq!(jobs.get(job_id).await?.unwrap().state(), &JobState::Succeeded);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        job_id: JobId,
        book: BookId,
        source: ExtractionSource,
        dry_run: bool,
    ) -> Result<BookUpdateReport, RunUpdateBookError> {
        let mut job = self
            .jobs
            .get(job_id)
            .await?
            .ok_or(RunUpdateBookError::JobNotFound(job_id))?;
        job.start()?;
        self.jobs.save(&job).await?;

        let result = self.update(book, &source, dry_run).await;

        match &result {
            Ok(_) => job.succeed()?,
            Err(error) => job.fail(error.to_string())?,
        }
        self.jobs.save(&job).await?;

        result
    }

    /// The work of [`Self::run`]. The order of the saves is what keeps a
    /// crash from leaving a transcript pointing at text the book no longer
    /// has: everything that can fail without saving anything comes first,
    /// transcripts are trimmed next, and the book itself is saved last.
    async fn update(
        &self,
        book_id: BookId,
        source: &ExtractionSource,
        dry_run: bool,
    ) -> Result<BookUpdateReport, RunUpdateBookError> {
        let old = self
            .books
            .get(book_id)
            .await?
            .ok_or(RunUpdateBookError::BookNotFound(book_id))?;
        let extracted = self.extractor.extract(source).await?;
        let mut chapters = canonical_chapters::<RunUpdateBookError>(extracted.chapters)?;

        let diff = diff_chapters(old.chapters(), &chapters)
            .ok_or(RunUpdateBookError::NothingInCommon(book_id))?;
        let added = chapters.split_off(diff.added_from);
        let kept = chapter_idx(diff.kept);

        let found = self.transcripts.find_by_book(book_id).await?;
        let report = BookUpdateReport {
            book: book_id,
            applied: !dry_run,
            kept: diff.kept,
            edited: diff
                .edited
                .iter()
                .map(|&i| summary(i, &old.chapters()[i]))
                .collect(),
            dropped: old.chapters()[diff.kept..]
                .iter()
                .enumerate()
                .map(|(n, chapter)| summary(diff.kept + n, chapter))
                .collect(),
            added: added
                .iter()
                .enumerate()
                .map(|(n, chapter)| summary(diff.kept + n, chapter))
                .collect(),
            transcripts_trimmed: found
                .iter()
                .filter(|t| t.segments().iter().any(|s| s.chapter >= kept))
                .count(),
        };

        if dry_run || (report.dropped.is_empty() && report.added.is_empty()) {
            return Ok(report);
        }

        let mut new_book = old.clone();
        new_book.replace_tail(diff.kept, added)?;

        // Before anything is saved: an attribution that no longer fits the
        // updated chapters must not outlive this update.
        let attribution = if self.attributions.get(book_id).await?.is_some() {
            let detected = self.detector.detect(&new_book).await?;
            Some(attribution_from_detection(&new_book, detected)?)
        } else {
            None
        };

        for mut transcript in found {
            let old_sealed = transcript.sealed_len();
            let removed = transcript.truncate_from_chapter(kept)?;
            if removed.is_empty() {
                continue;
            }
            self.transcripts.save(&transcript).await?;
            for segment in &removed {
                if usize::try_from(segment.id.get()).is_ok_and(|i| i >= old_sealed) {
                    // Best-effort, as finalize does: a clip that won't delete
                    // is wasted disk, not a reason to fail the update.
                    let _ = self.clips.delete(segment.render.clip).await;
                }
            }
            self.prune_review(&transcript).await?;
        }

        self.books.save(&new_book).await?;
        if let Some(attribution) = attribution {
            self.attributions.save(&attribution).await?;
        }
        Ok(report)
    }

    /// Drops the review entries of segments `transcript` no longer has.
    async fn prune_review(
        &self,
        transcript: &domain::transcript::Transcript,
    ) -> Result<(), RunUpdateBookError> {
        let Some(review) = self.reviews.get(transcript.id()).await? else {
            return Ok(());
        };
        let len = transcript.segments().len();
        let remaining: std::collections::BTreeMap<_, _> = review
            .entries()
            .iter()
            .filter(|(id, _)| usize::try_from(id.get()).is_ok_and(|i| i < len))
            .map(|(id, entry)| (*id, entry.clone()))
            .collect();
        if remaining.len() == review.entries().len() {
            return Ok(());
        }
        if remaining.is_empty() {
            self.reviews.delete(transcript.id()).await?;
        } else {
            self.reviews
                .save(&Review::from_stored(transcript.id(), remaining))
                .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use domain::{
        attribution::{Attribution, ContentHash},
        book::{Book, BookSource, Chapter},
        duration::Millis,
        ids::{BookId, ChapterIdx, ClipRef, EngineId, JobId, SegmentId, TranscriptId, VoiceId},
        job::{Job, JobKind, JobState},
        markup::Marks,
        review::{Review, ReviewStatus},
        transcript::{Rendered, Segment, SpeakerRef, Transcript},
        utterances::Utterance,
    };
    use uuid::Uuid;

    use super::{
        BookUpdateReport, RunUpdateBook, RunUpdateBookError, StartUpdateBook, StartUpdateBookError,
    };
    use crate::{
        ports::{
            extraction::{DetectedAttribution, ExtractedBook, ExtractedChapter, ExtractionSource},
            jobs::JobRepository,
            media::ClipStore,
            persistence::{
                AttributionRepository, BookRepository, ReviewRepository, TranscriptRepository,
            },
        },
        testing::{
            FakeBookExtractor, FakeSpeakerDetector, InMemoryAttributionRepository,
            InMemoryBookRepository, InMemoryClipStore, InMemoryJobQueue, InMemoryJobRepository,
            InMemoryReviewRepository, InMemoryTranscriptRepository, SequentialIds,
        },
    };

    const BOOK: u128 = 1;
    const TRANSCRIPT: u128 = 2;
    const JOB: u128 = 3;

    fn book_id() -> BookId {
        BookId::from_uuid(Uuid::from_u128(BOOK))
    }

    fn transcript_id() -> TranscriptId {
        TranscriptId::from_uuid(Uuid::from_u128(TRANSCRIPT))
    }

    fn job_id() -> JobId {
        JobId::from_uuid(Uuid::from_u128(JOB))
    }

    fn clip(n: u128) -> ClipRef {
        ClipRef::from_uuid(Uuid::from_u128(100 + n))
    }

    fn old_chapters() -> Vec<Chapter> {
        vec![
            Chapter::new(Some("Title page"), "Front.".to_owned()).unwrap(),
            Chapter::new(Some("Chapter 1"), "Old body.".to_owned()).unwrap(),
            Chapter::new(Some("Notes"), "Notes.".to_owned()).unwrap(),
        ]
    }

    fn extracted(chapters: &[(&str, &str)]) -> ExtractedBook {
        ExtractedBook {
            title: "Title".to_owned(),
            author: "Author".to_owned(),
            tags: Vec::new(),
            chapters: chapters
                .iter()
                .map(|(title, body)| ExtractedChapter {
                    title: Some((*title).to_owned()),
                    body: (*body).to_owned(),
                    marks: Vec::new(),
                })
                .collect(),
        }
    }

    /// The new source of the usual update: kept 2, edited [Chapter 1],
    /// dropped [Notes], added [Chapter 2].
    fn new_source() -> ExtractedBook {
        extracted(&[
            ("Summary", "A summary."),
            ("Chapter 1", "New body."),
            ("Chapter 2", "Two."),
        ])
    }

    fn segment(id: u32) -> Segment {
        Segment {
            id: SegmentId::new(id),
            chapter: ChapterIdx::new(id),
            speaker: SpeakerRef::Narrator,
            text: "Text.".to_owned(),
            marks: Marks::none(),
            spoken: None,
            render: Rendered {
                voice: VoiceId::parse("en-US-Jenny").unwrap(),
                utterance: Utterance::plain("Text."),
                clip: clip(u128::from(id)),
                duration: Millis::new(1000),
            },
        }
    }

    struct World {
        books: InMemoryBookRepository,
        transcripts: InMemoryTranscriptRepository,
        reviews: InMemoryReviewRepository,
        attributions: InMemoryAttributionRepository,
        clips: InMemoryClipStore,
        jobs: InMemoryJobRepository,
        detector: FakeSpeakerDetector,
    }

    impl World {
        /// A three-chapter book with a three-segment transcript, one segment
        /// per chapter, sealed or not.
        async fn new(finalized: bool) -> Self {
            let world = Self {
                books: InMemoryBookRepository::default(),
                transcripts: InMemoryTranscriptRepository::default(),
                reviews: InMemoryReviewRepository::default(),
                attributions: InMemoryAttributionRepository::default(),
                clips: InMemoryClipStore::default(),
                jobs: InMemoryJobRepository::default(),
                detector: FakeSpeakerDetector::new(DetectedAttribution {
                    content_hash: "new-hash".to_owned(),
                    spans: vec![],
                }),
            };
            world.books.seed(
                Book::new(
                    book_id(),
                    "Title",
                    "Author",
                    BookSource::Epub,
                    old_chapters(),
                )
                .unwrap(),
            );
            let mut transcript = Transcript::new(
                transcript_id(),
                book_id(),
                EngineId::parse("azure-tts").unwrap(),
                vec![],
                vec![segment(0), segment(1), segment(2)],
            )
            .unwrap();
            if finalized {
                transcript.mark_finalized();
            }
            world.transcripts.seed(transcript);
            world
                .jobs
                .save(&Job::new(job_id(), JobKind::UpdateBook))
                .await
                .unwrap();
            world
        }

        async fn run(
            &self,
            source: ExtractedBook,
            dry_run: bool,
        ) -> Result<BookUpdateReport, RunUpdateBookError> {
            let extractor = FakeBookExtractor::new(source);
            RunUpdateBook::new(
                &extractor,
                &self.books,
                &self.transcripts,
                &self.reviews,
                &self.attributions,
                &self.detector,
                &self.clips,
                &self.jobs,
            )
            .run(
                job_id(),
                book_id(),
                ExtractionSource::Epub("/books/new.epub".to_owned()),
                dry_run,
            )
            .await
        }

        async fn book(&self) -> Book {
            self.books.get(book_id()).await.unwrap().unwrap()
        }

        async fn transcript(&self) -> Transcript {
            self.transcripts
                .get(transcript_id())
                .await
                .unwrap()
                .unwrap()
        }
    }

    #[tokio::test]
    async fn start_fails_for_an_unknown_book() {
        let books = InMemoryBookRepository::default();
        let jobs = InMemoryJobRepository::default();
        let queue = InMemoryJobQueue::default();
        let ids = SequentialIds::default();

        let err = StartUpdateBook::new(&books, &jobs, &queue, &ids)
            .run(
                book_id(),
                ExtractionSource::Epub("/books/new.epub".to_owned()),
                false,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, StartUpdateBookError::BookNotFound(id) if id == book_id()));
        assert!(jobs.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn run_job_not_found() {
        let world = World::new(true).await;
        let extractor = FakeBookExtractor::new(new_source());
        let missing = JobId::from_uuid(Uuid::nil());

        let err = RunUpdateBook::new(
            &extractor,
            &world.books,
            &world.transcripts,
            &world.reviews,
            &world.attributions,
            &world.detector,
            &world.clips,
            &world.jobs,
        )
        .run(
            missing,
            book_id(),
            ExtractionSource::Epub("/books/new.epub".to_owned()),
            false,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, RunUpdateBookError::JobNotFound(id) if id == missing));
    }

    #[tokio::test]
    async fn run_refuses_a_source_with_nothing_in_common() {
        let world = World::new(true).await;
        let before = world.book().await;

        let err = world
            .run(extracted(&[("X", "x"), ("Y", "y")]), false)
            .await
            .unwrap_err();
        assert!(matches!(err, RunUpdateBookError::NothingInCommon(id) if id == book_id()));
        assert_eq!(world.book().await, before);
        assert!(matches!(
            world.jobs.get(job_id()).await.unwrap().unwrap().state(),
            JobState::Failed { .. }
        ));
    }

    #[tokio::test]
    async fn a_dry_run_reports_and_saves_nothing() {
        let dry = World::new(true).await;
        dry.attributions
            .save(
                &Attribution::new(
                    book_id(),
                    &old_chapters(),
                    ContentHash::new("old").unwrap(),
                    vec![],
                )
                .unwrap(),
            )
            .await
            .unwrap();
        let (book, transcript) = (dry.book().await, dry.transcript().await);

        let report = dry.run(new_source(), true).await.unwrap();
        assert!(!report.applied);
        assert_eq!(dry.book().await, book);
        assert_eq!(dry.transcript().await, transcript);
        assert_eq!(
            dry.attributions
                .get(book_id())
                .await
                .unwrap()
                .unwrap()
                .content_hash(),
            &ContentHash::new("old").unwrap()
        );
        assert_eq!(
            dry.jobs.get(job_id()).await.unwrap().unwrap().state(),
            &JobState::Succeeded
        );

        // An applied run reports the same lists.
        let applied = World::new(true)
            .await
            .run(new_source(), false)
            .await
            .unwrap();
        assert!(applied.applied);
        assert_eq!(
            BookUpdateReport {
                applied: true,
                ..report
            },
            applied
        );
    }

    #[tokio::test]
    async fn run_prunes_reviews_of_removed_segments() {
        let world = World::new(true).await;
        let transcript = world.transcript().await;
        let mut review = Review::new(transcript_id());
        for id in 0..3 {
            review
                .set(&transcript, SegmentId::new(id), ReviewStatus::Ok, None)
                .unwrap();
        }
        world.reviews.save(&review).await.unwrap();

        world.run(new_source(), false).await.unwrap();

        let review = world.reviews.get(transcript_id()).await.unwrap().unwrap();
        let ids: Vec<_> = review.entries().keys().map(|id| id.get()).collect();
        assert_eq!(ids, [0, 1]);
    }

    #[tokio::test]
    async fn run_deletes_clips_only_of_removed_unsealed_segments() {
        let world = World::new(false).await;
        for n in 0..3 {
            world.clips.seed(clip(n), format!("clip://{n}"));
        }

        world.run(new_source(), false).await.unwrap();

        assert_eq!(world.transcript().await.segments().len(), 2);
        assert!(world.clips.get(clip(0)).await.unwrap().is_some());
        assert!(world.clips.get(clip(1)).await.unwrap().is_some());
        assert!(world.clips.get(clip(2)).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn run_redetects_speakers_when_the_book_had_an_attribution() {
        let world = World::new(true).await;
        world
            .attributions
            .save(
                &Attribution::new(
                    book_id(),
                    &old_chapters(),
                    ContentHash::new("old").unwrap(),
                    vec![],
                )
                .unwrap(),
            )
            .await
            .unwrap();

        world.run(new_source(), false).await.unwrap();

        let attribution = world.attributions.get(book_id()).await.unwrap().unwrap();
        assert_eq!(
            attribution.content_hash(),
            &ContentHash::new("new-hash").unwrap()
        );
    }

    #[tokio::test]
    async fn run_leaves_attributions_alone_when_there_were_none() {
        let world = World::new(true).await;

        world.run(new_source(), false).await.unwrap();

        assert!(world.attributions.get(book_id()).await.unwrap().is_none());
        assert_eq!(world.book().await.chapters().len(), 3);
    }
}
