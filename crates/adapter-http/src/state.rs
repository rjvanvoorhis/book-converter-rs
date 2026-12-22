//! `AppState`: every adapter a route handler might need, cheap to clone
//! per request (axum's `State<AppState>` extractor clones it on every
//! call). The ports actually backed by a real `adapter-*` crate are
//! held as `Arc<dyn Dyn*>` (see [`crate::dynports`]) so this crate never
//! imports `adapter-store`/`adapter-extract`/`adapter-media`/
//! `adapter-speakers`/`adapter-media` directly;
//! [`AppState::new`] is generic over the real adapter types and erases
//! them internally — only `bin` needs to know their concrete types. Every
//! repository port in `app::ports::persistence` is backed by `store`
//! (`StoreHandle`, wrapping whatever `bin` constructed — in practice the
//! one `SqliteStore`); the remaining `Arc`-wrapped `app::testing` types
//! (`queue`, `engines`, `voices`) are in-memory by design (the one-process
//! job queue) or deliberate process-local caches — a documented
//! simplification, not a silent one — see `docs/architecture.md`'s
//! Decisions.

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
        library::{LibraryCatalog, LibraryPublisher},
        media::{AudioProcessor, ClipStore, M4bWriter, VoiceSampleStore},
        persistence::{
            AnalysisRepository, AttributionRepository, BookOverviews, BookRepository,
            CastingRepository, FinalizedAudioRepository, LibraryEntryRepository,
            PronunciationDictRepository, ReviewRepository, SeriesRepository, SpeakerRepository,
            TranscriptRepository,
        },
    },
    testing::{InMemoryEngineRegistry, InMemoryJobQueue, InMemoryVoiceCatalog},
};
use domain::{ids::JobId, segmentation::SegmentLimits};

use crate::{
    dynports::{
        AudioProcessorHandle, BookExtractorHandle, ClipStoreHandle, LibraryCatalogHandle,
        LibraryPublisherHandle, M4bWriterHandle, SpeakerDetectorHandle, StoreHandle,
        VoiceSampleStoreHandle,
    },
    ids::RandomIds,
    worker::JobWorker,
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
pub struct JobResults {
    links: Arc<Mutex<BTreeMap<JobId, Link>>>,
    reports: Arc<Mutex<BTreeMap<JobId, serde_json::Value>>>,
}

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
        self.links.lock().unwrap().insert(job, Link { rel, href });
    }

    /// Forgets `job`'s result link and report, if it has them.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn remove(&self, job: JobId) {
        self.links.lock().unwrap().remove(&job);
        self.reports.lock().unwrap().remove(&job);
    }

    /// Records `job`'s report (what an `update_book` job found), overwriting
    /// any previous one. Like the link, it lives only as long as the
    /// process.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    pub fn set_report(&self, job: JobId, report: serde_json::Value) {
        self.reports.lock().unwrap().insert(job, report);
    }

    /// Returns `job`'s report, if it produced one.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn report(&self, job: JobId) -> Option<serde_json::Value> {
        self.reports.lock().unwrap().get(&job).cloned()
    }

    /// Returns `job`'s result link, if it's succeeded and produced one.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn get(&self, job: JobId) -> Option<Link> {
        self.links.lock().unwrap().get(&job).cloned()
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
    /// `None` when no audiobook library is configured; publishing is then
    /// refused.
    pub publisher: Option<LibraryPublisherHandle>,
    /// `None` when no audiobook library is configured; listing and importing
    /// its ebooks is then refused.
    pub catalog: Option<LibraryCatalogHandle>,
    pub processor: AudioProcessorHandle,
    pub engines: Arc<InMemoryEngineRegistry>,
    pub voices: Arc<InMemoryVoiceCatalog>,
    pub queue: Arc<InMemoryJobQueue>,
    /// Runs the heavy jobs (generate, extend, regenerate, finalize) one at
    /// a time, in order; see [`crate::worker`].
    pub worker: JobWorker,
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
    /// `detector`/`processor` are generic over whatever real adapters `bin` constructed
    /// (erased to `Arc<dyn Dyn*>` internally) — `store` alone now covers
    /// every repository port in `app::ports::persistence`; `engines`/
    /// `voices` are taken already-populated (the caller is expected to
    /// have called `RefreshVoices` against the real engine before serving
    /// requests) and are deliberate process-local caches, not a
    /// simplification. The only remaining in-memory piece is `queue` (by the
    /// one-process design).
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new<St, Cl, Sa, Wr, Ex, De, Pr>(
        store: St,
        clips: Cl,
        samples: Sa,
        writer: Wr,
        extractor: Ex,
        detector: De,
        processor: Pr,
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
            + LibraryEntryRepository
            + BookOverviews
            + Send
            + Sync
            + 'static,
        Cl: ClipStore + Send + Sync + 'static,
        Sa: VoiceSampleStore + Send + Sync + 'static,
        Wr: M4bWriter + Send + Sync + 'static,
        Ex: BookExtractor + Send + Sync + 'static,
        De: SpeakerDetector + Send + Sync + 'static,
        Pr: AudioProcessor + Send + Sync + 'static,
    {
        let store = StoreHandle(Arc::new(store));
        Self {
            worker: JobWorker::new(store.clone()),
            store,
            clips: ClipStoreHandle(Arc::new(clips)),
            samples: VoiceSampleStoreHandle(Arc::new(samples)),
            writer: M4bWriterHandle(Arc::new(writer)),
            extractor: BookExtractorHandle(Arc::new(extractor)),
            detector: SpeakerDetectorHandle(Arc::new(detector)),
            publisher: None,
            catalog: None,
            processor: AudioProcessorHandle(Arc::new(processor)),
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

    /// Configures the audiobook library finished m4b files are published
    /// into; without it, `publish_audiobook` jobs are refused.
    #[must_use]
    pub fn with_publisher<P: LibraryPublisher + Send + Sync + 'static>(
        mut self,
        publisher: P,
    ) -> Self {
        self.publisher = Some(LibraryPublisherHandle(Arc::new(publisher)));
        self
    }

    /// Configures the audiobook library whose ebooks can be listed and
    /// imported; without it, the `/library/ebooks` routes answer 409.
    #[must_use]
    pub fn with_catalog<C: LibraryCatalog + Send + Sync + 'static>(mut self, catalog: C) -> Self {
        self.catalog = Some(LibraryCatalogHandle(Arc::new(catalog)));
        self
    }
}
