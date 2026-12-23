//! `StartGenerateAudiobook` / `RunGenerateAudiobook`: the centerpiece job.
//! Preflights with `plan_generation`, splits the book with `segment()`,
//! renders segments concurrently via `TtsEngine`, persists clips through
//! `ClipStore`, and builds the resulting `Transcript`. A transcript that
//! covers only the first chapters of its book can be extended
//! ([`StartExtendTranscript`] / [`RunGenerateAudiobook::extend`]): the new
//! chapters are narrated with the settings it was generated with.
//!
//! Segments are rendered with up to `N` [`TtsEngine::render`] calls in
//! flight at once, where `N` is the engine's own reported
//! [`TtsEngine::max_concurrency`] (queried once per run), falling back to
//! this use case's configured `default_concurrency` when the engine has no
//! fixed notion of capacity. Cancellation is checked as each render
//! completes, same as the earlier sequential version, but the granularity is
//! necessarily coarser: up to `N - 1` other renders may already be in flight
//! when a cancellation is noticed, since there is no per-render cancellation
//! token (yet) to abort them with. This does not survive a process crash
//! mid-render: `Transcript::new` only accepts a complete, fully-rendered
//! segment list, so there is no partial transcript to resume from. True
//! crash-resume (reusing clips a prior, interrupted attempt already
//! rendered) is a follow-up, once a design for persisting that partial
//! progress is settled.

use std::{num::NonZeroUsize, sync::Arc};

use domain::{
    attribution::{Attribution, AttributionError, ContentHash},
    book::Book,
    generation::{self, GenerateParams, GenerationContext, Narration, Plan, Problem},
    ids::{BookId, ChapterIdx, EngineId, JobId, SegmentId, TranscriptId, VoiceId},
    job::{Job, JobError, JobKind, JobState, Progress, ProgressError},
    markup::Marks,
    segmentation::{SegmentDraft, SegmentLimits, segment},
    transcript::{Rendered, Segment, SpeakerRef, Transcript, TranscriptError, Voicing},
    utterances::Utterance,
};
use futures_util::{StreamExt, stream};

use crate::ports::{
    engine::{EngineRegistry, TtsEngine, TtsEngineError, VoiceCatalog, VoiceCatalogError},
    jobs::{JobQueue, JobQueueError, JobRepository, JobRepositoryError, JobSubject},
    media::{ClipStore, ClipStoreError},
    persistence::{
        AttributionRepository, AttributionRepositoryError, BookRepository, BookRepositoryError,
        CastingRepository, CastingRepositoryError, PronunciationDictRepository,
        PronunciationDictRepositoryError, SpeakerRepository, SpeakerRepositoryError,
        TranscriptRepository, TranscriptRepositoryError,
    },
    system::IdGenerator,
};

/// Errors gathering the [`GenerationContext`] a [`GenerateParams`] request
/// needs to be preflighted or run — shared by [`StartGenerateAudiobook`] and
/// [`RunGenerateAudiobook`] so neither re-derives the other's logic.
#[derive(Debug, thiserror::Error)]
pub enum GatherContextError {
    /// No book has the given id.
    #[error("no such book: {0}")]
    BookNotFound(BookId),
    /// The book repository failed to read the book.
    #[error(transparent)]
    Books(#[from] BookRepositoryError),
    /// The attribution repository failed to read the book's attribution.
    #[error(transparent)]
    Attributions(#[from] AttributionRepositoryError),
    /// The casting repository failed to read the engine's casting.
    #[error(transparent)]
    Castings(#[from] CastingRepositoryError),
    /// The speaker repository failed to list known speakers.
    #[error(transparent)]
    Speakers(#[from] SpeakerRepositoryError),
    /// The pronunciation dict repository failed to read a requested dict.
    #[error(transparent)]
    Dicts(#[from] PronunciationDictRepositoryError),
    /// The voice catalog failed to read the engine's cached voices.
    #[error(transparent)]
    Voices(#[from] VoiceCatalogError),
}

/// Fetches `params.book` and assembles the [`GenerationContext`]
/// `plan_generation` needs to preflight or run it: the requested engine's
/// known capabilities and cached voices, the requested dicts that exist, the
/// full speaker roster, and the book's attribution and casting, if any.
///
/// `content_hash` mirrors the attribution's own stored hash when one
/// exists, rather than an independently computed "current" hash — nothing in
/// this codebase mutates a book's content in place once extracted (each
/// `ExtractBook` run mints a fresh `BookId`), so the attribution's hash
/// *is* the book's current hash for now. A real content-hashing port can
/// supersede this once that stops being true. When there's no attribution at
/// all, the value is never read (`plan_generation` only compares it inside
/// the `Some(attribution)` arm), so any non-empty placeholder works.
#[allow(clippy::too_many_arguments)]
async fn gather_context<B, A, C, S, D, R, V>(
    params: &GenerateParams,
    books: &B,
    attributions: &A,
    castings: &C,
    speakers: &S,
    dicts: &D,
    engines: &R,
    voices: &V,
) -> Result<(Book, GenerationContext), GatherContextError>
where
    B: BookRepository,
    A: AttributionRepository,
    C: CastingRepository,
    S: SpeakerRepository,
    D: PronunciationDictRepository,
    R: EngineRegistry,
    V: VoiceCatalog,
{
    let book = books
        .get(params.book)
        .await?
        .ok_or(GatherContextError::BookNotFound(params.book))?;

    let attribution = attributions.get(params.book).await?;
    let content_hash = attribution.as_ref().map_or_else(
        || ContentHash::new("unattributed").expect("non-empty literal"),
        |a| a.content_hash().clone(),
    );
    let casting = castings.get(params.engine.clone()).await?;
    let known_speakers = speakers.list().await?;

    let mut known_dicts = std::collections::BTreeMap::new();
    for dict_id in &params.dicts {
        if let Some(dict) = dicts.get(*dict_id).await? {
            known_dicts.insert(*dict_id, dict);
        }
    }

    let mut known_engines = std::collections::BTreeMap::new();
    let mut known_voices = std::collections::BTreeMap::new();
    if let Some(engine) = engines.get(&params.engine) {
        known_engines.insert(params.engine.clone(), engine.capabilities());
    }
    if let Some(cached) = voices.get(params.engine.clone()).await? {
        known_voices.insert(params.engine.clone(), cached.into_iter().collect());
    }

    Ok((
        book,
        GenerationContext {
            engines: known_engines,
            voices: known_voices,
            dicts: known_dicts,
            speakers: known_speakers,
            content_hash,
            attribution,
            casting,
        },
    ))
}

/// Errors returned by [`StartGenerateAudiobook::run`].
#[derive(Debug, thiserror::Error)]
pub enum StartGenerateAudiobookError {
    /// Gathering the generation context failed.
    #[error(transparent)]
    Context(#[from] GatherContextError),
    /// `params` failed preflight validation.
    #[error("generation preflight failed: {}", super::join_problems(.0))]
    Plan(Vec<Problem>),
    /// The job repository failed to persist the new job.
    #[error(transparent)]
    Jobs(#[from] JobRepositoryError),
    /// The queue failed to enqueue the request.
    #[error(transparent)]
    Queue(#[from] JobQueueError),
}

/// Preflights, persists, and enqueues a `GenerateAudiobook` job.
pub struct StartGenerateAudiobook<B, A, C, S, D, R, V, J, Q, I> {
    books: B,
    attributions: A,
    castings: C,
    speakers: S,
    dicts: D,
    engines: R,
    voices: V,
    jobs: J,
    queue: Q,
    ids: I,
}

impl<B, A, C, S, D, R, V, J, Q, I> StartGenerateAudiobook<B, A, C, S, D, R, V, J, Q, I>
where
    B: BookRepository,
    A: AttributionRepository,
    C: CastingRepository,
    S: SpeakerRepository,
    D: PronunciationDictRepository,
    R: EngineRegistry,
    V: VoiceCatalog,
    J: JobRepository,
    Q: JobQueue,
    I: IdGenerator,
{
    /// Creates the use case over every port a generation request needs to be
    /// preflighted and queued.
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        books: B,
        attributions: A,
        castings: C,
        speakers: S,
        dicts: D,
        engines: R,
        voices: V,
        jobs: J,
        queue: Q,
        ids: I,
    ) -> Self {
        Self {
            books,
            attributions,
            castings,
            speakers,
            dicts,
            engines,
            voices,
            jobs,
            queue,
            ids,
        }
    }

    /// Validates `params` via [`generation::plan_generation`] against live
    /// state, and — only if it validates clean — mints a [`JobId`], persists
    /// a queued [`Job`] of kind [`JobKind::GenerateAudiobook`], and enqueues
    /// `params` for the worker to render.
    ///
    /// Unlike `ExtractBook`/`ExtractSpeakers`, this request *can* be
    /// validated up front, so an invalid one fails here with every
    /// [`Problem`] found, rather than being queued only to fail later as a
    /// [`JobState::Failed`] job.
    ///
    /// # Errors
    /// See [`StartGenerateAudiobookError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeSet;
    /// use std::sync::Arc;
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::engine::Capability;
    /// use domain::generation::{GenerateParams, Narration};
    /// use domain::ids::{BookId, EngineId, VoiceId};
    /// use domain::job::{JobKind, JobState};
    /// use app::ports::engine::{EngineRegistry, VoiceCatalog};
    /// use app::ports::jobs::{JobRepository, JobSubject};
    /// use app::ports::system::IdGenerator;
    /// use app::testing::{
    ///     FakeTtsEngine, InMemoryAttributionRepository, InMemoryBookRepository,
    ///     InMemoryCastingRepository, InMemoryEngineRegistry, InMemoryJobQueue,
    ///     InMemoryJobRepository, InMemoryPronunciationDictRepository, InMemorySpeakerRepository,
    ///     InMemoryVoiceCatalog, SequentialIds,
    /// };
    /// use app::use_cases::jobs::generate_audiobook::StartGenerateAudiobook;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let books = InMemoryBookRepository::default();
    /// let attributions = InMemoryAttributionRepository::default();
    /// let castings = InMemoryCastingRepository::default();
    /// let speakers = InMemorySpeakerRepository::default();
    /// let dicts = InMemoryPronunciationDictRepository::default();
    /// let engines = InMemoryEngineRegistry::default();
    /// let voices = InMemoryVoiceCatalog::default();
    /// let jobs = InMemoryJobRepository::default();
    /// let queue = InMemoryJobQueue::default();
    /// let ids = SequentialIds::default();
    ///
    /// let book_id = ids.new_book_id();
    /// books.seed(Book::new(book_id, "Title", "Author", BookSource::Epub, vec![Chapter::new(None, "Once upon a time.".to_owned())?])?);
    ///
    /// let engine_id = EngineId::parse("azure-tts")?;
    /// let narrator_voice = VoiceId::parse("en-US-Jenny")?;
    /// engines.register(engine_id.clone(), Arc::new(FakeTtsEngine::new(BTreeSet::new(), vec![narrator_voice.clone()])));
    /// voices.store(engine_id.clone(), vec![narrator_voice.clone()]).await?;
    ///
    /// let params = GenerateParams {
    ///     book: book_id,
    ///     engine: engine_id,
    ///     narrator: narrator_voice,
    ///     dicts: vec![],
    ///     narration: Narration::NarratorOnly,
    /// };
    ///
    /// let job_id = StartGenerateAudiobook::new(&books, &attributions, &castings, &speakers, &dicts, &engines, &voices, &jobs, &queue, &ids)
    ///     .run(params.clone())
    ///     .await?;
    ///
    /// let job = jobs.get(job_id).await?.unwrap();
    /// assert_eq!(job.kind(), JobKind::GenerateAudiobook);
    /// assert_eq!(jobs.subject(job_id), Some(JobSubject::Book(book_id)));
    /// assert_eq!(job.state(), &JobState::Queued);
    /// assert_eq!(queue.generate_audiobook_params(job_id), Some(params));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, params: GenerateParams) -> Result<JobId, StartGenerateAudiobookError> {
        let (_, ctx) = gather_context(
            &params,
            &self.books,
            &self.attributions,
            &self.castings,
            &self.speakers,
            &self.dicts,
            &self.engines,
            &self.voices,
        )
        .await?;

        generation::plan_generation(&params, &ctx).map_err(StartGenerateAudiobookError::Plan)?;

        let id = self.ids.new_job_id();
        let job = Job::new(id, JobKind::GenerateAudiobook);
        self.jobs
            .save_about(&job, JobSubject::Book(params.book))
            .await?;
        self.queue.enqueue_generate_audiobook(id, params).await?;
        Ok(id)
    }
}

/// Errors returned by [`StartExtendTranscript::run`].
#[derive(Debug, thiserror::Error)]
pub enum StartExtendTranscriptError {
    /// No transcript has the given id.
    #[error("no such transcript: {0}")]
    TranscriptNotFound(TranscriptId),
    /// The transcript's book no longer exists.
    #[error("no such book: {0}")]
    BookNotFound(BookId),
    /// The transcript already covers every chapter of its book.
    #[error("transcript {0} already covers every chapter of its book")]
    NothingToAppend(TranscriptId),
    /// The transcript repository failed to read the transcript.
    #[error(transparent)]
    Transcripts(#[from] TranscriptRepositoryError),
    /// The book repository failed to read the book.
    #[error(transparent)]
    Books(#[from] BookRepositoryError),
    /// The job repository failed to persist the new job.
    #[error(transparent)]
    Jobs(#[from] JobRepositoryError),
    /// The queue failed to enqueue the request.
    #[error(transparent)]
    Queue(#[from] JobQueueError),
}

/// Preflights, persists, and enqueues an `ExtendTranscript` job.
pub struct StartExtendTranscript<T, B, J, Q, I> {
    transcripts: T,
    books: B,
    jobs: J,
    queue: Q,
    ids: I,
}

impl<T, B, J, Q, I> StartExtendTranscript<T, B, J, Q, I>
where
    T: TranscriptRepository,
    B: BookRepository,
    J: JobRepository,
    Q: JobQueue,
    I: IdGenerator,
{
    /// Creates the use case over `transcripts`, `books`, `jobs`, `queue` and
    /// `ids`.
    pub const fn new(transcripts: T, books: B, jobs: J, queue: Q, ids: I) -> Self {
        Self {
            transcripts,
            books,
            jobs,
            queue,
            ids,
        }
    }

    /// Checks that `transcript` exists and its book has chapters it doesn't
    /// cover yet, then mints a [`JobId`], persists a queued [`Job`] of kind
    /// [`JobKind::ExtendTranscript`], and enqueues it. Nothing is persisted
    /// on error.
    ///
    /// # Errors
    /// See [`StartExtendTranscriptError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::duration::Millis;
    /// use domain::ids::{ChapterIdx, ClipRef, EngineId, SegmentId, VoiceId};
    /// use domain::job::{JobKind, JobState};
    /// use domain::markup::Marks;
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use app::ports::jobs::JobRepository;
    /// use app::ports::system::IdGenerator;
    /// use app::testing::{
    ///     InMemoryBookRepository, InMemoryJobQueue, InMemoryJobRepository,
    ///     InMemoryTranscriptRepository, SequentialIds,
    /// };
    /// use app::use_cases::jobs::generate_audiobook::StartExtendTranscript;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let books = InMemoryBookRepository::default();
    /// let transcripts = InMemoryTranscriptRepository::default();
    /// let jobs = InMemoryJobRepository::default();
    /// let queue = InMemoryJobQueue::default();
    /// let ids = SequentialIds::default();
    ///
    /// let book_id = ids.new_book_id();
    /// books.seed(Book::new(
    ///     book_id,
    ///     "Title",
    ///     "Author",
    ///     BookSource::Epub,
    ///     vec![
    ///         Chapter::new(None, "Once upon a time.".to_owned())?,
    ///         Chapter::new(None, "The end.".to_owned())?,
    ///     ],
    /// )?);
    /// let transcript_id = ids.new_transcript_id();
    /// transcripts.seed(Transcript::new(
    ///     transcript_id,
    ///     book_id,
    ///     EngineId::parse("azure-tts")?,
    ///     vec![],
    ///     vec![Segment {
    ///         id: SegmentId::new(0),
    ///         chapter: ChapterIdx::new(0),
    ///         speaker: SpeakerRef::Narrator,
    ///         text: "Once upon a time.".to_owned(),
    ///         marks: Marks::none(),
    ///         spoken: None,
    ///         render: Rendered {
    ///             voice: VoiceId::parse("en-US-Jenny")?,
    ///             utterance: Utterance::plain("Once upon a time."),
    ///             clip: ClipRef::from_uuid(uuid::Uuid::nil()),
    ///             duration: Millis::new(1000),
    ///         },
    ///     }],
    /// )?);
    ///
    /// let job_id = StartExtendTranscript::new(&transcripts, &books, &jobs, &queue, &ids)
    ///     .run(transcript_id)
    ///     .await?;
    ///
    /// let job = jobs.get(job_id).await?.unwrap();
    /// assert_eq!(job.kind(), JobKind::ExtendTranscript);
    /// assert_eq!(job.state(), &JobState::Queued);
    /// assert_eq!(queue.extend_transcript_transcript(job_id), Some(transcript_id));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, transcript: TranscriptId) -> Result<JobId, StartExtendTranscriptError> {
        let found = self
            .transcripts
            .get(transcript)
            .await?
            .ok_or(StartExtendTranscriptError::TranscriptNotFound(transcript))?;
        let book = self
            .books
            .get(found.book())
            .await?
            .ok_or(StartExtendTranscriptError::BookNotFound(found.book()))?;
        if usize::try_from(found.next_chapter().get()).unwrap_or(usize::MAX)
            >= book.chapters().len()
        {
            return Err(StartExtendTranscriptError::NothingToAppend(transcript));
        }

        let id = self.ids.new_job_id();
        let job = Job::new(id, JobKind::ExtendTranscript);
        self.jobs
            .save_about(&job, JobSubject::Book(book.id()))
            .await?;
        self.queue.enqueue_extend_transcript(id, transcript).await?;
        Ok(id)
    }
}

/// Errors returned by [`RunGenerateAudiobook::run`].
#[derive(Debug, thiserror::Error)]
pub enum RunGenerateAudiobookError {
    /// No job has the given id.
    #[error("no such job: {0}")]
    JobNotFound(JobId),
    /// The job wasn't in a state `RunGenerateAudiobook` could transition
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
    /// Gathering the generation context failed.
    #[error(transparent)]
    Context(#[from] GatherContextError),
    /// `params` no longer validates — something changed since
    /// `StartGenerateAudiobook` preflighted it.
    #[error("generation preflight failed: {}", super::join_problems(.0))]
    Plan(Vec<Problem>),
    /// [`Plan::narration`] is [`Narration::Cast`], but the book's
    /// attribution has since disappeared.
    #[error("book {0} no longer has an attribution")]
    AttributionMissing(BookId),
    /// [`Plan::engine`] is no longer registered.
    #[error("no such engine: {0}")]
    UnknownEngine(EngineId),
    /// A segment's speaker label failed to resolve.
    #[error(transparent)]
    Speaker(#[from] Problem),
    /// The clip store failed to reserve storage for a segment's clip.
    #[error(transparent)]
    Clips(#[from] ClipStoreError),
    /// The engine failed to render a segment.
    #[error(transparent)]
    Engine(#[from] TtsEngineError),
    /// The rendered segments failed to assemble into a [`Transcript`].
    #[error(transparent)]
    Transcript(#[from] TranscriptError),
    /// The transcript repository failed to persist the finished transcript.
    #[error(transparent)]
    Transcripts(#[from] TranscriptRepositoryError),
    /// No transcript has the given id.
    #[error("no such transcript: {0}")]
    TranscriptNotFound(TranscriptId),
    /// The transcript already covers every chapter of its book.
    #[error("transcript {0} already covers every chapter of its book")]
    NothingToAppend(TranscriptId),
    /// The transcript changed while its new chapters were being narrated.
    #[error("transcript {0} changed while new chapters were being narrated")]
    TranscriptChanged(TranscriptId),
    /// The book's attribution no longer fits its chapters.
    #[error(transparent)]
    Attribution(#[from] AttributionError),
}

/// Builds an attribution-free [`Attribution`] over `book`'s current
/// chapters, used to segment a [`Narration::NarratorOnly`] generation
/// without touching the book's real attribution (which may be stale, or
/// simply absent). Always succeeds: an attribution with no spans has
/// nothing to validate against `book`'s chapters.
fn narrator_only_attribution(book: &Book) -> Attribution {
    Attribution::new(
        book.id(),
        book.chapters(),
        ContentHash::new("generate-audiobook:narrator-only").expect("non-empty literal"),
        Vec::new(),
    )
    .expect("empty spans always validate")
}

/// A segment with its speaker resolved and its pronunciation applied, ready
/// to render — the pure (no I/O) half of turning a [`domain::segmentation::SegmentDraft`]
/// into a [`Segment`], computed for every draft before any rendering starts
/// so an unresolvable speaker fails fast rather than after wasting earlier
/// render calls.
struct PreparedSegment {
    chapter: ChapterIdx,
    speaker: SpeakerRef,
    text: String,
    marks: Marks,
    utterance: Utterance,
    voice: VoiceId,
}

/// Renders an already-validated [`GenerateParams`] request into a
/// [`Transcript`].
pub struct RunGenerateAudiobook<B, A, C, S, D, R, V, L, T, J, I> {
    books: B,
    attributions: A,
    castings: C,
    speakers: S,
    dicts: D,
    engines: R,
    voices: V,
    clips: L,
    transcripts: T,
    jobs: J,
    ids: I,
    limits: SegmentLimits,
    default_concurrency: NonZeroUsize,
}

impl<B, A, C, S, D, R, V, L, T, J, I> RunGenerateAudiobook<B, A, C, S, D, R, V, L, T, J, I>
where
    B: BookRepository,
    A: AttributionRepository,
    C: CastingRepository,
    S: SpeakerRepository,
    D: PronunciationDictRepository,
    R: EngineRegistry,
    V: VoiceCatalog,
    L: ClipStore,
    T: TranscriptRepository,
    J: JobRepository,
    I: IdGenerator,
{
    /// Creates the use case over every port rendering needs, plus the
    /// `limits` to pass to [`segment`] and the `default_concurrency` to fan
    /// out renders with when the engine's own [`TtsEngine::max_concurrency`]
    /// reports no fixed capacity.
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        books: B,
        attributions: A,
        castings: C,
        speakers: S,
        dicts: D,
        engines: R,
        voices: V,
        clips: L,
        transcripts: T,
        jobs: J,
        ids: I,
        limits: SegmentLimits,
        default_concurrency: NonZeroUsize,
    ) -> Self {
        Self {
            books,
            attributions,
            castings,
            speakers,
            dicts,
            engines,
            voices,
            clips,
            transcripts,
            jobs,
            ids,
            limits,
            default_concurrency,
        }
    }

    /// Runs the `job` previously queued by [`StartGenerateAudiobook`]:
    /// re-validates `params` against live state, splits the book into
    /// segments, renders them with up to [`TtsEngine::max_concurrency`]
    /// (falling back to `default_concurrency`) in flight at once, and
    /// persists the resulting [`Transcript`].
    ///
    /// Checks `job`'s own stored state as each render completes, so a
    /// concurrent [`super::super::job_control::CancelJob`] stops this use
    /// case from starting further renders — returning `Ok(None)` in that
    /// case, leaving `job`'s state exactly as `CancelJob` set it (this
    /// method never transitions a job away from [`JobState::Cancelled`]).
    /// Renders already in flight when cancellation is noticed are not
    /// aborted (there is no per-render cancellation token yet), so up to
    /// `N - 1` of them may still complete and have their clips written
    /// before the run actually stops.
    ///
    /// # Errors
    /// See [`RunGenerateAudiobookError`]. On any other error after the job
    /// starts running, `job` is transitioned to [`JobState::Failed`] with
    /// the error's message before it's returned.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeSet;
    /// use std::num::NonZeroUsize;
    /// use std::sync::Arc;
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::generation::{GenerateParams, Narration};
    /// use domain::ids::{EngineId, VoiceId};
    /// use domain::job::{Job, JobKind, JobState};
    /// use domain::segmentation::SegmentLimits;
    /// use app::ports::engine::{EngineRegistry, VoiceCatalog};
    /// use app::ports::jobs::JobRepository;
    /// use app::ports::persistence::TranscriptRepository;
    /// use app::ports::system::IdGenerator;
    /// use app::testing::{
    ///     FakeTtsEngine, InMemoryAttributionRepository, InMemoryBookRepository,
    ///     InMemoryCastingRepository, InMemoryClipStore, InMemoryEngineRegistry,
    ///     InMemoryJobRepository, InMemoryPronunciationDictRepository, InMemorySpeakerRepository,
    ///     InMemoryTranscriptRepository, InMemoryVoiceCatalog, SequentialIds,
    /// };
    /// use app::use_cases::jobs::generate_audiobook::RunGenerateAudiobook;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let books = InMemoryBookRepository::default();
    /// let attributions = InMemoryAttributionRepository::default();
    /// let castings = InMemoryCastingRepository::default();
    /// let speakers = InMemorySpeakerRepository::default();
    /// let dicts = InMemoryPronunciationDictRepository::default();
    /// let engines = InMemoryEngineRegistry::default();
    /// let voices = InMemoryVoiceCatalog::default();
    /// let clips = InMemoryClipStore::default();
    /// let transcripts = InMemoryTranscriptRepository::default();
    /// let jobs = InMemoryJobRepository::default();
    /// let ids = SequentialIds::default();
    ///
    /// let book_id = ids.new_book_id();
    /// books.seed(Book::new(book_id, "Title", "Author", BookSource::Epub, vec![Chapter::new(None, "Once upon a time.".to_owned())?])?);
    ///
    /// let engine_id = EngineId::parse("azure-tts")?;
    /// let narrator_voice = VoiceId::parse("en-US-Jenny")?;
    /// engines.register(engine_id.clone(), Arc::new(FakeTtsEngine::new(BTreeSet::new(), vec![narrator_voice.clone()])));
    /// voices.store(engine_id.clone(), vec![narrator_voice.clone()]).await?;
    ///
    /// let job_id = ids.new_job_id();
    /// jobs.save(&Job::new(job_id, JobKind::GenerateAudiobook)).await?;
    ///
    /// let params = GenerateParams {
    ///     book: book_id,
    ///     engine: engine_id,
    ///     narrator: narrator_voice.clone(),
    ///     dicts: vec![],
    ///     narration: Narration::NarratorOnly,
    /// };
    ///
    /// let transcript_id = RunGenerateAudiobook::new(&books, &attributions, &castings, &speakers, &dicts, &engines, &voices, &clips, &transcripts, &jobs, &ids, SegmentLimits { target_chars: 500 }, NonZeroUsize::new(4).unwrap())
    ///     .run(job_id, params)
    ///     .await?
    ///     .unwrap();
    ///
    /// let transcript = transcripts.get(transcript_id).await?.unwrap();
    /// assert_eq!(transcript.segments().len(), 1);
    /// assert_eq!(transcript.segments()[0].render.voice, narrator_voice);
    /// assert_eq!(jobs.get(job_id).await?.unwrap().state(), &JobState::Succeeded);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        job_id: JobId,
        params: GenerateParams,
    ) -> Result<Option<TranscriptId>, RunGenerateAudiobookError> {
        let mut job = self
            .jobs
            .get(job_id)
            .await?
            .ok_or(RunGenerateAudiobookError::JobNotFound(job_id))?;
        job.start()?;
        self.jobs.save(&job).await?;

        let result = self.generate(&mut job, job_id, &params).await;

        match &result {
            // `None` means `generate` observed the job had already been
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

    /// Re-fetches `job_id`'s current stored state (not the caller's
    /// possibly-stale in-memory copy) and, unless it's already been
    /// [`JobState::Cancelled`] out from under this run, advances it to
    /// `progress` and persists the result.
    ///
    /// Re-fetching rather than mutating a long-lived local `Job` matters: a
    /// concurrent `CancelJob` can land between two calls to this method, and
    /// blindly saving a stale `Running` copy afterward would silently
    /// resurrect a cancelled job. Returns `None` when that's what happened,
    /// so the caller can stop without saving over it.
    async fn advance_progress(
        &self,
        job_id: JobId,
        progress: Progress,
    ) -> Result<Option<Job>, RunGenerateAudiobookError> {
        let mut current = self
            .jobs
            .get(job_id)
            .await?
            .ok_or(RunGenerateAudiobookError::JobNotFound(job_id))?;
        if matches!(current.state(), JobState::Cancelled) {
            return Ok(None);
        }
        current.advance(progress)?;
        self.jobs.save(&current).await?;
        Ok(Some(current))
    }

    async fn generate(
        &self,
        job: &mut Job,
        job_id: JobId,
        params: &GenerateParams,
    ) -> Result<Option<TranscriptId>, RunGenerateAudiobookError> {
        let (book, ctx) = gather_context(
            params,
            &self.books,
            &self.attributions,
            &self.castings,
            &self.speakers,
            &self.dicts,
            &self.engines,
            &self.voices,
        )
        .await?;

        let plan: Plan =
            generation::plan_generation(params, &ctx).map_err(RunGenerateAudiobookError::Plan)?;

        let attribution = match plan.narration() {
            Narration::Cast { .. } => ctx
                .attribution
                .clone()
                .ok_or(RunGenerateAudiobookError::AttributionMissing(params.book))?,
            Narration::NarratorOnly => narrator_only_attribution(&book),
        };

        let drafts = segment(&book, &attribution, self.limits);
        let total =
            u32::try_from(drafts.len()).expect("a book has far fewer than u32::MAX segments");
        let Some(started) = self
            .advance_progress(job_id, Progress::new(0, total)?)
            .await?
        else {
            return Ok(None);
        };
        *job = started;

        let engine = self
            .engines
            .get(plan.engine())
            .ok_or_else(|| RunGenerateAudiobookError::UnknownEngine(plan.engine().clone()))?;

        let prepared = Self::prepare_segments(drafts, &plan, &ctx)?;
        let Some(segments) = self
            .render_segments(job, job_id, &engine, prepared, total, 0)
            .await?
        else {
            return Ok(None);
        };

        let transcript_id = self.ids.new_transcript_id();
        let transcript = Transcript::new(
            transcript_id,
            plan.book(),
            plan.engine().clone(),
            params.dicts.clone(),
            segments,
        )?
        .with_voicing(Voicing {
            narrator: plan.narrator().clone(),
            narration: *plan.narration(),
        });
        self.transcripts.save(&transcript).await?;

        Ok(Some(transcript_id))
    }

    /// Runs the `job` previously queued by [`StartExtendTranscript`]:
    /// narrates the chapters of `transcript`'s book that it doesn't cover
    /// yet, with the settings it was generated with
    /// ([`Transcript::generate_params`]), and appends them. Returns how many
    /// segments were appended, or `Ok(None)` if the job was cancelled out
    /// from under the run (its state is then left as `CancelJob` set it).
    ///
    /// A pronunciation dict deleted since the transcript was generated is
    /// skipped, as `RegenerateSegments` does. A cast transcript's
    /// attribution is restricted to the new chapters and re-validated
    /// against the book's current chapters, so one that no longer fits them
    /// is an error rather than a panic while segmenting.
    ///
    /// # Errors
    /// See [`RunGenerateAudiobookError`]. On any error after the job starts
    /// running, `job` is transitioned to [`JobState::Failed`] with the
    /// error's message before it's returned.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeSet;
    /// use std::num::NonZeroUsize;
    /// use std::sync::Arc;
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::duration::Millis;
    /// use domain::ids::{ChapterIdx, ClipRef, EngineId, SegmentId, VoiceId};
    /// use domain::job::{Job, JobKind, JobState};
    /// use domain::markup::Marks;
    /// use domain::segmentation::SegmentLimits;
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript, Voicing};
    /// use domain::utterances::Utterance;
    /// use app::ports::engine::{EngineRegistry, VoiceCatalog};
    /// use app::ports::jobs::JobRepository;
    /// use app::ports::persistence::TranscriptRepository;
    /// use app::ports::system::IdGenerator;
    /// use app::testing::{
    ///     FakeTtsEngine, InMemoryAttributionRepository, InMemoryBookRepository,
    ///     InMemoryCastingRepository, InMemoryClipStore, InMemoryEngineRegistry,
    ///     InMemoryJobRepository, InMemoryPronunciationDictRepository, InMemorySpeakerRepository,
    ///     InMemoryTranscriptRepository, InMemoryVoiceCatalog, SequentialIds,
    /// };
    /// use app::use_cases::jobs::generate_audiobook::RunGenerateAudiobook;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let books = InMemoryBookRepository::default();
    /// let attributions = InMemoryAttributionRepository::default();
    /// let castings = InMemoryCastingRepository::default();
    /// let speakers = InMemorySpeakerRepository::default();
    /// let dicts = InMemoryPronunciationDictRepository::default();
    /// let engines = InMemoryEngineRegistry::default();
    /// let voices = InMemoryVoiceCatalog::default();
    /// let clips = InMemoryClipStore::default();
    /// let transcripts = InMemoryTranscriptRepository::default();
    /// let jobs = InMemoryJobRepository::default();
    /// let ids = SequentialIds::default();
    ///
    /// // A book of two chapters, of which the transcript covers only the first.
    /// let book_id = ids.new_book_id();
    /// books.seed(Book::new(
    ///     book_id,
    ///     "Title",
    ///     "Author",
    ///     BookSource::Epub,
    ///     vec![
    ///         Chapter::new(Some("One"), "Once upon a time.".to_owned())?,
    ///         Chapter::new(Some("Two"), "The end.".to_owned())?,
    ///     ],
    /// )?);
    ///
    /// let engine_id = EngineId::parse("azure-tts")?;
    /// let jenny = VoiceId::parse("en-US-Jenny")?;
    /// engines.register(engine_id.clone(), Arc::new(FakeTtsEngine::new(BTreeSet::new(), vec![jenny.clone()])));
    /// voices.store(engine_id.clone(), vec![jenny.clone()]).await?;
    ///
    /// let transcript_id = ids.new_transcript_id();
    /// let mut transcript = Transcript::new(
    ///     transcript_id,
    ///     book_id,
    ///     engine_id,
    ///     vec![],
    ///     vec![Segment {
    ///         id: SegmentId::new(0),
    ///         chapter: ChapterIdx::new(0),
    ///         speaker: SpeakerRef::Narrator,
    ///         text: "Once upon a time.".to_owned(),
    ///         marks: Marks::none(),
    ///         spoken: None,
    ///         render: Rendered {
    ///             voice: jenny.clone(),
    ///             utterance: Utterance::plain("Once upon a time."),
    ///             clip: ClipRef::from_uuid(uuid::Uuid::nil()),
    ///             duration: Millis::new(1000),
    ///         },
    ///     }],
    /// )?
    /// .with_voicing(Voicing::narrator_only(jenny.clone()));
    /// transcript.mark_finalized();
    /// transcripts.seed(transcript);
    ///
    /// let job_id = ids.new_job_id();
    /// jobs.save(&Job::new(job_id, JobKind::ExtendTranscript)).await?;
    ///
    /// let appended = RunGenerateAudiobook::new(&books, &attributions, &castings, &speakers, &dicts, &engines, &voices, &clips, &transcripts, &jobs, &ids, SegmentLimits { target_chars: 500 }, NonZeroUsize::new(4).unwrap())
    ///     .extend(job_id, transcript_id)
    ///     .await?;
    /// assert_eq!(appended, Some(1));
    ///
    /// let transcript = transcripts.get(transcript_id).await?.unwrap();
    /// assert_eq!(transcript.segments().len(), 2);
    /// assert_eq!(transcript.segments()[1].id, SegmentId::new(1));
    /// assert_eq!(transcript.segments()[1].chapter, ChapterIdx::new(1));
    /// assert_eq!(transcript.segments()[1].render.voice, jenny);
    /// assert_eq!(transcript.sealed_len(), 1);
    /// assert_eq!(transcript.revision(), 1);
    /// assert_eq!(jobs.get(job_id).await?.unwrap().state(), &JobState::Succeeded);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn extend(
        &self,
        job_id: JobId,
        transcript: TranscriptId,
    ) -> Result<Option<usize>, RunGenerateAudiobookError> {
        let mut job = self
            .jobs
            .get(job_id)
            .await?
            .ok_or(RunGenerateAudiobookError::JobNotFound(job_id))?;
        job.start()?;
        self.jobs.save(&job).await?;

        let result = self.extend_transcript(&mut job, job_id, transcript).await;

        match &result {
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

    async fn extend_transcript(
        &self,
        job: &mut Job,
        job_id: JobId,
        id: TranscriptId,
    ) -> Result<Option<usize>, RunGenerateAudiobookError> {
        let transcript = self
            .transcripts
            .get(id)
            .await?
            .ok_or(RunGenerateAudiobookError::TranscriptNotFound(id))?;
        let mut params = transcript.generate_params();
        let (book, mut ctx) = gather_context(
            &params,
            &self.books,
            &self.attributions,
            &self.castings,
            &self.speakers,
            &self.dicts,
            &self.engines,
            &self.voices,
        )
        .await?;
        // A dict deleted since generation is skipped, as RegenerateSegments does.
        params.dicts.retain(|d| ctx.dicts.contains_key(d));

        let first_new = transcript.next_chapter();
        if usize::try_from(first_new.get()).unwrap_or(usize::MAX) >= book.chapters().len() {
            return Err(RunGenerateAudiobookError::NothingToAppend(id));
        }

        let attribution = match params.narration {
            Narration::Cast { .. } => {
                let full = ctx
                    .attribution
                    .as_ref()
                    .ok_or(RunGenerateAudiobookError::AttributionMissing(book.id()))?;
                let spans = full
                    .spans()
                    .iter()
                    .filter(|s| s.chapter >= first_new)
                    .cloned()
                    .collect();
                // Re-validated against the book's current chapters: an
                // attribution that no longer fits them errors here instead of
                // panicking in `segment`.
                let restricted = Attribution::new(
                    book.id(),
                    book.chapters(),
                    full.content_hash().clone(),
                    spans,
                )?;
                ctx.content_hash = restricted.content_hash().clone();
                ctx.attribution = Some(restricted.clone());
                restricted
            }
            Narration::NarratorOnly => narrator_only_attribution(&book),
        };

        let plan: Plan =
            generation::plan_generation(&params, &ctx).map_err(RunGenerateAudiobookError::Plan)?;
        let drafts: Vec<_> = segment(&book, &attribution, self.limits)
            .into_iter()
            .filter(|d| d.chapter >= first_new)
            .collect();
        let total =
            u32::try_from(drafts.len()).expect("a book has far fewer than u32::MAX segments");
        let Some(started) = self
            .advance_progress(job_id, Progress::new(0, total)?)
            .await?
        else {
            return Ok(None);
        };
        *job = started;

        let engine = self
            .engines
            .get(plan.engine())
            .ok_or_else(|| RunGenerateAudiobookError::UnknownEngine(plan.engine().clone()))?;

        let prepared = Self::prepare_segments(drafts, &plan, &ctx)?;
        let Some(segments) = self
            .render_segments(
                job,
                job_id,
                &engine,
                prepared,
                total,
                transcript.segments().len(),
            )
            .await?
        else {
            return Ok(None);
        };

        let mut current = self
            .transcripts
            .get(id)
            .await?
            .ok_or(RunGenerateAudiobookError::TranscriptNotFound(id))?;
        if current.revision() != transcript.revision() {
            return Err(RunGenerateAudiobookError::TranscriptChanged(id));
        }
        let appended = segments.len();
        current.append(segments)?;
        self.transcripts.save(&current).await?;
        Ok(Some(appended))
    }

    /// Resolves each draft's speaker and applies pronunciation — the pure
    /// (no I/O) half of turning a [`domain::segmentation::SegmentDraft`]
    /// into a [`Segment`]. Done for every draft before any rendering starts,
    /// so an unresolvable speaker fails fast rather than after wasting
    /// render calls on the segments before it.
    fn prepare_segments(
        drafts: Vec<SegmentDraft>,
        plan: &Plan,
        ctx: &GenerationContext,
    ) -> Result<Vec<PreparedSegment>, RunGenerateAudiobookError> {
        let mut prepared = Vec::with_capacity(drafts.len());
        for draft in drafts {
            let (speaker, voice) = generation::resolve_speaker(
                draft.speaker.as_ref(),
                plan.narration(),
                &ctx.speakers,
                ctx.casting.as_ref(),
                plan.narrator(),
            )?;
            let utterance = plan.lexicon().apply(&draft.text);
            prepared.push(PreparedSegment {
                chapter: draft.chapter,
                speaker,
                text: draft.text,
                marks: draft.marks,
                utterance,
                voice,
            });
        }
        Ok(prepared)
    }

    /// Renders every `prepared` segment, with up to `engine`'s own
    /// [`TtsEngine::max_concurrency`] (or `self.default_concurrency`, absent
    /// that) in flight at once, persisting progress as each one completes
    /// and stopping — returning `Ok(None)` — the moment `job` is found
    /// [`JobState::Cancelled`].
    ///
    /// Segments complete in whatever order their renders finish, not
    /// original order, so they're reassembled into `prepared`'s original
    /// order before being returned.
    async fn render_segments(
        &self,
        job: &mut Job,
        job_id: JobId,
        engine: &Arc<dyn TtsEngine>,
        prepared: Vec<PreparedSegment>,
        total: u32,
        first_id: usize,
    ) -> Result<Option<Vec<Segment>>, RunGenerateAudiobookError> {
        // Bound fan-out by what the engine says it can usefully do right
        // now, falling back to this use case's own configured default when
        // the engine has no fixed notion of capacity (see
        // `max_concurrency`'s doc).
        let concurrency = engine
            .max_concurrency()
            .await?
            .unwrap_or(self.default_concurrency);

        let mut rendered: Vec<Option<Segment>> = (0..prepared.len()).map(|_| None).collect();
        let mut completed: u32 = 0;
        let mut renders = stream::iter(prepared.into_iter().enumerate())
            .map(|(index, item)| {
                let engine = &engine;
                async move {
                    let clip = self.ids.new_clip_ref();
                    let destination = self.clips.reserve(clip).await?;
                    let duration = engine
                        .render(&item.utterance, &item.voice, &destination)
                        .await?;
                    Ok::<_, RunGenerateAudiobookError>((
                        index,
                        Segment {
                            id: SegmentId::new(
                                u32::try_from(first_id + index)
                                    .expect("a book has far fewer than u32::MAX segments"),
                            ),
                            chapter: item.chapter,
                            speaker: item.speaker,
                            text: item.text,
                            marks: item.marks,
                            spoken: None,
                            render: Rendered {
                                voice: item.voice,
                                utterance: item.utterance,
                                clip,
                                duration,
                            },
                        },
                    ))
                }
            })
            .buffer_unordered(concurrency.get());

        while let Some(result) = renders.next().await {
            let (index, seg) = result?;
            rendered[index] = Some(seg);
            completed += 1;

            let Some(updated) = self
                .advance_progress(job_id, Progress::new(completed, total)?)
                .await?
            else {
                return Ok(None);
            };
            *job = updated;
        }

        Ok(Some(
            rendered
                .into_iter()
                .map(|seg| {
                    seg.expect("every prepared segment was rendered before the stream ended")
                })
                .collect(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, num::NonZeroUsize, sync::Arc};

    use domain::{
        book::{Book, BookSource, Chapter},
        duration::Millis,
        generation::{GenerateParams, Narration},
        ids::{BookId, EngineId, JobId, VoiceId},
        job::{Job, JobKind, JobState},
        segmentation::SegmentLimits,
    };
    use uuid::Uuid;

    use super::{RunGenerateAudiobook, RunGenerateAudiobookError, StartGenerateAudiobook};
    use crate::{
        ports::{
            engine::VoiceCatalog,
            jobs::JobRepository,
            persistence::{
                AttributionRepository, BookRepository, BookRepositoryError, CastingRepository,
                SpeakerRepository, TranscriptRepository,
            },
            system::IdGenerator,
        },
        testing::{
            FakeTtsEngine, InMemoryAttributionRepository, InMemoryBookRepository,
            InMemoryCastingRepository, InMemoryClipStore, InMemoryEngineRegistry, InMemoryJobQueue,
            InMemoryJobRepository, InMemoryPronunciationDictRepository, InMemorySpeakerRepository,
            InMemoryTranscriptRepository, InMemoryVoiceCatalog, SequentialIds,
        },
    };

    /// Wraps an [`InMemoryBookRepository`], cancelling `job_id` as a side
    /// effect of the first [`BookRepository::get`] call — simulating a
    /// concurrent `CancelJob` landing while `RunGenerateAudiobook::run` is
    /// already executing, without needing real concurrency in a test.
    struct CancelingBookRepository<'a> {
        inner: &'a InMemoryBookRepository,
        jobs: &'a InMemoryJobRepository,
        job_id: JobId,
    }

    impl BookRepository for CancelingBookRepository<'_> {
        async fn save(&self, book: &Book) -> Result<(), BookRepositoryError> {
            self.inner.save(book).await
        }

        async fn get(&self, id: BookId) -> Result<Option<Book>, BookRepositoryError> {
            let mut job = self.jobs.get(self.job_id).await.unwrap().unwrap();
            job.cancel().unwrap();
            self.jobs.save(&job).await.unwrap();
            self.inner.get(id).await
        }

        async fn list(&self) -> Result<Vec<Book>, BookRepositoryError> {
            self.inner.list().await
        }
    }

    fn narrator_only_params(book: BookId, engine: EngineId, narrator: VoiceId) -> GenerateParams {
        GenerateParams {
            book,
            engine,
            narrator,
            dicts: vec![],
            narration: Narration::NarratorOnly,
        }
    }

    #[tokio::test]
    async fn start_fails_without_queuing_a_job_when_preflight_finds_problems() {
        let books = InMemoryBookRepository::default();
        let attributions = InMemoryAttributionRepository::default();
        let castings = InMemoryCastingRepository::default();
        let speakers = InMemorySpeakerRepository::default();
        let dicts = InMemoryPronunciationDictRepository::default();
        let engines = InMemoryEngineRegistry::default();
        let voices = InMemoryVoiceCatalog::default();
        let jobs = InMemoryJobRepository::default();
        let queue = InMemoryJobQueue::default();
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

        // No engine is registered at all, so preflight fails before anything
        // is persisted or enqueued.
        let params = narrator_only_params(
            book_id,
            EngineId::parse("no-such-engine").unwrap(),
            VoiceId::parse("en-US-Jenny").unwrap(),
        );

        let err = StartGenerateAudiobook::new(
            &books,
            &attributions,
            &castings,
            &speakers,
            &dicts,
            &engines,
            &voices,
            &jobs,
            &queue,
            &ids,
        )
        .run(params)
        .await
        .unwrap_err();
        assert!(matches!(err, super::StartGenerateAudiobookError::Plan(_)));
        assert!(jobs.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn run_job_not_found() {
        let books = InMemoryBookRepository::default();
        let attributions = InMemoryAttributionRepository::default();
        let castings = InMemoryCastingRepository::default();
        let speakers = InMemorySpeakerRepository::default();
        let dicts = InMemoryPronunciationDictRepository::default();
        let engines = InMemoryEngineRegistry::default();
        let voices = InMemoryVoiceCatalog::default();
        let clips = InMemoryClipStore::default();
        let transcripts = InMemoryTranscriptRepository::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();
        let missing = JobId::from_uuid(Uuid::nil());

        let params = narrator_only_params(
            ids.new_book_id(),
            EngineId::parse("azure-tts").unwrap(),
            VoiceId::parse("en-US-Jenny").unwrap(),
        );

        let err = RunGenerateAudiobook::new(
            &books,
            &attributions,
            &castings,
            &speakers,
            &dicts,
            &engines,
            &voices,
            &clips,
            &transcripts,
            &jobs,
            &ids,
            SegmentLimits { target_chars: 500 },
            NonZeroUsize::new(4).unwrap(),
        )
        .run(missing, params)
        .await
        .unwrap_err();
        assert!(matches!(err, RunGenerateAudiobookError::JobNotFound(id) if id == missing));
    }

    #[tokio::test]
    async fn run_fails_the_job_when_the_engine_errors() {
        let books = InMemoryBookRepository::default();
        let attributions = InMemoryAttributionRepository::default();
        let castings = InMemoryCastingRepository::default();
        let speakers = InMemorySpeakerRepository::default();
        let dicts = InMemoryPronunciationDictRepository::default();
        let engines = InMemoryEngineRegistry::default();
        let voices = InMemoryVoiceCatalog::default();
        let clips = InMemoryClipStore::default();
        let transcripts = InMemoryTranscriptRepository::default();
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

        let engine_id = EngineId::parse("azure-tts").unwrap();
        let narrator_voice = VoiceId::parse("en-US-Jenny").unwrap();
        let engine = Arc::new(FakeTtsEngine::new(
            BTreeSet::new(),
            vec![narrator_voice.clone()],
        ));
        engine.fail_next();
        engines.register(engine_id.clone(), engine);
        voices
            .store(engine_id.clone(), vec![narrator_voice.clone()])
            .await
            .unwrap();

        let job_id = ids.new_job_id();
        jobs.save(&Job::new(job_id, JobKind::GenerateAudiobook))
            .await
            .unwrap();

        let params = narrator_only_params(book_id, engine_id, narrator_voice);

        let err = RunGenerateAudiobook::new(
            &books,
            &attributions,
            &castings,
            &speakers,
            &dicts,
            &engines,
            &voices,
            &clips,
            &transcripts,
            &jobs,
            &ids,
            SegmentLimits { target_chars: 500 },
            NonZeroUsize::new(4).unwrap(),
        )
        .run(job_id, params)
        .await
        .unwrap_err();
        assert!(matches!(err, RunGenerateAudiobookError::Engine(_)));
        assert!(matches!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            JobState::Failed { .. }
        ));
    }

    #[tokio::test]
    async fn run_stops_without_rendering_once_the_job_is_cancelled() {
        let books = InMemoryBookRepository::default();
        let attributions = InMemoryAttributionRepository::default();
        let castings = InMemoryCastingRepository::default();
        let speakers = InMemorySpeakerRepository::default();
        let dicts = InMemoryPronunciationDictRepository::default();
        let engines = InMemoryEngineRegistry::default();
        let voices = InMemoryVoiceCatalog::default();
        let clips = InMemoryClipStore::default();
        let transcripts = InMemoryTranscriptRepository::default();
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

        let engine_id = EngineId::parse("azure-tts").unwrap();
        let narrator_voice = VoiceId::parse("en-US-Jenny").unwrap();
        engines.register(
            engine_id.clone(),
            Arc::new(FakeTtsEngine::new(
                BTreeSet::new(),
                vec![narrator_voice.clone()],
            )),
        );
        voices
            .store(engine_id.clone(), vec![narrator_voice.clone()])
            .await
            .unwrap();

        let job_id = ids.new_job_id();
        jobs.save(&Job::new(job_id, JobKind::GenerateAudiobook))
            .await
            .unwrap();

        let params = narrator_only_params(book_id, engine_id, narrator_voice);

        // `CancelingBookRepository` cancels `job_id` as a side effect of the
        // one `BookRepository::get` call `generate` makes, simulating a
        // concurrent `CancelJob` landing after `run` has already moved the
        // job to `Running` but before the segment loop's own check. The
        // segment loop's very first cancellation check (before segment 0)
        // should then see `Cancelled` and stop without rendering anything.
        let books = CancelingBookRepository {
            inner: &books,
            jobs: &jobs,
            job_id,
        };

        let outcome = RunGenerateAudiobook::new(
            &books,
            &attributions,
            &castings,
            &speakers,
            &dicts,
            &engines,
            &voices,
            &clips,
            &transcripts,
            &jobs,
            &ids,
            SegmentLimits { target_chars: 500 },
            NonZeroUsize::new(4).unwrap(),
        )
        .run(job_id, params)
        .await
        .unwrap();
        assert_eq!(outcome, None);
        assert_eq!(
            jobs.get(job_id).await.unwrap().unwrap().state(),
            &JobState::Cancelled,
        );
    }

    #[test]
    fn fake_engine_render_duration_is_nonzero() {
        assert_ne!(FakeTtsEngine::RENDER_DURATION, Millis::ZERO);
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn run_renders_a_cast_speaker_with_their_assigned_voice() {
        use domain::{
            attribution::{Attribution, ContentHash, DialogueSpan, SpeakerLabel},
            casting::{Casting, UncastPolicy},
            ids::ChapterIdx,
            speaker::Speaker,
            transcript::SpeakerRef,
        };

        let books = InMemoryBookRepository::default();
        let attributions = InMemoryAttributionRepository::default();
        let castings = InMemoryCastingRepository::default();
        let speakers = InMemorySpeakerRepository::default();
        let dicts = InMemoryPronunciationDictRepository::default();
        let engines = InMemoryEngineRegistry::default();
        let voices = InMemoryVoiceCatalog::default();
        let clips = InMemoryClipStore::default();
        let transcripts = InMemoryTranscriptRepository::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();

        let book_id = ids.new_book_id();
        let dialogue = "Hello there.";
        let body = format!("Intro.\n\n{dialogue}\n\nOutro.");
        let start = body.find(dialogue).unwrap();
        let italic = domain::markup::Marks::new(vec![domain::markup::StyleSpan {
            range: start..start + 5,
            style: domain::markup::TextStyle::Italic,
        }])
        .unwrap();
        let chapters = vec![Chapter::with_marks(None, body, italic).unwrap()];
        books.seed(
            Book::new(
                book_id,
                "Title",
                "Author",
                BookSource::Epub,
                chapters.clone(),
            )
            .unwrap(),
        );

        let attribution = Attribution::new(
            book_id,
            &chapters,
            ContentHash::new("hash-v1").unwrap(),
            vec![DialogueSpan {
                chapter: ChapterIdx::new(0),
                range: start..start + dialogue.len(),
                label: SpeakerLabel::parse("Gandalf").unwrap(),
            }],
        )
        .unwrap();
        attributions.save(&attribution).await.unwrap();

        let gandalf_id = ids.new_speaker_id();
        speakers
            .save(&Speaker::new(gandalf_id, "Gandalf").unwrap())
            .await
            .unwrap();

        let engine_id = EngineId::parse("azure-tts").unwrap();
        let narrator_voice = VoiceId::parse("en-US-Jenny").unwrap();
        let gandalf_voice = VoiceId::parse("en-US-Davis").unwrap();
        engines.register(
            engine_id.clone(),
            Arc::new(FakeTtsEngine::new(
                BTreeSet::new(),
                vec![narrator_voice.clone(), gandalf_voice.clone()],
            )),
        );
        voices
            .store(
                engine_id.clone(),
                vec![narrator_voice.clone(), gandalf_voice.clone()],
            )
            .await
            .unwrap();

        let mut casting = Casting::new(engine_id.clone());
        casting.assign(gandalf_id, gandalf_voice.clone());
        castings.save(&casting).await.unwrap();

        let job_id = ids.new_job_id();
        jobs.save(&Job::new(job_id, JobKind::GenerateAudiobook))
            .await
            .unwrap();

        let params = GenerateParams {
            book: book_id,
            engine: engine_id,
            narrator: narrator_voice.clone(),
            dicts: vec![],
            narration: Narration::Cast {
                uncast: UncastPolicy::Reject,
            },
        };

        let transcript_id = RunGenerateAudiobook::new(
            &books,
            &attributions,
            &castings,
            &speakers,
            &dicts,
            &engines,
            &voices,
            &clips,
            &transcripts,
            &jobs,
            &ids,
            SegmentLimits { target_chars: 500 },
            NonZeroUsize::new(4).unwrap(),
        )
        .run(job_id, params)
        .await
        .unwrap()
        .unwrap();

        let transcript = transcripts.get(transcript_id).await.unwrap().unwrap();
        assert_eq!(transcript.segments().len(), 3);
        assert_eq!(transcript.segments()[0].speaker, SpeakerRef::Narrator);
        assert_eq!(transcript.segments()[0].render.voice, narrator_voice);
        assert_eq!(
            transcript.segments()[1].speaker,
            SpeakerRef::Character(gandalf_id)
        );
        assert_eq!(transcript.segments()[1].render.voice, gandalf_voice);
        assert_eq!(
            transcript.segments()[1].marks.spans(),
            [domain::markup::StyleSpan {
                range: 0..5,
                style: domain::markup::TextStyle::Italic,
            }]
        );
        assert!(transcript.segments()[0].marks.is_empty());
        assert_eq!(transcript.segments()[2].speaker, SpeakerRef::Narrator);
        assert_eq!(transcript.segments()[2].render.voice, narrator_voice);
    }

    /// A [`crate::ports::engine::TtsEngine`] whose `render` sleeps (yielding
    /// to the executor, so other in-flight renders can make progress) for a
    /// duration that *decreases* with a segment's index, parsed out of its
    /// text (`"Para {n}."`). Used to prove fan-out is real: if renders truly
    /// overlap, later segments finish before earlier ones; if they ran one
    /// at a time, completion order would just be dispatch order.
    #[derive(Default)]
    struct ConcurrencyTrackingTtsEngine {
        max_concurrency: Option<NonZeroUsize>,
        current: std::sync::atomic::AtomicUsize,
        peak: std::sync::atomic::AtomicUsize,
        completion_order: std::sync::Mutex<Vec<usize>>,
    }

    impl ConcurrencyTrackingTtsEngine {
        fn new(max_concurrency: NonZeroUsize) -> Self {
            Self {
                max_concurrency: Some(max_concurrency),
                ..Self::default()
            }
        }
    }

    #[async_trait::async_trait]
    impl crate::ports::engine::TtsEngine for ConcurrencyTrackingTtsEngine {
        fn capabilities(&self) -> BTreeSet<domain::engine::Capability> {
            BTreeSet::new()
        }

        async fn list_voices(&self) -> Result<Vec<VoiceId>, crate::ports::engine::TtsEngineError> {
            Ok(vec![])
        }

        async fn max_concurrency(
            &self,
        ) -> Result<Option<NonZeroUsize>, crate::ports::engine::TtsEngineError> {
            Ok(self.max_concurrency)
        }

        async fn render(
            &self,
            utterance: &domain::utterances::Utterance,
            _voice: &VoiceId,
            _destination: &str,
        ) -> Result<Millis, crate::ports::engine::TtsEngineError> {
            let n: usize = utterance
                .text()
                .trim_start_matches("Para ")
                .trim_end_matches('.')
                .parse()
                .expect("test paragraphs are named \"Para N.\"");

            let current = self
                .current
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1;
            self.peak
                .fetch_max(current, std::sync::atomic::Ordering::SeqCst);

            tokio::time::sleep(std::time::Duration::from_millis(
                5 * (6 - u64::try_from(n).unwrap()),
            ))
            .await;

            self.current
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            self.completion_order.lock().unwrap().push(n);
            Ok(Millis::new(1000))
        }
    }

    #[tokio::test]
    async fn run_renders_segments_concurrently_and_reassembles_original_order() {
        let books = InMemoryBookRepository::default();
        let attributions = InMemoryAttributionRepository::default();
        let castings = InMemoryCastingRepository::default();
        let speakers = InMemorySpeakerRepository::default();
        let dicts = InMemoryPronunciationDictRepository::default();
        let engines = InMemoryEngineRegistry::default();
        let voices = InMemoryVoiceCatalog::default();
        let clips = InMemoryClipStore::default();
        let transcripts = InMemoryTranscriptRepository::default();
        let jobs = InMemoryJobRepository::default();
        let ids = SequentialIds::default();

        let book_id = ids.new_book_id();
        // `target_chars: 1` (below) keeps every one of these paragraphs as
        // its own segment, per `segment()`'s greedy-packing rule.
        let body = (0..6)
            .map(|n| format!("Para {n}."))
            .collect::<Vec<_>>()
            .join("\n\n");
        books.seed(
            Book::new(
                book_id,
                "Title",
                "Author",
                BookSource::Epub,
                vec![Chapter::new(None, body).unwrap()],
            )
            .unwrap(),
        );

        let engine_id = EngineId::parse("azure-tts").unwrap();
        let narrator_voice = VoiceId::parse("en-US-Jenny").unwrap();
        // The engine reports a max_concurrency of 3; `RunGenerateAudiobook`
        // below is deliberately given a *different* default (1), so this
        // test also proves the engine's own reported value wins over the
        // configured default rather than the other way around.
        let engine = Arc::new(ConcurrencyTrackingTtsEngine::new(
            NonZeroUsize::new(3).unwrap(),
        ));
        engines.register(
            engine_id.clone(),
            Arc::clone(&engine) as Arc<dyn crate::ports::engine::TtsEngine>,
        );
        voices
            .store(engine_id.clone(), vec![narrator_voice.clone()])
            .await
            .unwrap();

        let job_id = ids.new_job_id();
        jobs.save(&Job::new(job_id, JobKind::GenerateAudiobook))
            .await
            .unwrap();

        let params = narrator_only_params(book_id, engine_id, narrator_voice);

        let transcript_id = RunGenerateAudiobook::new(
            &books,
            &attributions,
            &castings,
            &speakers,
            &dicts,
            &engines,
            &voices,
            &clips,
            &transcripts,
            &jobs,
            &ids,
            SegmentLimits { target_chars: 1 },
            NonZeroUsize::new(1).unwrap(),
        )
        .run(job_id, params)
        .await
        .unwrap()
        .unwrap();

        let transcript = transcripts.get(transcript_id).await.unwrap().unwrap();
        assert_eq!(transcript.segments().len(), 6);
        for (i, seg) in transcript.segments().iter().enumerate() {
            assert_eq!(seg.text, format!("Para {i}."), "segment {i} out of order");
        }

        let peak = engine.peak.load(std::sync::atomic::Ordering::SeqCst);
        assert!(peak > 1, "expected overlapping renders, peak was {peak}");
        assert!(
            peak <= 3,
            "exceeded the engine's own reported max_concurrency of 3, peak was {peak}"
        );

        let completion_order = engine.completion_order.lock().unwrap().clone();
        assert_ne!(
            completion_order,
            vec![0, 1, 2, 3, 4, 5],
            "expected out-of-order completion, proving renders actually overlapped"
        );
    }

    /// Everything an `ExtendTranscript` test needs: a two-chapter book, an
    /// engine with the narrator's voice, and a sealed transcript that covers
    /// chapter 0 only.
    struct ExtendWorld {
        books: InMemoryBookRepository,
        attributions: InMemoryAttributionRepository,
        castings: InMemoryCastingRepository,
        speakers: InMemorySpeakerRepository,
        dicts: InMemoryPronunciationDictRepository,
        engines: InMemoryEngineRegistry,
        voices: InMemoryVoiceCatalog,
        clips: InMemoryClipStore,
        transcripts: InMemoryTranscriptRepository,
        jobs: InMemoryJobRepository,
        ids: SequentialIds,
        book_id: BookId,
        engine_id: EngineId,
        narrator: VoiceId,
        transcript_id: domain::ids::TranscriptId,
        job_id: JobId,
    }

    impl ExtendWorld {
        async fn new(
            chapters: Vec<Chapter>,
            dicts: Vec<domain::ids::DictId>,
            voicing: domain::transcript::Voicing,
            extra_voices: &[VoiceId],
        ) -> Self {
            let world = Self {
                books: InMemoryBookRepository::default(),
                attributions: InMemoryAttributionRepository::default(),
                castings: InMemoryCastingRepository::default(),
                speakers: InMemorySpeakerRepository::default(),
                dicts: InMemoryPronunciationDictRepository::default(),
                engines: InMemoryEngineRegistry::default(),
                voices: InMemoryVoiceCatalog::default(),
                clips: InMemoryClipStore::default(),
                transcripts: InMemoryTranscriptRepository::default(),
                jobs: InMemoryJobRepository::default(),
                ids: SequentialIds::default(),
                book_id: BookId::from_uuid(Uuid::from_u128(1)),
                engine_id: EngineId::parse("azure-tts").unwrap(),
                narrator: VoiceId::parse("en-US-Jenny").unwrap(),
                transcript_id: domain::ids::TranscriptId::from_uuid(Uuid::from_u128(2)),
                job_id: JobId::from_uuid(Uuid::from_u128(3)),
            };
            world.books.seed(
                Book::new(world.book_id, "Title", "Author", BookSource::Epub, chapters).unwrap(),
            );
            let mut all_voices = vec![world.narrator.clone()];
            all_voices.extend_from_slice(extra_voices);
            world.engines.register(
                world.engine_id.clone(),
                Arc::new(FakeTtsEngine::new(BTreeSet::new(), all_voices.clone())),
            );
            world
                .voices
                .store(world.engine_id.clone(), all_voices)
                .await
                .unwrap();

            let mut transcript = domain::transcript::Transcript::new(
                world.transcript_id,
                world.book_id,
                world.engine_id.clone(),
                dicts,
                vec![domain::transcript::Segment {
                    id: domain::ids::SegmentId::new(0),
                    chapter: domain::ids::ChapterIdx::new(0),
                    speaker: domain::transcript::SpeakerRef::Narrator,
                    text: "Intro.".to_owned(),
                    marks: domain::markup::Marks::none(),
                    spoken: None,
                    render: domain::transcript::Rendered {
                        voice: world.narrator.clone(),
                        utterance: domain::utterances::Utterance::plain("Intro."),
                        clip: domain::ids::ClipRef::from_uuid(Uuid::nil()),
                        duration: Millis::new(1000),
                    },
                }],
            )
            .unwrap()
            .with_voicing(voicing);
            transcript.mark_finalized();
            world.transcripts.seed(transcript);

            world
                .jobs
                .save(&Job::new(world.job_id, JobKind::ExtendTranscript))
                .await
                .unwrap();
            world
        }

        fn runner(
            &self,
        ) -> RunGenerateAudiobook<
            &InMemoryBookRepository,
            &InMemoryAttributionRepository,
            &InMemoryCastingRepository,
            &InMemorySpeakerRepository,
            &InMemoryPronunciationDictRepository,
            &InMemoryEngineRegistry,
            &InMemoryVoiceCatalog,
            &InMemoryClipStore,
            &InMemoryTranscriptRepository,
            &InMemoryJobRepository,
            &SequentialIds,
        > {
            RunGenerateAudiobook::new(
                &self.books,
                &self.attributions,
                &self.castings,
                &self.speakers,
                &self.dicts,
                &self.engines,
                &self.voices,
                &self.clips,
                &self.transcripts,
                &self.jobs,
                &self.ids,
                SegmentLimits { target_chars: 500 },
                NonZeroUsize::new(4).unwrap(),
            )
        }
    }

    fn two_plain_chapters() -> Vec<Chapter> {
        vec![
            Chapter::new(None, "Intro.".to_owned()).unwrap(),
            Chapter::new(None, "More.".to_owned()).unwrap(),
        ]
    }

    #[tokio::test]
    async fn start_extend_refuses_when_nothing_is_missing() {
        let world = ExtendWorld::new(
            vec![Chapter::new(None, "Intro.".to_owned()).unwrap()],
            vec![],
            domain::transcript::Voicing::narrator_only(VoiceId::parse("en-US-Jenny").unwrap()),
            &[],
        )
        .await;
        let queue = InMemoryJobQueue::default();
        // The world seeds one job for the run tests; a refused start adds none.
        let jobs_before = world.jobs.list().await.unwrap().len();

        let err = super::StartExtendTranscript::new(
            &world.transcripts,
            &world.books,
            &world.jobs,
            &queue,
            &world.ids,
        )
        .run(world.transcript_id)
        .await
        .unwrap_err();
        assert!(matches!(
            err,
            super::StartExtendTranscriptError::NothingToAppend(id) if id == world.transcript_id
        ));
        assert_eq!(world.jobs.list().await.unwrap().len(), jobs_before);
    }

    #[tokio::test]
    async fn extend_skips_dicts_deleted_since_generation() {
        let world = ExtendWorld::new(
            two_plain_chapters(),
            vec![domain::ids::DictId::from_uuid(Uuid::from_u128(9))],
            domain::transcript::Voicing::narrator_only(VoiceId::parse("en-US-Jenny").unwrap()),
            &[],
        )
        .await;

        let appended = world
            .runner()
            .extend(world.job_id, world.transcript_id)
            .await
            .unwrap();
        assert_eq!(appended, Some(1));
        assert_eq!(
            world.jobs.get(world.job_id).await.unwrap().unwrap().state(),
            &JobState::Succeeded
        );
    }

    #[tokio::test]
    async fn extend_requires_an_attribution_for_a_cast_transcript() {
        use domain::{casting::UncastPolicy, transcript::Voicing};

        let world = ExtendWorld::new(
            two_plain_chapters(),
            vec![],
            Voicing {
                narrator: VoiceId::parse("en-US-Jenny").unwrap(),
                narration: Narration::Cast {
                    uncast: UncastPolicy::Reject,
                },
            },
            &[],
        )
        .await;
        let before = world
            .transcripts
            .get(world.transcript_id)
            .await
            .unwrap()
            .unwrap();

        let err = world
            .runner()
            .extend(world.job_id, world.transcript_id)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            RunGenerateAudiobookError::AttributionMissing(id) if id == world.book_id
        ));
        assert!(matches!(
            world.jobs.get(world.job_id).await.unwrap().unwrap().state(),
            JobState::Failed { .. }
        ));
        let after = world
            .transcripts
            .get(world.transcript_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(after, before);
    }

    #[tokio::test]
    async fn extend_only_validates_labels_in_new_chapters() {
        use domain::{
            attribution::{Attribution, ContentHash, DialogueSpan, SpeakerLabel},
            casting::{Casting, UncastPolicy},
            ids::ChapterIdx,
            speaker::Speaker,
            transcript::{SpeakerRef, Voicing},
        };

        let dialogue = "Hello there.";
        let body0 = format!("Intro.\n\n{dialogue}");
        let body1 = format!("More.\n\n{dialogue}");
        let chapters = vec![
            Chapter::new(None, body0.clone()).unwrap(),
            Chapter::new(None, body1.clone()).unwrap(),
        ];
        let gandalf_voice = VoiceId::parse("en-US-Davis").unwrap();
        let world = ExtendWorld::new(
            chapters.clone(),
            vec![],
            Voicing {
                narrator: VoiceId::parse("en-US-Jenny").unwrap(),
                narration: Narration::Cast {
                    uncast: UncastPolicy::Reject,
                },
            },
            std::slice::from_ref(&gandalf_voice),
        )
        .await;

        // Chapter 0's speaker is nobody the roster knows; chapter 1's is cast.
        let span = |chapter: u32, body: &str, label: &str| {
            let start = body.find(dialogue).unwrap();
            DialogueSpan {
                chapter: ChapterIdx::new(chapter),
                range: start..start + dialogue.len(),
                label: SpeakerLabel::parse(label).unwrap(),
            }
        };
        let attribution = Attribution::new(
            world.book_id,
            &chapters,
            ContentHash::new("hash-v1").unwrap(),
            vec![span(0, &body0, "Nobody"), span(1, &body1, "Gandalf")],
        )
        .unwrap();
        world.attributions.save(&attribution).await.unwrap();

        let gandalf_id = world.ids.new_speaker_id();
        world
            .speakers
            .save(&Speaker::new(gandalf_id, "Gandalf").unwrap())
            .await
            .unwrap();
        let mut casting = Casting::new(world.engine_id.clone());
        casting.assign(gandalf_id, gandalf_voice.clone());
        world.castings.save(&casting).await.unwrap();

        let appended = world
            .runner()
            .extend(world.job_id, world.transcript_id)
            .await
            .unwrap();
        assert_eq!(appended, Some(2));

        let transcript = world
            .transcripts
            .get(world.transcript_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(transcript.segments().len(), 3);
        assert_eq!(
            transcript.segments()[2].speaker,
            SpeakerRef::Character(gandalf_id)
        );
        assert_eq!(transcript.segments()[2].render.voice, gandalf_voice);
        assert_eq!(transcript.segments()[1].render.voice, world.narrator);
    }
}
