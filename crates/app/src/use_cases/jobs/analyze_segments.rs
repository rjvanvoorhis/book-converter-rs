//! `StartAnalyzeSegments` / `RunAnalyzeSegments`: scrubs rendered clips via
//! `AudioProcessor::probe`, producing an `Analysis` for human review.
//!
//! Unlike `GenerateAudiobook`, this doesn't fan segments out concurrently:
//! nothing analogous to an engine's reported `max_concurrency` exists for
//! `AudioProcessor` (no remote service backs it, just local scanning), so
//! there's no concrete capacity to size fan-out against yet. Segments are
//! probed sequentially, with the same per-segment progress/cancellation
//! shape `GenerateAudiobook` had before its own fan-out was added — revisit
//! if a real need for concurrent probing shows up.

use domain::{
    analysis::{Analysis, AnalysisError, Finding, SegmentAnalysis},
    ids::{ClipRef, JobId, TranscriptId},
    job::{Job, JobError, JobKind, JobState, Progress, ProgressError},
};

use crate::ports::{
    jobs::{JobQueue, JobQueueError, JobRepository, JobRepositoryError, JobSubject},
    media::{AudioProcessor, AudioProcessorError, ClipStore, ClipStoreError},
    persistence::{
        AnalysisRepository, AnalysisRepositoryError, TranscriptRepository,
        TranscriptRepositoryError,
    },
    system::IdGenerator,
};

/// Errors returned by [`StartAnalyzeSegments::run`].
#[derive(Debug, thiserror::Error)]
pub enum StartAnalyzeSegmentsError {
    /// The job repository failed to persist the new job.
    #[error(transparent)]
    Jobs(#[from] JobRepositoryError),
    /// The queue failed to enqueue the request.
    #[error(transparent)]
    Queue(#[from] JobQueueError),
}

/// Preflights, persists, and enqueues an `AnalyzeSegments` job.
pub struct StartAnalyzeSegments<J, Q, I> {
    jobs: J,
    queue: Q,
    ids: I,
}

impl<J: JobRepository, Q: JobQueue, I: IdGenerator> StartAnalyzeSegments<J, Q, I> {
    /// Creates the use case over `jobs`, `queue`, and `ids`.
    pub const fn new(jobs: J, queue: Q, ids: I) -> Self {
        Self { jobs, queue, ids }
    }

    /// Mints a new [`JobId`], persists a queued [`Job`] of kind
    /// [`JobKind::AnalyzeSegments`], and enqueues `transcript` for the
    /// worker to scan.
    ///
    /// No pure preflight here — same reasoning as `StartExtractSpeakers`:
    /// nothing about `transcript` can be validated until scanning is
    /// actually attempted, since `Start` never touches
    /// `TranscriptRepository`.
    ///
    /// # Errors
    /// See [`StartAnalyzeSegmentsError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::TranscriptId;
    /// use domain::job::{JobKind, JobState};
    /// use uuid::Uuid;
    /// use app::ports::jobs::{JobRepository, JobSubject};
    /// use app::testing::{InMemoryJobQueue, InMemoryJobRepository, SequentialIds};
    /// use app::use_cases::jobs::analyze_segments::StartAnalyzeSegments;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let jobs = InMemoryJobRepository::default();
    /// let queue = InMemoryJobQueue::default();
    /// let ids = SequentialIds::default();
    /// let transcript = TranscriptId::from_uuid(Uuid::nil());
    ///
    /// let job_id = StartAnalyzeSegments::new(&jobs, &queue, &ids).run(transcript).await?;
    ///
    /// let job = jobs.get(job_id).await?.unwrap();
    /// assert_eq!(job.kind(), JobKind::AnalyzeSegments);
    /// assert_eq!(jobs.subject(job_id), Some(JobSubject::Transcript(transcript)));
    /// assert_eq!(job.state(), &JobState::Queued);
    /// assert_eq!(queue.analyze_segments_transcript(job_id), Some(transcript));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, transcript: TranscriptId) -> Result<JobId, StartAnalyzeSegmentsError> {
        let id = self.ids.new_job_id();
        let job = Job::new(id, JobKind::AnalyzeSegments);
        self.jobs
            .save_about(&job, JobSubject::Transcript(transcript))
            .await?;
        self.queue.enqueue_analyze_segments(id, transcript).await?;
        Ok(id)
    }
}

/// Errors returned by [`RunAnalyzeSegments::run`].
#[derive(Debug, thiserror::Error)]
pub enum RunAnalyzeSegmentsError {
    /// No job has the given id.
    #[error("no such job: {0}")]
    JobNotFound(JobId),
    /// No transcript has the given id.
    #[error("no such transcript: {0}")]
    TranscriptNotFound(TranscriptId),
    /// The transcript has been finalized: its clips are gone, so there is no
    /// audio left to analyze.
    #[error("transcript {0} has been finalized; its clips are gone")]
    Finalized(TranscriptId),
    /// The job wasn't in a state `RunAnalyzeSegments` could transition from.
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
    /// A segment's clip has no handle in the clip store — shouldn't happen
    /// for an already-rendered transcript, but surfaces as a failure rather
    /// than silently skipping the segment if it somehow does.
    #[error("segment's clip has no handle: {0}")]
    ClipMissing(ClipRef),
    /// The clip store failed to resolve a segment's clip handle.
    #[error(transparent)]
    Clips(#[from] ClipStoreError),
    /// The audio processor failed to scan a segment's clip.
    #[error(transparent)]
    Processor(#[from] AudioProcessorError),
    /// The flagged segments failed to assemble into an [`Analysis`].
    #[error(transparent)]
    Analysis(#[from] AnalysisError),
    /// The analysis repository failed to persist the finished analysis.
    #[error(transparent)]
    Analyses(#[from] AnalysisRepositoryError),
}

/// Scans an already-rendered transcript's clips for issues and persists the
/// resulting [`Analysis`].
pub struct RunAnalyzeSegments<T, L, P, A, J> {
    transcripts: T,
    clips: L,
    processor: P,
    analyses: A,
    jobs: J,
}

impl<T, L, P, A, J> RunAnalyzeSegments<T, L, P, A, J>
where
    T: TranscriptRepository,
    L: ClipStore,
    P: AudioProcessor,
    A: AnalysisRepository,
    J: JobRepository,
{
    /// Creates the use case over every port scanning needs.
    pub const fn new(transcripts: T, clips: L, processor: P, analyses: A, jobs: J) -> Self {
        Self {
            transcripts,
            clips,
            processor,
            analyses,
            jobs,
        }
    }

    /// Runs the `job` previously queued by [`StartAnalyzeSegments`]:
    /// fetches `transcript`, probes every segment's clip, and persists the
    /// resulting [`Analysis`] (only segments with at least one finding are
    /// included — see [`Analysis::new`]).
    ///
    /// Checks `job`'s own stored state as each segment finishes, so a
    /// concurrent [`super::super::job_control::CancelJob`] stops this loop
    /// before the next segment — returning `Ok(None)` in that case, leaving
    /// `job`'s state exactly as `CancelJob` set it (this method never
    /// transitions a job away from [`JobState::Cancelled`]).
    ///
    /// # Errors
    /// See [`RunAnalyzeSegmentsError`]. On any other error after the job
    /// starts running, `job` is transitioned to [`JobState::Failed`] with
    /// the error's message before it's returned.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeMap;
    /// use domain::markup::Marks;
    /// use domain::analysis::{Finding, IssueKind};
    /// use domain::duration::Millis;
    /// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
    /// use domain::job::{Job, JobKind, JobState};
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use uuid::Uuid;
    /// use app::ports::jobs::JobRepository;
    /// use app::ports::system::IdGenerator;
    /// use app::testing::{
    ///     FakeAudioProcessor, InMemoryAnalysisRepository, InMemoryClipStore,
    ///     InMemoryJobRepository, InMemoryTranscriptRepository, SequentialIds,
    /// };
    /// use app::use_cases::jobs::analyze_segments::RunAnalyzeSegments;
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
    /// let clips = InMemoryClipStore::default();
    /// let analyses = InMemoryAnalysisRepository::default();
    /// let jobs = InMemoryJobRepository::default();
    /// let ids = SequentialIds::default();
    ///
    /// let clip0 = ClipRef::from_uuid(Uuid::from_u128(0));
    /// let clip1 = ClipRef::from_uuid(Uuid::from_u128(1));
    /// clips.seed(clip0, "clip-0".to_owned());
    /// clips.seed(clip1, "clip-1".to_owned());
    ///
    /// let transcript_id = TranscriptId::from_uuid(Uuid::nil());
    /// let transcript = Transcript::new(
    ///     transcript_id,
    ///     BookId::from_uuid(Uuid::nil()),
    ///     EngineId::parse("azure-tts")?,
    ///     vec![],
    ///     vec![segment(0, clip0), segment(1, clip1)],
    /// )?;
    /// transcripts.seed(transcript);
    ///
    /// // clip-1 is left unconfigured, i.e. "clean" (no findings).
    /// let mut findings = BTreeMap::new();
    /// findings.insert("clip-0".to_owned(), vec![Finding {
    ///     range: Millis::new(500)..Millis::new(800),
    ///     kind: IssueKind::DeadAir,
    /// }]);
    /// let processor = FakeAudioProcessor::new(findings);
    ///
    /// let job_id = ids.new_job_id();
    /// jobs.save(&Job::new(job_id, JobKind::AnalyzeSegments)).await?;
    ///
    /// let analysis = RunAnalyzeSegments::new(&transcripts, &clips, &processor, &analyses, &jobs)
    ///     .run(job_id, transcript_id)
    ///     .await?
    ///     .unwrap();
    ///
    /// assert_eq!(analysis.flagged().len(), 1);
    /// assert_eq!(analysis.flagged()[0].segment, SegmentId::new(0));
    /// assert_eq!(jobs.get(job_id).await?.unwrap().state(), &JobState::Succeeded);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        job_id: JobId,
        transcript: TranscriptId,
    ) -> Result<Option<Analysis>, RunAnalyzeSegmentsError> {
        let mut job = self
            .jobs
            .get(job_id)
            .await?
            .ok_or(RunAnalyzeSegmentsError::JobNotFound(job_id))?;
        job.start()?;
        self.jobs.save(&job).await?;

        let result = self.analyze(&mut job, job_id, transcript).await;

        match &result {
            // `None` means `analyze` observed the job had already been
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
    ) -> Result<Option<Job>, RunAnalyzeSegmentsError> {
        let mut current = self
            .jobs
            .get(job_id)
            .await?
            .ok_or(RunAnalyzeSegmentsError::JobNotFound(job_id))?;
        if matches!(current.state(), JobState::Cancelled) {
            return Ok(None);
        }
        current.advance(progress)?;
        self.jobs.save(&current).await?;
        Ok(Some(current))
    }

    async fn analyze(
        &self,
        job: &mut Job,
        job_id: JobId,
        transcript_id: TranscriptId,
    ) -> Result<Option<Analysis>, RunAnalyzeSegmentsError> {
        let transcript = self
            .transcripts
            .get(transcript_id)
            .await?
            .ok_or(RunAnalyzeSegmentsError::TranscriptNotFound(transcript_id))?;
        if transcript.is_finalized() {
            return Err(RunAnalyzeSegmentsError::Finalized(transcript_id));
        }

        // Sealed segments are in a finished m4b and have no clips to scan.
        let unsealed = &transcript.segments()[transcript.sealed_len()..];
        let total =
            u32::try_from(unsealed.len()).expect("a book has far fewer than u32::MAX segments");
        let Some(started) = self
            .advance_progress(job_id, Progress::new(0, total)?)
            .await?
        else {
            return Ok(None);
        };
        *job = started;

        let mut flagged = Vec::new();
        for (index, segment) in unsealed.iter().enumerate() {
            let handle = self
                .clips
                .get(segment.render.clip)
                .await?
                .ok_or(RunAnalyzeSegmentsError::ClipMissing(segment.render.clip))?;
            // A segment's recorded duration comes from the engine, not from
            // counting the clip's samples, so a finding that ends at the
            // clip's last frame can overshoot it by a millisecond and fail
            // `Analysis::new`'s bounds check. Clamp to the recorded duration,
            // dropping any finding that becomes empty.
            let limit = segment.render.duration;
            let findings: Vec<Finding> = self
                .processor
                .probe(&handle)
                .await?
                .into_iter()
                .filter_map(|finding| {
                    let range = finding.range.start.min(limit)..finding.range.end.min(limit);
                    (range.start < range.end).then_some(Finding { range, ..finding })
                })
                .collect();
            if !findings.is_empty() {
                flagged.push(SegmentAnalysis {
                    segment: segment.id,
                    findings,
                });
            }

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

        let analysis = Analysis::new(&transcript, flagged)?;
        self.analyses.save(&analysis).await?;
        Ok(Some(analysis))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use domain::{
        analysis::{Finding, IssueKind},
        duration::Millis,
        ids::{BookId, ChapterIdx, ClipRef, EngineId, JobId, SegmentId, TranscriptId, VoiceId},
        job::{Job, JobKind, JobState},
        transcript::{Rendered, Segment, SpeakerRef, Transcript},
        utterances::Utterance,
    };
    use uuid::Uuid;

    use super::{RunAnalyzeSegments, RunAnalyzeSegmentsError};
    use crate::{
        ports::{
            jobs::JobRepository,
            persistence::{AnalysisRepository, TranscriptRepository, TranscriptRepositoryError},
        },
        testing::{
            FakeAudioProcessor, InMemoryAnalysisRepository, InMemoryClipStore,
            InMemoryJobRepository, InMemoryTranscriptRepository,
        },
    };

    /// Wraps an [`InMemoryTranscriptRepository`], cancelling `job_id` as a
    /// side effect of the first [`TranscriptRepository::get`] call —
    /// simulating a concurrent `CancelJob` landing while
    /// `RunAnalyzeSegments::run` is already executing, without needing real
    /// concurrency in a test. Mirrors
    /// `generate_audiobook::tests::CancelingBookRepository`.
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

    fn one_segment_transcript(id: TranscriptId, clip: ClipRef) -> Transcript {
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
            BookId::from_uuid(Uuid::nil()),
            EngineId::parse("azure-tts").unwrap(),
            vec![],
            vec![segment],
        )
        .unwrap()
    }

    #[tokio::test]
    async fn run_job_not_found() {
        let transcripts = InMemoryTranscriptRepository::default();
        let clips = InMemoryClipStore::default();
        let processor = FakeAudioProcessor::default();
        let analyses = InMemoryAnalysisRepository::default();
        let jobs = InMemoryJobRepository::default();
        let missing = JobId::from_uuid(Uuid::nil());

        let err = RunAnalyzeSegments::new(&transcripts, &clips, &processor, &analyses, &jobs)
            .run(missing, TranscriptId::from_uuid(Uuid::nil()))
            .await
            .unwrap_err();
        assert!(matches!(err, RunAnalyzeSegmentsError::JobNotFound(id) if id == missing));
    }

    #[tokio::test]
    async fn run_fails_the_job_when_transcript_is_missing() {
        let transcripts = InMemoryTranscriptRepository::default();
        let clips = InMemoryClipStore::default();
        let processor = FakeAudioProcessor::default();
        let analyses = InMemoryAnalysisRepository::default();
        let jobs = InMemoryJobRepository::default();

        let job_id = JobId::from_uuid(Uuid::nil());
        jobs.save(&Job::new(job_id, JobKind::AnalyzeSegments))
            .await
            .unwrap();
        let missing_transcript = TranscriptId::from_uuid(Uuid::nil());

        let err = RunAnalyzeSegments::new(&transcripts, &clips, &processor, &analyses, &jobs)
            .run(job_id, missing_transcript)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            RunAnalyzeSegmentsError::TranscriptNotFound(id) if id == missing_transcript
        ));
        assert!(matches!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            JobState::Failed { .. }
        ));
    }

    #[tokio::test]
    async fn run_fails_the_job_when_a_clip_is_missing() {
        let transcripts = InMemoryTranscriptRepository::default();
        let clips = InMemoryClipStore::default(); // deliberately not seeded
        let processor = FakeAudioProcessor::default();
        let analyses = InMemoryAnalysisRepository::default();
        let jobs = InMemoryJobRepository::default();

        let transcript_id = TranscriptId::from_uuid(Uuid::nil());
        let clip = ClipRef::from_uuid(Uuid::from_u128(1));
        transcripts.seed(one_segment_transcript(transcript_id, clip));

        let job_id = JobId::from_uuid(Uuid::nil());
        jobs.save(&Job::new(job_id, JobKind::AnalyzeSegments))
            .await
            .unwrap();

        let err = RunAnalyzeSegments::new(&transcripts, &clips, &processor, &analyses, &jobs)
            .run(job_id, transcript_id)
            .await
            .unwrap_err();
        assert!(matches!(err, RunAnalyzeSegmentsError::ClipMissing(c) if c == clip));
    }

    #[tokio::test]
    async fn run_refuses_a_finalized_transcript() {
        let transcripts = InMemoryTranscriptRepository::default();
        let clips = InMemoryClipStore::default();
        let processor = FakeAudioProcessor::default();
        let analyses = InMemoryAnalysisRepository::default();
        let jobs = InMemoryJobRepository::default();

        let transcript_id = TranscriptId::from_uuid(Uuid::nil());
        let mut transcript =
            one_segment_transcript(transcript_id, ClipRef::from_uuid(Uuid::from_u128(1)));
        transcript.mark_finalized();
        transcripts.seed(transcript);

        let job_id = JobId::from_uuid(Uuid::nil());
        jobs.save(&Job::new(job_id, JobKind::AnalyzeSegments))
            .await
            .unwrap();

        let err = RunAnalyzeSegments::new(&transcripts, &clips, &processor, &analyses, &jobs)
            .run(job_id, transcript_id)
            .await
            .unwrap_err();
        assert!(matches!(err, RunAnalyzeSegmentsError::Finalized(id) if id == transcript_id));
        assert!(matches!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            JobState::Failed { .. }
        ));
    }

    #[tokio::test]
    async fn run_analyzes_only_unsealed_segments() {
        let transcripts = InMemoryTranscriptRepository::default();
        let clips = InMemoryClipStore::default();
        let processor = FakeAudioProcessor::default();
        let analyses = InMemoryAnalysisRepository::default();
        let jobs = InMemoryJobRepository::default();

        // Two chapters, one segment each; the first is sealed, so only the
        // second has a clip. Touching segment 0's would be `ClipMissing`.
        let transcript_id = TranscriptId::from_uuid(Uuid::nil());
        let segment = |index: u32| Segment {
            id: SegmentId::new(index),
            chapter: ChapterIdx::new(index),
            speaker: SpeakerRef::Narrator,
            text: "Hello, world!".to_owned(),
            marks: domain::markup::Marks::none(),
            spoken: None,
            render: Rendered {
                voice: VoiceId::parse("en-US-Jenny").unwrap(),
                utterance: Utterance::plain("Hello, world!"),
                clip: ClipRef::from_uuid(Uuid::from_u128(u128::from(index) + 1)),
                duration: Millis::new(1000),
            },
        };
        let mut transcript = Transcript::new(
            transcript_id,
            BookId::from_uuid(Uuid::nil()),
            EngineId::parse("azure-tts").unwrap(),
            vec![],
            vec![segment(0), segment(1)],
        )
        .unwrap();
        transcript.seal_through(1).unwrap();
        transcripts.seed(transcript);
        clips.seed(ClipRef::from_uuid(Uuid::from_u128(2)), "clip-1".to_owned());

        let job_id = JobId::from_uuid(Uuid::nil());
        jobs.save(&Job::new(job_id, JobKind::AnalyzeSegments))
            .await
            .unwrap();

        let computed = RunAnalyzeSegments::new(&transcripts, &clips, &processor, &analyses, &jobs)
            .run(job_id, transcript_id)
            .await
            .unwrap()
            .unwrap();
        assert!(computed.flagged().is_empty());
        assert_eq!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            &JobState::Succeeded
        );
    }

    #[tokio::test]
    async fn run_persists_an_empty_analysis_when_nothing_is_flagged() {
        let transcripts = InMemoryTranscriptRepository::default();
        let clips = InMemoryClipStore::default();
        let processor = FakeAudioProcessor::default(); // nothing configured: every clip is "clean"
        let analyses = InMemoryAnalysisRepository::default();
        let jobs = InMemoryJobRepository::default();

        let transcript_id = TranscriptId::from_uuid(Uuid::nil());
        let clip = ClipRef::from_uuid(Uuid::from_u128(1));
        clips.seed(clip, "clip-0".to_owned());
        transcripts.seed(one_segment_transcript(transcript_id, clip));

        let job_id = JobId::from_uuid(Uuid::nil());
        jobs.save(&Job::new(job_id, JobKind::AnalyzeSegments))
            .await
            .unwrap();

        let computed = RunAnalyzeSegments::new(&transcripts, &clips, &processor, &analyses, &jobs)
            .run(job_id, transcript_id)
            .await
            .unwrap()
            .unwrap();
        assert!(computed.flagged().is_empty());
        assert_eq!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            &JobState::Succeeded
        );
    }

    #[tokio::test]
    async fn run_clamps_findings_to_the_segments_recorded_duration() {
        let transcripts = InMemoryTranscriptRepository::default();
        let clips = InMemoryClipStore::default();
        let analyses = InMemoryAnalysisRepository::default();
        let jobs = InMemoryJobRepository::default();

        let transcript_id = TranscriptId::from_uuid(Uuid::nil());
        let clip = ClipRef::from_uuid(Uuid::from_u128(1));
        clips.seed(clip, "clip-0".to_owned());
        transcripts.seed(one_segment_transcript(transcript_id, clip));

        // The segment lasts 1000 ms; the finding ends 5 ms past that.
        let processor = FakeAudioProcessor::new(BTreeMap::from([(
            "clip-0".to_owned(),
            vec![Finding {
                range: Millis::new(400)..Millis::new(1005),
                kind: IssueKind::NoiseArtifact,
            }],
        )]));

        let job_id = JobId::from_uuid(Uuid::nil());
        jobs.save(&Job::new(job_id, JobKind::AnalyzeSegments))
            .await
            .unwrap();

        let computed = RunAnalyzeSegments::new(&transcripts, &clips, &processor, &analyses, &jobs)
            .run(job_id, transcript_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            &JobState::Succeeded
        );
        assert_eq!(computed.flagged().len(), 1);
        assert_eq!(
            computed.flagged()[0].findings[0].range,
            Millis::new(400)..Millis::new(1000)
        );
    }

    #[tokio::test]
    async fn run_stops_without_analyzing_once_the_job_is_cancelled() {
        let inner_transcripts = InMemoryTranscriptRepository::default();
        let clips = InMemoryClipStore::default();
        let processor = FakeAudioProcessor::default();
        let analyses = InMemoryAnalysisRepository::default();
        let jobs = InMemoryJobRepository::default();

        let transcript_id = TranscriptId::from_uuid(Uuid::nil());
        let clip = ClipRef::from_uuid(Uuid::from_u128(1));
        clips.seed(clip, "clip-0".to_owned());
        inner_transcripts.seed(one_segment_transcript(transcript_id, clip));

        let job_id = JobId::from_uuid(Uuid::nil());
        jobs.save(&Job::new(job_id, JobKind::AnalyzeSegments))
            .await
            .unwrap();

        let transcripts = CancelingTranscriptRepository {
            inner: &inner_transcripts,
            jobs: &jobs,
            job_id,
        };

        let outcome = RunAnalyzeSegments::new(&transcripts, &clips, &processor, &analyses, &jobs)
            .run(job_id, transcript_id)
            .await
            .unwrap();
        assert_eq!(outcome, None);
        assert_eq!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            &JobState::Cancelled,
        );
        assert!(analyses.get(transcript_id).await.unwrap().is_none());
    }
}
