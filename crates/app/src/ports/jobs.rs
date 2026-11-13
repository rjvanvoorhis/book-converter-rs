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
};

use crate::ports::extraction::ExtractionSource;

/// An opaque failure from a [`JobRepository`]'s backing store.
#[derive(Debug, thiserror::Error)]
#[error("job repository error: {0}")]
pub struct JobRepositoryError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Persists and retrieves [`Job`]s.
pub trait JobRepository {
    /// Creates or updates `job`, keyed by [`Job::id`].
    ///
    /// # Errors
    /// [`JobRepositoryError`] if the backing store fails.
    fn save(&self, job: &Job) -> impl Future<Output = Result<(), JobRepositoryError>> + Send;

    /// Returns the job with `id`, or `None` if there isn't one.
    ///
    /// # Errors
    /// [`JobRepositoryError`] if the backing store fails.
    fn get(
        &self,
        id: JobId,
    ) -> impl Future<Output = Result<Option<Job>, JobRepositoryError>> + Send;

    /// Returns every known job.
    ///
    /// # Errors
    /// [`JobRepositoryError`] if the backing store fails.
    fn list(&self) -> impl Future<Output = Result<Vec<Job>, JobRepositoryError>> + Send;
}

impl<T: JobRepository + Sync> JobRepository for &T {
    fn save(&self, job: &Job) -> impl Future<Output = Result<(), JobRepositoryError>> + Send {
        (**self).save(job)
    }

    fn get(
        &self,
        id: JobId,
    ) -> impl Future<Output = Result<Option<Job>, JobRepositoryError>> + Send {
        (**self).get(id)
    }

    fn list(&self) -> impl Future<Output = Result<Vec<Job>, JobRepositoryError>> + Send {
        (**self).list()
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
/// `enqueue_generate_audiobook`, `enqueue_analyze_segments` so far; later
/// rounds add more) rather than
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

    fn cancel(&self, id: JobId) -> impl Future<Output = Result<(), JobQueueError>> + Send {
        (**self).cancel(id)
    }
}
