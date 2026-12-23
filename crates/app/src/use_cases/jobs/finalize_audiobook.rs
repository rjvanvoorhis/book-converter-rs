//! `StartFinalizeAudiobook` / `RunFinalizeAudiobook`: builds an `M4bSpec` and
//! writes it via `M4bWriter`, producing a `FinalizedAudio`, then marks the
//! transcript finalized and deletes its clips — the m4b is the finished
//! product from then on.
//!
//! A transcript whose first segments are already sealed into an m4b (one
//! that was finalized, then extended with new chapters) is finalized by
//! *appending*: the existing m4b's chapters are kept as they are and only the
//! unsealed segments' clips are encoded after them. If that m4b is the copy
//! in the audiobook library it is brought home first (nothing appends in
//! place on the network share), and once the new m4b is saved the library's
//! copy is replaced by it in the same job.

use std::sync::Mutex;

use async_trait::async_trait;
use domain::{
    finalized_audio::{FinalizedAudio, FinalizedAudioError},
    ids::{BookId, ClipRef, JobId, TranscriptId},
    job::{Job, JobError, JobKind, JobState, Progress, ProgressError},
    m4b::M4bSpec,
    publication::{LibraryEntry, PublishParams, plan_publication},
};

use crate::ports::{
    jobs::{JobQueue, JobQueueError, JobRepository, JobRepositoryError, JobSubject},
    library::{LibraryPublisher, LibraryPublisherError},
    media::{
        ClipStore, ClipStoreError, M4bBase, M4bWriter, M4bWriterError, MuxClip, MuxControl,
        MuxProgress,
    },
    persistence::{
        BookRepository, BookRepositoryError, FinalizedAudioRepository,
        FinalizedAudioRepositoryError, LibraryEntryRepository, LibraryEntryRepositoryError,
        SeriesRepository, SeriesRepositoryError, TranscriptRepository, TranscriptRepositoryError,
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
    /// use app::ports::jobs::{JobRepository, JobSubject};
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
    /// assert_eq!(jobs.subject(job_id), Some(JobSubject::Transcript(transcript)));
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
        self.jobs
            .save_about(&job, JobSubject::Transcript(transcript))
            .await?;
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
    /// The transcript was already finalized; its clips are gone, so there is
    /// nothing to build an m4b from.
    #[error("transcript {0} has already been finalized")]
    AlreadyFinalized(TranscriptId),
    /// The transcript was edited while its m4b was being written, so the
    /// m4b doesn't match it. Nothing is finalized; finalizing again builds
    /// one that does.
    #[error("transcript {0} changed while it was being finalized")]
    TranscriptChanged(TranscriptId),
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
    /// The transcript repository failed to read or save the transcript.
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
    /// Segments are in a finished audiobook that no longer has a record.
    #[error(
        "transcript {0} has segments in a finished audiobook that no longer exists, so it can't be rebuilt"
    )]
    SealedAudioMissing(TranscriptId),
    /// The audio to build on is in the library, and no library is
    /// configured.
    #[error(
        "the finished audio of transcript {0} is in the audiobook library, and no library is configured"
    )]
    NoLibraryConfigured(TranscriptId),
    /// The audio is in the library and has no local path to come back to.
    #[error(
        "the finished audio of transcript {0} exists only in the library and can't be brought back"
    )]
    LibraryAudioNotRestorable(TranscriptId),
    /// The library entry repository failed.
    #[error(transparent)]
    Entries(#[from] LibraryEntryRepositoryError),
    /// The library failed to bring the audio home.
    #[error(transparent)]
    Publisher(#[from] LibraryPublisherError),
    /// The series repository failed.
    #[error(transparent)]
    Series(#[from] SeriesRepositoryError),
    /// The new chapters were appended and the m4b is complete on local disk,
    /// but putting it back in the library failed. The old library copy is
    /// already gone; "Send to library" retries.
    #[error(
        "the audiobook was finalized and is on local disk, but the library could not be updated ({1}); send it to the library again"
    )]
    LibraryNotUpdated(TranscriptId, String),
}

/// Builds an already-rendered transcript's finished m4b and persists it.
pub struct RunFinalizeAudiobook<T, B, L, W, F, J, E, S, P> {
    transcripts: T,
    books: B,
    clips: L,
    writer: W,
    audio: F,
    jobs: J,
    entries: E,
    series: S,
    publisher: Option<P>,
}

impl<T, B, L, W, F, J, E, S, P> RunFinalizeAudiobook<T, B, L, W, F, J, E, S, P>
where
    T: TranscriptRepository,
    B: BookRepository,
    L: ClipStore,
    W: M4bWriter,
    F: FinalizedAudioRepository,
    J: JobRepository + Sync,
    E: LibraryEntryRepository,
    S: SeriesRepository,
    P: LibraryPublisher,
{
    /// Creates the use case over `transcripts`, `books`, `clips`, `writer`,
    /// `audio`, `jobs`, and the library's `entries`, `series` and `publisher`. With no
    /// `publisher`, a transcript whose audio is in the library can't be
    /// extended.
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        transcripts: T,
        books: B,
        clips: L,
        writer: W,
        audio: F,
        jobs: J,
        entries: E,
        series: S,
        publisher: Option<P>,
    ) -> Self {
        Self {
            transcripts,
            books,
            clips,
            writer,
            audio,
            jobs,
            entries,
            series,
            publisher,
        }
    }

    /// Runs the `job` previously queued by [`StartFinalizeAudiobook`]:
    /// fetches `transcript` and its book, builds an [`M4bSpec`] from their
    /// chapter boundaries, resolves every segment's clip to a handle, muxes
    /// them via [`M4bWriter::write`], and persists the resulting
    /// [`FinalizedAudio`]. Then marks the transcript finalized
    /// ([`domain::transcript::Transcript::mark_finalized`]) and deletes
    /// every segment's clip: the m4b is the finished product, and the
    /// transcript's text stays readable but its audio can no longer be
    /// edited. Deleting clips is best-effort — a clip that fails to delete
    /// is left on disk rather than failing a job whose m4b is already done.
    ///
    /// A transcript with sealed segments (see
    /// [`domain::transcript::Transcript::seal_through`]) is finalized by
    /// [`M4bWriter::append`]: the existing m4b keeps its first chapters and
    /// only the unsealed segments' clips are encoded after them. A fully
    /// sealed transcript whose m4b is stale (an update only removed chapters
    /// from it) is rebuilt by cutting, with no clips. If the m4b is the copy
    /// in the audiobook library, it is retrieved to its local path first;
    /// once the new m4b is saved the library's copy is removed and the new
    /// one uploaded to where publishing would put it (the book's library work
    /// if linked, otherwise its shelf location), and the entry is saved for
    /// it, as `RunPublishAudiobook`'s replace path does. If that upload
    /// fails the job fails with
    /// [`RunFinalizeAudiobookError::LibraryNotUpdated`]: the m4b is complete
    /// on local disk, the book has no library entry, and sending it to the
    /// library again is the retry. This does not ask the library whether the
    /// audio is present: it acts on the recorded entry and the file, and
    /// fails if the file isn't there.
    ///
    /// Reports [`domain::job::Progress`] in segments whose audio has been
    /// encoded, as the writer reports them, plus one final unit for writing
    /// the finished file — so the total is the segment count plus one, or
    /// plus two when the audio is in the library (the last unit is the
    /// library update).
    /// Resolving clip handles is not counted, and neither is each segment
    /// landing in the file: both are quick, and the encode is where the
    /// time goes. Checks `job`'s own stored state as each
    /// report lands, so a concurrent
    /// [`super::super::job_control::CancelJob`] makes the writer abandon
    /// the mux — returning `Ok(None)` in that case, leaving `job`'s state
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
    /// use domain::markup::Marks;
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
    ///     FakeLibraryPublisher, FakeM4bWriter, InMemoryBookRepository, InMemoryClipStore,
    ///     InMemoryFinalizedAudioRepository, InMemoryJobRepository,
    ///     InMemoryLibraryEntryRepository, InMemorySeriesRepository, InMemoryTranscriptRepository,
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
    /// let entries = InMemoryLibraryEntryRepository::default();
    /// let series = InMemorySeriesRepository::default();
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
    ///     marks: Marks::none(),
    ///     spoken: None,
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
    /// let finalized = RunFinalizeAudiobook::new(&transcripts, &books, &clips, &writer, &audio, &jobs, &entries, &series, None::<&FakeLibraryPublisher>)
    ///     .run(job_id, transcript_id)
    ///     .await?
    ///     .unwrap();
    ///
    /// assert_eq!(finalized.transcript(), transcript_id);
    /// assert_eq!(writer.last_write().unwrap().1, vec!["clip-0".to_owned()]);
    /// assert_eq!(audio.get(transcript_id).await?.unwrap(), finalized);
    /// assert_eq!(jobs.get(job_id).await?.unwrap().state(), &JobState::Succeeded);
    ///
    /// // The transcript is now read-only, and its clips are gone.
    /// use app::ports::{media::ClipStore, persistence::TranscriptRepository};
    /// assert!(transcripts.get(transcript_id).await?.unwrap().is_finalized());
    /// assert_eq!(clips.get(clip).await?, None);
    ///
    /// // So it can't be finalized again.
    /// let again = ids.new_job_id();
    /// jobs.save(&Job::new(again, JobKind::FinalizeAudiobook)).await?;
    /// let err = RunFinalizeAudiobook::new(&transcripts, &books, &clips, &writer, &audio, &jobs, &entries, &series, None::<&FakeLibraryPublisher>)
    ///     .run(again, transcript_id)
    ///     .await;
    /// assert!(err.is_err());
    /// assert!(matches!(jobs.get(again).await?.unwrap().state(), JobState::Failed { .. }));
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

    #[allow(clippy::too_many_lines)]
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
        let existing = self.audio.get(transcript_id).await?;
        if transcript.is_finalized()
            && existing
                .as_ref()
                .is_some_and(|audio| !audio.is_stale_for(&transcript))
        {
            return Err(RunFinalizeAudiobookError::AlreadyFinalized(transcript_id));
        }
        let sealed = transcript.sealed_len();

        let spec =
            M4bSpec::build(&transcript, book.chapters()).with_tags(book.title(), book.author());
        let tail = &transcript.segments()[sealed..];

        // With sealed segments there is an m4b to build on. If it is the copy
        // in the library, it is brought home first (nothing appends in place
        // there) and replaced at the end.
        let in_library: Option<(LibraryEntry, &P)> = if sealed == 0 {
            None
        } else {
            match self
                .entries
                .get(book.id())
                .await?
                .filter(|entry| entry.holds(transcript_id))
            {
                None => None,
                Some(entry) => {
                    let publisher = self.publisher.as_ref().ok_or(
                        RunFinalizeAudiobookError::NoLibraryConfigured(transcript_id),
                    )?;
                    Some((entry, publisher))
                }
            }
        };

        // `+ 1` for writing the finished file once every segment's audio is
        // encoded, and one more for updating the library copy.
        let segments =
            u32::try_from(tail.len()).expect("a book has far fewer than u32::MAX segments");
        let total = segments
            .checked_add(1 + u32::from(in_library.is_some()))
            .expect("a book has far fewer than u32::MAX segments");
        let Some(started) = advance_progress(&self.jobs, job_id, Progress::new(0, total)?).await?
        else {
            return Ok(None);
        };
        *job = started;

        let base = if sealed == 0 {
            None
        } else {
            let audio =
                existing.ok_or(RunFinalizeAudiobookError::SealedAudioMissing(transcript_id))?;
            if let Some((entry, publisher)) = &in_library {
                if audio.path() == entry.handle() {
                    return Err(RunFinalizeAudiobookError::LibraryAudioNotRestorable(
                        transcript_id,
                    ));
                }
                publisher.retrieve(entry.handle(), audio.path()).await?;
            }
            Some(M4bBase {
                handle: audio.path().to_owned(),
                chapters: transcript.sealed_chapters(),
            })
        };

        let mut clips = Vec::with_capacity(tail.len());
        for segment in tail {
            let handle = self
                .clips
                .get(segment.render.clip)
                .await?
                .ok_or(RunFinalizeAudiobookError::ClipMissing(segment.render.clip))?;
            clips.push(MuxClip {
                handle,
                duration: segment.render.duration,
            });
        }

        let reporter = MuxReporter {
            jobs: &self.jobs,
            job_id,
            segments,
            total,
            failure: Mutex::new(None),
        };
        let written = match &base {
            Some(base) => {
                self.writer
                    .append(transcript_id, base, &spec, &clips, &reporter)
                    .await?
            }
            None => {
                self.writer
                    .write(transcript_id, &spec, &clips, &reporter)
                    .await?
            }
        };
        if let Some(error) = reporter.take_failure() {
            return Err(error);
        }
        let Some(path) = written else {
            // The reporter saw the job cancelled and told the writer to stop.
            return Ok(None);
        };

        // The file is written; with a library copy still to replace, the last
        // unit is saved after that.
        let written_at = total - u32::from(in_library.is_some());
        let Some(updated) =
            advance_progress(&self.jobs, job_id, Progress::new(written_at, total)?).await?
        else {
            // Cancelled right as the mux finished — the file is written, but
            // don't persist a `FinalizedAudio` over a job that's now
            // `Cancelled`.
            return Ok(None);
        };
        *job = updated;

        // Re-fetched rather than reusing `transcript`: saving the finalized
        // flag from that copy would undo any edit made during the write.
        let mut current = self
            .transcripts
            .get(transcript_id)
            .await?
            .ok_or(RunFinalizeAudiobookError::TranscriptNotFound(transcript_id))?;
        if current.revision() != transcript.revision() {
            return Err(RunFinalizeAudiobookError::TranscriptChanged(transcript_id));
        }

        let finalized = FinalizedAudio::new(&current, &path)?;
        self.audio.save(&finalized).await?;
        current.mark_finalized();
        self.transcripts.save(&current).await?;

        // Only the unsealed segments still have clips.
        for segment in &current.segments()[sealed..] {
            // Best-effort: the m4b is done, so a clip that won't delete is
            // only wasted disk, not a reason to fail the job.
            let _ = self.clips.delete(segment.render.clip).await;
        }
        if let Some((entry, publisher)) = in_library {
            // Plan where the updated audio goes, ignoring the entry being
            // replaced (with it, `plan_publication` reports
            // `AlreadyInLibrary`).
            let all_series = self.series.list().await?;
            let link = self.entries.get_link(book.id()).await?;
            let params = PublishParams {
                transcript: transcript_id,
                series: None,
                replace: false,
            };
            let plan = plan_publication(
                &params,
                &current,
                Some(&finalized),
                &book,
                &all_series,
                None,
                link.as_ref(),
            );
            // Record first, then remove, then upload: the same order as
            // `RunPublishAudiobook`. A crash between the first two leaves a
            // stray library file, never a record of a missing one; removing
            // before uploading lets the upload's rescan see both changes.
            self.entries.delete(entry.book()).await?;
            let _ = publisher.remove(entry.handle()).await;
            let republished = match plan {
                Ok(plan) => match publisher.upload(finalized.path(), plan.placement()).await {
                    Ok(handle) => plan
                        .entry_at(&handle)
                        .map(|entry| (entry, handle))
                        .map_err(|error| error.to_string()),
                    Err(error) => Err(error.to_string()),
                },
                Err(problems) => Err(super::join_problems(&problems)),
            };
            match republished {
                Ok((new_entry, handle)) => {
                    self.entries.save(&new_entry).await?;
                    if finalized.path() != handle {
                        // Best-effort: a local copy that won't delete is only
                        // wasted disk.
                        let _ = publisher.discard(finalized.path()).await;
                    }
                    // Best-effort: a stale library record is cosmetic.
                    let _ = publisher.moved(entry.handle(), &handle).await;
                }
                Err(reason) => {
                    return Err(RunFinalizeAudiobookError::LibraryNotUpdated(
                        transcript_id,
                        reason,
                    ));
                }
            }
            let Some(last) =
                advance_progress(&self.jobs, job_id, Progress::new(total, total)?).await?
            else {
                return Ok(None);
            };
            *job = last;
        }
        Ok(Some(finalized))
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
) -> Result<Option<Job>, RunFinalizeAudiobookError> {
    let mut current = jobs
        .get(job_id)
        .await?
        .ok_or(RunFinalizeAudiobookError::JobNotFound(job_id))?;
    if matches!(current.state(), JobState::Cancelled) {
        return Ok(None);
    }
    current.advance(progress)?;
    jobs.save(&current).await?;
    Ok(Some(current))
}

/// Turns the writer's "this many clips encoded" reports into job progress,
/// and tells the writer to stop once the job has been cancelled.
struct MuxReporter<'a, J> {
    jobs: &'a J,
    job_id: JobId,
    /// How many segments the transcript has.
    segments: u32,
    /// The job's total: `segments` plus the write, plus the library update
    /// when there is one.
    total: u32,
    /// The first error hit while saving progress. The writer is told to
    /// stop, and `finalize` returns this once it has.
    failure: Mutex<Option<RunFinalizeAudiobookError>>,
}

impl<J> MuxReporter<'_, J> {
    fn take_failure(&self) -> Option<RunFinalizeAudiobookError> {
        self.failure
            .lock()
            .expect("nothing panics while holding this lock")
            .take()
    }
}

impl<J: JobRepository + Sync> MuxReporter<'_, J> {
    /// Remembers `error` for `finalize` to return, and stops the writer.
    fn fail(&self, error: RunFinalizeAudiobookError) -> MuxControl {
        self.failure
            .lock()
            .expect("nothing panics while holding this lock")
            .get_or_insert(error);
        MuxControl::Stop
    }
}

#[async_trait]
impl<J: JobRepository + Sync> MuxProgress for MuxReporter<'_, J> {
    async fn clips_encoded(&self, count: usize) -> MuxControl {
        let completed = u32::try_from(count).unwrap_or(u32::MAX).min(self.segments);
        let advanced = match Progress::new(completed, self.total) {
            Ok(progress) => advance_progress(self.jobs, self.job_id, progress).await,
            Err(error) => Err(error.into()),
        };
        match advanced {
            Ok(Some(_)) => MuxControl::Continue,
            Ok(None) => MuxControl::Stop,
            Err(error) => self.fail(error),
        }
    }

    /// Writing the file is one unit of progress however many clips are in
    /// it so far, so this saves nothing; it only notices a cancel.
    async fn clips_written(&self, _count: usize) -> MuxControl {
        match self.jobs.get(self.job_id).await {
            Ok(Some(job)) if matches!(job.state(), JobState::Cancelled) => MuxControl::Stop,
            Ok(Some(_)) => MuxControl::Continue,
            Ok(None) => self.fail(RunFinalizeAudiobookError::JobNotFound(self.job_id)),
            Err(error) => self.fail(error.into()),
        }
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
            jobs::{JobRepository, JobRepositoryError, JobSubject},
            media::{
                ClipStore, M4bBase, M4bWriter, M4bWriterError, MuxClip, MuxControl, MuxProgress,
            },
            persistence::{
                FinalizedAudioRepository, LibraryEntryRepository, TranscriptRepository,
                TranscriptRepositoryError,
            },
            system::IdGenerator,
        },
        testing::{
            FakeLibraryPublisher, FakeM4bWriter, InMemoryBookRepository, InMemoryClipStore,
            InMemoryFinalizedAudioRepository, InMemoryJobRepository,
            InMemoryLibraryEntryRepository, InMemorySeriesRepository, InMemoryTranscriptRepository,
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
            marks: domain::markup::Marks::none(),
            spoken: None,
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
        let entries = InMemoryLibraryEntryRepository::default();
        let series = InMemorySeriesRepository::default();
        let jobs = InMemoryJobRepository::default();
        let missing = JobId::from_uuid(Uuid::nil());

        let err = RunFinalizeAudiobook::new(
            &transcripts,
            &books,
            &clips,
            &writer,
            &audio,
            &jobs,
            &entries,
            &series,
            None::<&FakeLibraryPublisher>,
        )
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
        let entries = InMemoryLibraryEntryRepository::default();
        let series = InMemorySeriesRepository::default();
        let jobs = InMemoryJobRepository::default();

        let job_id = JobId::from_uuid(Uuid::nil());
        jobs.save(&Job::new(job_id, JobKind::FinalizeAudiobook))
            .await
            .unwrap();
        let missing_transcript = TranscriptId::from_uuid(Uuid::nil());

        let err = RunFinalizeAudiobook::new(
            &transcripts,
            &books,
            &clips,
            &writer,
            &audio,
            &jobs,
            &entries,
            &series,
            None::<&FakeLibraryPublisher>,
        )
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
        let entries = InMemoryLibraryEntryRepository::default();
        let series = InMemorySeriesRepository::default();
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

        let err = RunFinalizeAudiobook::new(
            &transcripts,
            &books,
            &clips,
            &writer,
            &audio,
            &jobs,
            &entries,
            &series,
            None::<&FakeLibraryPublisher>,
        )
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
        let entries = InMemoryLibraryEntryRepository::default();
        let series = InMemorySeriesRepository::default();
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

        let err = RunFinalizeAudiobook::new(
            &transcripts,
            &books,
            &clips,
            &writer,
            &audio,
            &jobs,
            &entries,
            &series,
            None::<&FakeLibraryPublisher>,
        )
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
        let entries = InMemoryLibraryEntryRepository::default();
        let series = InMemorySeriesRepository::default();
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

        let err = RunFinalizeAudiobook::new(
            &transcripts,
            &books,
            &clips,
            &writer,
            &audio,
            &jobs,
            &entries,
            &series,
            None::<&FakeLibraryPublisher>,
        )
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
    async fn run_stops_without_finalizing_once_the_job_is_cancelled() {
        let inner_transcripts = InMemoryTranscriptRepository::default();
        let books = InMemoryBookRepository::default();
        let clips = InMemoryClipStore::default();
        let writer = FakeM4bWriter::default();
        let audio = InMemoryFinalizedAudioRepository::default();
        let entries = InMemoryLibraryEntryRepository::default();
        let series = InMemorySeriesRepository::default();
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

        let outcome = RunFinalizeAudiobook::new(
            &transcripts,
            &books,
            &clips,
            &writer,
            &audio,
            &jobs,
            &entries,
            &series,
            None::<&FakeLibraryPublisher>,
        )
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

    /// Wraps an [`InMemoryJobRepository`], recording the progress of every
    /// running job saved through it.
    struct RecordingJobRepository<'a> {
        inner: &'a InMemoryJobRepository,
        seen: std::sync::Mutex<Vec<(u32, u32)>>,
    }

    impl JobRepository for RecordingJobRepository<'_> {
        async fn save(&self, job: &Job) -> Result<(), JobRepositoryError> {
            if let JobState::Running { progress } = job.state() {
                self.seen
                    .lock()
                    .unwrap()
                    .push((progress.completed(), progress.total()));
            }
            self.inner.save(job).await
        }

        async fn save_about(
            &self,
            job: &Job,
            subject: JobSubject,
        ) -> Result<(), JobRepositoryError> {
            self.inner.save_about(job, subject).await
        }

        async fn get(&self, id: JobId) -> Result<Option<Job>, JobRepositoryError> {
            self.inner.get(id).await
        }

        async fn record(
            &self,
            id: JobId,
        ) -> Result<Option<crate::ports::jobs::JobRecord>, JobRepositoryError> {
            self.inner.record(id).await
        }

        async fn list(&self) -> Result<Vec<crate::ports::jobs::JobRecord>, JobRepositoryError> {
            self.inner.list().await
        }

        async fn delete(&self, id: JobId) -> Result<(), JobRepositoryError> {
            self.inner.delete(id).await
        }
    }

    fn three_segment_transcript(
        id: TranscriptId,
        book: domain::ids::BookId,
        clips: [domain::ids::ClipRef; 3],
    ) -> Transcript {
        let segments = clips
            .into_iter()
            .zip(0..)
            .map(|(clip, index)| Segment {
                id: SegmentId::new(index),
                chapter: ChapterIdx::new(0),
                speaker: SpeakerRef::Narrator,
                text: "Hello, world!".to_owned(),
                marks: domain::markup::Marks::none(),
                spoken: None,
                render: Rendered {
                    voice: VoiceId::parse("en-US-Jenny").unwrap(),
                    utterance: Utterance::plain("Hello, world!"),
                    clip,
                    duration: Millis::new(1000),
                },
            })
            .collect();
        Transcript::new(
            id,
            book,
            EngineId::parse("azure-tts").unwrap(),
            vec![],
            segments,
        )
        .unwrap()
    }

    /// Seeds a one-chapter book and a three-segment transcript of it, with
    /// every clip present in `clips`.
    fn seed_three_segments(
        ids: &SequentialIds,
        books: &InMemoryBookRepository,
        clips: &InMemoryClipStore,
        transcripts: &InMemoryTranscriptRepository,
    ) -> TranscriptId {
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
        let refs = [ids.new_clip_ref(), ids.new_clip_ref(), ids.new_clip_ref()];
        for (index, clip) in refs.iter().enumerate() {
            clips.seed(*clip, format!("clip-{index}"));
        }
        let transcript_id = ids.new_transcript_id();
        transcripts.seed(three_segment_transcript(transcript_id, book_id, refs));
        transcript_id
    }

    #[tokio::test]
    async fn run_reports_progress_as_the_writer_encodes_clips() {
        let transcripts = InMemoryTranscriptRepository::default();
        let books = InMemoryBookRepository::default();
        let clips = InMemoryClipStore::default();
        let writer = FakeM4bWriter::default();
        let audio = InMemoryFinalizedAudioRepository::default();
        let entries = InMemoryLibraryEntryRepository::default();
        let series = InMemorySeriesRepository::default();
        let inner_jobs = InMemoryJobRepository::default();
        let jobs = RecordingJobRepository {
            inner: &inner_jobs,
            seen: std::sync::Mutex::default(),
        };
        let ids = SequentialIds::default();
        let transcript_id = seed_three_segments(&ids, &books, &clips, &transcripts);

        let job_id = ids.new_job_id();
        inner_jobs
            .save(&Job::new(job_id, JobKind::FinalizeAudiobook))
            .await
            .unwrap();

        RunFinalizeAudiobook::new(
            &transcripts,
            &books,
            &clips,
            &writer,
            &audio,
            &jobs,
            &entries,
            &series,
            None::<&FakeLibraryPublisher>,
        )
        .run(job_id, transcript_id)
        .await
        .unwrap()
        .unwrap();

        // `Job::start` (0/0), the first tick, one per clip encoded, then
        // the last unit once the file is written.
        assert_eq!(
            *jobs.seen.lock().unwrap(),
            vec![(0, 0), (0, 4), (1, 4), (2, 4), (3, 4), (4, 4)],
        );
        assert_eq!(
            inner_jobs.get(job_id).await.unwrap().unwrap().state(),
            &JobState::Succeeded,
        );
    }

    /// An [`M4bWriter`] that cancels `job_id` partway through, the way a
    /// concurrent `CancelJob` would while ffmpeg is running, and records
    /// what its progress hook answered.
    struct CancelledMidMuxWriter<'a> {
        jobs: &'a InMemoryJobRepository,
        job_id: JobId,
        answers: std::sync::Mutex<Vec<MuxControl>>,
    }

    impl M4bWriter for CancelledMidMuxWriter<'_> {
        async fn write(
            &self,
            _transcript: TranscriptId,
            _spec: &domain::m4b::M4bSpec,
            _clips: &[MuxClip],
            progress: &dyn MuxProgress,
        ) -> Result<Option<String>, M4bWriterError> {
            let first = progress.clips_encoded(1).await;
            let mut job = self.jobs.get(self.job_id).await.unwrap().unwrap();
            job.cancel().unwrap();
            self.jobs.save(&job).await.unwrap();
            let second = progress.clips_encoded(2).await;
            self.answers.lock().unwrap().extend([first, second]);
            Ok(None)
        }

        async fn append(
            &self,
            _transcript: TranscriptId,
            _base: &M4bBase,
            _spec: &domain::m4b::M4bSpec,
            _clips: &[MuxClip],
            _progress: &dyn MuxProgress,
        ) -> Result<Option<String>, M4bWriterError> {
            Err(M4bWriterError(
                std::io::Error::other("this writer never appends").into(),
            ))
        }
    }

    #[tokio::test]
    async fn run_tells_the_writer_to_stop_once_the_job_is_cancelled_mid_mux() {
        let transcripts = InMemoryTranscriptRepository::default();
        let books = InMemoryBookRepository::default();
        let clips = InMemoryClipStore::default();
        let audio = InMemoryFinalizedAudioRepository::default();
        let entries = InMemoryLibraryEntryRepository::default();
        let series = InMemorySeriesRepository::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();
        let transcript_id = seed_three_segments(&ids, &books, &clips, &transcripts);

        let job_id = ids.new_job_id();
        jobs.save(&Job::new(job_id, JobKind::FinalizeAudiobook))
            .await
            .unwrap();
        let writer = CancelledMidMuxWriter {
            jobs: &jobs,
            job_id,
            answers: std::sync::Mutex::default(),
        };

        let outcome = RunFinalizeAudiobook::new(
            &transcripts,
            &books,
            &clips,
            &writer,
            &audio,
            &jobs,
            &entries,
            &series,
            None::<&FakeLibraryPublisher>,
        )
        .run(job_id, transcript_id)
        .await
        .unwrap();

        assert_eq!(outcome, None);
        assert_eq!(
            *writer.answers.lock().unwrap(),
            vec![MuxControl::Continue, MuxControl::Stop],
        );
        assert_eq!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            &JobState::Cancelled,
        );
        assert!(audio.get(transcript_id).await.unwrap().is_none());
    }

    /// A three-chapter book and a transcript with one segment per chapter, the
    /// first `sealed` of which are sealed (and so have no clip in the store).
    struct AppendFixture {
        transcripts: InMemoryTranscriptRepository,
        books: InMemoryBookRepository,
        clips: InMemoryClipStore,
        writer: FakeM4bWriter,
        audio: InMemoryFinalizedAudioRepository,
        jobs: InMemoryJobRepository,
        entries: InMemoryLibraryEntryRepository,
        series: InMemorySeriesRepository,
        publisher: FakeLibraryPublisher,
        book_id: domain::ids::BookId,
        transcript_id: TranscriptId,
        job_id: JobId,
        refs: [domain::ids::ClipRef; 3],
    }

    impl AppendFixture {
        /// `audio` is the `(path, revision)` of the m4b on record, if any.
        async fn new(sealed: usize, audio: Option<(&str, u64)>) -> Self {
            let fixture = Self {
                transcripts: InMemoryTranscriptRepository::default(),
                books: InMemoryBookRepository::default(),
                clips: InMemoryClipStore::default(),
                writer: FakeM4bWriter::default(),
                audio: InMemoryFinalizedAudioRepository::default(),
                jobs: InMemoryJobRepository::default(),
                entries: InMemoryLibraryEntryRepository::default(),
                series: InMemorySeriesRepository::default(),
                publisher: FakeLibraryPublisher::default(),
                book_id: domain::ids::BookId::from_uuid(Uuid::from_u128(1)),
                transcript_id: TranscriptId::from_uuid(Uuid::from_u128(2)),
                job_id: JobId::from_uuid(Uuid::from_u128(3)),
                refs: [10, 11, 12].map(|n| domain::ids::ClipRef::from_uuid(Uuid::from_u128(n))),
            };
            fixture.books.seed(
                Book::new(
                    fixture.book_id,
                    "Title",
                    "Author",
                    BookSource::Epub,
                    (0..3)
                        .map(|n| {
                            Chapter::new(Some(&format!("Chapter {n}")), "Body.".to_owned()).unwrap()
                        })
                        .collect(),
                )
                .unwrap(),
            );
            let segments = fixture
                .refs
                .into_iter()
                .zip(0..)
                .map(|(clip, index)| Segment {
                    id: SegmentId::new(index),
                    chapter: ChapterIdx::new(index),
                    speaker: SpeakerRef::Narrator,
                    text: "Hello, world!".to_owned(),
                    marks: domain::markup::Marks::none(),
                    spoken: None,
                    render: Rendered {
                        voice: VoiceId::parse("en-US-Jenny").unwrap(),
                        utterance: Utterance::plain("Hello, world!"),
                        clip,
                        duration: Millis::new(1000),
                    },
                })
                .collect();
            let mut transcript = Transcript::new(
                fixture.transcript_id,
                fixture.book_id,
                EngineId::parse("azure-tts").unwrap(),
                vec![],
                segments,
            )
            .unwrap();
            transcript.seal_through(sealed).unwrap();
            fixture.transcripts.seed(transcript);
            for (index, clip) in fixture.refs.iter().enumerate().skip(sealed) {
                fixture.clips.seed(*clip, format!("clip-{index}"));
            }
            if let Some((path, revision)) = audio {
                fixture.audio.seed(
                    domain::finalized_audio::FinalizedAudio::from_stored(
                        fixture.transcript_id,
                        revision,
                        path,
                    )
                    .unwrap(),
                );
            }
            fixture
                .jobs
                .save(&Job::new(fixture.job_id, JobKind::FinalizeAudiobook))
                .await
                .unwrap();
            fixture
        }

        /// Puts the transcript's audio in the library under `handle`.
        fn put_in_library(&self, handle: &str) {
            self.entries.seed(
                domain::publication::LibraryEntry::new(self.book_id, self.transcript_id, handle)
                    .unwrap(),
            );
        }

        async fn run(
            &self,
            with_publisher: bool,
        ) -> Result<Option<domain::finalized_audio::FinalizedAudio>, RunFinalizeAudiobookError>
        {
            let publisher = with_publisher.then_some(&self.publisher);
            RunFinalizeAudiobook::new(
                &self.transcripts,
                &self.books,
                &self.clips,
                &self.writer,
                &self.audio,
                &self.jobs,
                &self.entries,
                &self.series,
                publisher,
            )
            .run(self.job_id, self.transcript_id)
            .await
        }

        async fn job_state(&self) -> JobState {
            self.jobs
                .get(self.job_id)
                .await
                .unwrap()
                .unwrap()
                .state()
                .clone()
        }
    }

    #[tokio::test]
    async fn run_appends_unsealed_segments_to_the_existing_m4b() {
        let fixture = AppendFixture::new(2, Some(("m4b://old", 0))).await;

        fixture.run(false).await.unwrap().unwrap();

        assert_eq!(
            fixture.writer.last_append(),
            Some((
                fixture.transcript_id,
                M4bBase {
                    handle: "m4b://old".to_owned(),
                    chapters: 2,
                },
                vec!["clip-2".to_owned()],
            ))
        );
        assert_eq!(fixture.writer.last_write(), None);
        let transcript = fixture
            .transcripts
            .get(fixture.transcript_id)
            .await
            .unwrap()
            .unwrap();
        assert!(transcript.is_finalized());
        assert_eq!(fixture.clips.get(fixture.refs[2]).await.unwrap(), None);
        // The sealed segments never had clips in the store, and still don't.
        assert_eq!(fixture.clips.get(fixture.refs[0]).await.unwrap(), None);
        assert_eq!(fixture.job_state().await, JobState::Succeeded);
    }

    #[tokio::test]
    async fn run_fails_when_sealed_audio_is_missing() {
        let fixture = AppendFixture::new(1, None).await;

        let err = fixture.run(false).await.unwrap_err();

        assert!(matches!(
            err,
            RunFinalizeAudiobookError::SealedAudioMissing(id) if id == fixture.transcript_id
        ));
        assert!(matches!(fixture.job_state().await, JobState::Failed { .. }));
    }

    #[tokio::test]
    async fn run_rebuilds_a_fully_sealed_transcript_whose_m4b_is_stale() {
        // The m4b was written at revision 7; the transcript is at 0.
        let fixture = AppendFixture::new(3, Some(("m4b://old", 7))).await;

        fixture.run(false).await.unwrap().unwrap();

        let (_, base, clips) = fixture.writer.last_append().unwrap();
        assert_eq!(base.chapters, 3);
        assert!(clips.is_empty());
        assert_eq!(fixture.job_state().await, JobState::Succeeded);
    }

    #[tokio::test]
    async fn run_brings_library_audio_home_before_appending() {
        let fixture = AppendFixture::new(2, Some(("m4b://old", 0))).await;
        fixture.put_in_library("library://x");

        fixture.run(true).await.unwrap().unwrap();

        assert_eq!(
            fixture.publisher.retrieved(),
            vec![("library://x".to_owned(), "m4b://old".to_owned())]
        );
        assert_eq!(fixture.publisher.removed(), vec!["library://x".to_owned()]);
        // The update goes back: one upload, recorded for the same transcript.
        let uploaded = fixture.publisher.uploaded();
        assert_eq!(uploaded.len(), 1);
        let entry = fixture.entries.get(fixture.book_id).await.unwrap().unwrap();
        assert!(entry.holds(fixture.transcript_id));
    }

    #[tokio::test]
    async fn finalizing_audio_in_the_library_puts_the_update_back() {
        let fixture = AppendFixture::new(2, Some(("m4b://old", 0))).await;
        fixture.put_in_library("library://x");

        let finalized = fixture.run(true).await.unwrap().unwrap();

        let uploaded = fixture.publisher.uploaded();
        assert_eq!(uploaded.len(), 1);
        assert_eq!(uploaded[0].0, finalized.path());
        let entry = fixture.entries.get(fixture.book_id).await.unwrap().unwrap();
        assert_eq!(entry.transcript(), fixture.transcript_id);
        assert_eq!(entry.handle(), "library://Author/Title");
        assert_eq!(
            fixture.publisher.retrieved(),
            vec![("library://x".to_owned(), "m4b://old".to_owned())]
        );
        assert_eq!(fixture.publisher.removed(), vec!["library://x".to_owned()]);
        assert_eq!(
            fixture.publisher.moved_calls(),
            vec![(
                "library://x".to_owned(),
                "library://Author/Title".to_owned()
            )]
        );
        assert_eq!(
            fixture.publisher.discarded(),
            vec![finalized.path().to_owned()]
        );
        assert_eq!(fixture.job_state().await, JobState::Succeeded);
    }

    #[tokio::test]
    async fn a_failed_library_update_leaves_the_audio_local_and_fails_the_job() {
        let fixture = AppendFixture::new(2, Some(("m4b://old", 0))).await;
        fixture.put_in_library("library://x");
        fixture.publisher.fail_next();

        let err = fixture.run(true).await.unwrap_err();

        assert!(matches!(
            err,
            RunFinalizeAudiobookError::LibraryNotUpdated(id, _) if id == fixture.transcript_id
        ));
        assert!(matches!(fixture.job_state().await, JobState::Failed { .. }));
        assert_eq!(fixture.entries.get(fixture.book_id).await.unwrap(), None);
        let transcript = fixture
            .transcripts
            .get(fixture.transcript_id)
            .await
            .unwrap()
            .unwrap();
        assert!(transcript.is_finalized());
        assert!(
            fixture
                .audio
                .get(fixture.transcript_id)
                .await
                .unwrap()
                .is_some()
        );
        assert!(fixture.publisher.discarded().is_empty());
        assert!(fixture.publisher.moved_calls().is_empty());
    }

    #[tokio::test]
    async fn a_linked_book_is_put_back_into_its_library_work() {
        let fixture = AppendFixture::new(2, Some(("m4b://old", 0))).await;
        fixture.put_in_library("library://x");
        fixture
            .entries
            .seed_link(domain::publication::LibraryLink::new(fixture.book_id, "work-1").unwrap());

        fixture.run(true).await.unwrap().unwrap();

        let uploaded = fixture.publisher.uploaded();
        assert_eq!(uploaded.len(), 1);
        assert!(matches!(
            &uploaded[0].1,
            domain::publication::Placement::Existing { work, .. } if work == "work-1"
        ));
        assert_eq!(fixture.job_state().await, JobState::Succeeded);
    }

    #[tokio::test]
    async fn run_fails_without_a_library_when_the_audio_is_in_it() {
        let fixture = AppendFixture::new(2, Some(("m4b://old", 0))).await;
        fixture.put_in_library("library://x");

        let err = fixture.run(false).await.unwrap_err();

        assert!(matches!(
            err,
            RunFinalizeAudiobookError::NoLibraryConfigured(id) if id == fixture.transcript_id
        ));
        assert!(
            fixture
                .entries
                .get(fixture.book_id)
                .await
                .unwrap()
                .is_some()
        );
        assert!(matches!(fixture.job_state().await, JobState::Failed { .. }));
    }

    #[tokio::test]
    async fn run_refuses_library_audio_with_no_local_home() {
        // The recorded local path *is* the library's handle: nowhere to bring
        // the audio back to.
        let fixture = AppendFixture::new(2, Some(("library://x", 0))).await;
        fixture.put_in_library("library://x");

        let err = fixture.run(true).await.unwrap_err();

        assert!(matches!(
            err,
            RunFinalizeAudiobookError::LibraryAudioNotRestorable(id) if id == fixture.transcript_id
        ));
        assert!(fixture.publisher.retrieved().is_empty());
    }
}
