//! `JobRepository` (persists `Job`s) and `JobQueue` (enqueues work for the
//! worker, and signals cancellation of in-flight work). `ProgressSink`
//! (reports a running job's progress) is deliberately not here yet — no
//! `Run*` use case exists to call it until Round 7's job pipeline is built;
//! see `docs/architecture.md`'s "ports are grown incrementally" decision.

use std::future::Future;

use domain::{
    generation::GenerateParams,
    ids::{BookId, EngineId, JobId, TranscriptId, VoiceId},
    job::Job,
    publication::PublishParams,
    regeneration::RegenerateParams,
};

use crate::ports::extraction::ExtractionSource;

/// An opaque failure from a [`JobRepository`]'s backing store.
#[derive(Debug, thiserror::Error)]
#[error("job repository error: {0}")]
pub struct JobRepositoryError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// What a job is about, as whoever starts it knows it. The repository records
/// the book: a transcript stands for the book it narrates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobSubject {
    /// The job works on this book.
    Book(BookId),
    /// The job works on this transcript, so on its book.
    Transcript(TranscriptId),
}

/// The book a stored job is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobBook {
    /// The book's id.
    pub id: BookId,
    /// The book's title.
    pub title: String,
}

/// A stored job plus when the store recorded it. Times are milliseconds since
/// the Unix epoch, set by the repository, not by the job: `created` when the
/// job was first saved, `finished` when it was first saved in a finished state
/// (`Succeeded`, `Failed`, `Cancelled`). Both are `None` for jobs saved before
/// times were recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRecord {
    /// The job itself.
    pub job: Job,
    /// When the job was first saved.
    pub created_ms: Option<u64>,
    /// When the job was first saved in a finished state.
    pub finished_ms: Option<u64>,
    /// The book the job is about. `None` for a job about no book (a voice
    /// sample), an extraction that hasn't produced its book, or a job saved
    /// before this was recorded.
    pub book: Option<JobBook>,
}

/// Persists and retrieves [`Job`]s.
pub trait JobRepository {
    /// Creates or updates `job`, keyed by [`Job::id`]. The repository stamps
    /// the time: `created` on the first save of an id, `finished` on the first
    /// save in a finished state (`Succeeded`, `Failed`, `Cancelled`); neither
    /// is ever changed afterwards.
    ///
    /// # Errors
    /// [`JobRepositoryError`] if the backing store fails.
    fn save(&self, job: &Job) -> impl Future<Output = Result<(), JobRepositoryError>> + Send;

    /// Like [`save`](Self::save), and also records what the job is about.
    /// Later plain `save`s keep it. A transcript is resolved to its book now,
    /// so the record survives the transcript's deletion; one that doesn't
    /// exist records nothing.
    ///
    /// # Errors
    /// [`JobRepositoryError`] if the backing store fails.
    fn save_about(
        &self,
        job: &Job,
        subject: JobSubject,
    ) -> impl Future<Output = Result<(), JobRepositoryError>> + Send;

    /// Returns the job with `id` with its recorded times and book, or `None`
    /// if there isn't one.
    ///
    /// # Errors
    /// [`JobRepositoryError`] if the backing store fails.
    fn record(
        &self,
        id: JobId,
    ) -> impl Future<Output = Result<Option<JobRecord>, JobRepositoryError>> + Send;

    /// Returns the job with `id`, or `None` if there isn't one.
    ///
    /// # Errors
    /// [`JobRepositoryError`] if the backing store fails.
    fn get(
        &self,
        id: JobId,
    ) -> impl Future<Output = Result<Option<Job>, JobRepositoryError>> + Send;

    /// Returns every known job with its recorded times and book, in no particular
    /// order.
    ///
    /// # Errors
    /// [`JobRepositoryError`] if the backing store fails.
    fn list(&self) -> impl Future<Output = Result<Vec<JobRecord>, JobRepositoryError>> + Send;

    /// Deletes the job with `id`. Deleting a missing job succeeds.
    ///
    /// # Errors
    /// [`JobRepositoryError`] if the backing store fails.
    fn delete(&self, id: JobId) -> impl Future<Output = Result<(), JobRepositoryError>> + Send;
}

impl<T: JobRepository + Sync> JobRepository for &T {
    fn save(&self, job: &Job) -> impl Future<Output = Result<(), JobRepositoryError>> + Send {
        (**self).save(job)
    }

    fn save_about(
        &self,
        job: &Job,
        subject: JobSubject,
    ) -> impl Future<Output = Result<(), JobRepositoryError>> + Send {
        (**self).save_about(job, subject)
    }

    fn record(
        &self,
        id: JobId,
    ) -> impl Future<Output = Result<Option<JobRecord>, JobRepositoryError>> + Send {
        (**self).record(id)
    }

    fn get(
        &self,
        id: JobId,
    ) -> impl Future<Output = Result<Option<Job>, JobRepositoryError>> + Send {
        (**self).get(id)
    }

    fn list(&self) -> impl Future<Output = Result<Vec<JobRecord>, JobRepositoryError>> + Send {
        (**self).list()
    }

    fn delete(&self, id: JobId) -> impl Future<Output = Result<(), JobRepositoryError>> + Send {
        (**self).delete(id)
    }
}

/// An opaque failure from a [`JobQueue`].
#[derive(Debug, thiserror::Error)]
#[error("job queue error: {0}")]
pub struct JobQueueError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Enqueues work for the worker and signals cancellation of in-flight work.
///
/// One `enqueue_*` method per job kind, each taking that kind's own
/// parameter type (`enqueue_extract_book`, `enqueue_extract_speakers`,
/// `enqueue_generate_audiobook`, `enqueue_analyze_segments`,
/// `enqueue_regenerate_segments`, `enqueue_publish_audiobook`,
/// `enqueue_update_book`, `enqueue_extend_transcript` so far; later rounds add more) rather than
/// one generic method over a shared payload type. Per
/// `docs/architecture.md`'s one-process decision, the worker that dequeues
/// this runs in the same process — there's no serialization boundary to
/// design around, so there's no reason to force every job kind's
/// parameters through one shared enum or `Box<dyn Any>`; a plain typed
/// method per kind is simpler and keeps each round's addition isolated to
/// this one port, same as every other port's incremental growth.
///
/// A queue adapter is expected to track, per queued/running job, whatever
/// it needs to actually stop that work (e.g. a
/// `tokio_util::sync::CancellationToken` a `Run*` use case checks
/// mid-flight per the Generation semantics decision) — that mechanism is
/// the adapter's concern, not this port's.
pub trait JobQueue {
    /// Enqueues an `ExtractBook` job's parameters for the worker to pick up.
    ///
    /// # Errors
    /// [`JobQueueError`] if the queue fails.
    fn enqueue_extract_book(
        &self,
        job: JobId,
        source: ExtractionSource,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send;

    /// Enqueues an `ExtractSpeakers` job's parameters for the worker to
    /// pick up.
    ///
    /// # Errors
    /// [`JobQueueError`] if the queue fails.
    fn enqueue_extract_speakers(
        &self,
        job: JobId,
        book: BookId,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send;

    /// Enqueues a `GenerateAudiobook` job's parameters for the worker to
    /// pick up. Carries the raw [`GenerateParams`], not the [`domain::generation::Plan`]
    /// `StartGenerateAudiobook` validated them into — the worker re-derives
    /// the plan from live state when it runs, the same "trust fresh state,
    /// not a stale snapshot" reasoning the rest of this job pipeline uses.
    ///
    /// # Errors
    /// [`JobQueueError`] if the queue fails.
    fn enqueue_generate_audiobook(
        &self,
        job: JobId,
        params: GenerateParams,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send;

    /// Enqueues an `AnalyzeSegments` job's parameters for the worker to pick
    /// up.
    ///
    /// # Errors
    /// [`JobQueueError`] if the queue fails.
    fn enqueue_analyze_segments(
        &self,
        job: JobId,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send;

    /// Enqueues a `FinalizeAudiobook` job's parameters for the worker to
    /// pick up.
    ///
    /// # Errors
    /// [`JobQueueError`] if the queue fails.
    fn enqueue_finalize_audiobook(
        &self,
        job: JobId,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send;

    /// Enqueues a `GenerateSample` job's parameters for the worker to pick
    /// up.
    ///
    /// # Errors
    /// [`JobQueueError`] if the queue fails.
    fn enqueue_generate_sample(
        &self,
        job: JobId,
        engine: EngineId,
        voice: VoiceId,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send;

    /// Enqueues a `RegenerateSegments` job's parameters for the worker to
    /// pick up. Carries the raw [`RegenerateParams`]; the worker re-plans
    /// against the live transcript when it runs.
    ///
    /// # Errors
    /// [`JobQueueError`] if the queue fails.
    fn enqueue_regenerate_segments(
        &self,
        job: JobId,
        params: RegenerateParams,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send;

    /// Enqueues a `PublishAudiobook` job's parameters for the worker to
    /// pick up. Carries the raw [`PublishParams`]; the worker re-plans
    /// against live state when it runs.
    ///
    /// # Errors
    /// [`JobQueueError`] if the queue fails.
    fn enqueue_publish_audiobook(
        &self,
        job: JobId,
        params: PublishParams,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send;

    /// Enqueues an `UpdateBook` job's parameters for the worker to pick up:
    /// the book to update, where its new copy is, and whether this is a dry
    /// run that saves nothing.
    ///
    /// # Errors
    /// [`JobQueueError`] if the queue fails.
    fn enqueue_update_book(
        &self,
        job: JobId,
        book: BookId,
        source: ExtractionSource,
        dry_run: bool,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send;

    /// Enqueues an `ExtendTranscript` job's parameters for the worker to
    /// pick up.
    ///
    /// # Errors
    /// [`JobQueueError`] if the queue fails.
    fn enqueue_extend_transcript(
        &self,
        job: JobId,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send;

    /// Requests that `id`'s work stop, if it's queued or running. A no-op if
    /// the queue has nothing for `id` (e.g. it already finished).
    ///
    /// # Errors
    /// [`JobQueueError`] if the queue fails.
    fn cancel(&self, id: JobId) -> impl Future<Output = Result<(), JobQueueError>> + Send;
}

impl<T: JobQueue + Sync> JobQueue for &T {
    fn enqueue_extract_book(
        &self,
        job: JobId,
        source: ExtractionSource,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send {
        (**self).enqueue_extract_book(job, source)
    }

    fn enqueue_extract_speakers(
        &self,
        job: JobId,
        book: BookId,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send {
        (**self).enqueue_extract_speakers(job, book)
    }

    fn enqueue_generate_audiobook(
        &self,
        job: JobId,
        params: GenerateParams,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send {
        (**self).enqueue_generate_audiobook(job, params)
    }

    fn enqueue_analyze_segments(
        &self,
        job: JobId,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send {
        (**self).enqueue_analyze_segments(job, transcript)
    }

    fn enqueue_finalize_audiobook(
        &self,
        job: JobId,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send {
        (**self).enqueue_finalize_audiobook(job, transcript)
    }

    fn enqueue_generate_sample(
        &self,
        job: JobId,
        engine: EngineId,
        voice: VoiceId,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send {
        (**self).enqueue_generate_sample(job, engine, voice)
    }

    fn enqueue_regenerate_segments(
        &self,
        job: JobId,
        params: RegenerateParams,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send {
        (**self).enqueue_regenerate_segments(job, params)
    }

    fn enqueue_publish_audiobook(
        &self,
        job: JobId,
        params: PublishParams,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send {
        (**self).enqueue_publish_audiobook(job, params)
    }

    fn enqueue_update_book(
        &self,
        job: JobId,
        book: BookId,
        source: ExtractionSource,
        dry_run: bool,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send {
        (**self).enqueue_update_book(job, book, source, dry_run)
    }

    fn enqueue_extend_transcript(
        &self,
        job: JobId,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<(), JobQueueError>> + Send {
        (**self).enqueue_extend_transcript(job, transcript)
    }

    fn cancel(&self, id: JobId) -> impl Future<Output = Result<(), JobQueueError>> + Send {
        (**self).cancel(id)
    }
}
