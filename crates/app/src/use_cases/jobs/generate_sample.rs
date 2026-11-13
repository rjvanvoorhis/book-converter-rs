//! `StartGenerateSample` / `RunGenerateSample`: renders a short, fixed
//! sample clip for a voice, so a user can hear it before casting or picking
//! a narrator.

use domain::{
    ids::{EngineId, JobId, VoiceId},
    job::{Job, JobError, JobKind},
    utterances::Utterance,
};

use crate::ports::{
    engine::{EngineRegistry, TtsEngineError},
    jobs::{JobQueue, JobQueueError, JobRepository, JobRepositoryError},
    media::{VoiceSampleStore, VoiceSampleStoreError},
};

/// The fixed line every voice sample renders — plain text, no dict/IPA
/// needed for a short preview clip.
const SAMPLE_TEXT: &str =
    "The quick brown fox jumps over the lazy dog, speaking in a clear and natural voice.";

/// Errors returned by [`StartGenerateSample::run`].
#[derive(Debug, thiserror::Error)]
pub enum StartGenerateSampleError {
    /// The job repository failed to persist the new job.
    #[error(transparent)]
    Jobs(#[from] JobRepositoryError),
    /// The queue failed to enqueue the render.
    #[error(transparent)]
    Queue(#[from] JobQueueError),
}

/// Preflights, persists, and enqueues a `GenerateSample` job.
pub struct StartGenerateSample<J, Q, I> {
    jobs: J,
    queue: Q,
    ids: I,
}

impl<J: JobRepository, Q: JobQueue, I: crate::ports::system::IdGenerator>
    StartGenerateSample<J, Q, I>
{
    /// Creates the use case over `jobs`, `queue`, and `ids`.
    pub const fn new(jobs: J, queue: Q, ids: I) -> Self {
        Self { jobs, queue, ids }
    }

    /// Mints a new [`JobId`], persists a queued [`Job`] of kind
    /// [`JobKind::GenerateSample`], and enqueues `engine`/`voice` for the
    /// worker to render. No preflight here — same reasoning as
    /// `StartExtractBook`: deliberately does **not** check `VoiceCatalog`
    /// for whether `voice` is already known, since the point of this job is
    /// supporting voices added outside this app that the cache doesn't
    /// know about yet. Validation happens at render time, per the existing
    /// "voices validated at use time" decision.
    ///
    /// # Errors
    /// See [`StartGenerateSampleError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::{EngineId, VoiceId};
    /// use domain::job::{JobKind, JobState};
    /// use app::ports::jobs::JobRepository;
    /// use app::testing::{InMemoryJobQueue, InMemoryJobRepository, SequentialIds};
    /// use app::use_cases::jobs::generate_sample::StartGenerateSample;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let jobs = InMemoryJobRepository::default();
    /// let queue = InMemoryJobQueue::default();
    /// let ids = SequentialIds::default();
    /// let engine = EngineId::parse("pocket-tts")?;
    /// let voice = VoiceId::parse("narrator-warm")?;
    ///
    /// let job_id = StartGenerateSample::new(&jobs, &queue, &ids)
    ///     .run(engine.clone(), voice.clone())
    ///     .await?;
    ///
    /// let job = jobs.get(job_id).await?.unwrap();
    /// assert_eq!(job.kind(), JobKind::GenerateSample);
    /// assert_eq!(job.state(), &JobState::Queued);
    /// assert_eq!(queue.generate_sample_params(job_id), Some((engine, voice)));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> Result<JobId, StartGenerateSampleError> {
        let id = self.ids.new_job_id();
        let job = Job::new(id, JobKind::GenerateSample);
        self.jobs.save(&job).await?;
        self.queue
            .enqueue_generate_sample(id, engine, voice)
            .await?;
        Ok(id)
    }
}

/// Errors returned by [`RunGenerateSample::run`].
#[derive(Debug, thiserror::Error)]
pub enum RunGenerateSampleError {
    /// No job has the given id.
    #[error("no such job: {0}")]
    JobNotFound(JobId),
    /// No engine is registered for the given id.
    #[error("no such engine: {0}")]
    UnknownEngine(EngineId),
    /// The job wasn't in a state `RunGenerateSample` could transition from.
    #[error(transparent)]
    Transition(#[from] JobError),
    /// The job repository failed to read or save the job.
    #[error(transparent)]
    Jobs(#[from] JobRepositoryError),
    /// The sample store failed to reserve a destination.
    #[error(transparent)]
    Store(#[from] VoiceSampleStoreError),
    /// The engine failed to render the sample.
    #[error(transparent)]
    Engine(#[from] TtsEngineError),
}

/// Renders a fixed sample line for a voice and persists the resulting clip.
pub struct RunGenerateSample<R, S, J> {
    registry: R,
    samples: S,
    jobs: J,
}

impl<R: EngineRegistry, S: VoiceSampleStore, J: JobRepository> RunGenerateSample<R, S, J> {
    /// Creates the use case over `registry`, `samples`, and `jobs`.
    pub const fn new(registry: R, samples: S, jobs: J) -> Self {
        Self {
            registry,
            samples,
            jobs,
        }
    }

    /// Runs the `job` previously queued by [`StartGenerateSample`]: renders
    /// [`SAMPLE_TEXT`] through `engine` in `voice`, writing it to the
    /// sample store, and transitions `job` to `Succeeded` or `Failed`
    /// accordingly. Idempotent: if `engine`'s `voice` already has a stored
    /// sample (per [`VoiceSampleStore::get`]), this succeeds immediately
    /// without looking up the engine or rendering again — samples are
    /// durable once produced, so a redundant request (a stale client
    /// retrying, two near-simultaneous "play" clicks) is cheap rather than
    /// re-running the engine.
    ///
    /// Same shape as `RunExtractBook`: one unit of work, no resumability or
    /// progress to report, and (unlike every other `Run*` here) no
    /// `IdGenerator` dependency at all — `(engine, voice)` is already a
    /// stable key, so there's no entity id to mint.
    ///
    /// # Errors
    /// See [`RunGenerateSampleError`]. On any error after the job starts
    /// running, `job` is transitioned to `Failed` with the error's message
    /// before it's returned.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeSet;
    /// use std::sync::Arc;
    /// use domain::ids::{EngineId, VoiceId};
    /// use domain::job::{Job, JobKind, JobState};
    /// use app::ports::engine::EngineRegistry;
    /// use app::ports::jobs::JobRepository;
    /// use app::ports::media::VoiceSampleStore;
    /// use app::ports::system::IdGenerator;
    /// use app::testing::{
    ///     FakeTtsEngine, InMemoryEngineRegistry, InMemoryJobRepository, InMemoryVoiceSampleStore,
    ///     SequentialIds,
    /// };
    /// use app::use_cases::jobs::generate_sample::RunGenerateSample;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let registry = InMemoryEngineRegistry::default();
    /// let samples = InMemoryVoiceSampleStore::default();
    /// let jobs = InMemoryJobRepository::default();
    /// let ids = SequentialIds::default();
    ///
    /// let engine = EngineId::parse("pocket-tts")?;
    /// let voice = VoiceId::parse("narrator-warm")?;
    /// registry.register(
    ///     engine.clone(),
    ///     Arc::new(FakeTtsEngine::new(BTreeSet::new(), vec![voice.clone()])),
    /// );
    ///
    /// let job_id = ids.new_job_id();
    /// jobs.save(&Job::new(job_id, JobKind::GenerateSample)).await?;
    ///
    /// RunGenerateSample::new(&registry, &samples, &jobs)
    ///     .run(job_id, engine.clone(), voice.clone())
    ///     .await?;
    ///
    /// assert!(samples.get(engine, voice).await?.is_some());
    /// assert_eq!(jobs.get(job_id).await?.unwrap().state(), &JobState::Succeeded);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        job_id: JobId,
        engine: EngineId,
        voice: VoiceId,
    ) -> Result<(), RunGenerateSampleError> {
        let mut job = self
            .jobs
            .get(job_id)
            .await?
            .ok_or(RunGenerateSampleError::JobNotFound(job_id))?;
        job.start()?;
        self.jobs.save(&job).await?;

        let result = self.render_and_save(engine, voice).await;

        match &result {
            Ok(()) => job.succeed()?,
            Err(error) => job.fail(error.to_string())?,
        }
        self.jobs.save(&job).await?;

        result
    }

    async fn render_and_save(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> Result<(), RunGenerateSampleError> {
        if self
            .samples
            .get(engine.clone(), voice.clone())
            .await?
            .is_some()
        {
            return Ok(());
        }
        let tts_engine = self
            .registry
            .get(&engine)
            .ok_or_else(|| RunGenerateSampleError::UnknownEngine(engine.clone()))?;
        let destination = self.samples.reserve(engine, voice.clone()).await?;
        tts_engine
            .render(&Utterance::plain(SAMPLE_TEXT), &voice, &destination)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use domain::ids::{EngineId, JobId, VoiceId};
    use domain::job::{Job, JobKind, JobState};
    use uuid::Uuid;

    use super::{RunGenerateSample, RunGenerateSampleError};
    use crate::ports::jobs::JobRepository;
    use crate::testing::{InMemoryEngineRegistry, InMemoryJobRepository, InMemoryVoiceSampleStore};

    #[tokio::test]
    async fn run_generate_sample_job_not_found() {
        let registry = InMemoryEngineRegistry::default();
        let samples = InMemoryVoiceSampleStore::default();
        let jobs = InMemoryJobRepository::default();
        let missing = JobId::from_uuid(Uuid::nil());

        let err = RunGenerateSample::new(&registry, &samples, &jobs)
            .run(
                missing,
                EngineId::parse("pocket-tts").unwrap(),
                VoiceId::parse("v").unwrap(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, RunGenerateSampleError::JobNotFound(id) if id == missing));
    }

    #[tokio::test]
    async fn run_generate_sample_fails_the_job_for_an_unknown_engine() {
        let registry = InMemoryEngineRegistry::default();
        let samples = InMemoryVoiceSampleStore::default();
        let jobs = InMemoryJobRepository::default();
        let job_id = JobId::from_uuid(Uuid::nil());
        jobs.save(&Job::new(job_id, JobKind::GenerateSample))
            .await
            .unwrap();
        let engine = EngineId::parse("no-such-engine").unwrap();

        let err = RunGenerateSample::new(&registry, &samples, &jobs)
            .run(job_id, engine.clone(), VoiceId::parse("v").unwrap())
            .await
            .unwrap_err();
        assert!(matches!(err, RunGenerateSampleError::UnknownEngine(id) if id == engine));
        assert!(matches!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            JobState::Failed { .. }
        ));
    }

    #[tokio::test]
    async fn run_generate_sample_is_idempotent_once_a_sample_already_exists() {
        // The engine is deliberately left unregistered: if this didn't
        // short-circuit on an existing sample, it would fail with
        // `UnknownEngine` instead of succeeding.
        let registry = InMemoryEngineRegistry::default();
        let samples = InMemoryVoiceSampleStore::default();
        let jobs = InMemoryJobRepository::default();
        let job_id = JobId::from_uuid(Uuid::nil());
        jobs.save(&Job::new(job_id, JobKind::GenerateSample))
            .await
            .unwrap();
        let engine = EngineId::parse("no-such-engine").unwrap();
        let voice = VoiceId::parse("v").unwrap();
        samples.seed(
            engine.clone(),
            voice.clone(),
            "sample://existing".to_owned(),
        );

        RunGenerateSample::new(&registry, &samples, &jobs)
            .run(job_id, engine, voice)
            .await
            .unwrap();
        assert_eq!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            &JobState::Succeeded
        );
    }
}
