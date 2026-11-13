//! `AppState`: every adapter a route handler might need, cheap to clone
//! per request (axum's `State<AppState>` extractor clones it on every
//! call). The ports actually backed by a real `adapter-*` crate are
//! held as `Arc<dyn Dyn*>` (see [`crate::dynports`]) so this crate never
//! imports `adapter-store`/`adapter-extract`/`adapter-media`/
//! `adapter-speakers` directly;
//! [`AppState::new`] is generic over the real adapter types and erases
//! them internally — only `bin` needs to know their concrete types. Every
//! repository port in `app::ports::persistence` is backed by `store`
//! (`StoreHandle`, wrapping whatever `bin` constructed — in practice the
//! one `SqliteStore`); the remaining `Arc`-wrapped `app::testing` fakes
//! (`processor`, `queue`) stand in for ports with no real adapter yet, or
//! are deliberate process-local caches (`engines`, `voices`) — a
//! documented simplification, not a silent one — see
//! `docs/architecture.md`'s Decisions.

use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use app::{
    ports::{
        extraction::{BookExtractor, SpeakerDetector},
        jobs::JobRepository,
        media::{ClipStore, M4bWriter, VoiceSampleStore},
        persistence::{
            AnalysisRepository, AttributionRepository, BookRepository, CastingRepository,
            FinalizedAudioRepository, PronunciationDictRepository, ReviewRepository,
            SeriesRepository, SpeakerRepository, TranscriptRepository,
        },
    },
    testing::{FakeAudioProcessor, InMemoryEngineRegistry, InMemoryJobQueue, InMemoryVoiceCatalog},
};
use domain::{ids::JobId, segmentation::SegmentLimits};

use crate::{
    dynports::{
        BookExtractorHandle, ClipStoreHandle, M4bWriterHandle, SpeakerDetectorHandle, StoreHandle,
        VoiceSampleStoreHandle,
    },
    ids::RandomIds,
};

/// What a succeeded job actually produced, as a HATEOAS link a client can
/// follow — the one thing `domain::job::Job` deliberately doesn't carry
/// (it's "identity, kind, and lifecycle state" only, per its own doc
/// comment), but a client polling `GET /jobs/{id}` genuinely needs a way
/// to discover what came out the other end once it succeeds. Purely an
/// `adapter-http` side-table, written by [`crate::routes::jobs::create_job`]'s
/// background task when a `Run*` call succeeds; never persisted, same
/// lifetime as every other in-memory fake here.
#[derive(Clone, Default)]
pub struct JobResults(Arc<Mutex<BTreeMap<JobId, Link>>>);

/// A relation name and href, mirroring [`crate::hal::Link`] minus the
/// method (a result link is always followed with `GET`).
#[derive(Clone)]
pub struct Link {
    pub rel: &'static str,
    pub href: String,
}

impl JobResults {
    /// Records `job`'s result link, overwriting any previous one.
    ///
    /// # Panics
    /// If the internal lock is poisoned (another thread panicked while
    /// holding it) — not expected in normal operation.
    pub fn set(&self, job: JobId, rel: &'static str, href: String) {
        self.0.lock().unwrap().insert(job, Link { rel, href });
    }

    /// Returns `job`'s result link, if it's succeeded and produced one.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn get(&self, job: JobId) -> Option<Link> {
        self.0.lock().unwrap().get(&job).cloned()
    }
}

/// Every adapter a route handler might need.
#[derive(Clone)]
pub struct AppState {
    pub store: StoreHandle,
    pub clips: ClipStoreHandle,
    pub samples: VoiceSampleStoreHandle,
    pub writer: M4bWriterHandle,
    pub extractor: BookExtractorHandle,
    pub detector: SpeakerDetectorHandle,
    pub processor: Arc<FakeAudioProcessor>,
    pub engines: Arc<InMemoryEngineRegistry>,
    pub voices: Arc<InMemoryVoiceCatalog>,
    pub queue: Arc<InMemoryJobQueue>,
    pub results: JobResults,
    pub ids: RandomIds,
    pub default_concurrency: NonZeroUsize,
    pub segment_limits: SegmentLimits,
    /// Where `routes::uploads::create_upload` writes a web-UI upload's
    /// bytes before handing `ExtractBook` the resulting path — see that
    /// module's doc for why this exists instead of asking a user to type a
    /// server-side path.
    pub uploads_dir: PathBuf,
}

impl AppState {
    /// Builds the full state. `store`/`clips`/`samples`/`writer`/`extractor`/
    /// `detector` are generic over whatever real adapters `bin` constructed
    /// (erased to `Arc<dyn Dyn*>` internally) — `store` alone now covers
    /// every repository port in `app::ports::persistence`; `engines`/
    /// `voices` are taken already-populated (the caller is expected to
    /// have called `RefreshVoices` against the real engine before serving
    /// requests) and are deliberate process-local caches, not a
    /// simplification. The only remaining `app::testing` fakes are
    /// `processor` (no real `AudioProcessor` adapter exists yet) and
    /// `queue` (in-memory by the one-process design).
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new<St, Cl, Sa, Wr, Ex, De>(
        store: St,
        clips: Cl,
        samples: Sa,
        writer: Wr,
        extractor: Ex,
        detector: De,
        engines: InMemoryEngineRegistry,
        voices: InMemoryVoiceCatalog,
        default_concurrency: NonZeroUsize,
        segment_limits: SegmentLimits,
        uploads_dir: PathBuf,
    ) -> Self
    where
        St: BookRepository
            + TranscriptRepository
            + JobRepository
            + FinalizedAudioRepository
            + SeriesRepository
            + SpeakerRepository
            + PronunciationDictRepository
            + CastingRepository
            + AttributionRepository
            + AnalysisRepository
            + ReviewRepository
            + Send
            + Sync
            + 'static,
        Cl: ClipStore + Send + Sync + 'static,
        Sa: VoiceSampleStore + Send + Sync + 'static,
        Wr: M4bWriter + Send + Sync + 'static,
        Ex: BookExtractor + Send + Sync + 'static,
        De: SpeakerDetector + Send + Sync + 'static,
    {
        Self {
            store: StoreHandle(Arc::new(store)),
            clips: ClipStoreHandle(Arc::new(clips)),
            samples: VoiceSampleStoreHandle(Arc::new(samples)),
            writer: M4bWriterHandle(Arc::new(writer)),
            extractor: BookExtractorHandle(Arc::new(extractor)),
            detector: SpeakerDetectorHandle(Arc::new(detector)),
            processor: Arc::new(FakeAudioProcessor::default()),
            engines: Arc::new(engines),
            voices: Arc::new(voices),
            queue: Arc::new(InMemoryJobQueue::default()),
            results: JobResults::default(),
            ids: RandomIds,
            default_concurrency,
            segment_limits,
            uploads_dir,
        }
    }
}
