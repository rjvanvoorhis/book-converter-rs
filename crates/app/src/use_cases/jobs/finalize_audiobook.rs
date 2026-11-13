//! `StartFinalizeAudiobook` / `RunFinalizeAudiobook`: builds an `M4bSpec` and
//! writes it via `M4bWriter`, producing a `FinalizedAudio`.

use domain::{
    finalized_audio::{FinalizedAudio, FinalizedAudioError},
    ids::{BookId, ClipRef, JobId, TranscriptId},
    job::{Job, JobError, JobKind, JobState, Progress, ProgressError},
    m4b::M4bSpec,
};

use crate::ports::{
    jobs::{JobQueue, JobQueueError, JobRepository, JobRepositoryError},
    media::{ClipStore, ClipStoreError, M4bWriter, M4bWriterError},
    persistence::{
        BookRepository, BookRepositoryError, FinalizedAudioRepository,
        FinalizedAudioRepositoryError, TranscriptRepository, TranscriptRepositoryError,
    },
    system::IdGenerator,
};

/// Errors returned by [`StartFinalizeAudiobook::run`].
#[derive(Debug, thiserror::Error)]
pub enum StartFinalizeAudiobookError {
    /// The job repository failed to persist the new job.
    #[error(transparent)]
    Jobs(#[from] JobRepositoryError),
    /// The queue failed to enqueue the request.
    #[error(transparent)]
    Queue(#[from] JobQueueError),
}

/// Preflights, persists, and enqueues a `FinalizeAudiobook` job.
pub struct StartFinalizeAudiobook<J, Q, I> {
    jobs: J,
    queue: Q,
    ids: I,
}

impl<J: JobRepository, Q: JobQueue, I: IdGenerator> StartFinalizeAudiobook<J, Q, I> {
    /// Creates the use case over `jobs`, `queue`, and `ids`.
    pub const fn new(jobs: J, queue: Q, ids: I) -> Self {
        Self { jobs, queue, ids }
    }

    /// Mints a new [`JobId`], persists a queued [`Job`] of kind
    /// [`JobKind::FinalizeAudiobook`], and enqueues `transcript` for the
    /// worker to mux.
    ///
    /// No pure preflight here — same reasoning as `StartAnalyzeSegments`:
    /// nothing about `transcript` can be validated until muxing is actually
    /// attempted, since `Start` never touches `TranscriptRepository`.
    ///
    /// # Errors
    /// See [`StartFinalizeAudiobookError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::TranscriptId;
    /// use domain::job::{JobKind, JobState};
    /// use uuid::Uuid;
    /// use app::ports::jobs::JobRepository;
    /// use app::testing::{InMemoryJobQueue, InMemoryJobRepository, SequentialIds};
    /// use app::use_cases::jobs::finalize_audiobook::StartFinalizeAudiobook;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let jobs = InMemoryJobRepository::default();
    /// let queue = InMemoryJobQueue::default();
    /// let ids = SequentialIds::default();
    /// let transcript = TranscriptId::from_uuid(Uuid::nil());
    ///
    /// let job_id = StartFinalizeAudiobook::new(&jobs, &queue, &ids).run(transcript).await?;
    ///
    /// let job = jobs.get(job_id).await?.unwrap();
    /// assert_eq!(job.kind(), JobKind::FinalizeAudiobook);
    /// assert_eq!(job.state(), &JobState::Queued);
    /// assert_eq!(queue.finalize_audiobook_transcript(job_id), Some(transcript));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        transcript: TranscriptId,
    ) -> Result<JobId, StartFinalizeAudiobookError> {
        let id = self.ids.new_job_id();
        let job = Job::new(id, JobKind::FinalizeAudiobook);
        self.jobs.save(&job).await?;
        self.queue
            .enqueue_finalize_audiobook(id, transcript)
            .await?;
        Ok(id)
    }
}

/// Errors returned by [`RunFinalizeAudiobook::run`].
#[derive(Debug, thiserror::Error)]
pub enum RunFinalizeAudiobookError {
    /// No job has the given id.
    #[error("no such job: {0}")]
    JobNotFound(JobId),
    /// No transcript has the given id.
    #[error("no such transcript: {0}")]
    TranscriptNotFound(TranscriptId),
    /// No book has the given id.
    #[error("no such book: {0}")]
    BookNotFound(BookId),
    /// The job wasn't in a state `RunFinalizeAudiobook` could transition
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
    /// The transcript repository failed to read the transcript.
    #[error(transparent)]
    Transcripts(#[from] TranscriptRepositoryError),
    /// The book repository failed to read the transcript's book.
    #[error(transparent)]
    Books(#[from] BookRepositoryError),
    /// A segment's clip has no handle in the clip store — shouldn't happen
    /// for an already-rendered transcript, but surfaces as a failure rather
    /// than silently skipping the segment if it somehow does.
    #[error("segment's clip has no handle: {0}")]
    ClipMissing(ClipRef),
    /// The clip store failed to resolve a segment's clip handle.
    #[error(transparent)]
    Clips(#[from] ClipStoreError),
    /// The writer failed to mux the clips into an m4b.
    #[error(transparent)]
    Writer(#[from] M4bWriterError),
    /// The finished m4b's path failed [`FinalizedAudio::new`]'s validation.
    #[error(transparent)]
    FinalizedAudio(#[from] FinalizedAudioError),
    /// The finalized audio repository failed to persist the result.
    #[error(transparent)]
    Audio(#[from] FinalizedAudioRepositoryError),
}

/// Builds an already-rendered transcript's finished m4b and persists it.
pub struct RunFinalizeAudiobook<T, B, L, W, F, J> {
    transcripts: T,
    books: B,
    clips: L,
    writer: W,
    audio: F,
    jobs: J,
}

impl<T, B, L, W, F, J> RunFinalizeAudiobook<T, B, L, W, F, J>
where
    T: TranscriptRepository,
    B: BookRepository,
    L: ClipStore,
    W: M4bWriter,
    F: FinalizedAudioRepository,
    J: JobRepository,
{
    /// Creates the use case over `transcripts`, `books`, `clips`, `writer`,
    /// `audio`, and `jobs`.
    pub const fn new(transcripts: T, books: B, clips: L, writer: W, audio: F, jobs: J) -> Self {
        Self {
            transcripts,
            books,
            clips,
            writer,
            audio,
            jobs,
        }
    }

    /// Runs the `job` previously queued by [`StartFinalizeAudiobook`]:
    /// fetches `transcript` and its book, builds an [`M4bSpec`] from their
    /// chapter boundaries, resolves every segment's clip to a handle, muxes
    /// them via [`M4bWriter::write`], and persists the resulting
    /// [`FinalizedAudio`].
    ///
    /// Always a full rebuild — every call re-muxes every clip from scratch,
    /// never a partial splice of just what changed since a previous
    /// finalize (see `docs/architecture.md`'s Decisions).
    ///
    /// Reports [`domain::job::Progress`] the same way
    /// [`super::analyze_segments::RunAnalyzeSegments`] does: one tick per
    /// segment as its clip handle is resolved, plus one final tick for the
    /// mux/write step itself — the mux is often the slowest part (ffmpeg
    /// re-encoding every clip), so without that last tick the UI would sit
    /// at "done" while still waiting on it. Checks `job`'s own stored state
    /// as each tick lands, so a concurrent
    /// [`super::super::job_control::CancelJob`] stops this before the next
    /// step — returning `Ok(None)` in that case, leaving `job`'s state
    /// exactly as `CancelJob` set it (this method never transitions a job
    /// away from [`JobState::Cancelled`]).
    ///
    /// # Errors
    /// See [`RunFinalizeAudiobookError`]. On any other error after the job
    /// starts running, `job` is transitioned to [`JobState::Failed`] with
    /// the error's message before it's returned.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::duration::Millis;
    /// use domain::ids::{ChapterIdx, ClipRef, EngineId, SegmentId, VoiceId};
    /// use domain::job::{Job, JobKind, JobState};
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use app::ports::jobs::JobRepository;
    /// use app::ports::persistence::{BookRepository, FinalizedAudioRepository};
    /// use app::ports::system::IdGenerator;
    /// use app::testing::{
    ///     FakeM4bWriter, InMemoryBookRepository, InMemoryClipStore,
    ///     InMemoryFinalizedAudioRepository, InMemoryJobRepository, InMemoryTranscriptRepository,
    ///     SequentialIds,
    /// };
    /// use app::use_cases::jobs::finalize_audiobook::RunFinalizeAudiobook;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let transcripts = InMemoryTranscriptRepository::default();
    /// let books = InMemoryBookRepository::default();
    /// let clips = InMemoryClipStore::default();
    /// let writer = FakeM4bWriter::default();
    /// let audio = InMemoryFinalizedAudioRepository::default();
    /// let jobs = InMemoryJobRepository::default();
    /// let ids = SequentialIds::default();
    ///
    /// let book_id = ids.new_book_id();
    /// books.seed(Book::new(book_id, "Title", "Author", BookSource::Epub, vec![Chapter::new(Some("Ch. 1"), "Once upon a time.".to_owned())?])?);
    ///
    /// let clip = ids.new_clip_ref();
    /// clips.seed(clip, "clip-0".to_owned());
    /// let segment = Segment {
    ///     id: SegmentId::new(0),
    ///     chapter: ChapterIdx::new(0),
    ///     speaker: SpeakerRef::Narrator,
    ///     text: "Once upon a time.".to_owned(),
    ///     render: Rendered {
    ///         voice: VoiceId::parse("en-US-Jenny")?,
    ///         utterance: Utterance::plain("Once upon a time."),
    ///         clip,
    ///         duration: Millis::new(1500),
    ///     },
    /// };
    /// let transcript_id = ids.new_transcript_id();
    /// let transcript = Transcript::new(transcript_id, book_id, EngineId::parse("azure-tts")?, vec![], vec![segment])?;
    /// transcripts.seed(transcript);
    ///
    /// let job_id = ids.new_job_id();
    /// jobs.save(&Job::new(job_id, JobKind::FinalizeAudiobook)).await?;
    ///
    /// let finalized = RunFinalizeAudiobook::new(&transcripts, &books, &clips, &writer, &audio, &jobs)
    ///     .run(job_id, transcript_id)
    ///     .await?
    ///     .unwrap();
    ///
    /// assert_eq!(finalized.transcript(), transcript_id);
    /// assert_eq!(writer.last_write().unwrap().1, vec!["clip-0".to_owned()]);
    /// assert_eq!(audio.get(transcript_id).await?.unwrap(), finalized);
    /// assert_eq!(jobs.get(job_id).await?.unwrap().state(), &JobState::Succeeded);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        job_id: JobId,
        transcript: TranscriptId,
    ) -> Result<Option<FinalizedAudio>, RunFinalizeAudiobookError> {
        let mut job = self
            .jobs
            .get(job_id)
            .await?
            .ok_or(RunFinalizeAudiobookError::JobNotFound(job_id))?;
        job.start()?;
        self.jobs.save(&job).await?;

        let result = self.finalize(&mut job, job_id, transcript).await;

        match &result {
            // `None` means `finalize` observed the job had already been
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

    /// Re-fetches `job_id`'s current stored state and, unless it's already
    /// been [`JobState::Cancelled`] out from under this run, advances it to
    /// `progress` and persists the result. See
    /// `RunGenerateAudiobook::advance_progress` for why this re-fetches
    /// rather than mutating a long-lived local `Job`.
    async fn advance_progress(
        &self,
        job_id: JobId,
        progress: Progress,
    ) -> Result<Option<Job>, RunFinalizeAudiobookError> {
        let mut current = self
            .jobs
            .get(job_id)
            .await?
            .ok_or(RunFinalizeAudiobookError::JobNotFound(job_id))?;
        if matches!(current.state(), JobState::Cancelled) {
            return Ok(None);
        }
        current.advance(progress)?;
        self.jobs.save(&current).await?;
        Ok(Some(current))
    }

    async fn finalize(
        &self,
        job: &mut Job,
        job_id: JobId,
        transcript_id: TranscriptId,
    ) -> Result<Option<FinalizedAudio>, RunFinalizeAudiobookError> {
        let transcript = self
            .transcripts
            .get(transcript_id)
            .await?
            .ok_or(RunFinalizeAudiobookError::TranscriptNotFound(transcript_id))?;
        let book = self
            .books
            .get(transcript.book())
            .await?
            .ok_or(RunFinalizeAudiobookError::BookNotFound(transcript.book()))?;

        let spec = M4bSpec::build(&transcript, book.chapters());

        // `+ 1` for the mux/write step below — otherwise invisible to
        // progress reporting, and often the slowest part.
        let total = u32::try_from(transcript.segments().len() + 1)
            .expect("a book has far fewer than u32::MAX segments");
        let Some(started) = self
            .advance_progress(job_id, Progress::new(0, total)?)
            .await?
        else {
            return Ok(None);
        };
        *job = started;

        let mut clips = Vec::with_capacity(transcript.segments().len());
        for (index, segment) in transcript.segments().iter().enumerate() {
            let handle = self
                .clips
                .get(segment.render.clip)
                .await?
                .ok_or(RunFinalizeAudiobookError::ClipMissing(segment.render.clip))?;
            clips.push(handle);

            let completed =
                u32::try_from(index + 1).expect("a book has far fewer than u32::MAX segments");
            let Some(updated) = self
                .advance_progress(job_id, Progress::new(completed, total)?)
                .await?
            else {
                return Ok(None);
            };
            *job = updated;
        }

        let path = self.writer.write(transcript_id, &spec, &clips).await?;

        let Some(updated) = self
            .advance_progress(job_id, Progress::new(total, total)?)
            .await?
        else {
            // Cancelled right as the mux finished — the write already
            // happened (wasted work, same coarse-cancellation tradeoff
            // `RunGenerateAudiobook`'s fan-out accepts), but don't persist
            // a `FinalizedAudio` over a job that's now `Cancelled`.
            return Ok(None);
        };
        *job = updated;

        let finalized = FinalizedAudio::new(&transcript, &path)?;
        self.audio.save(&finalized).await?;
        Ok(Some(finalized))
    }
}

#[cfg(test)]
mod tests {
    use domain::{
        book::{Book, BookSource, Chapter},
        duration::Millis,
        ids::{ChapterIdx, EngineId, JobId, SegmentId, TranscriptId, VoiceId},
        job::{Job, JobKind, JobState},
        transcript::{Rendered, Segment, SpeakerRef, Transcript},
        utterances::Utterance,
    };
    use uuid::Uuid;

    use super::{RunFinalizeAudiobook, RunFinalizeAudiobookError};
    use crate::{
        ports::{
            jobs::JobRepository,
            persistence::{
                FinalizedAudioRepository, TranscriptRepository, TranscriptRepositoryError,
            },
            system::IdGenerator,
        },
        testing::{
            FakeM4bWriter, InMemoryBookRepository, InMemoryClipStore,
            InMemoryFinalizedAudioRepository, InMemoryJobRepository, InMemoryTranscriptRepository,
            SequentialIds,
        },
    };

    fn one_segment_transcript(
        id: TranscriptId,
        book: domain::ids::BookId,
        clip: domain::ids::ClipRef,
    ) -> Transcript {
        let segment = Segment {
            id: SegmentId::new(0),
            chapter: ChapterIdx::new(0),
            speaker: SpeakerRef::Narrator,
            text: "Hello, world!".to_owned(),
            render: Rendered {
                voice: VoiceId::parse("en-US-Jenny").unwrap(),
                utterance: Utterance::plain("Hello, world!"),
                clip,
                duration: Millis::new(1000),
            },
        };
        Transcript::new(
            id,
            book,
            EngineId::parse("azure-tts").unwrap(),
            vec![],
            vec![segment],
        )
        .unwrap()
    }

    #[tokio::test]
    async fn run_job_not_found() {
        let transcripts = InMemoryTranscriptRepository::default();
        let books = InMemoryBookRepository::default();
        let clips = InMemoryClipStore::default();
        let writer = FakeM4bWriter::default();
        let audio = InMemoryFinalizedAudioRepository::default();
        let jobs = InMemoryJobRepository::default();
        let missing = JobId::from_uuid(Uuid::nil());

        let err = RunFinalizeAudiobook::new(&transcripts, &books, &clips, &writer, &audio, &jobs)
            .run(missing, TranscriptId::from_uuid(Uuid::nil()))
            .await
            .unwrap_err();
        assert!(matches!(err, RunFinalizeAudiobookError::JobNotFound(id) if id == missing));
    }

    #[tokio::test]
    async fn run_fails_the_job_when_transcript_is_missing() {
        let transcripts = InMemoryTranscriptRepository::default();
        let books = InMemoryBookRepository::default();
        let clips = InMemoryClipStore::default();
        let writer = FakeM4bWriter::default();
        let audio = InMemoryFinalizedAudioRepository::default();
        let jobs = InMemoryJobRepository::default();

        let job_id = JobId::from_uuid(Uuid::nil());
        jobs.save(&Job::new(job_id, JobKind::FinalizeAudiobook))
            .await
            .unwrap();
        let missing_transcript = TranscriptId::from_uuid(Uuid::nil());

        let err = RunFinalizeAudiobook::new(&transcripts, &books, &clips, &writer, &audio, &jobs)
            .run(job_id, missing_transcript)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            RunFinalizeAudiobookError::TranscriptNotFound(id) if id == missing_transcript
        ));
        assert!(matches!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            JobState::Failed { .. }
        ));
    }

    #[tokio::test]
    async fn run_fails_the_job_when_the_book_is_missing() {
        let transcripts = InMemoryTranscriptRepository::default();
        let books = InMemoryBookRepository::default(); // deliberately not seeded
        let clips = InMemoryClipStore::default();
        let writer = FakeM4bWriter::default();
        let audio = InMemoryFinalizedAudioRepository::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();

        let book_id = ids.new_book_id();
        let clip = ids.new_clip_ref();
        clips.seed(clip, "clip-0".to_owned());
        let transcript_id = ids.new_transcript_id();
        transcripts.seed(one_segment_transcript(transcript_id, book_id, clip));

        let job_id = ids.new_job_id();
        jobs.save(&Job::new(job_id, JobKind::FinalizeAudiobook))
            .await
            .unwrap();

        let err = RunFinalizeAudiobook::new(&transcripts, &books, &clips, &writer, &audio, &jobs)
            .run(job_id, transcript_id)
            .await
            .unwrap_err();
        assert!(matches!(err, RunFinalizeAudiobookError::BookNotFound(id) if id == book_id));
        assert!(matches!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            JobState::Failed { .. }
        ));
    }

    #[tokio::test]
    async fn run_fails_the_job_when_a_clip_is_missing() {
        let transcripts = InMemoryTranscriptRepository::default();
        let books = InMemoryBookRepository::default();
        let clips = InMemoryClipStore::default(); // deliberately not seeded
        let writer = FakeM4bWriter::default();
        let audio = InMemoryFinalizedAudioRepository::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();

        let book_id = ids.new_book_id();
        books.seed(
            Book::new(
                book_id,
                "Title",
                "Author",
                BookSource::Epub,
                vec![Chapter::new(None, "Body".to_owned()).unwrap()],
            )
            .unwrap(),
        );
        let clip = ids.new_clip_ref();
        let transcript_id = ids.new_transcript_id();
        transcripts.seed(one_segment_transcript(transcript_id, book_id, clip));

        let job_id = ids.new_job_id();
        jobs.save(&Job::new(job_id, JobKind::FinalizeAudiobook))
            .await
            .unwrap();

        let err = RunFinalizeAudiobook::new(&transcripts, &books, &clips, &writer, &audio, &jobs)
            .run(job_id, transcript_id)
            .await
            .unwrap_err();
        assert!(matches!(err, RunFinalizeAudiobookError::ClipMissing(c) if c == clip));
        assert!(matches!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            JobState::Failed { .. }
        ));
    }

    #[tokio::test]
    async fn run_fails_the_job_when_the_writer_errors() {
        let transcripts = InMemoryTranscriptRepository::default();
        let books = InMemoryBookRepository::default();
        let clips = InMemoryClipStore::default();
        let writer = FakeM4bWriter::default();
        writer.fail_next();
        let audio = InMemoryFinalizedAudioRepository::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();

        let book_id = ids.new_book_id();
        books.seed(
            Book::new(
                book_id,
                "Title",
                "Author",
                BookSource::Epub,
                vec![Chapter::new(None, "Body".to_owned()).unwrap()],
            )
            .unwrap(),
        );
        let clip = ids.new_clip_ref();
        clips.seed(clip, "clip-0".to_owned());
        let transcript_id = ids.new_transcript_id();
        transcripts.seed(one_segment_transcript(transcript_id, book_id, clip));

        let job_id = ids.new_job_id();
        jobs.save(&Job::new(job_id, JobKind::FinalizeAudiobook))
            .await
            .unwrap();

        let err = RunFinalizeAudiobook::new(&transcripts, &books, &clips, &writer, &audio, &jobs)
            .run(job_id, transcript_id)
            .await
            .unwrap_err();
        assert!(matches!(err, RunFinalizeAudiobookError::Writer(_)));
        assert!(matches!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            JobState::Failed { .. }
        ));
    }

    /// Wraps an [`InMemoryTranscriptRepository`], cancelling `job_id` as a
    /// side effect of the first [`TranscriptRepository::get`] call —
    /// simulating a concurrent `CancelJob` landing while
    /// `RunFinalizeAudiobook::run` is already executing, without needing
    /// real concurrency in a test. Mirrors
    /// `analyze_segments::tests::CancelingTranscriptRepository`.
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
            book: domain::ids::BookId,
        ) -> Result<Vec<Transcript>, TranscriptRepositoryError> {
            self.inner.find_by_book(book).await
        }

        async fn delete(&self, id: TranscriptId) -> Result<(), TranscriptRepositoryError> {
            self.inner.delete(id).await
        }
    }

    #[tokio::test]
    async fn run_stops_without_finalizing_once_the_job_is_cancelled() {
        let inner_transcripts = InMemoryTranscriptRepository::default();
        let books = InMemoryBookRepository::default();
        let clips = InMemoryClipStore::default();
        let writer = FakeM4bWriter::default();
        let audio = InMemoryFinalizedAudioRepository::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();

        let book_id = ids.new_book_id();
        books.seed(
            Book::new(
                book_id,
                "Title",
                "Author",
                BookSource::Epub,
                vec![Chapter::new(None, "Body".to_owned()).unwrap()],
            )
            .unwrap(),
        );
        let clip = ids.new_clip_ref();
        clips.seed(clip, "clip-0".to_owned());
        let transcript_id = ids.new_transcript_id();
        inner_transcripts.seed(one_segment_transcript(transcript_id, book_id, clip));

        let job_id = ids.new_job_id();
        jobs.save(&Job::new(job_id, JobKind::FinalizeAudiobook))
            .await
            .unwrap();

        let transcripts = CancelingTranscriptRepository {
            inner: &inner_transcripts,
            jobs: &jobs,
            job_id,
        };

        let outcome =
            RunFinalizeAudiobook::new(&transcripts, &books, &clips, &writer, &audio, &jobs)
                .run(job_id, transcript_id)
                .await
                .unwrap();
        assert_eq!(outcome, None);
        assert_eq!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            &JobState::Cancelled,
        );
        assert!(audio.get(transcript_id).await.unwrap().is_none());
    }
}
