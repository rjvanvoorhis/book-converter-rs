//! Type-erased shadow traits for the six ports actually backed by a real
//! `adapter-*` crate (`adapter-store`'s `SqliteStore`/`FileClipStore`
//! — the former now implementing all twelve repository ports in
//! `app::ports::persistence` — `adapter-media`'s `FfmpegM4bWriter`,
//! `adapter-extract`'s `FileBookExtractor`, `adapter-speakers`'s
//! `QuoteSpeakerDetector`, `adapter-audiobookshelf`'s `AudiobookshelfLibrary`), so
//! [`crate::state::AppState`] can hold one
//! concrete field type per port without `adapter-http` importing any of
//! those crates directly — "adapters never depend on each other" per
//! `CLAUDE.md`; only `bin` (which may depend on anything) constructs the
//! real adapters, and [`crate::state::AppState::new`] is generic over
//! them, erasing each internally.
//!
//! Every port here is declared with native `async fn` / `-> impl Future`
//! elsewhere in this workspace (not `dyn`-compatible) by design — see
//! `docs/architecture.md`'s Decisions on `TtsEngine` being the *one*
//! `#[async_trait]`, `dyn`-dispatched port, because the engine is chosen
//! at runtime. This module extends that same, already-approved pattern to
//! the handful of ports a composition root needs to hold without being
//! generic over them everywhere they're used: each `Dyn*` trait here is
//! blanket-implemented for anything implementing the real port, and the
//! real port is implemented back for a local newtype wrapping
//! `Arc<dyn Dyn*>` — a newtype, specifically, rather than the bare
//! `Arc<dyn Dyn*>` or `dyn Dyn*`, because: (a) a `dyn Trait` is never
//! `Sized`, and `app`'s own ports have a blanket `impl<T: Port + Sync>
//! Port for &T` whose unconstrained `T` implicitly requires `Sized`, so
//! `&dyn Dyn*` could never satisfy it; and (b) `Arc` isn't one of the few
//! std types (`Box`, `&`, `&mut`) marked `#[fundamental]`, so Rust's
//! orphan rules forbid implementing a foreign trait (`app`'s port)
//! directly for `Arc<dyn Dyn*>` even though `Dyn*` itself is local — only
//! a genuinely local head type (this module's own newtype) is allowed.

use std::sync::Arc;

use async_trait::async_trait;
use domain::{
    analysis::{Analysis, Finding},
    attribution::Attribution,
    book::Book,
    casting::Casting,
    finalized_audio::FinalizedAudio,
    ids::{BookId, ClipRef, DictId, EngineId, JobId, SeriesId, SpeakerId, TranscriptId, VoiceId},
    job::Job,
    m4b::M4bSpec,
    pronunciation::PronunciationDict,
    publication::{LibraryEntry, LibraryLink, Placement},
    review::Review,
    series::Series,
    speaker::Speaker,
    transcript::Transcript,
};

use app::ports::{
    extraction::{
        BookExtractor, BookExtractorError, DetectedAttribution, ExtractedBook, ExtractionSource,
        SpeakerDetector, SpeakerDetectorError,
    },
    jobs::{JobRecord, JobRepository, JobRepositoryError, JobSubject},
    library::{
        LibraryCatalog, LibraryCatalogError, LibraryEbook, LibraryPublisher, LibraryPublisherError,
    },
    media::{
        AudioProcessor, AudioProcessorError, ClipStore, ClipStoreError, M4bBase, M4bWriter,
        M4bWriterError, MuxClip, MuxProgress, VoiceSampleStore, VoiceSampleStoreError,
    },
    persistence::{
        AnalysisRepository, AnalysisRepositoryError, AttributionRepository,
        AttributionRepositoryError, BookOverview, BookOverviews, BookOverviewsError,
        BookRepository, BookRepositoryError, CastingRepository, CastingRepositoryError,
        FinalizedAudioRepository, FinalizedAudioRepositoryError, LibraryEntryRepository,
        LibraryEntryRepositoryError, Page, PageRequest, PronunciationDictRepository,
        PronunciationDictRepositoryError, ReviewRepository, ReviewRepositoryError,
        SeriesRepository, SeriesRepositoryError, SpeakerRepository, SpeakerRepositoryError,
        TranscriptRepository, TranscriptRepositoryError, TranscriptSummary,
    },
};

/// Shadow for all twelve repository ports in `app::ports::persistence`
/// combined — in practice all twelve are always implemented by the one
/// `SqliteStore`, so one shadow trait covers it rather than twelve.
#[async_trait]
pub trait DynStore: Send + Sync {
    async fn save_book(&self, book: &Book) -> Result<(), BookRepositoryError>;
    async fn get_book(&self, id: BookId) -> Result<Option<Book>, BookRepositoryError>;
    async fn list_books(&self) -> Result<Vec<Book>, BookRepositoryError>;
    async fn list_book_overviews(
        &self,
        page: PageRequest,
    ) -> Result<Page<BookOverview>, BookOverviewsError>;

    async fn save_transcript(
        &self,
        transcript: &Transcript,
    ) -> Result<(), TranscriptRepositoryError>;
    async fn get_transcript(
        &self,
        id: TranscriptId,
    ) -> Result<Option<Transcript>, TranscriptRepositoryError>;
    async fn find_transcripts_by_book(
        &self,
        book: BookId,
    ) -> Result<Vec<Transcript>, TranscriptRepositoryError>;
    async fn list_transcript_summaries(
        &self,
    ) -> Result<Vec<TranscriptSummary>, TranscriptRepositoryError>;
    async fn delete_transcript(&self, id: TranscriptId) -> Result<(), TranscriptRepositoryError>;

    async fn save_job(&self, job: &Job) -> Result<(), JobRepositoryError>;
    async fn save_job_about(
        &self,
        job: &Job,
        subject: JobSubject,
    ) -> Result<(), JobRepositoryError>;
    async fn job_record(&self, id: JobId) -> Result<Option<JobRecord>, JobRepositoryError>;
    async fn get_job(&self, id: JobId) -> Result<Option<Job>, JobRepositoryError>;
    async fn list_jobs(&self) -> Result<Vec<JobRecord>, JobRepositoryError>;
    async fn delete_job(&self, id: JobId) -> Result<(), JobRepositoryError>;

    async fn save_finalized_audio(
        &self,
        audio: &FinalizedAudio,
    ) -> Result<(), FinalizedAudioRepositoryError>;
    async fn get_finalized_audio(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<FinalizedAudio>, FinalizedAudioRepositoryError>;
    async fn delete_finalized_audio(
        &self,
        transcript: TranscriptId,
    ) -> Result<(), FinalizedAudioRepositoryError>;

    async fn save_series(&self, series: &Series) -> Result<(), SeriesRepositoryError>;
    async fn get_series(&self, id: SeriesId) -> Result<Option<Series>, SeriesRepositoryError>;
    async fn list_series(&self) -> Result<Vec<Series>, SeriesRepositoryError>;
    async fn delete_series(&self, id: SeriesId) -> Result<(), SeriesRepositoryError>;

    async fn save_speaker(&self, speaker: &Speaker) -> Result<(), SpeakerRepositoryError>;
    async fn get_speaker(&self, id: SpeakerId) -> Result<Option<Speaker>, SpeakerRepositoryError>;
    async fn list_speakers(&self) -> Result<Vec<Speaker>, SpeakerRepositoryError>;
    async fn delete_speaker(&self, id: SpeakerId) -> Result<(), SpeakerRepositoryError>;

    async fn save_dict(
        &self,
        dict: &PronunciationDict,
    ) -> Result<(), PronunciationDictRepositoryError>;
    async fn get_dict(
        &self,
        id: DictId,
    ) -> Result<Option<PronunciationDict>, PronunciationDictRepositoryError>;
    async fn list_dicts(&self) -> Result<Vec<PronunciationDict>, PronunciationDictRepositoryError>;
    async fn delete_dict(&self, id: DictId) -> Result<(), PronunciationDictRepositoryError>;

    async fn save_casting(&self, casting: &Casting) -> Result<(), CastingRepositoryError>;
    async fn get_casting(
        &self,
        engine: EngineId,
    ) -> Result<Option<Casting>, CastingRepositoryError>;
    async fn reassign_casting(
        &self,
        old: SpeakerId,
        new: SpeakerId,
    ) -> Result<(), CastingRepositoryError>;

    async fn save_attribution(
        &self,
        attribution: &Attribution,
    ) -> Result<(), AttributionRepositoryError>;
    async fn get_attribution(
        &self,
        book: BookId,
    ) -> Result<Option<Attribution>, AttributionRepositoryError>;

    async fn save_analysis(&self, analysis: &Analysis) -> Result<(), AnalysisRepositoryError>;
    async fn get_analysis(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<Analysis>, AnalysisRepositoryError>;
    async fn delete_analysis(
        &self,
        transcript: TranscriptId,
    ) -> Result<(), AnalysisRepositoryError>;

    async fn save_review(&self, review: &Review) -> Result<(), ReviewRepositoryError>;
    async fn get_review(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<Review>, ReviewRepositoryError>;
    async fn delete_review(&self, transcript: TranscriptId) -> Result<(), ReviewRepositoryError>;

    async fn save_library_entry(
        &self,
        entry: &LibraryEntry,
    ) -> Result<(), LibraryEntryRepositoryError>;
    async fn get_library_entry(
        &self,
        book: BookId,
    ) -> Result<Option<LibraryEntry>, LibraryEntryRepositoryError>;
    async fn delete_library_entry(&self, book: BookId) -> Result<(), LibraryEntryRepositoryError>;
    async fn save_library_link(
        &self,
        link: &LibraryLink,
    ) -> Result<(), LibraryEntryRepositoryError>;
    async fn get_library_link(
        &self,
        book: BookId,
    ) -> Result<Option<LibraryLink>, LibraryEntryRepositoryError>;
    async fn list_library_links(&self) -> Result<Vec<LibraryLink>, LibraryEntryRepositoryError>;
}

#[async_trait]
impl<T> DynStore for T
where
    T: BookRepository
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
        + Sync,
{
    async fn save_book(&self, book: &Book) -> Result<(), BookRepositoryError> {
        BookRepository::save(self, book).await
    }

    async fn get_book(&self, id: BookId) -> Result<Option<Book>, BookRepositoryError> {
        BookRepository::get(self, id).await
    }

    async fn list_books(&self) -> Result<Vec<Book>, BookRepositoryError> {
        BookRepository::list(self).await
    }

    async fn list_book_overviews(
        &self,
        page: PageRequest,
    ) -> Result<Page<BookOverview>, BookOverviewsError> {
        BookOverviews::list(self, page).await
    }

    async fn save_transcript(
        &self,
        transcript: &Transcript,
    ) -> Result<(), TranscriptRepositoryError> {
        TranscriptRepository::save(self, transcript).await
    }

    async fn get_transcript(
        &self,
        id: TranscriptId,
    ) -> Result<Option<Transcript>, TranscriptRepositoryError> {
        TranscriptRepository::get(self, id).await
    }

    async fn find_transcripts_by_book(
        &self,
        book: BookId,
    ) -> Result<Vec<Transcript>, TranscriptRepositoryError> {
        TranscriptRepository::find_by_book(self, book).await
    }

    async fn list_transcript_summaries(
        &self,
    ) -> Result<Vec<TranscriptSummary>, TranscriptRepositoryError> {
        TranscriptRepository::list_summaries(self).await
    }

    async fn delete_transcript(&self, id: TranscriptId) -> Result<(), TranscriptRepositoryError> {
        TranscriptRepository::delete(self, id).await
    }

    async fn save_job(&self, job: &Job) -> Result<(), JobRepositoryError> {
        JobRepository::save(self, job).await
    }

    async fn save_job_about(
        &self,
        job: &Job,
        subject: JobSubject,
    ) -> Result<(), JobRepositoryError> {
        JobRepository::save_about(self, job, subject).await
    }

    async fn job_record(&self, id: JobId) -> Result<Option<JobRecord>, JobRepositoryError> {
        JobRepository::record(self, id).await
    }

    async fn get_job(&self, id: JobId) -> Result<Option<Job>, JobRepositoryError> {
        JobRepository::get(self, id).await
    }

    async fn list_jobs(&self) -> Result<Vec<JobRecord>, JobRepositoryError> {
        JobRepository::list(self).await
    }

    async fn delete_job(&self, id: JobId) -> Result<(), JobRepositoryError> {
        JobRepository::delete(self, id).await
    }

    async fn save_finalized_audio(
        &self,
        audio: &FinalizedAudio,
    ) -> Result<(), FinalizedAudioRepositoryError> {
        FinalizedAudioRepository::save(self, audio).await
    }

    async fn get_finalized_audio(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<FinalizedAudio>, FinalizedAudioRepositoryError> {
        FinalizedAudioRepository::get(self, transcript).await
    }

    async fn delete_finalized_audio(
        &self,
        transcript: TranscriptId,
    ) -> Result<(), FinalizedAudioRepositoryError> {
        FinalizedAudioRepository::delete(self, transcript).await
    }

    async fn save_series(&self, series: &Series) -> Result<(), SeriesRepositoryError> {
        SeriesRepository::save(self, series).await
    }

    async fn get_series(&self, id: SeriesId) -> Result<Option<Series>, SeriesRepositoryError> {
        SeriesRepository::get(self, id).await
    }

    async fn list_series(&self) -> Result<Vec<Series>, SeriesRepositoryError> {
        SeriesRepository::list(self).await
    }

    async fn delete_series(&self, id: SeriesId) -> Result<(), SeriesRepositoryError> {
        SeriesRepository::delete(self, id).await
    }

    async fn save_speaker(&self, speaker: &Speaker) -> Result<(), SpeakerRepositoryError> {
        SpeakerRepository::save(self, speaker).await
    }

    async fn get_speaker(&self, id: SpeakerId) -> Result<Option<Speaker>, SpeakerRepositoryError> {
        SpeakerRepository::get(self, id).await
    }

    async fn list_speakers(&self) -> Result<Vec<Speaker>, SpeakerRepositoryError> {
        SpeakerRepository::list(self).await
    }

    async fn delete_speaker(&self, id: SpeakerId) -> Result<(), SpeakerRepositoryError> {
        SpeakerRepository::delete(self, id).await
    }

    async fn save_dict(
        &self,
        dict: &PronunciationDict,
    ) -> Result<(), PronunciationDictRepositoryError> {
        PronunciationDictRepository::save(self, dict).await
    }

    async fn get_dict(
        &self,
        id: DictId,
    ) -> Result<Option<PronunciationDict>, PronunciationDictRepositoryError> {
        PronunciationDictRepository::get(self, id).await
    }

    async fn list_dicts(&self) -> Result<Vec<PronunciationDict>, PronunciationDictRepositoryError> {
        PronunciationDictRepository::list(self).await
    }

    async fn delete_dict(&self, id: DictId) -> Result<(), PronunciationDictRepositoryError> {
        PronunciationDictRepository::delete(self, id).await
    }

    async fn save_casting(&self, casting: &Casting) -> Result<(), CastingRepositoryError> {
        CastingRepository::save(self, casting).await
    }

    async fn get_casting(
        &self,
        engine: EngineId,
    ) -> Result<Option<Casting>, CastingRepositoryError> {
        CastingRepository::get(self, engine).await
    }

    async fn reassign_casting(
        &self,
        old: SpeakerId,
        new: SpeakerId,
    ) -> Result<(), CastingRepositoryError> {
        CastingRepository::reassign(self, old, new).await
    }

    async fn save_attribution(
        &self,
        attribution: &Attribution,
    ) -> Result<(), AttributionRepositoryError> {
        AttributionRepository::save(self, attribution).await
    }

    async fn get_attribution(
        &self,
        book: BookId,
    ) -> Result<Option<Attribution>, AttributionRepositoryError> {
        AttributionRepository::get(self, book).await
    }

    async fn save_analysis(&self, analysis: &Analysis) -> Result<(), AnalysisRepositoryError> {
        AnalysisRepository::save(self, analysis).await
    }

    async fn get_analysis(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<Analysis>, AnalysisRepositoryError> {
        AnalysisRepository::get(self, transcript).await
    }

    async fn delete_analysis(
        &self,
        transcript: TranscriptId,
    ) -> Result<(), AnalysisRepositoryError> {
        AnalysisRepository::delete(self, transcript).await
    }

    async fn save_review(&self, review: &Review) -> Result<(), ReviewRepositoryError> {
        ReviewRepository::save(self, review).await
    }

    async fn get_review(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<Review>, ReviewRepositoryError> {
        ReviewRepository::get(self, transcript).await
    }

    async fn delete_review(&self, transcript: TranscriptId) -> Result<(), ReviewRepositoryError> {
        ReviewRepository::delete(self, transcript).await
    }

    async fn save_library_entry(
        &self,
        entry: &LibraryEntry,
    ) -> Result<(), LibraryEntryRepositoryError> {
        LibraryEntryRepository::save(self, entry).await
    }

    async fn get_library_entry(
        &self,
        book: BookId,
    ) -> Result<Option<LibraryEntry>, LibraryEntryRepositoryError> {
        LibraryEntryRepository::get(self, book).await
    }

    async fn delete_library_entry(&self, book: BookId) -> Result<(), LibraryEntryRepositoryError> {
        LibraryEntryRepository::delete(self, book).await
    }

    async fn save_library_link(
        &self,
        link: &LibraryLink,
    ) -> Result<(), LibraryEntryRepositoryError> {
        LibraryEntryRepository::save_link(self, link).await
    }

    async fn get_library_link(
        &self,
        book: BookId,
    ) -> Result<Option<LibraryLink>, LibraryEntryRepositoryError> {
        LibraryEntryRepository::get_link(self, book).await
    }

    async fn list_library_links(&self) -> Result<Vec<LibraryLink>, LibraryEntryRepositoryError> {
        LibraryEntryRepository::list_links(self).await
    }
}

/// Owns an `Arc<dyn DynStore>` — a local newtype so the real port traits
/// can be implemented for it (see the module doc comment for why the bare
/// `Arc<dyn DynStore>` can't be used directly).
#[derive(Clone)]
pub struct StoreHandle(pub Arc<dyn DynStore>);

impl BookOverviews for StoreHandle {
    async fn list(&self, page: PageRequest) -> Result<Page<BookOverview>, BookOverviewsError> {
        self.0.list_book_overviews(page).await
    }
}

impl BookRepository for StoreHandle {
    async fn save(&self, book: &Book) -> Result<(), BookRepositoryError> {
        self.0.save_book(book).await
    }

    async fn get(&self, id: BookId) -> Result<Option<Book>, BookRepositoryError> {
        self.0.get_book(id).await
    }

    async fn list(&self) -> Result<Vec<Book>, BookRepositoryError> {
        self.0.list_books().await
    }
}

impl TranscriptRepository for StoreHandle {
    async fn save(&self, transcript: &Transcript) -> Result<(), TranscriptRepositoryError> {
        self.0.save_transcript(transcript).await
    }

    async fn get(&self, id: TranscriptId) -> Result<Option<Transcript>, TranscriptRepositoryError> {
        self.0.get_transcript(id).await
    }

    async fn find_by_book(
        &self,
        book: BookId,
    ) -> Result<Vec<Transcript>, TranscriptRepositoryError> {
        self.0.find_transcripts_by_book(book).await
    }

    async fn list_summaries(&self) -> Result<Vec<TranscriptSummary>, TranscriptRepositoryError> {
        self.0.list_transcript_summaries().await
    }

    async fn delete(&self, id: TranscriptId) -> Result<(), TranscriptRepositoryError> {
        self.0.delete_transcript(id).await
    }
}

impl JobRepository for StoreHandle {
    async fn save(&self, job: &Job) -> Result<(), JobRepositoryError> {
        self.0.save_job(job).await
    }

    async fn save_about(&self, job: &Job, subject: JobSubject) -> Result<(), JobRepositoryError> {
        self.0.save_job_about(job, subject).await
    }

    async fn record(&self, id: JobId) -> Result<Option<JobRecord>, JobRepositoryError> {
        self.0.job_record(id).await
    }

    async fn get(&self, id: JobId) -> Result<Option<Job>, JobRepositoryError> {
        self.0.get_job(id).await
    }

    async fn list(&self) -> Result<Vec<JobRecord>, JobRepositoryError> {
        self.0.list_jobs().await
    }

    async fn delete(&self, id: JobId) -> Result<(), JobRepositoryError> {
        self.0.delete_job(id).await
    }
}

impl FinalizedAudioRepository for StoreHandle {
    async fn save(&self, audio: &FinalizedAudio) -> Result<(), FinalizedAudioRepositoryError> {
        self.0.save_finalized_audio(audio).await
    }

    async fn get(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<FinalizedAudio>, FinalizedAudioRepositoryError> {
        self.0.get_finalized_audio(transcript).await
    }

    async fn delete(&self, transcript: TranscriptId) -> Result<(), FinalizedAudioRepositoryError> {
        self.0.delete_finalized_audio(transcript).await
    }
}

impl SeriesRepository for StoreHandle {
    async fn save(&self, series: &Series) -> Result<(), SeriesRepositoryError> {
        self.0.save_series(series).await
    }

    async fn get(&self, id: SeriesId) -> Result<Option<Series>, SeriesRepositoryError> {
        self.0.get_series(id).await
    }

    async fn list(&self) -> Result<Vec<Series>, SeriesRepositoryError> {
        self.0.list_series().await
    }

    async fn delete(&self, id: SeriesId) -> Result<(), SeriesRepositoryError> {
        self.0.delete_series(id).await
    }
}

impl SpeakerRepository for StoreHandle {
    async fn save(&self, speaker: &Speaker) -> Result<(), SpeakerRepositoryError> {
        self.0.save_speaker(speaker).await
    }

    async fn get(&self, id: SpeakerId) -> Result<Option<Speaker>, SpeakerRepositoryError> {
        self.0.get_speaker(id).await
    }

    async fn list(&self) -> Result<Vec<Speaker>, SpeakerRepositoryError> {
        self.0.list_speakers().await
    }

    async fn delete(&self, id: SpeakerId) -> Result<(), SpeakerRepositoryError> {
        self.0.delete_speaker(id).await
    }
}

impl PronunciationDictRepository for StoreHandle {
    async fn save(&self, dict: &PronunciationDict) -> Result<(), PronunciationDictRepositoryError> {
        self.0.save_dict(dict).await
    }

    async fn get(
        &self,
        id: DictId,
    ) -> Result<Option<PronunciationDict>, PronunciationDictRepositoryError> {
        self.0.get_dict(id).await
    }

    async fn list(&self) -> Result<Vec<PronunciationDict>, PronunciationDictRepositoryError> {
        self.0.list_dicts().await
    }

    async fn delete(&self, id: DictId) -> Result<(), PronunciationDictRepositoryError> {
        self.0.delete_dict(id).await
    }
}

impl CastingRepository for StoreHandle {
    async fn save(&self, casting: &Casting) -> Result<(), CastingRepositoryError> {
        self.0.save_casting(casting).await
    }

    async fn get(&self, engine: EngineId) -> Result<Option<Casting>, CastingRepositoryError> {
        self.0.get_casting(engine).await
    }

    async fn reassign(&self, old: SpeakerId, new: SpeakerId) -> Result<(), CastingRepositoryError> {
        self.0.reassign_casting(old, new).await
    }
}

impl AttributionRepository for StoreHandle {
    async fn save(&self, attribution: &Attribution) -> Result<(), AttributionRepositoryError> {
        self.0.save_attribution(attribution).await
    }

    async fn get(&self, book: BookId) -> Result<Option<Attribution>, AttributionRepositoryError> {
        self.0.get_attribution(book).await
    }
}

impl AnalysisRepository for StoreHandle {
    async fn save(&self, analysis: &Analysis) -> Result<(), AnalysisRepositoryError> {
        self.0.save_analysis(analysis).await
    }

    async fn get(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<Analysis>, AnalysisRepositoryError> {
        self.0.get_analysis(transcript).await
    }

    async fn delete(&self, transcript: TranscriptId) -> Result<(), AnalysisRepositoryError> {
        self.0.delete_analysis(transcript).await
    }
}

impl ReviewRepository for StoreHandle {
    async fn save(&self, review: &Review) -> Result<(), ReviewRepositoryError> {
        self.0.save_review(review).await
    }

    async fn get(&self, transcript: TranscriptId) -> Result<Option<Review>, ReviewRepositoryError> {
        self.0.get_review(transcript).await
    }

    async fn delete(&self, transcript: TranscriptId) -> Result<(), ReviewRepositoryError> {
        self.0.delete_review(transcript).await
    }
}

impl LibraryEntryRepository for StoreHandle {
    async fn save(&self, entry: &LibraryEntry) -> Result<(), LibraryEntryRepositoryError> {
        self.0.save_library_entry(entry).await
    }

    async fn get(&self, book: BookId) -> Result<Option<LibraryEntry>, LibraryEntryRepositoryError> {
        self.0.get_library_entry(book).await
    }

    async fn delete(&self, book: BookId) -> Result<(), LibraryEntryRepositoryError> {
        self.0.delete_library_entry(book).await
    }

    async fn save_link(&self, link: &LibraryLink) -> Result<(), LibraryEntryRepositoryError> {
        self.0.save_library_link(link).await
    }

    async fn get_link(
        &self,
        book: BookId,
    ) -> Result<Option<LibraryLink>, LibraryEntryRepositoryError> {
        self.0.get_library_link(book).await
    }

    async fn list_links(&self) -> Result<Vec<LibraryLink>, LibraryEntryRepositoryError> {
        self.0.list_library_links().await
    }
}

/// Shadow for `ClipStore`.
#[async_trait]
pub trait DynClipStore: Send + Sync {
    async fn get_clip(&self, clip: ClipRef) -> Result<Option<String>, ClipStoreError>;
    async fn reserve_clip(&self, clip: ClipRef) -> Result<String, ClipStoreError>;
    async fn delete_clip(&self, clip: ClipRef) -> Result<(), ClipStoreError>;
}

#[async_trait]
impl<T: ClipStore + Send + Sync> DynClipStore for T {
    async fn get_clip(&self, clip: ClipRef) -> Result<Option<String>, ClipStoreError> {
        ClipStore::get(self, clip).await
    }

    async fn reserve_clip(&self, clip: ClipRef) -> Result<String, ClipStoreError> {
        ClipStore::reserve(self, clip).await
    }

    async fn delete_clip(&self, clip: ClipRef) -> Result<(), ClipStoreError> {
        ClipStore::delete(self, clip).await
    }
}

/// Owns an `Arc<dyn DynClipStore>` — see [`StoreHandle`] for why this
/// needs to be a local newtype.
#[derive(Clone)]
pub struct ClipStoreHandle(pub Arc<dyn DynClipStore>);

impl ClipStore for ClipStoreHandle {
    async fn get(&self, clip: ClipRef) -> Result<Option<String>, ClipStoreError> {
        self.0.get_clip(clip).await
    }

    async fn reserve(&self, clip: ClipRef) -> Result<String, ClipStoreError> {
        self.0.reserve_clip(clip).await
    }

    async fn delete(&self, clip: ClipRef) -> Result<(), ClipStoreError> {
        self.0.delete_clip(clip).await
    }
}

/// Shadow for `M4bWriter`.
#[async_trait]
pub trait DynM4bWriter: Send + Sync {
    async fn write_m4b(
        &self,
        transcript: TranscriptId,
        spec: &M4bSpec,
        clips: &[MuxClip],
        progress: &dyn MuxProgress,
    ) -> Result<Option<String>, M4bWriterError>;

    async fn append_m4b(
        &self,
        transcript: TranscriptId,
        base: &M4bBase,
        spec: &M4bSpec,
        clips: &[MuxClip],
        progress: &dyn MuxProgress,
    ) -> Result<Option<String>, M4bWriterError>;
}

#[async_trait]
impl<T: M4bWriter + Send + Sync> DynM4bWriter for T {
    async fn write_m4b(
        &self,
        transcript: TranscriptId,
        spec: &M4bSpec,
        clips: &[MuxClip],
        progress: &dyn MuxProgress,
    ) -> Result<Option<String>, M4bWriterError> {
        M4bWriter::write(self, transcript, spec, clips, progress).await
    }

    async fn append_m4b(
        &self,
        transcript: TranscriptId,
        base: &M4bBase,
        spec: &M4bSpec,
        clips: &[MuxClip],
        progress: &dyn MuxProgress,
    ) -> Result<Option<String>, M4bWriterError> {
        M4bWriter::append(self, transcript, base, spec, clips, progress).await
    }
}

/// Owns an `Arc<dyn DynM4bWriter>` — see [`StoreHandle`] for why this
/// needs to be a local newtype.
#[derive(Clone)]
pub struct M4bWriterHandle(pub Arc<dyn DynM4bWriter>);

impl M4bWriter for M4bWriterHandle {
    async fn write(
        &self,
        transcript: TranscriptId,
        spec: &M4bSpec,
        clips: &[MuxClip],
        progress: &dyn MuxProgress,
    ) -> Result<Option<String>, M4bWriterError> {
        self.0.write_m4b(transcript, spec, clips, progress).await
    }

    async fn append(
        &self,
        transcript: TranscriptId,
        base: &M4bBase,
        spec: &M4bSpec,
        clips: &[MuxClip],
        progress: &dyn MuxProgress,
    ) -> Result<Option<String>, M4bWriterError> {
        self.0
            .append_m4b(transcript, base, spec, clips, progress)
            .await
    }
}

/// Shadow for `AudioProcessor`.
#[async_trait]
pub trait DynAudioProcessor: Send + Sync {
    async fn probe_clip(&self, clip: &str) -> Result<Vec<Finding>, AudioProcessorError>;
}

#[async_trait]
impl<T: AudioProcessor + Send + Sync> DynAudioProcessor for T {
    async fn probe_clip(&self, clip: &str) -> Result<Vec<Finding>, AudioProcessorError> {
        AudioProcessor::probe(self, clip).await
    }
}

/// Owns an `Arc<dyn DynAudioProcessor>` — see [`StoreHandle`] for why this
/// needs to be a local newtype.
#[derive(Clone)]
pub struct AudioProcessorHandle(pub Arc<dyn DynAudioProcessor>);

impl AudioProcessor for AudioProcessorHandle {
    async fn probe(&self, clip: &str) -> Result<Vec<Finding>, AudioProcessorError> {
        self.0.probe_clip(clip).await
    }
}

/// Shadow for `LibraryPublisher`.
#[async_trait]
pub trait DynLibraryPublisher: Send + Sync {
    async fn upload_to_library(
        &self,
        audio: &str,
        placement: &Placement,
    ) -> Result<String, LibraryPublisherError>;
    async fn download_from_library(&self, published: &str)
    -> Result<String, LibraryPublisherError>;
    async fn retrieve_from_library(
        &self,
        published: &str,
        destination: &str,
    ) -> Result<(), LibraryPublisherError>;
    async fn remove_from_library(&self, published: &str) -> Result<(), LibraryPublisherError>;
    async fn discard_audio(&self, audio: &str) -> Result<(), LibraryPublisherError>;
    async fn library_presence(
        &self,
        published: &[String],
    ) -> Result<Vec<bool>, LibraryPublisherError>;
    async fn moved_in_library(&self, old: &str, new: &str) -> Result<(), LibraryPublisherError>;
}

#[async_trait]
impl<T: LibraryPublisher + Send + Sync> DynLibraryPublisher for T {
    async fn upload_to_library(
        &self,
        audio: &str,
        placement: &Placement,
    ) -> Result<String, LibraryPublisherError> {
        LibraryPublisher::upload(self, audio, placement).await
    }

    async fn download_from_library(
        &self,
        published: &str,
    ) -> Result<String, LibraryPublisherError> {
        LibraryPublisher::download(self, published).await
    }

    async fn retrieve_from_library(
        &self,
        published: &str,
        destination: &str,
    ) -> Result<(), LibraryPublisherError> {
        LibraryPublisher::retrieve(self, published, destination).await
    }

    async fn remove_from_library(&self, published: &str) -> Result<(), LibraryPublisherError> {
        LibraryPublisher::remove(self, published).await
    }

    async fn discard_audio(&self, audio: &str) -> Result<(), LibraryPublisherError> {
        LibraryPublisher::discard(self, audio).await
    }

    async fn library_presence(
        &self,
        published: &[String],
    ) -> Result<Vec<bool>, LibraryPublisherError> {
        LibraryPublisher::present(self, published).await
    }

    async fn moved_in_library(&self, old: &str, new: &str) -> Result<(), LibraryPublisherError> {
        LibraryPublisher::moved(self, old, new).await
    }
}

/// Owns an `Arc<dyn DynLibraryPublisher>` — see [`StoreHandle`] for why this
/// needs to be a local newtype.
#[derive(Clone)]
pub struct LibraryPublisherHandle(pub Arc<dyn DynLibraryPublisher>);

impl LibraryPublisher for LibraryPublisherHandle {
    async fn upload(
        &self,
        audio: &str,
        placement: &Placement,
    ) -> Result<String, LibraryPublisherError> {
        self.0.upload_to_library(audio, placement).await
    }

    async fn download(&self, published: &str) -> Result<String, LibraryPublisherError> {
        self.0.download_from_library(published).await
    }

    async fn retrieve(
        &self,
        published: &str,
        destination: &str,
    ) -> Result<(), LibraryPublisherError> {
        self.0.retrieve_from_library(published, destination).await
    }

    async fn remove(&self, published: &str) -> Result<(), LibraryPublisherError> {
        self.0.remove_from_library(published).await
    }

    async fn discard(&self, audio: &str) -> Result<(), LibraryPublisherError> {
        self.0.discard_audio(audio).await
    }

    async fn present(&self, published: &[String]) -> Result<Vec<bool>, LibraryPublisherError> {
        self.0.library_presence(published).await
    }

    async fn moved(&self, old: &str, new: &str) -> Result<(), LibraryPublisherError> {
        self.0.moved_in_library(old, new).await
    }
}

/// Shadow for `LibraryCatalog`.
#[async_trait]
pub trait DynLibraryCatalog: Send + Sync {
    async fn list_ebooks_without_audio(&self) -> Result<Vec<LibraryEbook>, LibraryCatalogError>;
    async fn fetch_library_ebook(
        &self,
        item: &str,
        destination: &str,
    ) -> Result<(), LibraryCatalogError>;
}

#[async_trait]
impl<T: LibraryCatalog + Send + Sync> DynLibraryCatalog for T {
    async fn list_ebooks_without_audio(&self) -> Result<Vec<LibraryEbook>, LibraryCatalogError> {
        LibraryCatalog::ebooks_without_audio(self).await
    }

    async fn fetch_library_ebook(
        &self,
        item: &str,
        destination: &str,
    ) -> Result<(), LibraryCatalogError> {
        LibraryCatalog::fetch_ebook(self, item, destination).await
    }
}

/// Owns an `Arc<dyn DynLibraryCatalog>` — see [`StoreHandle`] for why this
/// needs to be a local newtype.
#[derive(Clone)]
pub struct LibraryCatalogHandle(pub Arc<dyn DynLibraryCatalog>);

impl LibraryCatalog for LibraryCatalogHandle {
    async fn ebooks_without_audio(&self) -> Result<Vec<LibraryEbook>, LibraryCatalogError> {
        self.0.list_ebooks_without_audio().await
    }

    async fn fetch_ebook(&self, item: &str, destination: &str) -> Result<(), LibraryCatalogError> {
        self.0.fetch_library_ebook(item, destination).await
    }
}

/// Shadow for `VoiceSampleStore`.
#[async_trait]
pub trait DynVoiceSampleStore: Send + Sync {
    async fn get_sample(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> Result<Option<String>, VoiceSampleStoreError>;
    async fn reserve_sample(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> Result<String, VoiceSampleStoreError>;
}

#[async_trait]
impl<T: VoiceSampleStore + Send + Sync> DynVoiceSampleStore for T {
    async fn get_sample(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> Result<Option<String>, VoiceSampleStoreError> {
        VoiceSampleStore::get(self, engine, voice).await
    }

    async fn reserve_sample(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> Result<String, VoiceSampleStoreError> {
        VoiceSampleStore::reserve(self, engine, voice).await
    }
}

/// Owns an `Arc<dyn DynVoiceSampleStore>` — see [`StoreHandle`] for why
/// this needs to be a local newtype.
#[derive(Clone)]
pub struct VoiceSampleStoreHandle(pub Arc<dyn DynVoiceSampleStore>);

impl VoiceSampleStore for VoiceSampleStoreHandle {
    async fn get(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> Result<Option<String>, VoiceSampleStoreError> {
        self.0.get_sample(engine, voice).await
    }

    async fn reserve(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> Result<String, VoiceSampleStoreError> {
        self.0.reserve_sample(engine, voice).await
    }
}

/// Shadow for `BookExtractor`.
#[async_trait]
pub trait DynBookExtractor: Send + Sync {
    async fn extract_book(
        &self,
        source: &ExtractionSource,
    ) -> Result<ExtractedBook, BookExtractorError>;
}

#[async_trait]
impl<T: BookExtractor + Send + Sync> DynBookExtractor for T {
    async fn extract_book(
        &self,
        source: &ExtractionSource,
    ) -> Result<ExtractedBook, BookExtractorError> {
        BookExtractor::extract(self, source).await
    }
}

/// Owns an `Arc<dyn DynBookExtractor>` — see [`StoreHandle`] for why this
/// needs to be a local newtype.
#[derive(Clone)]
pub struct BookExtractorHandle(pub Arc<dyn DynBookExtractor>);

impl BookExtractor for BookExtractorHandle {
    async fn extract(
        &self,
        source: &ExtractionSource,
    ) -> Result<ExtractedBook, BookExtractorError> {
        self.0.extract_book(source).await
    }
}

/// Shadow for `SpeakerDetector`.
#[async_trait]
pub trait DynSpeakerDetector: Send + Sync {
    async fn detect_speakers(
        &self,
        book: &Book,
    ) -> Result<DetectedAttribution, SpeakerDetectorError>;
}

#[async_trait]
impl<T: SpeakerDetector + Send + Sync> DynSpeakerDetector for T {
    async fn detect_speakers(
        &self,
        book: &Book,
    ) -> Result<DetectedAttribution, SpeakerDetectorError> {
        SpeakerDetector::detect(self, book).await
    }
}

/// Owns an `Arc<dyn DynSpeakerDetector>` — see [`StoreHandle`] for why this
/// needs to be a local newtype.
#[derive(Clone)]
pub struct SpeakerDetectorHandle(pub Arc<dyn DynSpeakerDetector>);

impl SpeakerDetector for SpeakerDetectorHandle {
    async fn detect(&self, book: &Book) -> Result<DetectedAttribution, SpeakerDetectorError> {
        self.0.detect_speakers(book).await
    }
}
