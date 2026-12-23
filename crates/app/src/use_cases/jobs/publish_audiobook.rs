//! `StartPublishAudiobook` / `RunPublishAudiobook`: moves a transcript's
//! finished m4b into the audiobook library and records the book's
//! [`LibraryEntry`], so the library holds the only copy. Replacing another
//! transcript of the same book first returns that transcript's audio to its
//! own local path.

use domain::{
    ids::{BookId, JobId, TranscriptId},
    job::{Job, JobError, JobKind, JobState, Progress, ProgressError},
    publication::{
        LibraryEntry, LibraryEntryError, PublishParams, PublishPlan, PublishProblem,
        plan_publication,
    },
};

use crate::ports::{
    jobs::{JobQueue, JobQueueError, JobRepository, JobRepositoryError, JobSubject},
    library::{LibraryPublisher, LibraryPublisherError},
    persistence::{
        BookRepository, BookRepositoryError, FinalizedAudioRepository,
        FinalizedAudioRepositoryError, LibraryEntryRepository, LibraryEntryRepositoryError,
        SeriesRepository, SeriesRepositoryError, TranscriptRepository, TranscriptRepositoryError,
    },
    system::IdGenerator,
};

/// Errors from the preflight shared by [`StartPublishAudiobook`] and
/// [`RunPublishAudiobook`].
#[derive(Debug, thiserror::Error)]
pub enum PublishPreflightError {
    /// No transcript has the given id.
    #[error("no such transcript: {0}")]
    TranscriptNotFound(TranscriptId),
    /// The transcript's book doesn't exist.
    #[error("no such book: {0}")]
    BookNotFound(BookId),
    /// The request failed [`plan_publication`]'s checks.
    #[error("publish preflight failed: {}", super::join_problems(.0))]
    Plan(Vec<PublishProblem>),
    /// The transcript repository failed.
    #[error(transparent)]
    Transcripts(#[from] TranscriptRepositoryError),
    /// The book repository failed.
    #[error(transparent)]
    Books(#[from] BookRepositoryError),
    /// The finalized audio repository failed.
    #[error(transparent)]
    Audio(#[from] FinalizedAudioRepositoryError),
    /// The series repository failed.
    #[error(transparent)]
    Series(#[from] SeriesRepositoryError),
    /// The library entry repository failed.
    #[error(transparent)]
    Entries(#[from] LibraryEntryRepositoryError),
    /// The library couldn't be asked whether it holds the recorded audio.
    #[error("the audiobook library couldn't be asked what it holds, so nothing was published: {0}")]
    LibraryUnreachable(#[source] LibraryPublisherError),
}

/// Gathers live state and runs [`plan_publication`] over it.
async fn preflight<T, F, B, S, E, P>(
    transcripts: &T,
    audio: &F,
    books: &B,
    series: &S,
    entries: &E,
    publisher: &P,
    params: &PublishParams,
) -> Result<PublishPlan, PublishPreflightError>
where
    T: TranscriptRepository,
    F: FinalizedAudioRepository,
    B: BookRepository,
    S: SeriesRepository,
    E: LibraryEntryRepository,
    P: LibraryPublisher,
{
    let transcript = transcripts
        .get(params.transcript)
        .await?
        .ok_or(PublishPreflightError::TranscriptNotFound(params.transcript))?;
    let finalized = audio.get(transcript.id()).await?;
    let book = books
        .get(transcript.book())
        .await?
        .ok_or(PublishPreflightError::BookNotFound(transcript.book()))?;
    let all_series = series.list().await?;
    let entry = match entries.get(book.id()).await? {
        None => None,
        Some(e) => match publisher.present(&[e.handle().to_owned()]).await {
            Ok(answers) if answers.first() == Some(&true) => Some(e),
            // The library says it has no such audio: the record is stale,
            // and publishing proceeds as if nothing were there.
            Ok(_) => None,
            Err(source) => return Err(PublishPreflightError::LibraryUnreachable(source)),
        },
    };
    let link = entries.get_link(book.id()).await?;
    plan_publication(
        params,
        &transcript,
        finalized.as_ref(),
        &book,
        &all_series,
        entry.as_ref(),
        link.as_ref(),
    )
    .map_err(PublishPreflightError::Plan)
}

/// Errors returned by [`StartPublishAudiobook::run`].
#[derive(Debug, thiserror::Error)]
pub enum StartPublishAudiobookError {
    /// The request failed preflight; nothing was persisted.
    #[error(transparent)]
    Preflight(#[from] PublishPreflightError),
    /// The job repository failed to persist the new job.
    #[error(transparent)]
    Jobs(#[from] JobRepositoryError),
    /// The queue failed to enqueue the request.
    #[error(transparent)]
    Queue(#[from] JobQueueError),
}

/// Preflights, persists, and enqueues a `PublishAudiobook` job.
pub struct StartPublishAudiobook<T, F, B, S, E, P, J, Q, I> {
    transcripts: T,
    audio: F,
    books: B,
    series: S,
    entries: E,
    publisher: P,
    jobs: J,
    queue: Q,
    ids: I,
}

impl<T, F, B, S, E, P, J, Q, I> StartPublishAudiobook<T, F, B, S, E, P, J, Q, I>
where
    T: TranscriptRepository,
    F: FinalizedAudioRepository,
    B: BookRepository,
    S: SeriesRepository,
    E: LibraryEntryRepository,
    P: LibraryPublisher,
    J: JobRepository,
    Q: JobQueue,
    I: IdGenerator,
{
    /// Creates the use case over its repositories, `publisher` (asked what
    /// the library holds), `jobs`, `queue`, and `ids`.
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        transcripts: T,
        audio: F,
        books: B,
        series: S,
        entries: E,
        publisher: P,
        jobs: J,
        queue: Q,
        ids: I,
    ) -> Self {
        Self {
            transcripts,
            audio,
            books,
            series,
            entries,
            publisher,
            jobs,
            queue,
            ids,
        }
    }

    /// Preflights `params` against live state *before* persisting anything
    /// (a recorded entry is checked with the library; one it can't be asked
    /// about refuses the request), then mints a [`JobId`], persists a queued [`Job`] of kind
    /// [`JobKind::PublishAudiobook`], and enqueues `params` for the worker.
    ///
    /// # Errors
    /// See [`StartPublishAudiobookError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::markup::Marks;
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::duration::Millis;
    /// use domain::finalized_audio::FinalizedAudio;
    /// use domain::ids::{ChapterIdx, EngineId, SegmentId, VoiceId};
    /// use domain::job::{JobKind, JobState};
    /// use domain::publication::PublishParams;
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use app::ports::jobs::JobRepository;
    /// use app::ports::system::IdGenerator;
    /// use app::testing::{
    ///     FakeLibraryPublisher, InMemoryBookRepository, InMemoryFinalizedAudioRepository, InMemoryJobQueue,
    ///     InMemoryJobRepository, InMemoryLibraryEntryRepository, InMemorySeriesRepository,
    ///     InMemoryTranscriptRepository, SequentialIds,
    /// };
    /// use app::use_cases::jobs::publish_audiobook::StartPublishAudiobook;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let transcripts = InMemoryTranscriptRepository::default();
    /// let audio = InMemoryFinalizedAudioRepository::default();
    /// let books = InMemoryBookRepository::default();
    /// let series = InMemorySeriesRepository::default();
    /// let entries = InMemoryLibraryEntryRepository::default();
    /// let publisher = FakeLibraryPublisher::default();
    /// let jobs = InMemoryJobRepository::default();
    /// let queue = InMemoryJobQueue::default();
    /// let ids = SequentialIds::default();
    ///
    /// let book_id = ids.new_book_id();
    /// books.seed(Book::new(book_id, "Title", "Author", BookSource::Epub, vec![Chapter::new(None, "Once.".to_owned())?])?);
    /// let segment = Segment {
    ///     id: SegmentId::new(0),
    ///     chapter: ChapterIdx::new(0),
    ///     speaker: SpeakerRef::Narrator,
    ///     text: "Once.".to_owned(),
    ///     marks: Marks::none(),
    ///     spoken: None,
    ///     render: Rendered {
    ///         voice: VoiceId::parse("en-US-Jenny")?,
    ///         utterance: Utterance::plain("Once."),
    ///         clip: ids.new_clip_ref(),
    ///         duration: Millis::new(1500),
    ///     },
    /// };
    /// let transcript_id = ids.new_transcript_id();
    /// let transcript = Transcript::new(transcript_id, book_id, EngineId::parse("azure-tts")?, vec![], vec![segment])?;
    /// audio.seed(FinalizedAudio::new(&transcript, "local.m4b")?);
    /// transcripts.seed(transcript);
    ///
    /// let params = PublishParams { transcript: transcript_id, series: None, replace: false };
    /// let job_id = StartPublishAudiobook::new(&transcripts, &audio, &books, &series, &entries, &publisher, &jobs, &queue, &ids)
    ///     .run(params.clone())
    ///     .await?;
    ///
    /// let job = jobs.get(job_id).await?.unwrap();
    /// assert_eq!(job.kind(), JobKind::PublishAudiobook);
    /// assert_eq!(job.state(), &JobState::Queued);
    /// assert_eq!(queue.publish_audiobook_params(job_id), Some(params));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, params: PublishParams) -> Result<JobId, StartPublishAudiobookError> {
        preflight(
            &self.transcripts,
            &self.audio,
            &self.books,
            &self.series,
            &self.entries,
            &self.publisher,
            &params,
        )
        .await?;
        let id = self.ids.new_job_id();
        let job = Job::new(id, JobKind::PublishAudiobook);
        self.jobs
            .save_about(&job, JobSubject::Transcript(params.transcript))
            .await?;
        self.queue.enqueue_publish_audiobook(id, params).await?;
        Ok(id)
    }
}

/// Errors returned by [`RunPublishAudiobook::run`].
#[derive(Debug, thiserror::Error)]
pub enum RunPublishAudiobookError {
    /// No job has the given id.
    #[error("no such job: {0}")]
    JobNotFound(JobId),
    /// Preflight against live state failed.
    #[error(transparent)]
    Preflight(#[from] PublishPreflightError),
    /// The transcript was finalized again while it was being published.
    #[error("finished audio for transcript {0} changed while it was being published")]
    AudioChanged(TranscriptId),
    /// The job wasn't in a state `RunPublishAudiobook` could transition
    /// from.
    #[error(transparent)]
    Transition(#[from] JobError),
    /// `completed`/`total` bookkeeping produced an invalid [`Progress`] —
    /// not expected to actually happen given how this use case counts.
    #[error(transparent)]
    Progress(#[from] ProgressError),
    /// The job repository failed to read or save the job.
    #[error(transparent)]
    Jobs(#[from] JobRepositoryError),
    /// The finalized audio repository failed to read the audio.
    #[error(transparent)]
    Audio(#[from] FinalizedAudioRepositoryError),
    /// The library entry repository failed.
    #[error(transparent)]
    Entries(#[from] LibraryEntryRepositoryError),
    /// The library publisher failed.
    #[error(transparent)]
    Publisher(#[from] LibraryPublisherError),
    /// The library's handle failed [`LibraryEntry::new`]'s validation.
    #[error(transparent)]
    Entry(#[from] LibraryEntryError),
    /// The transcript being replaced has no local home for its audio, so
    /// taking it out of the library would destroy the only copy.
    #[error("the audio of transcript {0} exists only in the library and can't be moved out of it")]
    PreviousAudioNotRestorable(TranscriptId),
}

/// Moves a transcript's finished m4b into the audiobook library.
pub struct RunPublishAudiobook<T, F, B, S, E, P, J> {
    transcripts: T,
    audio: F,
    books: B,
    series: S,
    entries: E,
    publisher: P,
    jobs: J,
}

impl<T, F, B, S, E, P, J> RunPublishAudiobook<T, F, B, S, E, P, J>
where
    T: TranscriptRepository,
    F: FinalizedAudioRepository,
    B: BookRepository,
    S: SeriesRepository,
    E: LibraryEntryRepository,
    P: LibraryPublisher,
    J: JobRepository + Sync,
{
    /// Creates the use case over its repositories, `publisher`, and `jobs`.
    pub const fn new(
        transcripts: T,
        audio: F,
        books: B,
        series: S,
        entries: E,
        publisher: P,
        jobs: J,
    ) -> Self {
        Self {
            transcripts,
            audio,
            books,
            series,
            entries,
            publisher,
            jobs,
        }
    }

    /// Runs the `job` previously queued by [`StartPublishAudiobook`]:
    /// re-plans against live state, moves the m4b into the library, and
    /// records the book's [`LibraryEntry`]. If another transcript of the
    /// book was in the library (`replace`), its audio first returns to its
    /// own `FinalizedAudio::path`, then its entry is deleted, then its
    /// library copy removed; only then is the new audio uploaded, its entry
    /// saved, and the old local copy discarded. In that order, so a crash
    /// never leaves the database pointing at a missing file, and audio that
    /// can't be rebuilt is never deleted before it has a local copy. The
    /// transcript's `FinalizedAudio` itself never changes.
    ///
    /// A recorded entry of another transcript that the library no longer
    /// holds is ignored: `plan.replaces()` is then `None`, so nothing is
    /// retrieved or removed, and saving the new entry overwrites the stale
    /// row (entries are keyed by book).
    ///
    /// Returns `Ok(None)` if the job was cancelled, leaving its state as
    /// `CancelJob` set it.
    ///
    /// # Errors
    /// See [`RunPublishAudiobookError`]. On any error after the job starts
    /// running, `job` is transitioned to [`JobState::Failed`] with the
    /// error's message before it's returned.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::markup::Marks;
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::duration::Millis;
    /// use domain::finalized_audio::FinalizedAudio;
    /// use domain::ids::{ChapterIdx, EngineId, SegmentId, VoiceId};
    /// use domain::job::{Job, JobKind, JobState};
    /// use domain::publication::PublishParams;
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use app::ports::jobs::JobRepository;
    /// use app::ports::persistence::{FinalizedAudioRepository, LibraryEntryRepository};
    /// use app::ports::system::IdGenerator;
    /// use app::testing::{
    ///     FakeLibraryPublisher, InMemoryBookRepository, InMemoryFinalizedAudioRepository,
    ///     InMemoryJobRepository, InMemoryLibraryEntryRepository, InMemorySeriesRepository,
    ///     InMemoryTranscriptRepository, SequentialIds,
    /// };
    /// use app::use_cases::jobs::publish_audiobook::RunPublishAudiobook;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let transcripts = InMemoryTranscriptRepository::default();
    /// let audio = InMemoryFinalizedAudioRepository::default();
    /// let books = InMemoryBookRepository::default();
    /// let series = InMemorySeriesRepository::default();
    /// let entries = InMemoryLibraryEntryRepository::default();
    /// let publisher = FakeLibraryPublisher::default();
    /// let jobs = InMemoryJobRepository::default();
    /// let ids = SequentialIds::default();
    ///
    /// let book_id = ids.new_book_id();
    /// books.seed(Book::new(book_id, "Title", "Author", BookSource::Epub, vec![Chapter::new(None, "Once.".to_owned())?])?);
    /// let segment = Segment {
    ///     id: SegmentId::new(0),
    ///     chapter: ChapterIdx::new(0),
    ///     speaker: SpeakerRef::Narrator,
    ///     text: "Once.".to_owned(),
    ///     marks: Marks::none(),
    ///     spoken: None,
    ///     render: Rendered {
    ///         voice: VoiceId::parse("en-US-Jenny")?,
    ///         utterance: Utterance::plain("Once."),
    ///         clip: ids.new_clip_ref(),
    ///         duration: Millis::new(1500),
    ///     },
    /// };
    /// let transcript_id = ids.new_transcript_id();
    /// let transcript = Transcript::new(transcript_id, book_id, EngineId::parse("azure-tts")?, vec![], vec![segment])?;
    /// let built = FinalizedAudio::new(&transcript, "local.m4b")?;
    /// audio.seed(built.clone());
    /// transcripts.seed(transcript);
    ///
    /// let job_id = ids.new_job_id();
    /// jobs.save(&Job::new(job_id, JobKind::PublishAudiobook)).await?;
    ///
    /// let params = PublishParams { transcript: transcript_id, series: None, replace: false };
    /// let entry = RunPublishAudiobook::new(&transcripts, &audio, &books, &series, &entries, &publisher, &jobs)
    ///     .run(job_id, params)
    ///     .await?
    ///     .unwrap();
    ///
    /// assert_eq!(entry.handle(), "library://Author/Title");
    /// assert!(entry.holds(transcript_id));
    /// assert_eq!(entries.get(book_id).await?, Some(entry));
    /// // The finished-audio record is untouched: `path` is its local home.
    /// assert_eq!(audio.get(transcript_id).await?.unwrap(), built);
    /// assert_eq!(audio.get(transcript_id).await?.unwrap().path(), "local.m4b");
    /// assert_eq!(publisher.discarded(), vec!["local.m4b".to_owned()]);
    /// assert_eq!(jobs.get(job_id).await?.unwrap().state(), &JobState::Succeeded);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        job_id: JobId,
        params: PublishParams,
    ) -> Result<Option<LibraryEntry>, RunPublishAudiobookError> {
        let mut job = self
            .jobs
            .get(job_id)
            .await?
            .ok_or(RunPublishAudiobookError::JobNotFound(job_id))?;
        job.start()?;
        self.jobs.save(&job).await?;

        let result = self.publish(job_id, &params).await;

        match &result {
            // `None` means `publish` observed the job had already been
            // cancelled out from under it — leave that state as-is.
            Ok(None) => {}
            Ok(Some(_)) => {
                job.succeed()?;
                self.jobs.save(&job).await?;
            }
            Err(error) => {
                job.fail(error.to_string())?;
                self.jobs.save(&job).await?;
            }
        }

        result
    }

    async fn publish(
        &self,
        job_id: JobId,
        params: &PublishParams,
    ) -> Result<Option<LibraryEntry>, RunPublishAudiobookError> {
        let plan = preflight(
            &self.transcripts,
            &self.audio,
            &self.books,
            &self.series,
            &self.entries,
            &self.publisher,
            params,
        )
        .await?;

        if advance_progress(&self.jobs, job_id, Progress::new(0, 1)?)
            .await?
            .is_none()
        {
            return Ok(None);
        }

        let local = plan.audio().path().to_owned();

        let previous_handle = plan.replaces().map(|p| p.handle().to_owned());
        if let Some(previous) = plan.replaces() {
            // Bring the previous transcript's audio home before its library
            // copy goes: it can't be rebuilt.
            if let Some(theirs) = self.audio.get(previous.transcript()).await? {
                if theirs.path() == previous.handle() {
                    return Err(RunPublishAudiobookError::PreviousAudioNotRestorable(
                        previous.transcript(),
                    ));
                }
                self.publisher
                    .retrieve(previous.handle(), theirs.path())
                    .await?;
            }
            // Record first, then remove: a crash in between leaves a stray
            // library file nothing points at, never a record of a missing
            // file.
            self.entries.delete(previous.book()).await?;
            self.publisher.remove(previous.handle()).await?;
        }

        let handle = self.publisher.upload(&local, plan.placement()).await?;

        // If cancelled now, the library copy stays: nothing records it, and
        // sending again overwrites the same destination.
        if advance_progress(&self.jobs, job_id, Progress::new(1, 1)?)
            .await?
            .is_none()
        {
            return Ok(None);
        }

        // The transcript may have been finalized again mid-publish.
        let current = self.audio.get(params.transcript).await?;
        if !current
            .as_ref()
            .is_some_and(|c| c.revision() == plan.audio().revision() && c.path() == local)
        {
            return Err(RunPublishAudiobookError::AudioChanged(params.transcript));
        }

        let entry = plan.entry_at(&handle)?;
        self.entries.save(&entry).await?;

        if local != handle {
            // Best-effort: a local copy that won't delete is only wasted
            // disk, not a reason to fail a job whose library copy is
            // recorded.
            let _ = self.publisher.discard(&local).await;
        }
        if let Some(previous_handle) = previous_handle {
            // Best-effort: a stale library record is cosmetic.
            let _ = self.publisher.moved(&previous_handle, &handle).await;
        }
        Ok(Some(entry))
    }
}

/// Re-fetches `job_id`'s current stored state and, unless it's already been
/// [`JobState::Cancelled`] out from under this run, advances it to
/// `progress` and persists the result. See
/// `RunGenerateAudiobook::advance_progress` for why this re-fetches rather
/// than mutating a long-lived local `Job`.
async fn advance_progress<J: JobRepository>(
    jobs: &J,
    job_id: JobId,
    progress: Progress,
) -> Result<Option<Job>, RunPublishAudiobookError> {
    let mut current = jobs
        .get(job_id)
        .await?
        .ok_or(RunPublishAudiobookError::JobNotFound(job_id))?;
    if matches!(current.state(), JobState::Cancelled) {
        return Ok(None);
    }
    current.advance(progress)?;
    jobs.save(&current).await?;
    Ok(Some(current))
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, num::NonZeroU32};

    use domain::{
        book::{Book, BookSource, Chapter},
        duration::Millis,
        finalized_audio::FinalizedAudio,
        ids::{
            BookId, ChapterIdx, ClipRef, EngineId, JobId, SegmentId, SeriesId, TranscriptId,
            VoiceId,
        },
        job::{Job, JobKind, JobState},
        publication::{LibraryEntry, LibraryLink, Placement, PublishParams, PublishProblem},
        series::{Membership, Series},
        transcript::{Rendered, Segment, SpeakerRef, Transcript},
        utterances::Utterance,
    };

    use super::{
        PublishPreflightError, RunPublishAudiobook, RunPublishAudiobookError,
        StartPublishAudiobook, StartPublishAudiobookError,
    };
    use crate::{
        ports::{
            jobs::JobRepository,
            persistence::{
                FinalizedAudioRepository, LibraryEntryRepository, SeriesRepository,
                TranscriptRepository, TranscriptRepositoryError,
            },
            system::IdGenerator,
        },
        testing::{
            FakeLibraryPublisher, InMemoryBookRepository, InMemoryFinalizedAudioRepository,
            InMemoryJobQueue, InMemoryJobRepository, InMemoryLibraryEntryRepository,
            InMemorySeriesRepository, InMemoryTranscriptRepository, SequentialIds,
        },
    };

    struct World {
        transcripts: InMemoryTranscriptRepository,
        audio: InMemoryFinalizedAudioRepository,
        books: InMemoryBookRepository,
        series: InMemorySeriesRepository,
        entries: InMemoryLibraryEntryRepository,
        publisher: FakeLibraryPublisher,
        jobs: InMemoryJobRepository,
        ids: SequentialIds,
        book_id: BookId,
        transcript_id: TranscriptId,
        job_id: JobId,
    }

    fn transcript(id: TranscriptId, book: BookId) -> Transcript {
        Transcript::new(
            id,
            book,
            EngineId::parse("azure-tts").unwrap(),
            vec![],
            vec![Segment {
                id: SegmentId::new(0),
                chapter: ChapterIdx::new(0),
                speaker: SpeakerRef::Narrator,
                text: "Once.".to_owned(),
                marks: domain::markup::Marks::none(),
                spoken: None,
                render: Rendered {
                    voice: VoiceId::parse("en-US-Jenny").unwrap(),
                    utterance: Utterance::plain("Once."),
                    clip: ClipRef::from_uuid(uuid::Uuid::nil()),
                    duration: Millis::new(1000),
                },
            }],
        )
        .unwrap()
    }

    /// A seeded book and transcript, with a running-ready `PublishAudiobook`
    /// job. `local` seeds the transcript's finished audio at that path;
    /// `None` leaves it unfinalized.
    async fn world(local: Option<&str>) -> World {
        let ids = SequentialIds::default();
        let transcripts = InMemoryTranscriptRepository::default();
        let audio = InMemoryFinalizedAudioRepository::default();
        let books = InMemoryBookRepository::default();
        let jobs = InMemoryJobRepository::default();

        let book_id = ids.new_book_id();
        books.seed(
            Book::new(
                book_id,
                "Title",
                "Author",
                BookSource::Epub,
                vec![Chapter::new(None, "Once.".to_owned()).unwrap()],
            )
            .unwrap(),
        );
        let transcript_id = ids.new_transcript_id();
        let transcript = transcript(transcript_id, book_id);
        if let Some(path) = local {
            audio.seed(FinalizedAudio::new(&transcript, path).unwrap());
        }
        transcripts.seed(transcript);

        let job_id = ids.new_job_id();
        jobs.save(&Job::new(job_id, JobKind::PublishAudiobook))
            .await
            .unwrap();

        World {
            transcripts,
            audio,
            books,
            series: InMemorySeriesRepository::default(),
            entries: InMemoryLibraryEntryRepository::default(),
            publisher: FakeLibraryPublisher::default(),
            jobs,
            ids,
            book_id,
            transcript_id,
            job_id,
        }
    }

    /// Seeds another finalized transcript of `w`'s book, its audio local at
    /// `path`, and records it as the one in the library at `handle`.
    fn seed_in_library(w: &World, path: &str, handle: &str) -> TranscriptId {
        let id = w.ids.new_transcript_id();
        let t = transcript(id, w.book_id);
        w.audio.seed(FinalizedAudio::new(&t, path).unwrap());
        w.transcripts.seed(t);
        w.entries
            .seed(LibraryEntry::new(w.book_id, id, handle).unwrap());
        id
    }

    fn params(w: &World, series: Option<SeriesId>) -> PublishParams {
        PublishParams {
            transcript: w.transcript_id,
            series,
            replace: false,
        }
    }

    fn replacing(w: &World) -> PublishParams {
        PublishParams {
            replace: true,
            ..params(w, None)
        }
    }

    fn runner(
        w: &World,
    ) -> RunPublishAudiobook<
        &InMemoryTranscriptRepository,
        &InMemoryFinalizedAudioRepository,
        &InMemoryBookRepository,
        &InMemorySeriesRepository,
        &InMemoryLibraryEntryRepository,
        &FakeLibraryPublisher,
        &InMemoryJobRepository,
    > {
        RunPublishAudiobook::new(
            &w.transcripts,
            &w.audio,
            &w.books,
            &w.series,
            &w.entries,
            &w.publisher,
            &w.jobs,
        )
    }

    async fn job_state(w: &World) -> JobState {
        w.jobs.get(w.job_id).await.unwrap().unwrap().state().clone()
    }

    #[tokio::test]
    async fn start_without_finished_audio_persists_no_job() {
        let w = world(None).await;
        let jobs = InMemoryJobRepository::default();
        let queue = InMemoryJobQueue::default();

        let err = StartPublishAudiobook::new(
            &w.transcripts,
            &w.audio,
            &w.books,
            &w.series,
            &w.entries,
            &w.publisher,
            &jobs,
            &queue,
            &w.ids,
        )
        .run(params(&w, None))
        .await
        .unwrap_err();

        // What an HTTP client sees: each problem's own sentence.
        assert_eq!(
            err.to_string(),
            "publish preflight failed: the transcript has no finished audio yet; finalize it first"
        );
        assert!(matches!(
            err,
            StartPublishAudiobookError::Preflight(PublishPreflightError::Plan(ref p))
                if p == &[PublishProblem::NotFinalized]
        ));
        assert!(jobs.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn publishing_the_transcript_already_in_the_library_is_refused() {
        let w = world(Some("local.m4b")).await;
        w.entries
            .seed(LibraryEntry::new(w.book_id, w.transcript_id, "library://Author/Title").unwrap());
        let jobs = InMemoryJobRepository::default();
        let queue = InMemoryJobQueue::default();

        let err = StartPublishAudiobook::new(
            &w.transcripts,
            &w.audio,
            &w.books,
            &w.series,
            &w.entries,
            &w.publisher,
            &jobs,
            &queue,
            &w.ids,
        )
        .run(params(&w, None))
        .await
        .unwrap_err();

        assert!(matches!(
            err,
            StartPublishAudiobookError::Preflight(PublishPreflightError::Plan(ref p))
                if p == &[PublishProblem::AlreadyInLibrary]
        ));
        assert!(jobs.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_confirmed_entry_still_refuses() {
        let w = world(Some("local.m4b")).await;
        w.entries
            .seed(LibraryEntry::new(w.book_id, w.transcript_id, "library://Author/Title").unwrap());
        let jobs = InMemoryJobRepository::default();
        let queue = InMemoryJobQueue::default();

        let err = start(&w, &jobs, &queue).await.unwrap_err();

        assert!(matches!(
            err,
            StartPublishAudiobookError::Preflight(PublishPreflightError::Plan(ref p))
                if p == &[PublishProblem::AlreadyInLibrary]
        ));
        assert_eq!(
            w.publisher.presence_checks(),
            vec![vec!["library://Author/Title".to_owned()]]
        );
    }

    async fn start(
        w: &World,
        jobs: &InMemoryJobRepository,
        queue: &InMemoryJobQueue,
    ) -> Result<JobId, StartPublishAudiobookError> {
        StartPublishAudiobook::new(
            &w.transcripts,
            &w.audio,
            &w.books,
            &w.series,
            &w.entries,
            &w.publisher,
            jobs,
            queue,
            &w.ids,
        )
        .run(params(w, None))
        .await
    }

    #[tokio::test]
    async fn a_stale_entry_does_not_block_publishing() {
        let w = world(Some("local.m4b")).await;
        let handle = "/elsewhere/Title.m4b";
        w.entries
            .seed(LibraryEntry::new(w.book_id, w.transcript_id, handle).unwrap());
        w.publisher.mark_absent(handle);
        let jobs = InMemoryJobRepository::default();
        let queue = InMemoryJobQueue::default();

        start(&w, &jobs, &queue).await.unwrap();
        let entry = runner(&w)
            .run(w.job_id, params(&w, None))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(w.publisher.uploaded().len(), 1);
        assert_eq!(entry.handle(), "library://Author/Title");
        assert_eq!(w.entries.get(w.book_id).await.unwrap(), Some(entry));
    }

    #[tokio::test]
    async fn a_stale_entry_of_another_transcript_needs_no_replace() {
        let w = world(Some("b.m4b")).await;
        let handle = "library://Author/Title";
        seed_in_library(&w, "a.m4b", handle);
        w.publisher.mark_absent(handle);
        let jobs = InMemoryJobRepository::default();
        let queue = InMemoryJobQueue::default();

        start(&w, &jobs, &queue).await.unwrap();
        let entry = runner(&w)
            .run(w.job_id, params(&w, None))
            .await
            .unwrap()
            .unwrap();

        assert!(entry.holds(w.transcript_id));
        assert!(w.publisher.retrieved().is_empty());
        assert!(w.publisher.removed().is_empty());
        assert!(w.publisher.moved_calls().is_empty());
    }

    #[tokio::test]
    async fn an_unreachable_library_refuses_at_start() {
        let w = world(Some("local.m4b")).await;
        w.entries
            .seed(LibraryEntry::new(w.book_id, w.transcript_id, "library://Author/Title").unwrap());
        w.publisher.fail_presence();
        let jobs = InMemoryJobRepository::default();
        let queue = InMemoryJobQueue::default();

        let err = start(&w, &jobs, &queue).await.unwrap_err();

        assert!(matches!(
            err,
            StartPublishAudiobookError::Preflight(PublishPreflightError::LibraryUnreachable(_))
        ));
        assert!(jobs.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn another_transcript_in_the_library_needs_replace() {
        let w = world(Some("b.m4b")).await;
        let a = seed_in_library(&w, "a.m4b", "library://Author/Title");
        let jobs = InMemoryJobRepository::default();
        let queue = InMemoryJobQueue::default();

        let err = StartPublishAudiobook::new(
            &w.transcripts,
            &w.audio,
            &w.books,
            &w.series,
            &w.entries,
            &w.publisher,
            &jobs,
            &queue,
            &w.ids,
        )
        .run(params(&w, None))
        .await
        .unwrap_err();

        assert!(matches!(
            err,
            StartPublishAudiobookError::Preflight(PublishPreflightError::Plan(ref p))
                if p == &[PublishProblem::OtherInLibrary(a)]
        ));
    }

    #[tokio::test]
    async fn replacing_brings_the_previous_audio_home() {
        let w = world(Some("b.m4b")).await;
        let handle = "library://Author/Title";
        seed_in_library(&w, "a.m4b", handle);

        let entry = runner(&w)
            .run(w.job_id, replacing(&w))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(
            w.publisher.retrieved(),
            vec![(handle.to_owned(), "a.m4b".to_owned())]
        );
        assert_eq!(w.publisher.removed(), vec![handle.to_owned()]);
        assert!(entry.holds(w.transcript_id));
        assert_eq!(w.entries.get(w.book_id).await.unwrap(), Some(entry));
        assert_eq!(w.publisher.discarded(), vec!["b.m4b".to_owned()]);
        assert_eq!(
            w.publisher.moved_calls(),
            vec![(handle.to_owned(), "library://Author/Title".to_owned())]
        );
        assert_eq!(job_state(&w).await, JobState::Succeeded);
    }

    #[tokio::test]
    async fn a_failed_upload_while_replacing_leaves_the_previous_audio_local() {
        let w = world(Some("b.m4b")).await;
        let handle = "library://Author/Title";
        seed_in_library(&w, "a.m4b", handle);
        w.publisher.fail_next();

        let err = runner(&w).run(w.job_id, replacing(&w)).await.unwrap_err();

        assert!(matches!(err, RunPublishAudiobookError::Publisher(_)));
        assert!(matches!(job_state(&w).await, JobState::Failed { .. }));
        assert_eq!(w.entries.get(w.book_id).await.unwrap(), None);
        assert_eq!(
            w.publisher.retrieved(),
            vec![(handle.to_owned(), "a.m4b".to_owned())]
        );
        assert!(w.publisher.discarded().is_empty());
    }

    #[tokio::test]
    async fn a_previous_transcript_without_a_local_home_is_never_removed() {
        let w = world(Some("b.m4b")).await;
        let handle = "library://Author/Title";
        // A leftover row whose audio path is the library file itself.
        let a = seed_in_library(&w, handle, handle);

        let err = runner(&w).run(w.job_id, replacing(&w)).await.unwrap_err();

        assert!(matches!(
            err,
            RunPublishAudiobookError::PreviousAudioNotRestorable(id) if id == a
        ));
        assert!(w.publisher.retrieved().is_empty());
        assert!(w.publisher.removed().is_empty());
        let entry = w.entries.get(w.book_id).await.unwrap().unwrap();
        assert!(entry.holds(a));
    }

    #[tokio::test]
    async fn publisher_failure_fails_the_job_and_keeps_the_local_path() {
        let w = world(Some("local.m4b")).await;
        w.publisher.fail_next();

        let err = runner(&w)
            .run(w.job_id, params(&w, None))
            .await
            .unwrap_err();

        assert!(matches!(err, RunPublishAudiobookError::Publisher(_)));
        assert!(matches!(job_state(&w).await, JobState::Failed { .. }));
        let stored = w.audio.get(w.transcript_id).await.unwrap().unwrap();
        assert_eq!(stored.path(), "local.m4b");
        assert_eq!(w.entries.get(w.book_id).await.unwrap(), None);
        assert!(w.publisher.discarded().is_empty());
    }

    #[tokio::test]
    async fn run_time_preflight_failure_fails_the_job() {
        // The audio was deleted between Start and Run.
        let w = world(None).await;

        let err = runner(&w)
            .run(w.job_id, params(&w, None))
            .await
            .unwrap_err();

        assert!(matches!(
            err,
            RunPublishAudiobookError::Preflight(PublishPreflightError::Plan(ref p))
                if p == &[PublishProblem::NotFinalized]
        ));
        assert!(matches!(job_state(&w).await, JobState::Failed { .. }));
    }

    /// Wraps an [`InMemoryTranscriptRepository`], cancelling `job_id` as a
    /// side effect of the first [`TranscriptRepository::get`] call —
    /// simulating a concurrent `CancelJob` landing while the run is already
    /// executing. Mirrors `finalize_audiobook::tests`.
    struct CancelingTranscriptRepository<'a> {
        inner: &'a InMemoryTranscriptRepository,
        jobs: &'a InMemoryJobRepository,
        job_id: JobId,
    }

    impl TranscriptRepository for CancelingTranscriptRepository<'_> {
        async fn save(&self, transcript: &Transcript) -> Result<(), TranscriptRepositoryError> {
            self.inner.save(transcript).await
        }

        async fn get(
            &self,
            id: TranscriptId,
        ) -> Result<Option<Transcript>, TranscriptRepositoryError> {
            let mut job = self.jobs.get(self.job_id).await.unwrap().unwrap();
            job.cancel().unwrap();
            self.jobs.save(&job).await.unwrap();
            self.inner.get(id).await
        }

        async fn find_by_book(
            &self,
            book: BookId,
        ) -> Result<Vec<Transcript>, TranscriptRepositoryError> {
            self.inner.find_by_book(book).await
        }

        async fn list_summaries(
            &self,
        ) -> Result<Vec<crate::ports::persistence::TranscriptSummary>, TranscriptRepositoryError>
        {
            self.inner.list_summaries().await
        }

        async fn delete(&self, id: TranscriptId) -> Result<(), TranscriptRepositoryError> {
            self.inner.delete(id).await
        }
    }

    #[tokio::test]
    async fn run_stops_before_publishing_once_the_job_is_cancelled() {
        let w = world(Some("local.m4b")).await;
        let transcripts = CancelingTranscriptRepository {
            inner: &w.transcripts,
            jobs: &w.jobs,
            job_id: w.job_id,
        };

        let outcome = RunPublishAudiobook::new(
            &transcripts,
            &w.audio,
            &w.books,
            &w.series,
            &w.entries,
            &w.publisher,
            &w.jobs,
        )
        .run(w.job_id, params(&w, None))
        .await
        .unwrap();

        assert_eq!(outcome, None);
        assert_eq!(job_state(&w).await, JobState::Cancelled);
        assert!(w.publisher.uploaded().is_empty());
    }

    #[tokio::test]
    async fn explicit_series_choice_reaches_the_publisher() {
        let w = world(Some("local.m4b")).await;
        let other = BookId::from_uuid(uuid::Uuid::from_u128(900));
        let a = SeriesId::from_uuid(uuid::Uuid::from_u128(1));
        let b = SeriesId::from_uuid(uuid::Uuid::from_u128(2));
        w.series
            .save(
                &Series::new(
                    a,
                    "Alpha",
                    Membership::Unordered(BTreeSet::from([w.book_id])),
                )
                .unwrap(),
            )
            .await
            .unwrap();
        w.series
            .save(&Series::new(b, "Beta", Membership::Ordered(vec![other, w.book_id])).unwrap())
            .await
            .unwrap();

        runner(&w)
            .run(w.job_id, params(&w, Some(b)))
            .await
            .unwrap()
            .unwrap();

        let uploaded = w.publisher.uploaded();
        assert_eq!(uploaded.len(), 1);
        let shelf = uploaded[0].1.location().unwrap().series().unwrap();
        assert_eq!(shelf.name(), "Beta");
        assert_eq!(shelf.sequence(), NonZeroU32::new(2));
    }

    #[tokio::test]
    async fn a_linked_book_is_uploaded_into_its_library_work() {
        let w = world(Some("local.m4b")).await;
        w.entries
            .save_link(&LibraryLink::new(w.book_id, "work-7").unwrap())
            .await
            .unwrap();

        let entry = runner(&w)
            .run(w.job_id, params(&w, None))
            .await
            .unwrap()
            .unwrap();

        let uploaded = w.publisher.uploaded();
        assert_eq!(uploaded.len(), 1);
        assert!(matches!(
            &uploaded[0].1,
            Placement::Existing { work, .. } if work == "work-7"
        ));
        assert!(entry.handle().starts_with("library://work/work-7/"));
        // Publishing doesn't consume the link: a later replace joins the
        // same work.
        assert!(w.entries.get_link(w.book_id).await.unwrap().is_some());
    }
}
