//! Hand-written in-memory fakes for every port in [`crate::ports`], public so
//! both this crate's doctests/`#[cfg(test)]` modules and later `bin`-level
//! smoke tests can use them. No `mockall` — see the `testing-patterns` skill.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
    sync::{Arc, Mutex, atomic::AtomicU64},
};

use async_trait::async_trait;
use domain::{
    duration::Millis,
    engine::Capability,
    generation::GenerateParams,
    ids::{BookId, ClipRef, DictId, EngineId, JobId, SeriesId, SpeakerId, TranscriptId, VoiceId},
    publication::{LibraryEntry, LibraryLink, Placement, PublishParams},
    regeneration::RegenerateParams,
    utterances::Utterance,
};
use uuid::Uuid;

use crate::ports::{
    engine::{EngineRegistry, TtsEngine, TtsEngineError, VoiceCatalog, VoiceCatalogError},
    jobs::{JobQueue, JobQueueError, JobRepository, JobRepositoryError, JobSubject},
    library::{
        LibraryCatalog, LibraryCatalogError, LibraryEbook, LibraryPublisher, LibraryPublisherError,
    },
    media::{
        AudioProcessor, AudioProcessorError, ClipStore, ClipStoreError, M4bBase, M4bWriter,
        M4bWriterError, MuxClip, MuxControl, MuxProgress, VoiceSampleStore, VoiceSampleStoreError,
    },
    persistence::{
        AnalysisRepository, AnalysisRepositoryError, AttributionRepository,
        AttributionRepositoryError, BookOverview, BookOverviews, BookOverviewsError,
        BookRepository, BookRepositoryError, CastingRepository, CastingRepositoryError,
        FinalizedAudioRepository, FinalizedAudioRepositoryError, LibraryEntryRepository,
        LibraryEntryRepositoryError, Page, PageRequest, PronunciationDictRepository,
        PronunciationDictRepositoryError, ReviewRepository, ReviewRepositoryError,
        SeriesRepository, SeriesRepositoryError, SpeakerRepository, SpeakerRepositoryError,
        TranscriptRepository, TranscriptRepositoryError,
    },
    system::IdGenerator,
};

/// Mints deterministic ids from an incrementing counter, so doctests and
/// tests get stable, reproducible values instead of random ones.
#[derive(Debug, Default)]
pub struct SequentialIds {
    next: AtomicU64,
}

impl SequentialIds {
    fn next_uuid(&self) -> Uuid {
        let n = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Uuid::from_u128(u128::from(n))
    }
}

impl IdGenerator for SequentialIds {
    fn new_speaker_id(&self) -> SpeakerId {
        SpeakerId::from_uuid(self.next_uuid())
    }

    fn new_series_id(&self) -> SeriesId {
        SeriesId::from_uuid(self.next_uuid())
    }

    fn new_dict_id(&self) -> DictId {
        DictId::from_uuid(self.next_uuid())
    }

    fn new_job_id(&self) -> JobId {
        JobId::from_uuid(self.next_uuid())
    }

    fn new_book_id(&self) -> BookId {
        BookId::from_uuid(self.next_uuid())
    }

    fn new_clip_ref(&self) -> ClipRef {
        ClipRef::from_uuid(self.next_uuid())
    }

    fn new_transcript_id(&self) -> TranscriptId {
        TranscriptId::from_uuid(self.next_uuid())
    }
}

/// An in-memory [`SpeakerRepository`], for use-case tests.
///
/// Call [`Self::fail_next`] to make the *next* call to any method return
/// [`SpeakerRepositoryError`] instead of touching the map — the only way a
/// hand-written fake can exercise a use case's port-error path.
#[derive(Debug, Default)]
pub struct InMemorySpeakerRepository {
    speakers: Mutex<BTreeMap<SpeakerId, domain::speaker::Speaker>>,
    fail_next: Mutex<bool>,
}

impl InMemorySpeakerRepository {
    /// Makes the next call to any [`SpeakerRepository`] method on `self`
    /// return a [`SpeakerRepositoryError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned (another thread panicked while
    /// holding it) — not expected in a single-threaded test.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<SpeakerRepositoryError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(SpeakerRepositoryError(
                std::io::Error::other("simulated repository failure").into(),
            ))
        } else {
            None
        }
    }
}

impl SpeakerRepository for InMemorySpeakerRepository {
    async fn save(&self, speaker: &domain::speaker::Speaker) -> Result<(), SpeakerRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.speakers
            .lock()
            .unwrap()
            .insert(speaker.id(), speaker.clone());
        Ok(())
    }

    async fn get(
        &self,
        id: SpeakerId,
    ) -> Result<Option<domain::speaker::Speaker>, SpeakerRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.speakers.lock().unwrap().get(&id).cloned())
    }

    async fn list(&self) -> Result<Vec<domain::speaker::Speaker>, SpeakerRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.speakers.lock().unwrap().values().cloned().collect())
    }

    async fn delete(&self, id: SpeakerId) -> Result<(), SpeakerRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.speakers.lock().unwrap().remove(&id);
        Ok(())
    }
}

/// An in-memory [`BookRepository`], for use-case tests. [`Self::seed`] is a
/// convenience for tests that don't care about going through [`Self::save`].
#[derive(Debug, Default)]
pub struct InMemoryBookRepository {
    books: Mutex<BTreeMap<BookId, domain::book::Book>>,
    fail_next: Mutex<bool>,
}

impl InMemoryBookRepository {
    /// Seeds the repository with `book`, as if it had already been
    /// extracted.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn seed(&self, book: domain::book::Book) {
        self.books.lock().unwrap().insert(book.id(), book);
    }

    /// Makes the next call to any [`BookRepository`] method on `self` return
    /// a [`BookRepositoryError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<BookRepositoryError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(BookRepositoryError(
                std::io::Error::other("simulated repository failure").into(),
            ))
        } else {
            None
        }
    }
}

impl BookRepository for InMemoryBookRepository {
    async fn save(&self, book: &domain::book::Book) -> Result<(), BookRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.books.lock().unwrap().insert(book.id(), book.clone());
        Ok(())
    }

    async fn get(&self, id: BookId) -> Result<Option<domain::book::Book>, BookRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.books.lock().unwrap().get(&id).cloned())
    }

    async fn list(&self) -> Result<Vec<domain::book::Book>, BookRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.books.lock().unwrap().values().cloned().collect())
    }
}

/// An in-memory [`SeriesRepository`], for use-case tests.
///
/// Call [`Self::fail_next`] to make the *next* call to any method return
/// [`SeriesRepositoryError`] instead of touching the map.
#[derive(Debug, Default)]
pub struct InMemorySeriesRepository {
    series: Mutex<BTreeMap<SeriesId, domain::series::Series>>,
    fail_next: Mutex<bool>,
}

impl InMemorySeriesRepository {
    /// Makes the next call to any [`SeriesRepository`] method on `self`
    /// return a [`SeriesRepositoryError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<SeriesRepositoryError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(SeriesRepositoryError(
                std::io::Error::other("simulated repository failure").into(),
            ))
        } else {
            None
        }
    }
}

impl SeriesRepository for InMemorySeriesRepository {
    async fn save(&self, series: &domain::series::Series) -> Result<(), SeriesRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.series
            .lock()
            .unwrap()
            .insert(series.id(), series.clone());
        Ok(())
    }

    async fn get(
        &self,
        id: SeriesId,
    ) -> Result<Option<domain::series::Series>, SeriesRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.series.lock().unwrap().get(&id).cloned())
    }

    async fn list(&self) -> Result<Vec<domain::series::Series>, SeriesRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.series.lock().unwrap().values().cloned().collect())
    }

    async fn delete(&self, id: SeriesId) -> Result<(), SeriesRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.series.lock().unwrap().remove(&id);
        Ok(())
    }
}

/// An in-memory [`PronunciationDictRepository`], for use-case tests.
///
/// Call [`Self::fail_next`] to make the *next* call to any method return
/// [`PronunciationDictRepositoryError`] instead of touching the map.
#[derive(Debug, Default)]
pub struct InMemoryPronunciationDictRepository {
    dicts: Mutex<BTreeMap<DictId, domain::pronunciation::PronunciationDict>>,
    fail_next: Mutex<bool>,
}

impl InMemoryPronunciationDictRepository {
    /// Makes the next call to any [`PronunciationDictRepository`] method on
    /// `self` return a [`PronunciationDictRepositoryError`] instead of
    /// succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<PronunciationDictRepositoryError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(PronunciationDictRepositoryError(
                std::io::Error::other("simulated repository failure").into(),
            ))
        } else {
            None
        }
    }
}

impl PronunciationDictRepository for InMemoryPronunciationDictRepository {
    async fn save(
        &self,
        dict: &domain::pronunciation::PronunciationDict,
    ) -> Result<(), PronunciationDictRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.dicts.lock().unwrap().insert(dict.id(), dict.clone());
        Ok(())
    }

    async fn get(
        &self,
        id: DictId,
    ) -> Result<Option<domain::pronunciation::PronunciationDict>, PronunciationDictRepositoryError>
    {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.dicts.lock().unwrap().get(&id).cloned())
    }

    async fn list(
        &self,
    ) -> Result<Vec<domain::pronunciation::PronunciationDict>, PronunciationDictRepositoryError>
    {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.dicts.lock().unwrap().values().cloned().collect())
    }

    async fn delete(&self, id: DictId) -> Result<(), PronunciationDictRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.dicts.lock().unwrap().remove(&id);
        Ok(())
    }
}

/// An in-memory [`CastingRepository`], for use-case tests.
///
/// Call [`Self::fail_next`] to make the *next* call to any method return
/// [`CastingRepositoryError`] instead of touching the map.
#[derive(Debug, Default)]
pub struct InMemoryCastingRepository {
    castings: Mutex<BTreeMap<EngineId, domain::casting::Casting>>,
    fail_next: Mutex<bool>,
}

impl InMemoryCastingRepository {
    /// Makes the next call to any [`CastingRepository`] method on `self`
    /// return a [`CastingRepositoryError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<CastingRepositoryError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(CastingRepositoryError(
                std::io::Error::other("simulated repository failure").into(),
            ))
        } else {
            None
        }
    }
}

impl CastingRepository for InMemoryCastingRepository {
    async fn save(&self, casting: &domain::casting::Casting) -> Result<(), CastingRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.castings
            .lock()
            .unwrap()
            .insert(casting.engine().clone(), casting.clone());
        Ok(())
    }

    async fn get(
        &self,
        engine: EngineId,
    ) -> Result<Option<domain::casting::Casting>, CastingRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.castings.lock().unwrap().get(&engine).cloned())
    }

    async fn reassign(&self, old: SpeakerId, new: SpeakerId) -> Result<(), CastingRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        for casting in self.castings.lock().unwrap().values_mut() {
            casting.reassign(old, new);
        }
        Ok(())
    }
}

/// A fixed, fake [`TtsEngine`]: reports `capabilities` and `voices` as given
/// at construction time, [`TtsEngine::max_concurrency`] as `None` unless set
/// via [`Self::with_max_concurrency`], and [`TtsEngine::render`] always
/// reports a fixed one-second duration without writing anything to
/// `destination`.
///
/// Call [`Self::fail_next`] to make the next [`TtsEngine::list_voices`],
/// [`TtsEngine::max_concurrency`], or [`TtsEngine::render`] call return
/// [`TtsEngineError`] instead of succeeding.
pub struct FakeTtsEngine {
    capabilities: BTreeSet<Capability>,
    voices: Vec<VoiceId>,
    max_concurrency: Option<NonZeroUsize>,
    fail_next: Mutex<bool>,
}

impl FakeTtsEngine {
    /// A segment rendered by this fake always reports this duration.
    pub const RENDER_DURATION: Millis = Millis::new(1000);

    /// Creates a fake engine that reports `capabilities` and `voices`.
    #[must_use]
    pub const fn new(capabilities: BTreeSet<Capability>, voices: Vec<VoiceId>) -> Self {
        Self {
            capabilities,
            voices,
            max_concurrency: None,
            fail_next: Mutex::new(false),
        }
    }

    /// Reports `max_concurrency` from [`TtsEngine::max_concurrency`] instead
    /// of the default `None`.
    #[must_use]
    pub const fn with_max_concurrency(mut self, max_concurrency: NonZeroUsize) -> Self {
        self.max_concurrency = Some(max_concurrency);
        self
    }

    /// Makes the next [`TtsEngine::list_voices`], [`TtsEngine::max_concurrency`],
    /// or [`TtsEngine::render`] call on `self` return [`TtsEngineError`]
    /// instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<TtsEngineError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(TtsEngineError(
                std::io::Error::other("simulated engine failure").into(),
            ))
        } else {
            None
        }
    }
}

#[async_trait]
impl TtsEngine for FakeTtsEngine {
    fn capabilities(&self) -> BTreeSet<Capability> {
        self.capabilities.clone()
    }

    async fn list_voices(&self) -> Result<Vec<VoiceId>, TtsEngineError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.voices.clone())
    }

    async fn max_concurrency(&self) -> Result<Option<NonZeroUsize>, TtsEngineError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.max_concurrency)
    }

    async fn render(
        &self,
        _utterance: &Utterance,
        _voice: &VoiceId,
        _destination: &str,
    ) -> Result<Millis, TtsEngineError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(Self::RENDER_DURATION)
    }
}

/// An in-memory [`EngineRegistry`], for use-case tests.
#[derive(Default)]
pub struct InMemoryEngineRegistry {
    engines: Mutex<BTreeMap<EngineId, Arc<dyn TtsEngine>>>,
}

impl InMemoryEngineRegistry {
    /// Registers `engine` under `id`, replacing any previous registration.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn register(&self, id: EngineId, engine: Arc<dyn TtsEngine>) {
        self.engines.lock().unwrap().insert(id, engine);
    }
}

impl EngineRegistry for InMemoryEngineRegistry {
    fn entries(&self) -> Vec<(EngineId, Arc<dyn TtsEngine>)> {
        self.engines
            .lock()
            .unwrap()
            .iter()
            .map(|(id, engine)| (id.clone(), Arc::clone(engine)))
            .collect()
    }

    fn get(&self, id: &EngineId) -> Option<Arc<dyn TtsEngine>> {
        self.engines.lock().unwrap().get(id).map(Arc::clone)
    }
}

/// An in-memory [`VoiceCatalog`], for use-case tests.
///
/// Call [`Self::fail_next`] to make the *next* call to any method return
/// [`VoiceCatalogError`] instead of touching the map.
#[derive(Debug, Default)]
pub struct InMemoryVoiceCatalog {
    voices: Mutex<BTreeMap<EngineId, Vec<VoiceId>>>,
    fail_next: Mutex<bool>,
}

impl InMemoryVoiceCatalog {
    /// Makes the next call to any [`VoiceCatalog`] method on `self` return
    /// [`VoiceCatalogError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<VoiceCatalogError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(VoiceCatalogError(
                std::io::Error::other("simulated catalog failure").into(),
            ))
        } else {
            None
        }
    }
}

impl VoiceCatalog for InMemoryVoiceCatalog {
    async fn get(&self, engine: EngineId) -> Result<Option<Vec<VoiceId>>, VoiceCatalogError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.voices.lock().unwrap().get(&engine).cloned())
    }

    async fn store(&self, engine: EngineId, voices: Vec<VoiceId>) -> Result<(), VoiceCatalogError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.voices.lock().unwrap().insert(engine, voices);
        Ok(())
    }
}

/// A stored job with its `created`/`finished` stamps.
type StoredJob = (domain::job::Job, Option<u64>, Option<u64>);

/// An in-memory [`JobRepository`], for use-case tests.
///
/// Stamps times with a counter instead of a clock: it starts at 1 and
/// increments on every `save`, so later saves get larger "times".
///
/// Call [`Self::fail_next`] to make the *next* call to any method return
/// [`JobRepositoryError`] instead of touching the map.
#[derive(Debug, Default)]
pub struct InMemoryJobRepository {
    jobs: Mutex<BTreeMap<JobId, StoredJob>>,
    tick: Mutex<u64>,
    subjects: Mutex<BTreeMap<JobId, JobSubject>>,
    fail_next: Mutex<bool>,
}

impl InMemoryJobRepository {
    /// What `job` was last saved as being about. This fake knows no books,
    /// so the records it returns always have `book: None`; tests check the
    /// subject here instead.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn subject(&self, job: JobId) -> Option<JobSubject> {
        self.subjects.lock().unwrap().get(&job).copied()
    }

    /// Makes the next call to any [`JobRepository`] method on `self` return
    /// a [`JobRepositoryError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<JobRepositoryError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(JobRepositoryError(
                std::io::Error::other("simulated repository failure").into(),
            ))
        } else {
            None
        }
    }
}

impl JobRepository for InMemoryJobRepository {
    async fn save(&self, job: &domain::job::Job) -> Result<(), JobRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        let now = {
            let mut tick = self.tick.lock().unwrap();
            *tick += 1;
            *tick
        };
        let finished = matches!(
            job.state(),
            domain::job::JobState::Succeeded
                | domain::job::JobState::Failed { .. }
                | domain::job::JobState::Cancelled
        );
        let mut jobs = self.jobs.lock().unwrap();
        let entry = jobs
            .entry(job.id())
            .or_insert_with(|| (job.clone(), Some(now), None));
        entry.0 = job.clone();
        if finished && entry.2.is_none() {
            entry.2 = Some(now);
        }
        Ok(())
    }

    async fn save_about(
        &self,
        job: &domain::job::Job,
        subject: JobSubject,
    ) -> Result<(), JobRepositoryError> {
        self.save(job).await?;
        self.subjects.lock().unwrap().insert(job.id(), subject);
        Ok(())
    }

    async fn record(
        &self,
        id: JobId,
    ) -> Result<Option<crate::ports::jobs::JobRecord>, JobRepositoryError> {
        Ok(self.list().await?.into_iter().find(|r| r.job.id() == id))
    }

    async fn get(&self, id: JobId) -> Result<Option<domain::job::Job>, JobRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.jobs.lock().unwrap().get(&id).map(|e| e.0.clone()))
    }

    async fn list(&self) -> Result<Vec<crate::ports::jobs::JobRecord>, JobRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self
            .jobs
            .lock()
            .unwrap()
            .values()
            .map(|(job, created, finished)| crate::ports::jobs::JobRecord {
                job: job.clone(),
                created_ms: *created,
                finished_ms: *finished,
                book: None,
            })
            .collect())
    }

    async fn delete(&self, id: JobId) -> Result<(), JobRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.jobs.lock().unwrap().remove(&id);
        Ok(())
    }
}

/// An in-memory [`JobQueue`], for use-case tests. Records which jobs
/// [`JobQueue::cancel`] was called for, via [`Self::was_cancelled`], and
/// what each `enqueue_*` call carried, via [`Self::extract_book_source`]/
/// [`Self::extract_speakers_book`]/[`Self::generate_audiobook_params`]/
/// [`Self::analyze_segments_transcript`] — there's no real worker here to
/// observe any of this otherwise.
#[derive(Debug, Default)]
pub struct InMemoryJobQueue {
    cancelled: Mutex<BTreeSet<JobId>>,
    extract_book: Mutex<BTreeMap<JobId, crate::ports::extraction::ExtractionSource>>,
    extract_speakers: Mutex<BTreeMap<JobId, BookId>>,
    generate_audiobook: Mutex<BTreeMap<JobId, GenerateParams>>,
    analyze_segments: Mutex<BTreeMap<JobId, TranscriptId>>,
    finalize_audiobook: Mutex<BTreeMap<JobId, TranscriptId>>,
    generate_sample: Mutex<BTreeMap<JobId, (EngineId, VoiceId)>>,
    regenerate_segments: Mutex<BTreeMap<JobId, RegenerateParams>>,
    publish_audiobook: Mutex<BTreeMap<JobId, PublishParams>>,
    update_book: Mutex<BTreeMap<JobId, (BookId, crate::ports::extraction::ExtractionSource, bool)>>,
    extend_transcript: Mutex<BTreeMap<JobId, TranscriptId>>,
    fail_next: Mutex<bool>,
}

impl InMemoryJobQueue {
    /// Returns the `(book, source, dry_run)` [`JobQueue::enqueue_update_book`]
    /// was called with for `id`, if any.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn update_book_params(
        &self,
        id: JobId,
    ) -> Option<(BookId, crate::ports::extraction::ExtractionSource, bool)> {
        self.update_book.lock().unwrap().get(&id).cloned()
    }

    /// Returns the transcript [`JobQueue::enqueue_extend_transcript`] was
    /// called with for `id`, if any.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn extend_transcript_transcript(&self, id: JobId) -> Option<TranscriptId> {
        self.extend_transcript.lock().unwrap().get(&id).copied()
    }

    /// Returns `true` if [`JobQueue::cancel`] has been called for `id`.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn was_cancelled(&self, id: JobId) -> bool {
        self.cancelled.lock().unwrap().contains(&id)
    }

    /// Returns the source [`JobQueue::enqueue_extract_book`] was called
    /// with for `id`, if any.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn extract_book_source(
        &self,
        id: JobId,
    ) -> Option<crate::ports::extraction::ExtractionSource> {
        self.extract_book.lock().unwrap().get(&id).cloned()
    }

    /// Returns the book [`JobQueue::enqueue_extract_speakers`] was called
    /// with for `id`, if any.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn extract_speakers_book(&self, id: JobId) -> Option<BookId> {
        self.extract_speakers.lock().unwrap().get(&id).copied()
    }

    /// Returns the params [`JobQueue::enqueue_generate_audiobook`] was
    /// called with for `id`, if any.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn generate_audiobook_params(&self, id: JobId) -> Option<GenerateParams> {
        self.generate_audiobook.lock().unwrap().get(&id).cloned()
    }

    /// Returns the transcript [`JobQueue::enqueue_analyze_segments`] was
    /// called with for `id`, if any.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn analyze_segments_transcript(&self, id: JobId) -> Option<TranscriptId> {
        self.analyze_segments.lock().unwrap().get(&id).copied()
    }

    /// Returns the transcript [`JobQueue::enqueue_finalize_audiobook`] was
    /// called with for `id`, if any.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn finalize_audiobook_transcript(&self, id: JobId) -> Option<TranscriptId> {
        self.finalize_audiobook.lock().unwrap().get(&id).copied()
    }

    /// Returns the `(engine, voice)` [`JobQueue::enqueue_generate_sample`]
    /// was called with for `id`, if any.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn generate_sample_params(&self, id: JobId) -> Option<(EngineId, VoiceId)> {
        self.generate_sample.lock().unwrap().get(&id).cloned()
    }

    /// Returns the params [`JobQueue::enqueue_regenerate_segments`] was
    /// called with for `id`, if any.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn regenerate_segments_params(&self, id: JobId) -> Option<RegenerateParams> {
        self.regenerate_segments.lock().unwrap().get(&id).cloned()
    }

    /// Returns the params [`JobQueue::enqueue_publish_audiobook`] was
    /// called with for `id`, if any.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn publish_audiobook_params(&self, id: JobId) -> Option<PublishParams> {
        self.publish_audiobook.lock().unwrap().get(&id).cloned()
    }

    /// Makes the next call to [`JobQueue::cancel`] or any `enqueue_*`
    /// method on `self` return a [`JobQueueError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<JobQueueError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(JobQueueError(
                std::io::Error::other("simulated queue failure").into(),
            ))
        } else {
            None
        }
    }
}

impl JobQueue for InMemoryJobQueue {
    async fn enqueue_extract_book(
        &self,
        job: JobId,
        source: crate::ports::extraction::ExtractionSource,
    ) -> Result<(), JobQueueError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.extract_book.lock().unwrap().insert(job, source);
        Ok(())
    }

    async fn enqueue_extract_speakers(
        &self,
        job: JobId,
        book: BookId,
    ) -> Result<(), JobQueueError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.extract_speakers.lock().unwrap().insert(job, book);
        Ok(())
    }

    async fn enqueue_generate_audiobook(
        &self,
        job: JobId,
        params: GenerateParams,
    ) -> Result<(), JobQueueError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.generate_audiobook.lock().unwrap().insert(job, params);
        Ok(())
    }

    async fn enqueue_analyze_segments(
        &self,
        job: JobId,
        transcript: TranscriptId,
    ) -> Result<(), JobQueueError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.analyze_segments
            .lock()
            .unwrap()
            .insert(job, transcript);
        Ok(())
    }

    async fn enqueue_finalize_audiobook(
        &self,
        job: JobId,
        transcript: TranscriptId,
    ) -> Result<(), JobQueueError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.finalize_audiobook
            .lock()
            .unwrap()
            .insert(job, transcript);
        Ok(())
    }

    async fn enqueue_generate_sample(
        &self,
        job: JobId,
        engine: EngineId,
        voice: VoiceId,
    ) -> Result<(), JobQueueError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.generate_sample
            .lock()
            .unwrap()
            .insert(job, (engine, voice));
        Ok(())
    }

    async fn enqueue_regenerate_segments(
        &self,
        job: JobId,
        params: RegenerateParams,
    ) -> Result<(), JobQueueError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.regenerate_segments.lock().unwrap().insert(job, params);
        Ok(())
    }

    async fn enqueue_publish_audiobook(
        &self,
        job: JobId,
        params: PublishParams,
    ) -> Result<(), JobQueueError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.publish_audiobook.lock().unwrap().insert(job, params);
        Ok(())
    }

    async fn enqueue_update_book(
        &self,
        job: JobId,
        book: BookId,
        source: crate::ports::extraction::ExtractionSource,
        dry_run: bool,
    ) -> Result<(), JobQueueError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.update_book
            .lock()
            .unwrap()
            .insert(job, (book, source, dry_run));
        Ok(())
    }

    async fn enqueue_extend_transcript(
        &self,
        job: JobId,
        transcript: TranscriptId,
    ) -> Result<(), JobQueueError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.extend_transcript
            .lock()
            .unwrap()
            .insert(job, transcript);
        Ok(())
    }

    async fn cancel(&self, id: JobId) -> Result<(), JobQueueError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.cancelled.lock().unwrap().insert(id);
        Ok(())
    }
}

/// An in-memory [`TranscriptRepository`], for use-case tests. [`Self::seed`]
/// is a convenience for tests that don't care about going through
/// [`Self::save`].
#[derive(Debug, Default)]
pub struct InMemoryTranscriptRepository {
    transcripts: Mutex<BTreeMap<TranscriptId, domain::transcript::Transcript>>,
    fail_next: Mutex<bool>,
}

impl InMemoryTranscriptRepository {
    /// Seeds the repository with `transcript`, as if it had already been
    /// rendered.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn seed(&self, transcript: domain::transcript::Transcript) {
        self.transcripts
            .lock()
            .unwrap()
            .insert(transcript.id(), transcript);
    }

    /// Makes the next call to any [`TranscriptRepository`] method on `self`
    /// return a [`TranscriptRepositoryError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<TranscriptRepositoryError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(TranscriptRepositoryError(
                std::io::Error::other("simulated repository failure").into(),
            ))
        } else {
            None
        }
    }
}

impl TranscriptRepository for InMemoryTranscriptRepository {
    async fn save(
        &self,
        transcript: &domain::transcript::Transcript,
    ) -> Result<(), TranscriptRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.transcripts
            .lock()
            .unwrap()
            .insert(transcript.id(), transcript.clone());
        Ok(())
    }

    async fn get(
        &self,
        id: TranscriptId,
    ) -> Result<Option<domain::transcript::Transcript>, TranscriptRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.transcripts.lock().unwrap().get(&id).cloned())
    }

    async fn find_by_book(
        &self,
        book: BookId,
    ) -> Result<Vec<domain::transcript::Transcript>, TranscriptRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self
            .transcripts
            .lock()
            .unwrap()
            .values()
            .filter(|t| t.book() == book)
            .cloned()
            .collect())
    }

    async fn list_summaries(
        &self,
    ) -> Result<Vec<crate::ports::persistence::TranscriptSummary>, TranscriptRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self
            .transcripts
            .lock()
            .unwrap()
            .values()
            .map(Into::into)
            .collect())
    }

    async fn delete(&self, id: TranscriptId) -> Result<(), TranscriptRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.transcripts.lock().unwrap().remove(&id);
        Ok(())
    }
}

/// An in-memory [`AnalysisRepository`], for use-case tests. [`Self::seed`] is
/// a convenience for tests that don't care about going through
/// [`Self::save`].
#[derive(Debug, Default)]
pub struct InMemoryAnalysisRepository {
    analyses: Mutex<BTreeMap<TranscriptId, domain::analysis::Analysis>>,
    fail_next: Mutex<bool>,
}

impl InMemoryAnalysisRepository {
    /// Seeds the repository with `analysis`, keyed by
    /// [`domain::analysis::Analysis::transcript`].
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn seed(&self, analysis: domain::analysis::Analysis) {
        self.analyses
            .lock()
            .unwrap()
            .insert(analysis.transcript(), analysis);
    }

    /// Makes the next call to any [`AnalysisRepository`] method on `self`
    /// return an [`AnalysisRepositoryError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<AnalysisRepositoryError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(AnalysisRepositoryError(
                std::io::Error::other("simulated repository failure").into(),
            ))
        } else {
            None
        }
    }
}

impl AnalysisRepository for InMemoryAnalysisRepository {
    async fn save(
        &self,
        analysis: &domain::analysis::Analysis,
    ) -> Result<(), AnalysisRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.analyses
            .lock()
            .unwrap()
            .insert(analysis.transcript(), analysis.clone());
        Ok(())
    }

    async fn get(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<domain::analysis::Analysis>, AnalysisRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.analyses.lock().unwrap().get(&transcript).cloned())
    }

    async fn delete(&self, transcript: TranscriptId) -> Result<(), AnalysisRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.analyses.lock().unwrap().remove(&transcript);
        Ok(())
    }
}

/// An in-memory [`FinalizedAudioRepository`], for use-case tests.
/// [`Self::seed`] is a convenience for tests that don't care about going
/// through [`Self::save`].
#[derive(Debug, Default)]
pub struct InMemoryFinalizedAudioRepository {
    audio: Mutex<BTreeMap<TranscriptId, domain::finalized_audio::FinalizedAudio>>,
    fail_next: Mutex<bool>,
}

impl InMemoryFinalizedAudioRepository {
    /// Seeds the repository with `audio`, keyed by
    /// [`domain::finalized_audio::FinalizedAudio::transcript`].
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn seed(&self, audio: domain::finalized_audio::FinalizedAudio) {
        self.audio.lock().unwrap().insert(audio.transcript(), audio);
    }

    /// Makes the next call to any [`FinalizedAudioRepository`] method on
    /// `self` return a [`FinalizedAudioRepositoryError`] instead of
    /// succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<FinalizedAudioRepositoryError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(FinalizedAudioRepositoryError(
                std::io::Error::other("simulated repository failure").into(),
            ))
        } else {
            None
        }
    }
}

impl FinalizedAudioRepository for InMemoryFinalizedAudioRepository {
    async fn save(
        &self,
        audio: &domain::finalized_audio::FinalizedAudio,
    ) -> Result<(), FinalizedAudioRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.audio
            .lock()
            .unwrap()
            .insert(audio.transcript(), audio.clone());
        Ok(())
    }

    async fn get(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<domain::finalized_audio::FinalizedAudio>, FinalizedAudioRepositoryError>
    {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.audio.lock().unwrap().get(&transcript).cloned())
    }

    async fn delete(&self, transcript: TranscriptId) -> Result<(), FinalizedAudioRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.audio.lock().unwrap().remove(&transcript);
        Ok(())
    }
}

/// An in-memory [`BookOverviews`]: pages over the overviews it was built
/// with, in the port's order (title ignoring case, then id).
#[derive(Debug, Default)]
pub struct InMemoryBookOverviews {
    overviews: Vec<BookOverview>,
}

impl InMemoryBookOverviews {
    /// Creates a listing of `overviews`, in any order.
    #[must_use]
    pub fn new(mut overviews: Vec<BookOverview>) -> Self {
        overviews.sort_by_cached_key(|o| (o.title.to_lowercase(), o.id));
        Self { overviews }
    }
}

impl BookOverviews for InMemoryBookOverviews {
    async fn list(&self, page: PageRequest) -> Result<Page<BookOverview>, BookOverviewsError> {
        let skip = usize::try_from(page.offset()).unwrap_or(usize::MAX);
        let take = usize::try_from(page.size.get()).unwrap_or(usize::MAX);
        Ok(Page {
            items: self
                .overviews
                .iter()
                .skip(skip)
                .take(take)
                .cloned()
                .collect(),
            total: self.overviews.len() as u64,
        })
    }
}

/// An in-memory [`LibraryEntryRepository`], for use-case tests.
/// [`Self::seed`] is a convenience for tests that don't care about going
/// through [`Self::save`].
#[derive(Debug, Default)]
pub struct InMemoryLibraryEntryRepository {
    entries: Mutex<BTreeMap<BookId, LibraryEntry>>,
    links: Mutex<BTreeMap<BookId, LibraryLink>>,
}

impl InMemoryLibraryEntryRepository {
    /// Seeds the repository with `link`, keyed by [`LibraryLink::book`].
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn seed_link(&self, link: LibraryLink) {
        self.links.lock().unwrap().insert(link.book(), link);
    }

    /// Seeds the repository with `entry`, keyed by [`LibraryEntry::book`].
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn seed(&self, entry: LibraryEntry) {
        self.entries.lock().unwrap().insert(entry.book(), entry);
    }
}

impl LibraryEntryRepository for InMemoryLibraryEntryRepository {
    async fn save_link(&self, link: &LibraryLink) -> Result<(), LibraryEntryRepositoryError> {
        self.links.lock().unwrap().insert(link.book(), link.clone());
        Ok(())
    }

    async fn get_link(
        &self,
        book: BookId,
    ) -> Result<Option<LibraryLink>, LibraryEntryRepositoryError> {
        Ok(self.links.lock().unwrap().get(&book).cloned())
    }

    async fn list_links(&self) -> Result<Vec<LibraryLink>, LibraryEntryRepositoryError> {
        Ok(self.links.lock().unwrap().values().cloned().collect())
    }

    async fn save(&self, entry: &LibraryEntry) -> Result<(), LibraryEntryRepositoryError> {
        self.entries
            .lock()
            .unwrap()
            .insert(entry.book(), entry.clone());
        Ok(())
    }

    async fn get(&self, book: BookId) -> Result<Option<LibraryEntry>, LibraryEntryRepositoryError> {
        Ok(self.entries.lock().unwrap().get(&book).cloned())
    }

    async fn delete(&self, book: BookId) -> Result<(), LibraryEntryRepositoryError> {
        self.entries.lock().unwrap().remove(&book);
        Ok(())
    }
}

/// An in-memory [`ClipStore`], for use-case tests. [`Self::seed`] is a
/// convenience for tests that don't care about going through
/// [`ClipStore::reserve`].
#[derive(Debug, Default)]
pub struct InMemoryClipStore {
    clips: Mutex<BTreeMap<ClipRef, String>>,
    fail_next: Mutex<bool>,
}

impl InMemoryClipStore {
    /// Seeds the store with `handle` for `clip`.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn seed(&self, clip: ClipRef, handle: String) {
        self.clips.lock().unwrap().insert(clip, handle);
    }

    /// Makes the next call to any [`ClipStore`] method on `self` return a
    /// [`ClipStoreError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<ClipStoreError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(ClipStoreError(
                std::io::Error::other("simulated store failure").into(),
            ))
        } else {
            None
        }
    }
}

impl ClipStore for InMemoryClipStore {
    async fn get(&self, clip: ClipRef) -> Result<Option<String>, ClipStoreError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.clips.lock().unwrap().get(&clip).cloned())
    }

    async fn reserve(&self, clip: ClipRef) -> Result<String, ClipStoreError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        let handle = format!("clip://{clip}");
        self.clips.lock().unwrap().insert(clip, handle.clone());
        Ok(handle)
    }

    async fn delete(&self, clip: ClipRef) -> Result<(), ClipStoreError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.clips.lock().unwrap().remove(&clip);
        Ok(())
    }
}

/// An in-memory [`VoiceSampleStore`], for use-case tests. [`Self::seed`] is
/// a convenience for tests that don't care about going through
/// [`VoiceSampleStore::reserve`].
#[derive(Debug, Default)]
pub struct InMemoryVoiceSampleStore {
    samples: Mutex<BTreeMap<(EngineId, VoiceId), String>>,
    fail_next: Mutex<bool>,
}

impl InMemoryVoiceSampleStore {
    /// Seeds the store with `handle` for `engine`'s `voice` sample.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn seed(&self, engine: EngineId, voice: VoiceId, handle: String) {
        self.samples.lock().unwrap().insert((engine, voice), handle);
    }

    /// Makes the next call to any [`VoiceSampleStore`] method on `self`
    /// return a [`VoiceSampleStoreError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<VoiceSampleStoreError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(VoiceSampleStoreError(
                std::io::Error::other("simulated store failure").into(),
            ))
        } else {
            None
        }
    }
}

impl VoiceSampleStore for InMemoryVoiceSampleStore {
    async fn get(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> Result<Option<String>, VoiceSampleStoreError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.samples.lock().unwrap().get(&(engine, voice)).cloned())
    }

    async fn reserve(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> Result<String, VoiceSampleStoreError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        let handle = format!("sample://{engine}/{voice}");
        self.samples
            .lock()
            .unwrap()
            .insert((engine, voice), handle.clone());
        Ok(handle)
    }
}

/// A fake [`AudioProcessor`]: [`AudioProcessor::probe`] returns whatever
/// findings were configured for a given clip handle at construction time
/// (empty if that handle wasn't configured — a "clean" clip).
///
/// Call [`Self::fail_next`] to make the next `probe` call return
/// [`AudioProcessorError`] instead of succeeding.
#[derive(Debug, Default)]
pub struct FakeAudioProcessor {
    findings: BTreeMap<String, Vec<domain::analysis::Finding>>,
    fail_next: Mutex<bool>,
}

impl FakeAudioProcessor {
    /// Creates a fake processor that reports `findings` for the clip
    /// handles that key it, and nothing for any other handle.
    #[must_use]
    pub fn new(findings: BTreeMap<String, Vec<domain::analysis::Finding>>) -> Self {
        Self {
            findings,
            fail_next: Mutex::new(false),
        }
    }

    /// Makes the next [`AudioProcessor::probe`] call on `self` return
    /// [`AudioProcessorError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<AudioProcessorError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(AudioProcessorError(
                std::io::Error::other("simulated processor failure").into(),
            ))
        } else {
            None
        }
    }
}

impl AudioProcessor for FakeAudioProcessor {
    async fn probe(
        &self,
        clip: &str,
    ) -> Result<Vec<domain::analysis::Finding>, AudioProcessorError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.findings.get(clip).cloned().unwrap_or_default())
    }
}

/// A fixed, fake [`BookExtractor`]: always returns the same [`ExtractedBook`]
/// given at construction time.
///
/// Call [`Self::fail_next`] to make the next [`BookExtractor::extract`] call
/// return [`BookExtractorError`] instead of succeeding.
#[derive(Debug)]
pub struct FakeBookExtractor {
    book: crate::ports::extraction::ExtractedBook,
    fail_next: Mutex<bool>,
}

impl FakeBookExtractor {
    /// Creates a fake extractor that always returns `book`.
    #[must_use]
    pub const fn new(book: crate::ports::extraction::ExtractedBook) -> Self {
        Self {
            book,
            fail_next: Mutex::new(false),
        }
    }

    /// Makes the next [`BookExtractor::extract`] call on `self` return
    /// [`BookExtractorError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }
}

impl crate::ports::extraction::BookExtractor for FakeBookExtractor {
    async fn extract(
        &self,
        _source: &crate::ports::extraction::ExtractionSource,
    ) -> Result<crate::ports::extraction::ExtractedBook, crate::ports::extraction::BookExtractorError>
    {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            return Err(crate::ports::extraction::BookExtractorError(
                std::io::Error::other("simulated extractor failure").into(),
            ));
        }
        Ok(self.book.clone())
    }
}

/// An in-memory [`AttributionRepository`], for use-case tests.
///
/// Call [`Self::fail_next`] to make the *next* call to any method return
/// [`AttributionRepositoryError`] instead of touching the map.
#[derive(Debug, Default)]
pub struct InMemoryAttributionRepository {
    attributions: Mutex<BTreeMap<BookId, domain::attribution::Attribution>>,
    fail_next: Mutex<bool>,
}

impl InMemoryAttributionRepository {
    /// Makes the next call to any [`AttributionRepository`] method on
    /// `self` return an [`AttributionRepositoryError`] instead of
    /// succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<AttributionRepositoryError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(AttributionRepositoryError(
                std::io::Error::other("simulated repository failure").into(),
            ))
        } else {
            None
        }
    }
}

impl AttributionRepository for InMemoryAttributionRepository {
    async fn save(
        &self,
        attribution: &domain::attribution::Attribution,
    ) -> Result<(), AttributionRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.attributions
            .lock()
            .unwrap()
            .insert(attribution.book(), attribution.clone());
        Ok(())
    }

    async fn get(
        &self,
        book: BookId,
    ) -> Result<Option<domain::attribution::Attribution>, AttributionRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.attributions.lock().unwrap().get(&book).cloned())
    }
}

/// An in-memory [`ReviewRepository`], for use-case tests.
///
/// Call [`Self::fail_next`] to make the *next* call to any method return
/// [`ReviewRepositoryError`] instead of touching the map.
#[derive(Debug, Default)]
pub struct InMemoryReviewRepository {
    reviews: Mutex<BTreeMap<TranscriptId, domain::review::Review>>,
    fail_next: Mutex<bool>,
}

impl InMemoryReviewRepository {
    /// Makes the next call to any [`ReviewRepository`] method on `self`
    /// return a [`ReviewRepositoryError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> Option<ReviewRepositoryError> {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            Some(ReviewRepositoryError(
                std::io::Error::other("simulated repository failure").into(),
            ))
        } else {
            None
        }
    }
}

impl ReviewRepository for InMemoryReviewRepository {
    async fn save(&self, review: &domain::review::Review) -> Result<(), ReviewRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.reviews
            .lock()
            .unwrap()
            .insert(review.transcript(), review.clone());
        Ok(())
    }

    async fn get(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<domain::review::Review>, ReviewRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        Ok(self.reviews.lock().unwrap().get(&transcript).cloned())
    }

    async fn delete(&self, transcript: TranscriptId) -> Result<(), ReviewRepositoryError> {
        if let Some(err) = self.take_failure() {
            return Err(err);
        }
        self.reviews.lock().unwrap().remove(&transcript);
        Ok(())
    }
}

/// A fixed, fake [`SpeakerDetector`](crate::ports::extraction::SpeakerDetector):
/// always returns the same [`DetectedAttribution`](crate::ports::extraction::DetectedAttribution)
/// given at construction time.
///
/// Call [`Self::fail_next`] to make the next `detect` call return
/// [`SpeakerDetectorError`](crate::ports::extraction::SpeakerDetectorError)
/// instead of succeeding.
#[derive(Debug)]
pub struct FakeSpeakerDetector {
    attribution: crate::ports::extraction::DetectedAttribution,
    fail_next: Mutex<bool>,
}

impl FakeSpeakerDetector {
    /// Creates a fake detector that always returns `attribution`.
    #[must_use]
    pub const fn new(attribution: crate::ports::extraction::DetectedAttribution) -> Self {
        Self {
            attribution,
            fail_next: Mutex::new(false),
        }
    }

    /// Makes the next `detect` call on `self` return
    /// [`SpeakerDetectorError`](crate::ports::extraction::SpeakerDetectorError)
    /// instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }
}

impl crate::ports::extraction::SpeakerDetector for FakeSpeakerDetector {
    async fn detect(
        &self,
        _book: &domain::book::Book,
    ) -> Result<
        crate::ports::extraction::DetectedAttribution,
        crate::ports::extraction::SpeakerDetectorError,
    > {
        let mut flag = self.fail_next.lock().unwrap();
        if *flag {
            *flag = false;
            return Err(crate::ports::extraction::SpeakerDetectorError(
                std::io::Error::other("simulated detector failure").into(),
            ));
        }
        Ok(self.attribution.clone())
    }
}

/// A fake [`M4bWriter`]: records the `(transcript, clips)` each call was
/// given (via [`Self::last_write`]) and returns a deterministic handle
/// (`"m4b://{transcript}"`) without actually muxing anything — the real
/// ffmpeg-backed implementation lives in `adapter-media`, tested there
/// against the real binary. Reports progress one clip at a time, and stops
/// (returning `None`) as soon as it is told to.
///
/// Call [`Self::fail_next`] to make the next [`M4bWriter::write`] call
/// return [`M4bWriterError`] instead of succeeding.
#[derive(Debug, Default)]
pub struct FakeM4bWriter {
    last_write: Mutex<Option<(TranscriptId, Vec<String>)>>,
    last_append: Mutex<Option<(TranscriptId, M4bBase, Vec<String>)>>,
    fail_next: Mutex<bool>,
}

impl FakeM4bWriter {
    /// Returns the `(transcript, base, clip handles)` the most recent
    /// [`M4bWriter::append`] call was given, if any.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn last_append(&self) -> Option<(TranscriptId, M4bBase, Vec<String>)> {
        self.last_append.lock().unwrap().clone()
    }

    /// Returns the `(transcript, clip handles)` the most recent
    /// [`M4bWriter::write`] call was given, if any.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn last_write(&self) -> Option<(TranscriptId, Vec<String>)> {
        self.last_write.lock().unwrap().clone()
    }

    /// Makes the next [`M4bWriter::write`] call on `self` return
    /// [`M4bWriterError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> bool {
        std::mem::take(&mut *self.fail_next.lock().unwrap())
    }
}

impl M4bWriter for FakeM4bWriter {
    async fn write(
        &self,
        transcript: TranscriptId,
        _spec: &domain::m4b::M4bSpec,
        clips: &[MuxClip],
        progress: &dyn MuxProgress,
    ) -> Result<Option<String>, M4bWriterError> {
        if self.take_failure() {
            return Err(M4bWriterError(
                std::io::Error::other("simulated writer failure").into(),
            ));
        }
        for count in 1..=clips.len() {
            if progress.clips_encoded(count).await == MuxControl::Stop {
                return Ok(None);
            }
        }
        for count in 1..=clips.len() {
            if progress.clips_written(count).await == MuxControl::Stop {
                return Ok(None);
            }
        }
        let handles = clips.iter().map(|clip| clip.handle.clone()).collect();
        *self.last_write.lock().unwrap() = Some((transcript, handles));
        Ok(Some(format!("m4b://{transcript}")))
    }

    async fn append(
        &self,
        transcript: TranscriptId,
        base: &M4bBase,
        _spec: &domain::m4b::M4bSpec,
        clips: &[MuxClip],
        progress: &dyn MuxProgress,
    ) -> Result<Option<String>, M4bWriterError> {
        if self.take_failure() {
            return Err(M4bWriterError(
                std::io::Error::other("simulated writer failure").into(),
            ));
        }
        for count in 1..=clips.len() {
            if progress.clips_encoded(count).await == MuxControl::Stop {
                return Ok(None);
            }
        }
        for count in 1..=clips.len() {
            if progress.clips_written(count).await == MuxControl::Stop {
                return Ok(None);
            }
        }
        let handles = clips.iter().map(|clip| clip.handle.clone()).collect();
        *self.last_append.lock().unwrap() = Some((transcript, base.clone(), handles));
        Ok(Some(format!("m4b://{transcript}")))
    }
}

/// A fake [`LibraryPublisher`]: records what it was asked to do and returns
/// deterministic handles without touching any file or server — the real
/// implementation lives in `adapter-audiobookshelf`, tested there.
///
/// - [`LibraryPublisher::upload`] returns `"library://{author}/{title}"` for
///   a new placement and `"library://work/{work}/{title}"` for an existing
///   work, and records `(audio, placement)` ([`Self::uploaded`]).
/// - [`LibraryPublisher::download`] returns `"fetched:{published}"`.
/// - [`LibraryPublisher::retrieve`] records `(published, destination)`
///   ([`Self::retrieved`]).
/// - [`LibraryPublisher::remove`] records the handle ([`Self::removed`]).
/// - [`LibraryPublisher::discard`] records the handle ([`Self::discarded`]).
/// - [`LibraryPublisher::moved`] records `(old, new)` ([`Self::moved_calls`]).
///
/// Call [`Self::fail_next`] to make the next [`LibraryPublisher::upload`]
/// call return [`LibraryPublisherError`] instead of succeeding.
#[derive(Debug, Default)]
pub struct FakeLibraryPublisher {
    uploaded: Mutex<Vec<(String, Placement)>>,
    retrieved: Mutex<Vec<(String, String)>>,
    removed: Mutex<Vec<String>>,
    discarded: Mutex<Vec<String>>,
    moved: Mutex<Vec<(String, String)>>,
    fail_next: Mutex<bool>,
    absent: Mutex<Vec<String>>,
    fail_presence: Mutex<bool>,
    presence_checks: Mutex<Vec<Vec<String>>>,
}

impl FakeLibraryPublisher {
    /// Makes [`LibraryPublisher::present`] answer `false` for `handle`.
    /// Every other handle is present.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn mark_absent(&self, handle: &str) {
        self.absent.lock().unwrap().push(handle.to_owned());
    }

    /// Makes the next [`LibraryPublisher::present`] call return
    /// [`LibraryPublisherError`].
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_presence(&self) {
        *self.fail_presence.lock().unwrap() = true;
    }

    /// Returns the handles of every [`LibraryPublisher::present`] call, in
    /// order.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn presence_checks(&self) -> Vec<Vec<String>> {
        self.presence_checks.lock().unwrap().clone()
    }

    /// Returns every `(audio, placement)` [`LibraryPublisher::upload`] was
    /// called with, in order.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn uploaded(&self) -> Vec<(String, Placement)> {
        self.uploaded.lock().unwrap().clone()
    }

    /// Returns every `(published, destination)` [`LibraryPublisher::retrieve`]
    /// was called with, in order.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn retrieved(&self) -> Vec<(String, String)> {
        self.retrieved.lock().unwrap().clone()
    }

    /// Returns every handle [`LibraryPublisher::remove`] was called with,
    /// in order.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn removed(&self) -> Vec<String> {
        self.removed.lock().unwrap().clone()
    }

    /// Returns every handle [`LibraryPublisher::discard`] was called with,
    /// in order.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn discarded(&self) -> Vec<String> {
        self.discarded.lock().unwrap().clone()
    }

    /// Returns every `(old, new)` [`LibraryPublisher::moved`] was called
    /// with, in order.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn moved_calls(&self) -> Vec<(String, String)> {
        self.moved.lock().unwrap().clone()
    }

    /// Makes the next [`LibraryPublisher::upload`] call on `self` return
    /// [`LibraryPublisherError`] instead of succeeding.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }

    fn take_failure(&self) -> bool {
        std::mem::take(&mut *self.fail_next.lock().unwrap())
    }
}

impl LibraryPublisher for FakeLibraryPublisher {
    async fn upload(
        &self,
        audio: &str,
        placement: &Placement,
    ) -> Result<String, LibraryPublisherError> {
        if self.take_failure() {
            return Err(LibraryPublisherError(
                std::io::Error::other("simulated publisher failure").into(),
            ));
        }
        self.uploaded
            .lock()
            .unwrap()
            .push((audio.to_owned(), placement.clone()));
        Ok(match placement {
            Placement::New(location) => {
                format!("library://{}/{}", location.author(), location.title())
            }
            Placement::Existing { work, title } => format!("library://work/{work}/{title}"),
        })
    }

    async fn download(&self, published: &str) -> Result<String, LibraryPublisherError> {
        Ok(format!("fetched:{published}"))
    }

    async fn retrieve(
        &self,
        published: &str,
        destination: &str,
    ) -> Result<(), LibraryPublisherError> {
        self.retrieved
            .lock()
            .unwrap()
            .push((published.to_owned(), destination.to_owned()));
        Ok(())
    }

    async fn remove(&self, published: &str) -> Result<(), LibraryPublisherError> {
        self.removed.lock().unwrap().push(published.to_owned());
        Ok(())
    }

    async fn discard(&self, audio: &str) -> Result<(), LibraryPublisherError> {
        self.discarded.lock().unwrap().push(audio.to_owned());
        Ok(())
    }

    async fn moved(&self, old: &str, new: &str) -> Result<(), LibraryPublisherError> {
        self.moved
            .lock()
            .unwrap()
            .push((old.to_owned(), new.to_owned()));
        Ok(())
    }

    async fn present(&self, published: &[String]) -> Result<Vec<bool>, LibraryPublisherError> {
        self.presence_checks
            .lock()
            .unwrap()
            .push(published.to_vec());
        if std::mem::take(&mut *self.fail_presence.lock().unwrap()) {
            return Err(LibraryPublisherError(
                std::io::Error::other("simulated presence failure").into(),
            ));
        }
        let absent = self.absent.lock().unwrap();
        Ok(published.iter().map(|h| !absent.contains(h)).collect())
    }
}

/// A fake [`LibraryCatalog`]: lists the ebooks it was built with, and
/// records every `(item, destination)` [`LibraryCatalog::fetch_ebook`] was
/// asked for ([`Self::fetched`]) without writing any file. Fetching an id it
/// doesn't list fails, as a real library would.
#[derive(Debug, Default)]
pub struct FakeLibraryCatalog {
    ebooks: Vec<LibraryEbook>,
    fetched: Mutex<Vec<(String, String)>>,
}

impl FakeLibraryCatalog {
    /// Creates a fake catalog holding `ebooks`.
    #[must_use]
    pub const fn new(ebooks: Vec<LibraryEbook>) -> Self {
        Self {
            ebooks,
            fetched: Mutex::new(Vec::new()),
        }
    }

    /// Returns every `(item, destination)` [`LibraryCatalog::fetch_ebook`]
    /// succeeded for, in order.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn fetched(&self) -> Vec<(String, String)> {
        self.fetched.lock().unwrap().clone()
    }
}

impl LibraryCatalog for FakeLibraryCatalog {
    async fn ebooks_without_audio(&self) -> Result<Vec<LibraryEbook>, LibraryCatalogError> {
        Ok(self.ebooks.clone())
    }

    async fn fetch_ebook(&self, item: &str, destination: &str) -> Result<(), LibraryCatalogError> {
        if !self.ebooks.iter().any(|e| e.id == item) {
            return Err(LibraryCatalogError(
                std::io::Error::other(format!("no ebook {item} in the fake library")).into(),
            ));
        }
        self.fetched
            .lock()
            .unwrap()
            .push((item.to_owned(), destination.to_owned()));
        Ok(())
    }
}

/// A [`MuxProgress`] that records every count it is given and always
/// answers [`MuxControl::Continue`] — for driving an [`M4bWriter`] directly
/// in a test.
#[derive(Debug, Default)]
pub struct RecordingMuxProgress {
    encoded: Mutex<Vec<usize>>,
    written: Mutex<Vec<usize>>,
}

impl RecordingMuxProgress {
    /// Every [`MuxProgress::clips_encoded`] count so far, in the order
    /// reported.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn encoded(&self) -> Vec<usize> {
        self.encoded.lock().unwrap().clone()
    }

    /// Every [`MuxProgress::clips_written`] count so far, in the order
    /// reported.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn written(&self) -> Vec<usize> {
        self.written.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl MuxProgress for RecordingMuxProgress {
    async fn clips_encoded(&self, count: usize) -> MuxControl {
        self.encoded.lock().unwrap().push(count);
        MuxControl::Continue
    }

    async fn clips_written(&self, count: usize) -> MuxControl {
        self.written.lock().unwrap().push(count);
        MuxControl::Continue
    }
}
