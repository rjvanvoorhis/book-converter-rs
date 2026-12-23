//! `StartRegenerateSegments` / `RunRegenerateSegments`: re-renders specific
//! segments (optionally with a voice override and a spoken-text edit), via `Transcript::replace_render`.
//!
//! - The engine is always the transcript's own; there is no engine
//!   parameter. A segment's voice defaults to the one it was last rendered
//!   with unless the request overrides it.
//! - Pronunciation uses the transcript's recorded dict ids, re-fetched at
//!   run time so their *current* content applies. A dict that has since been
//!   deleted is skipped rather than failing the job, so a deleted dict can't
//!   permanently block repairing a transcript.
//! - Each finished render is applied and saved on its own (re-fetch the
//!   transcript, `replace_render`, save), so the stored transcript is
//!   consistent after every segment. Cancellation or a mid-run failure
//!   leaves already-replaced segments replaced — there is no rollback — and
//!   `revision` rises by one per regenerated segment.
//! - A replaced clip's file is left on disk: `ClipStore` has no delete.

use std::num::NonZeroUsize;

use domain::{
    ids::{EngineId, JobId, TranscriptId},
    job::{Job, JobError, JobKind, JobState, Progress, ProgressError},
    lexicon::Lexicon,
    regeneration::{self, RegenerateParams, RegenerateProblem},
    transcript::{Rendered, TranscriptError},
};
use futures_util::{StreamExt, stream};

use crate::ports::{
    engine::{EngineRegistry, TtsEngineError},
    jobs::{JobQueue, JobQueueError, JobRepository, JobRepositoryError, JobSubject},
    media::{ClipStore, ClipStoreError},
    persistence::{
        PronunciationDictRepository, PronunciationDictRepositoryError, TranscriptRepository,
        TranscriptRepositoryError,
    },
    system::IdGenerator,
};

/// Errors returned by [`StartRegenerateSegments::run`].
#[derive(Debug, thiserror::Error)]
pub enum StartRegenerateSegmentsError {
    /// No transcript has the requested id.
    #[error("no such transcript: {0}")]
    TranscriptNotFound(TranscriptId),
    /// The request didn't pass preflight.
    #[error("regeneration preflight failed: {}", super::join_problems(.0))]
    Plan(Vec<RegenerateProblem>),
    /// The transcript repository failed to read the transcript.
    #[error(transparent)]
    Transcripts(#[from] TranscriptRepositoryError),
    /// The job repository failed to persist the new job.
    #[error(transparent)]
    Jobs(#[from] JobRepositoryError),
    /// The queue failed to enqueue the request.
    #[error(transparent)]
    Queue(#[from] JobQueueError),
}

/// Preflights, persists, and enqueues a `RegenerateSegments` job.
pub struct StartRegenerateSegments<T, J, Q, I> {
    transcripts: T,
    jobs: J,
    queue: Q,
    ids: I,
}

impl<T: TranscriptRepository, J: JobRepository, Q: JobQueue, I: IdGenerator>
    StartRegenerateSegments<T, J, Q, I>
{
    /// Creates the use case over `transcripts`, `jobs`, `queue`, and `ids`.
    pub const fn new(transcripts: T, jobs: J, queue: Q, ids: I) -> Self {
        Self {
            transcripts,
            jobs,
            queue,
            ids,
        }
    }

    /// Validates `params` via [`regeneration::plan_regeneration`] against the
    /// stored transcript and — only if it validates clean — mints a
    /// [`JobId`], persists a queued [`Job`] of kind
    /// [`JobKind::RegenerateSegments`], and enqueues `params` for the worker.
    /// Nothing is persisted or enqueued when preflight fails.
    ///
    /// # Errors
    /// See [`StartRegenerateSegmentsError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeMap;
    /// use domain::markup::Marks;
    /// use domain::duration::Millis;
    /// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
    /// use domain::job::{JobKind, JobState};
    /// use domain::regeneration::{RegenerateParams, TargetEdit};
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use uuid::Uuid;
    /// use app::ports::jobs::JobRepository;
    /// use app::testing::{
    ///     InMemoryJobQueue, InMemoryJobRepository, InMemoryTranscriptRepository, SequentialIds,
    /// };
    /// use app::use_cases::jobs::regenerate_segments::StartRegenerateSegments;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let transcripts = InMemoryTranscriptRepository::default();
    /// let jobs = InMemoryJobRepository::default();
    /// let queue = InMemoryJobQueue::default();
    /// let ids = SequentialIds::default();
    ///
    /// let transcript_id = TranscriptId::from_uuid(Uuid::nil());
    /// transcripts.seed(Transcript::new(
    ///     transcript_id,
    ///     BookId::from_uuid(Uuid::nil()),
    ///     EngineId::parse("azure-tts")?,
    ///     vec![],
    ///     vec![Segment {
    ///         id: SegmentId::new(0),
    ///         chapter: ChapterIdx::new(0),
    ///         speaker: SpeakerRef::Narrator,
    ///         text: "Hello, world!".to_owned(),
    ///         marks: Marks::none(),
    ///         spoken: None,
    ///         render: Rendered {
    ///             voice: VoiceId::parse("en-US-Jenny")?,
    ///             utterance: Utterance::plain("Hello, world!"),
    ///             clip: ClipRef::from_uuid(Uuid::nil()),
    ///             duration: Millis::new(1000),
    ///         },
    ///     }],
    /// )?);
    ///
    /// let mut targets = BTreeMap::new();
    /// targets.insert(SegmentId::new(0), TargetEdit::default());
    /// let params = RegenerateParams { transcript: transcript_id, targets };
    ///
    /// let job_id = StartRegenerateSegments::new(&transcripts, &jobs, &queue, &ids)
    ///     .run(params.clone())
    ///     .await?;
    ///
    /// let job = jobs.get(job_id).await?.unwrap();
    /// assert_eq!(job.kind(), JobKind::RegenerateSegments);
    /// assert_eq!(job.state(), &JobState::Queued);
    /// assert_eq!(queue.regenerate_segments_params(job_id), Some(params));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        params: RegenerateParams,
    ) -> Result<JobId, StartRegenerateSegmentsError> {
        let transcript = self.transcripts.get(params.transcript).await?.ok_or(
            StartRegenerateSegmentsError::TranscriptNotFound(params.transcript),
        )?;

        regeneration::plan_regeneration(&params, &transcript)
            .map_err(StartRegenerateSegmentsError::Plan)?;

        let id = self.ids.new_job_id();
        let job = Job::new(id, JobKind::RegenerateSegments);
        self.jobs
            .save_about(&job, JobSubject::Book(transcript.book()))
            .await?;
        self.queue.enqueue_regenerate_segments(id, params).await?;
        Ok(id)
    }
}

/// Errors returned by [`RunRegenerateSegments::run`].
#[derive(Debug, thiserror::Error)]
pub enum RunRegenerateSegmentsError {
    /// No job has the given id.
    #[error("no such job: {0}")]
    JobNotFound(JobId),
    /// No transcript has the given id.
    #[error("no such transcript: {0}")]
    TranscriptNotFound(TranscriptId),
    /// `params` no longer validates — something changed since
    /// [`StartRegenerateSegments`] preflighted it.
    #[error("regeneration preflight failed: {}", super::join_problems(.0))]
    Plan(Vec<RegenerateProblem>),
    /// The transcript's engine is no longer registered.
    #[error("no such engine: {0}")]
    UnknownEngine(EngineId),
    /// The job wasn't in a state `RunRegenerateSegments` could transition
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
    /// The pronunciation dict repository failed to read a dict.
    #[error(transparent)]
    Dicts(#[from] PronunciationDictRepositoryError),
    /// The clip store failed to reserve storage for a clip.
    #[error(transparent)]
    Clips(#[from] ClipStoreError),
    /// The engine failed.
    #[error(transparent)]
    Engine(#[from] TtsEngineError),
    /// A new render was rejected by the transcript.
    #[error(transparent)]
    Transcript(#[from] TranscriptError),
}

/// Re-renders the requested segments of an existing transcript.
pub struct RunRegenerateSegments<T, D, R, L, J, I> {
    transcripts: T,
    dicts: D,
    engines: R,
    clips: L,
    jobs: J,
    ids: I,
    default_concurrency: NonZeroUsize,
}

impl<T, D, R, L, J, I> RunRegenerateSegments<T, D, R, L, J, I>
where
    T: TranscriptRepository,
    D: PronunciationDictRepository,
    R: EngineRegistry,
    L: ClipStore,
    J: JobRepository,
    I: IdGenerator,
{
    /// Creates the use case over every port regeneration needs, plus the
    /// `default_concurrency` to fan out renders with when the engine's own
    /// `max_concurrency` reports no fixed capacity.
    pub const fn new(
        transcripts: T,
        dicts: D,
        engines: R,
        clips: L,
        jobs: J,
        ids: I,
        default_concurrency: NonZeroUsize,
    ) -> Self {
        Self {
            transcripts,
            dicts,
            engines,
            clips,
            jobs,
            ids,
            default_concurrency,
        }
    }

    /// Runs the `job` previously queued by [`StartRegenerateSegments`]:
    /// re-plans `params` against the live transcript, re-renders each target
    /// segment (up to the engine's `max_concurrency` at once), and applies
    /// and saves each render as it completes.
    ///
    /// Returns the transcript's new revision, or `None` if the job was
    /// cancelled mid-run (in which case the job's state is left exactly as
    /// `CancelJob` set it). A render that finished before cancellation was
    /// noticed is kept.
    ///
    /// # Errors
    /// See [`RunRegenerateSegmentsError`]. On any other error after the job
    /// starts running, `job` is transitioned to [`JobState::Failed`] with
    /// the error's message before it's returned.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::{BTreeMap, BTreeSet};
    /// use std::num::NonZeroUsize;
    /// use std::sync::Arc;
    /// use domain::markup::Marks;
    /// use domain::duration::Millis;
    /// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
    /// use domain::job::{Job, JobKind, JobState};
    /// use domain::regeneration::{RegenerateParams, TargetEdit};
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use uuid::Uuid;
    /// use app::ports::jobs::JobRepository;
    /// use app::ports::persistence::TranscriptRepository;
    /// use app::ports::system::IdGenerator;
    /// use app::testing::{
    ///     FakeTtsEngine, InMemoryClipStore, InMemoryEngineRegistry, InMemoryJobRepository,
    ///     InMemoryPronunciationDictRepository, InMemoryTranscriptRepository, SequentialIds,
    /// };
    /// use app::use_cases::jobs::regenerate_segments::RunRegenerateSegments;
    ///
    /// fn segment(id: u32, clip: ClipRef) -> Segment {
    ///     Segment {
    ///         id: SegmentId::new(id),
    ///         chapter: ChapterIdx::new(0),
    ///         speaker: SpeakerRef::Narrator,
    ///         text: "Hello, world!".to_owned(),
    ///         marks: Marks::none(),
    ///         spoken: None,
    ///         render: Rendered {
    ///             voice: VoiceId::parse("en-US-Jenny").unwrap(),
    ///             utterance: Utterance::plain("Hello, world!"),
    ///             clip,
    ///             duration: Millis::new(2000),
    ///         },
    ///     }
    /// }
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let transcripts = InMemoryTranscriptRepository::default();
    /// let dicts = InMemoryPronunciationDictRepository::default();
    /// let engines = InMemoryEngineRegistry::default();
    /// let clips = InMemoryClipStore::default();
    /// let jobs = InMemoryJobRepository::default();
    /// let ids = SequentialIds::default();
    ///
    /// let engine_id = EngineId::parse("azure-tts")?;
    /// let override_voice = VoiceId::parse("en-US-Guy")?;
    /// engines.register(
    ///     engine_id.clone(),
    ///     Arc::new(FakeTtsEngine::new(BTreeSet::new(), vec![override_voice.clone()])),
    /// );
    ///
    /// let clip0 = ClipRef::from_uuid(Uuid::from_u128(1000));
    /// let clip1 = ClipRef::from_uuid(Uuid::from_u128(1001));
    /// let transcript_id = TranscriptId::from_uuid(Uuid::nil());
    /// transcripts.seed(Transcript::new(
    ///     transcript_id,
    ///     BookId::from_uuid(Uuid::nil()),
    ///     engine_id,
    ///     vec![],
    ///     vec![segment(0, clip0), segment(1, clip1)],
    /// )?);
    ///
    /// let job_id = ids.new_job_id();
    /// jobs.save(&Job::new(job_id, JobKind::RegenerateSegments)).await?;
    ///
    /// let mut targets = BTreeMap::new();
    /// targets.insert(
    ///     SegmentId::new(1),
    ///     TargetEdit { voice: Some(override_voice.clone()), ..TargetEdit::default() },
    /// );
    /// let params = RegenerateParams { transcript: transcript_id, targets };
    ///
    /// let revision = RunRegenerateSegments::new(
    ///     &transcripts, &dicts, &engines, &clips, &jobs, &ids, NonZeroUsize::new(4).unwrap(),
    /// )
    /// .run(job_id, params)
    /// .await?;
    /// assert_eq!(revision, Some(1));
    ///
    /// let transcript = transcripts.get(transcript_id).await?.unwrap();
    /// let regenerated = &transcript.segments()[1].render;
    /// assert_eq!(regenerated.voice, override_voice);
    /// assert_eq!(regenerated.duration, FakeTtsEngine::RENDER_DURATION);
    /// assert_ne!(regenerated.clip, clip1);
    /// assert_eq!(transcript.segments()[0].render.clip, clip0);
    /// assert_eq!(jobs.get(job_id).await?.unwrap().state(), &JobState::Succeeded);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        job_id: JobId,
        params: RegenerateParams,
    ) -> Result<Option<u64>, RunRegenerateSegmentsError> {
        let mut job = self
            .jobs
            .get(job_id)
            .await?
            .ok_or(RunRegenerateSegmentsError::JobNotFound(job_id))?;
        job.start()?;
        self.jobs.save(&job).await?;

        let result = self.regenerate(&mut job, job_id, &params).await;

        match &result {
            // `None` means `regenerate` observed the job had already been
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
    ) -> Result<Option<Job>, RunRegenerateSegmentsError> {
        let mut current = self
            .jobs
            .get(job_id)
            .await?
            .ok_or(RunRegenerateSegmentsError::JobNotFound(job_id))?;
        if matches!(current.state(), JobState::Cancelled) {
            return Ok(None);
        }
        current.advance(progress)?;
        self.jobs.save(&current).await?;
        Ok(Some(current))
    }

    async fn regenerate(
        &self,
        job: &mut Job,
        job_id: JobId,
        params: &RegenerateParams,
    ) -> Result<Option<u64>, RunRegenerateSegmentsError> {
        let transcript = self.transcripts.get(params.transcript).await?.ok_or(
            RunRegenerateSegmentsError::TranscriptNotFound(params.transcript),
        )?;

        let targets = regeneration::plan_regeneration(params, &transcript)
            .map_err(RunRegenerateSegmentsError::Plan)?;

        let engine = self.engines.get(transcript.engine()).ok_or_else(|| {
            RunRegenerateSegmentsError::UnknownEngine(transcript.engine().clone())
        })?;

        // A dict deleted since the transcript was generated is skipped, not
        // an error.
        let mut loaded = Vec::new();
        for dict_id in transcript.dicts() {
            if let Some(dict) = self.dicts.get(*dict_id).await? {
                loaded.push(dict);
            }
        }
        let lexicon = Lexicon::compile(&loaded);

        let total =
            u32::try_from(targets.len()).expect("a book has far fewer than u32::MAX segments");
        let Some(started) = self
            .advance_progress(job_id, Progress::new(0, total)?)
            .await?
        else {
            return Ok(None);
        };
        *job = started;

        let concurrency = engine
            .max_concurrency()
            .await?
            .unwrap_or(self.default_concurrency);

        let mut renders = stream::iter(targets)
            .map(|target| {
                let engine = &engine;
                let lexicon = &lexicon;
                async move {
                    let utterance = lexicon.apply(target.spoken_text());
                    let clip = self.ids.new_clip_ref();
                    let destination = self.clips.reserve(clip).await?;
                    let duration = engine
                        .render(&utterance, &target.voice, &destination)
                        .await?;
                    Ok::<_, RunRegenerateSegmentsError>((
                        target.segment,
                        Rendered {
                            voice: target.voice,
                            utterance,
                            clip,
                            duration,
                        },
                        target.spoken,
                    ))
                }
            })
            .buffer_unordered(concurrency.get());

        let mut revision = transcript.revision();
        let mut completed: u32 = 0;
        while let Some(result) = renders.next().await {
            let (segment, render, spoken) = result?;
            // Re-fetch rather than mutate the copy loaded above: another
            // edit may have landed on a different segment since.
            let mut current = self.transcripts.get(params.transcript).await?.ok_or(
                RunRegenerateSegmentsError::TranscriptNotFound(params.transcript),
            )?;
            current.replace_render(segment, render, spoken)?;
            self.transcripts.save(&current).await?;
            revision = current.revision();

            completed += 1;
            let Some(updated) = self
                .advance_progress(job_id, Progress::new(completed, total)?)
                .await?
            else {
                return Ok(None);
            };
            *job = updated;
        }
        Ok(Some(revision))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        num::NonZeroUsize,
        sync::Arc,
    };

    use domain::{
        duration::Millis,
        ids::{
            BookId, ChapterIdx, ClipRef, DictId, EngineId, JobId, SegmentId, TranscriptId, VoiceId,
        },
        job::{Job, JobKind, JobState},
        pronunciation::{DictContent, PronunciationDict, Respelling, Term},
        regeneration::{RegenerateParams, RegenerateProblem, SpokenEdit, TargetEdit},
        transcript::{Rendered, Segment, SpeakerRef, Transcript},
        utterances::Utterance,
    };
    use uuid::Uuid;

    use super::{
        RunRegenerateSegments, RunRegenerateSegmentsError, StartRegenerateSegments,
        StartRegenerateSegmentsError,
    };
    use crate::{
        ports::{
            jobs::JobRepository,
            persistence::{
                PronunciationDictRepository, TranscriptRepository, TranscriptRepositoryError,
            },
        },
        testing::{
            FakeTtsEngine, InMemoryClipStore, InMemoryEngineRegistry, InMemoryJobQueue,
            InMemoryJobRepository, InMemoryPronunciationDictRepository,
            InMemoryTranscriptRepository, SequentialIds,
        },
    };

    /// Wraps an [`InMemoryTranscriptRepository`], cancelling `job_id` as a
    /// side effect of the first [`TranscriptRepository::get`] call —
    /// simulating a concurrent `CancelJob` landing while
    /// `RunRegenerateSegments::run` is already executing. Mirrors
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

    fn engine_id() -> EngineId {
        EngineId::parse("azure-tts").unwrap()
    }

    fn jenny() -> VoiceId {
        VoiceId::parse("en-US-Jenny").unwrap()
    }

    fn seeded_clip(n: u128) -> ClipRef {
        ClipRef::from_uuid(Uuid::from_u128(1000 + n))
    }

    fn segment(id: u32, text: &str) -> Segment {
        Segment {
            id: SegmentId::new(id),
            chapter: ChapterIdx::new(0),
            speaker: SpeakerRef::Narrator,
            text: text.to_owned(),
            marks: domain::markup::Marks::none(),
            spoken: None,
            render: Rendered {
                voice: jenny(),
                utterance: Utterance::plain(text),
                clip: seeded_clip(u128::from(id)),
                duration: Millis::new(2000),
            },
        }
    }

    fn transcript_id() -> TranscriptId {
        TranscriptId::from_uuid(Uuid::nil())
    }

    fn transcript(dicts: Vec<DictId>, segments: Vec<Segment>) -> Transcript {
        Transcript::new(
            transcript_id(),
            BookId::from_uuid(Uuid::nil()),
            engine_id(),
            dicts,
            segments,
        )
        .unwrap()
    }

    fn three_segments() -> Vec<Segment> {
        vec![segment(0, "Zero."), segment(1, "One."), segment(2, "Two.")]
    }

    fn params(ids: &[u32]) -> RegenerateParams {
        RegenerateParams {
            transcript: transcript_id(),
            targets: ids
                .iter()
                .map(|&i| (SegmentId::new(i), TargetEdit::default()))
                .collect(),
        }
    }

    fn registry_with_engine() -> (InMemoryEngineRegistry, Arc<FakeTtsEngine>) {
        let engines = InMemoryEngineRegistry::default();
        let engine = Arc::new(FakeTtsEngine::new(BTreeSet::new(), vec![jenny()]));
        engines.register(engine_id(), engine.clone());
        (engines, engine)
    }

    async fn queued_job(jobs: &InMemoryJobRepository) -> JobId {
        let job_id = JobId::from_uuid(Uuid::nil());
        jobs.save(&Job::new(job_id, JobKind::RegenerateSegments))
            .await
            .unwrap();
        job_id
    }

    fn concurrency() -> NonZeroUsize {
        NonZeroUsize::new(4).unwrap()
    }

    #[tokio::test]
    async fn start_fails_for_an_unknown_transcript() {
        let transcripts = InMemoryTranscriptRepository::default();
        let jobs = InMemoryJobRepository::default();
        let queue = InMemoryJobQueue::default();
        let ids = SequentialIds::default();

        let err = StartRegenerateSegments::new(&transcripts, &jobs, &queue, &ids)
            .run(params(&[0]))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            StartRegenerateSegmentsError::TranscriptNotFound(id) if id == transcript_id()
        ));
        assert!(jobs.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn start_fails_without_queuing_when_preflight_finds_problems() {
        let transcripts = InMemoryTranscriptRepository::default();
        let jobs = InMemoryJobRepository::default();
        let queue = InMemoryJobQueue::default();
        let ids = SequentialIds::default();
        transcripts.seed(transcript(vec![], three_segments()));

        let err = StartRegenerateSegments::new(&transcripts, &jobs, &queue, &ids)
            .run(params(&[99]))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            StartRegenerateSegmentsError::Plan(ref problems)
                if problems == &[RegenerateProblem::UnknownSegment(SegmentId::new(99))]
        ));
        assert!(jobs.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn run_job_not_found() {
        let transcripts = InMemoryTranscriptRepository::default();
        let dicts = InMemoryPronunciationDictRepository::default();
        let (engines, _) = registry_with_engine();
        let clips = InMemoryClipStore::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();
        let missing = JobId::from_uuid(Uuid::nil());

        let err = RunRegenerateSegments::new(
            &transcripts,
            &dicts,
            &engines,
            &clips,
            &jobs,
            &ids,
            concurrency(),
        )
        .run(missing, params(&[0]))
        .await
        .unwrap_err();
        assert!(matches!(err, RunRegenerateSegmentsError::JobNotFound(id) if id == missing));
    }

    #[tokio::test]
    async fn run_fails_the_job_when_the_transcript_is_missing() {
        let transcripts = InMemoryTranscriptRepository::default();
        let dicts = InMemoryPronunciationDictRepository::default();
        let (engines, _) = registry_with_engine();
        let clips = InMemoryClipStore::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();
        let job_id = queued_job(&jobs).await;

        let err = RunRegenerateSegments::new(
            &transcripts,
            &dicts,
            &engines,
            &clips,
            &jobs,
            &ids,
            concurrency(),
        )
        .run(job_id, params(&[0]))
        .await
        .unwrap_err();
        assert!(matches!(
            err,
            RunRegenerateSegmentsError::TranscriptNotFound(id) if id == transcript_id()
        ));
        assert!(matches!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            JobState::Failed { .. }
        ));
    }

    #[tokio::test]
    async fn run_fails_the_job_when_the_engine_is_not_registered() {
        let transcripts = InMemoryTranscriptRepository::default();
        let dicts = InMemoryPronunciationDictRepository::default();
        let engines = InMemoryEngineRegistry::default(); // deliberately empty
        let clips = InMemoryClipStore::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();
        transcripts.seed(transcript(vec![], three_segments()));
        let job_id = queued_job(&jobs).await;

        let err = RunRegenerateSegments::new(
            &transcripts,
            &dicts,
            &engines,
            &clips,
            &jobs,
            &ids,
            concurrency(),
        )
        .run(job_id, params(&[0]))
        .await
        .unwrap_err();
        assert!(matches!(err, RunRegenerateSegmentsError::UnknownEngine(e) if e == engine_id()));
        assert!(matches!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            JobState::Failed { .. }
        ));
        let stored = transcripts.get(transcript_id()).await.unwrap().unwrap();
        assert_eq!(stored.revision(), 0);
    }

    #[tokio::test]
    async fn run_fails_the_job_when_the_engine_errors() {
        let transcripts = InMemoryTranscriptRepository::default();
        let dicts = InMemoryPronunciationDictRepository::default();
        let (engines, engine) = registry_with_engine();
        let clips = InMemoryClipStore::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();
        transcripts.seed(transcript(vec![], three_segments()));
        let job_id = queued_job(&jobs).await;

        // `max_concurrency` is the first engine call, so the failure
        // surfaces there; it is still an `Engine` error.
        engine.fail_next();

        let err = RunRegenerateSegments::new(
            &transcripts,
            &dicts,
            &engines,
            &clips,
            &jobs,
            &ids,
            concurrency(),
        )
        .run(job_id, params(&[0]))
        .await
        .unwrap_err();
        assert!(matches!(err, RunRegenerateSegmentsError::Engine(_)));
        assert!(matches!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            JobState::Failed { .. }
        ));
    }

    #[tokio::test]
    async fn run_keeps_the_recorded_voice_and_applies_current_dicts() {
        let transcripts = InMemoryTranscriptRepository::default();
        let dicts = InMemoryPronunciationDictRepository::default();
        let (engines, _) = registry_with_engine();
        let clips = InMemoryClipStore::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();

        // The transcript lists two dicts; only the first still exists.
        let present = DictId::from_uuid(Uuid::from_u128(1));
        let deleted = DictId::from_uuid(Uuid::from_u128(2));
        let mut entries = BTreeMap::new();
        entries.insert(
            Term::parse("Ruby").unwrap(),
            Respelling::parse("ROO-bee").unwrap(),
        );
        dicts
            .save(
                &PronunciationDict::new(present, "respellings", DictContent::Respelling(entries))
                    .unwrap(),
            )
            .await
            .unwrap();

        transcripts.seed(transcript(
            vec![present, deleted],
            vec![segment(0, "Ruby runs.")],
        ));
        let job_id = queued_job(&jobs).await;

        let outcome = RunRegenerateSegments::new(
            &transcripts,
            &dicts,
            &engines,
            &clips,
            &jobs,
            &ids,
            concurrency(),
        )
        .run(job_id, params(&[0]))
        .await
        .unwrap();
        assert_eq!(outcome, Some(1));
        assert_eq!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            &JobState::Succeeded
        );

        let stored = transcripts.get(transcript_id()).await.unwrap().unwrap();
        let seg = &stored.segments()[0];
        assert_eq!(seg.render.utterance.text(), "ROO-bee runs.");
        assert_eq!(seg.text, "Ruby runs.");
        assert_eq!(seg.render.voice, jenny());
    }

    fn edit_params(id: u32, spoken: SpokenEdit) -> RegenerateParams {
        let mut targets = BTreeMap::new();
        targets.insert(
            SegmentId::new(id),
            TargetEdit {
                voice: None,
                spoken,
            },
        );
        RegenerateParams {
            transcript: transcript_id(),
            targets,
        }
    }

    async fn run_edit(initial: Segment, dict: bool, params: RegenerateParams) -> Segment {
        let transcripts = InMemoryTranscriptRepository::default();
        let dicts = InMemoryPronunciationDictRepository::default();
        let (engines, _) = registry_with_engine();
        let clips = InMemoryClipStore::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();
        let dict_id = DictId::from_uuid(Uuid::from_u128(1));
        if dict {
            let mut entries = BTreeMap::new();
            entries.insert(
                Term::parse("Ruby").unwrap(),
                Respelling::parse("ROO-bee").unwrap(),
            );
            dicts
                .save(
                    &PronunciationDict::new(
                        dict_id,
                        "respellings",
                        DictContent::Respelling(entries),
                    )
                    .unwrap(),
                )
                .await
                .unwrap();
        }
        transcripts.seed(transcript(
            if dict { vec![dict_id] } else { vec![] },
            vec![initial],
        ));
        let job_id = queued_job(&jobs).await;
        RunRegenerateSegments::new(
            &transcripts,
            &dicts,
            &engines,
            &clips,
            &jobs,
            &ids,
            concurrency(),
        )
        .run(job_id, params)
        .await
        .unwrap();
        let stored = transcripts.get(transcript_id()).await.unwrap().unwrap();
        stored.segments()[0].clone()
    }

    #[tokio::test]
    async fn run_speaks_and_stores_a_spoken_override() {
        let seg = run_edit(
            segment(0, "Ruby runs."),
            true,
            edit_params(0, SpokenEdit::Set("Ruby sprints.".to_owned())),
        )
        .await;
        assert_eq!(seg.render.utterance.text(), "ROO-bee sprints.");
        assert_eq!(seg.spoken.as_deref(), Some("Ruby sprints."));
        assert_eq!(seg.text, "Ruby runs.");
    }

    #[tokio::test]
    async fn run_keeps_and_speaks_an_existing_override_on_a_voice_only_regeneration() {
        let mut initial = segment(0, "Ruby runs.");
        initial.spoken = Some("Ruby sprints.".to_owned());
        let seg = run_edit(initial, true, edit_params(0, SpokenEdit::Keep)).await;
        assert_eq!(seg.render.utterance.text(), "ROO-bee sprints.");
        assert_eq!(seg.spoken.as_deref(), Some("Ruby sprints."));
    }

    #[tokio::test]
    async fn run_clear_reverts_to_speaking_the_text() {
        let mut initial = segment(0, "Ruby runs.");
        initial.spoken = Some("Ruby sprints.".to_owned());
        let seg = run_edit(initial, true, edit_params(0, SpokenEdit::Clear)).await;
        assert_eq!(seg.render.utterance.text(), "ROO-bee runs.");
        assert_eq!(seg.spoken, None);
    }

    #[tokio::test]
    async fn run_bumps_revision_once_per_regenerated_segment() {
        let transcripts = InMemoryTranscriptRepository::default();
        let dicts = InMemoryPronunciationDictRepository::default();
        let (engines, _) = registry_with_engine();
        let clips = InMemoryClipStore::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();
        transcripts.seed(transcript(vec![], three_segments()));
        let job_id = queued_job(&jobs).await;

        let outcome = RunRegenerateSegments::new(
            &transcripts,
            &dicts,
            &engines,
            &clips,
            &jobs,
            &ids,
            concurrency(),
        )
        .run(job_id, params(&[0, 1, 2]))
        .await
        .unwrap();
        assert_eq!(outcome, Some(3));

        let stored = transcripts.get(transcript_id()).await.unwrap().unwrap();
        assert_eq!(stored.revision(), 3);
        for (index, seg) in stored.segments().iter().enumerate() {
            assert_ne!(seg.render.clip, seeded_clip(index as u128));
        }
    }

    #[tokio::test]
    async fn run_stops_without_replacing_once_the_job_is_cancelled() {
        let inner_transcripts = InMemoryTranscriptRepository::default();
        let dicts = InMemoryPronunciationDictRepository::default();
        let (engines, _) = registry_with_engine();
        let clips = InMemoryClipStore::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();
        inner_transcripts.seed(transcript(vec![], three_segments()));
        let job_id = queued_job(&jobs).await;

        let transcripts = CancelingTranscriptRepository {
            inner: &inner_transcripts,
            jobs: &jobs,
            job_id,
        };

        let outcome = RunRegenerateSegments::new(
            &transcripts,
            &dicts,
            &engines,
            &clips,
            &jobs,
            &ids,
            concurrency(),
        )
        .run(job_id, params(&[0]))
        .await
        .unwrap();
        assert_eq!(outcome, None);
        assert_eq!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            &JobState::Cancelled
        );
        let stored = inner_transcripts
            .get(transcript_id())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.revision(), 0);
    }
}
