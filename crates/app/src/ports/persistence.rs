//! Repository ports: `Book`, `Series`, `Speaker`, `Attribution`, `Casting`,
//! `PronunciationDict`, `Transcript`, `FinalizedAudio`, `Analysis`. One
//! trait per entity, grown method-by-method as the use case that needs each
//! method is built.

use std::{future::Future, num::NonZeroU32};

use domain::{
    analysis::Analysis,
    attribution::Attribution,
    book::{Book, BookSource},
    casting::Casting,
    finalized_audio::FinalizedAudio,
    ids::{BookId, DictId, EngineId, SeriesId, SpeakerId, TranscriptId},
    pronunciation::PronunciationDict,
    publication::{LibraryEntry, LibraryLink},
    review::Review,
    series::Series,
    speaker::Speaker,
    transcript::Transcript,
};

/// An opaque failure from a [`SpeakerRepository`]'s backing store. Not-found
/// is modeled by [`SpeakerRepository::get`] returning `Ok(None)`, not this
/// type — a missing row isn't a repository failure, it's a question with a
/// `None` answer; callers decide whether that's an error for their use case.
#[derive(Debug, thiserror::Error)]
#[error("speaker repository error: {0}")]
pub struct SpeakerRepositoryError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Persists and retrieves [`Speaker`]s.
///
/// Methods are declared `-> impl Future<...> + Send` rather than `async fn`:
/// native `async fn` in a public trait can't express that the returned
/// future is `Send`, which the worker pool (`adapter-worker`, spawning jobs
/// onto `tokio` tasks) needs. See `docs/architecture.md`'s Decisions.
pub trait SpeakerRepository {
    /// Creates or updates `speaker`, keyed by [`Speaker::id`].
    ///
    /// # Errors
    /// [`SpeakerRepositoryError`] if the backing store fails.
    fn save(
        &self,
        speaker: &Speaker,
    ) -> impl Future<Output = Result<(), SpeakerRepositoryError>> + Send;

    /// Returns the speaker with `id`, or `None` if there isn't one.
    ///
    /// # Errors
    /// [`SpeakerRepositoryError`] if the backing store fails.
    fn get(
        &self,
        id: SpeakerId,
    ) -> impl Future<Output = Result<Option<Speaker>, SpeakerRepositoryError>> + Send;

    /// Returns every known speaker.
    ///
    /// # Errors
    /// [`SpeakerRepositoryError`] if the backing store fails.
    fn list(&self) -> impl Future<Output = Result<Vec<Speaker>, SpeakerRepositoryError>> + Send;

    /// Removes the speaker with `id`, if one exists. A no-op if it doesn't.
    ///
    /// # Errors
    /// [`SpeakerRepositoryError`] if the backing store fails.
    fn delete(
        &self,
        id: SpeakerId,
    ) -> impl Future<Output = Result<(), SpeakerRepositoryError>> + Send;
}

// Lets a use case hold `R: SpeakerRepository` by value while callers pass a
// shared `&SomeConcreteRepository` — see the matching impl in `system.rs`.
// Requires `T: Sync` so `&T` itself is `Send` (needed for the returned
// futures, which hold `self: &&T` while awaiting `T`'s own future).
impl<T: SpeakerRepository + Sync> SpeakerRepository for &T {
    fn save(
        &self,
        speaker: &Speaker,
    ) -> impl Future<Output = Result<(), SpeakerRepositoryError>> + Send {
        (**self).save(speaker)
    }

    fn get(
        &self,
        id: SpeakerId,
    ) -> impl Future<Output = Result<Option<Speaker>, SpeakerRepositoryError>> + Send {
        (**self).get(id)
    }

    fn list(&self) -> impl Future<Output = Result<Vec<Speaker>, SpeakerRepositoryError>> + Send {
        (**self).list()
    }

    fn delete(
        &self,
        id: SpeakerId,
    ) -> impl Future<Output = Result<(), SpeakerRepositoryError>> + Send {
        (**self).delete(id)
    }
}

/// Which slice of a listing to return: page `number` (1-based) of `size`
/// items each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRequest {
    /// The page, counting from 1.
    pub number: NonZeroU32,
    /// How many items a page holds.
    pub size: NonZeroU32,
}

impl PageRequest {
    /// How many items precede this page.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::num::NonZeroU32;
    /// use app::ports::persistence::PageRequest;
    ///
    /// let third = PageRequest {
    ///     number: NonZeroU32::new(3).unwrap(),
    ///     size: NonZeroU32::new(50).unwrap(),
    /// };
    /// assert_eq!(third.offset(), 100);
    /// ```
    #[must_use]
    pub const fn offset(self) -> u64 {
        (self.number.get() as u64 - 1) * self.size.get() as u64
    }
}

/// One page of a listing, and how many items the whole listing holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<T> {
    /// This page's items, in the listing's order. Empty past the last page.
    pub items: Vec<T>,
    /// The number of items across every page.
    pub total: u64,
}

/// A book as a listing shows it: who it is, how big it is, and what the
/// pipeline has done for it. Holds facts, not a computed "stage"; how to
/// summarize them is the caller's presentation choice. Carries no chapter
/// text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookOverview {
    /// [`Book::id`].
    pub id: BookId,
    /// [`Book::title`].
    pub title: String,
    /// [`Book::author`].
    pub author: String,
    /// [`Book::source`].
    pub source: BookSource,
    /// [`Book::tags`].
    pub tags: Vec<String>,
    /// How many chapters the book has.
    pub chapters: u64,
    /// [`Book::word_count`], as recorded when the book was saved.
    pub words: u64,
    /// Whether `ExtractSpeakers` has stored an attribution for it.
    pub speakers_detected: bool,
    /// Every transcript generated for it, in no particular order.
    pub transcripts: Vec<TranscriptOverview>,
    /// Whether narration is waiting or under way for it: an unfinished
    /// `GenerateAudiobook` or `ExtendTranscript` job.
    pub narration_job: Option<NarrationJob>,
    /// What the app recorded about the book's audio being in the audiobook
    /// library, if anything. A claim, not a fact: the library confirms it.
    pub library_claim: Option<LibraryClaim>,
    /// The library work this book is linked to
    /// ([`LibraryLink::work`]), if any.
    pub library_work: Option<String>,
}

/// Where a book's unfinished narration job stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NarrationJob {
    /// Waiting its turn.
    Queued,
    /// Running now (even if another is queued behind it).
    Running,
}

/// What the app recorded about a book's audio being in the library.
/// A claim, not a fact: see `LibraryStanding`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryClaim {
    /// The transcript recorded as being in the library.
    pub transcript: TranscriptId,
    /// The recorded library handle (`LibraryEntry::handle`).
    pub handle: String,
}

/// One transcript in a [`BookOverview`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranscriptOverview {
    /// The transcript, without its segments.
    pub summary: TranscriptSummary,
    /// The transcript revision its m4b was written at, if it has one. The
    /// m4b is current when this equals `summary.revision`.
    pub m4b_revision: Option<u64>,
    /// When the transcript was first saved (when it was generated), in
    /// milliseconds since the Unix epoch, as the store recorded it. `None`
    /// for a transcript saved before the store recorded this.
    pub created_ms: Option<u64>,
}

/// An opaque failure from a [`BookOverviews`]' backing store.
#[derive(Debug, thiserror::Error)]
#[error("book overviews error: {0}")]
pub struct BookOverviewsError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// The read side of the books listing: [`BookOverview`]s by page.
///
/// A port of its own, not a use case composed from the repositories,
/// because the cost of a page must not depend on the size of the library or
/// of any book: an implementation answers from what it recorded when each
/// book, transcript, attribution, finished audio and library record was
/// saved, and never loads a chapter body or a transcript's segments.
pub trait BookOverviews {
    /// Returns `page` of every known book's overview, ordered by title
    /// (ignoring case), then id, so pages are stable.
    ///
    /// # Errors
    /// [`BookOverviewsError`] if the backing store fails.
    fn list(
        &self,
        page: PageRequest,
    ) -> impl Future<Output = Result<Page<BookOverview>, BookOverviewsError>> + Send;
}

impl<T: BookOverviews + Sync> BookOverviews for &T {
    fn list(
        &self,
        page: PageRequest,
    ) -> impl Future<Output = Result<Page<BookOverview>, BookOverviewsError>> + Send {
        (**self).list(page)
    }
}

/// An opaque failure from a [`BookRepository`]'s backing store.
#[derive(Debug, thiserror::Error)]
#[error("book repository error: {0}")]
pub struct BookRepositoryError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Persists and retrieves already-extracted [`Book`]s.
pub trait BookRepository {
    /// Creates or updates `book`, keyed by [`Book::id`].
    ///
    /// # Errors
    /// [`BookRepositoryError`] if the backing store fails.
    fn save(&self, book: &Book) -> impl Future<Output = Result<(), BookRepositoryError>> + Send;

    /// Returns the book with `id`, or `None` if there isn't one.
    ///
    /// # Errors
    /// [`BookRepositoryError`] if the backing store fails.
    fn get(
        &self,
        id: BookId,
    ) -> impl Future<Output = Result<Option<Book>, BookRepositoryError>> + Send;

    /// Returns every known book.
    ///
    /// # Errors
    /// [`BookRepositoryError`] if the backing store fails.
    fn list(&self) -> impl Future<Output = Result<Vec<Book>, BookRepositoryError>> + Send;
}

impl<T: BookRepository + Sync> BookRepository for &T {
    fn save(&self, book: &Book) -> impl Future<Output = Result<(), BookRepositoryError>> + Send {
        (**self).save(book)
    }

    fn get(
        &self,
        id: BookId,
    ) -> impl Future<Output = Result<Option<Book>, BookRepositoryError>> + Send {
        (**self).get(id)
    }

    fn list(&self) -> impl Future<Output = Result<Vec<Book>, BookRepositoryError>> + Send {
        (**self).list()
    }
}

/// An opaque failure from a [`SeriesRepository`]'s backing store.
#[derive(Debug, thiserror::Error)]
#[error("series repository error: {0}")]
pub struct SeriesRepositoryError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Persists and retrieves [`Series`].
pub trait SeriesRepository {
    /// Creates or updates `series`, keyed by [`Series::id`].
    ///
    /// # Errors
    /// [`SeriesRepositoryError`] if the backing store fails.
    fn save(
        &self,
        series: &Series,
    ) -> impl Future<Output = Result<(), SeriesRepositoryError>> + Send;

    /// Returns the series with `id`, or `None` if there isn't one.
    ///
    /// # Errors
    /// [`SeriesRepositoryError`] if the backing store fails.
    fn get(
        &self,
        id: SeriesId,
    ) -> impl Future<Output = Result<Option<Series>, SeriesRepositoryError>> + Send;

    /// Returns every known series.
    ///
    /// # Errors
    /// [`SeriesRepositoryError`] if the backing store fails.
    fn list(&self) -> impl Future<Output = Result<Vec<Series>, SeriesRepositoryError>> + Send;

    /// Removes the series with `id`, if one exists. A no-op if it doesn't.
    ///
    /// # Errors
    /// [`SeriesRepositoryError`] if the backing store fails.
    fn delete(
        &self,
        id: SeriesId,
    ) -> impl Future<Output = Result<(), SeriesRepositoryError>> + Send;
}

impl<T: SeriesRepository + Sync> SeriesRepository for &T {
    fn save(
        &self,
        series: &Series,
    ) -> impl Future<Output = Result<(), SeriesRepositoryError>> + Send {
        (**self).save(series)
    }

    fn get(
        &self,
        id: SeriesId,
    ) -> impl Future<Output = Result<Option<Series>, SeriesRepositoryError>> + Send {
        (**self).get(id)
    }

    fn list(&self) -> impl Future<Output = Result<Vec<Series>, SeriesRepositoryError>> + Send {
        (**self).list()
    }

    fn delete(
        &self,
        id: SeriesId,
    ) -> impl Future<Output = Result<(), SeriesRepositoryError>> + Send {
        (**self).delete(id)
    }
}

/// An opaque failure from a [`PronunciationDictRepository`]'s backing store.
#[derive(Debug, thiserror::Error)]
#[error("pronunciation dict repository error: {0}")]
pub struct PronunciationDictRepositoryError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Persists and retrieves [`PronunciationDict`]s.
pub trait PronunciationDictRepository {
    /// Creates or updates `dict`, keyed by [`PronunciationDict::id`].
    ///
    /// # Errors
    /// [`PronunciationDictRepositoryError`] if the backing store fails.
    fn save(
        &self,
        dict: &PronunciationDict,
    ) -> impl Future<Output = Result<(), PronunciationDictRepositoryError>> + Send;

    /// Returns the dict with `id`, or `None` if there isn't one.
    ///
    /// # Errors
    /// [`PronunciationDictRepositoryError`] if the backing store fails.
    fn get(
        &self,
        id: DictId,
    ) -> impl Future<Output = Result<Option<PronunciationDict>, PronunciationDictRepositoryError>> + Send;

    /// Returns every known dict.
    ///
    /// # Errors
    /// [`PronunciationDictRepositoryError`] if the backing store fails.
    fn list(
        &self,
    ) -> impl Future<Output = Result<Vec<PronunciationDict>, PronunciationDictRepositoryError>> + Send;

    /// Removes the dict with `id`, if one exists. A no-op if it doesn't.
    ///
    /// # Errors
    /// [`PronunciationDictRepositoryError`] if the backing store fails.
    fn delete(
        &self,
        id: DictId,
    ) -> impl Future<Output = Result<(), PronunciationDictRepositoryError>> + Send;
}

impl<T: PronunciationDictRepository + Sync> PronunciationDictRepository for &T {
    fn save(
        &self,
        dict: &PronunciationDict,
    ) -> impl Future<Output = Result<(), PronunciationDictRepositoryError>> + Send {
        (**self).save(dict)
    }

    fn get(
        &self,
        id: DictId,
    ) -> impl Future<Output = Result<Option<PronunciationDict>, PronunciationDictRepositoryError>> + Send
    {
        (**self).get(id)
    }

    fn list(
        &self,
    ) -> impl Future<Output = Result<Vec<PronunciationDict>, PronunciationDictRepositoryError>> + Send
    {
        (**self).list()
    }

    fn delete(
        &self,
        id: DictId,
    ) -> impl Future<Output = Result<(), PronunciationDictRepositoryError>> + Send {
        (**self).delete(id)
    }
}

/// An opaque failure from a [`CastingRepository`]'s backing store.
#[derive(Debug, thiserror::Error)]
#[error("casting repository error: {0}")]
pub struct CastingRepositoryError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Persists and retrieves per-engine [`Casting`]s.
///
/// No `list`/`delete` yet — nothing in the backlog needs them (an engine's
/// casting is addressed directly by [`EngineId`], and nothing deletes one).
pub trait CastingRepository {
    /// Creates or updates `casting`, keyed by [`Casting::engine`].
    ///
    /// # Errors
    /// [`CastingRepositoryError`] if the backing store fails.
    fn save(
        &self,
        casting: &Casting,
    ) -> impl Future<Output = Result<(), CastingRepositoryError>> + Send;

    /// Returns the casting for `engine`, or `None` if nothing has been
    /// assigned for it yet.
    ///
    /// # Errors
    /// [`CastingRepositoryError`] if the backing store fails.
    fn get(
        &self,
        engine: EngineId,
    ) -> impl Future<Output = Result<Option<Casting>, CastingRepositoryError>> + Send;

    /// Applies [`Casting::reassign`] across *every* engine's casting, for
    /// speakers being merged (see `MergeSpeakers`). A single bulk operation
    /// rather than fetch-mutate-save per engine, since the caller has no way
    /// to enumerate known engines itself (no `EngineRegistry` dependency
    /// needed here) and a real backing store can do this as one query.
    ///
    /// # Errors
    /// [`CastingRepositoryError`] if the backing store fails.
    fn reassign(
        &self,
        old: SpeakerId,
        new: SpeakerId,
    ) -> impl Future<Output = Result<(), CastingRepositoryError>> + Send;
}

impl<T: CastingRepository + Sync> CastingRepository for &T {
    fn save(
        &self,
        casting: &Casting,
    ) -> impl Future<Output = Result<(), CastingRepositoryError>> + Send {
        (**self).save(casting)
    }

    fn get(
        &self,
        engine: EngineId,
    ) -> impl Future<Output = Result<Option<Casting>, CastingRepositoryError>> + Send {
        (**self).get(engine)
    }

    fn reassign(
        &self,
        old: SpeakerId,
        new: SpeakerId,
    ) -> impl Future<Output = Result<(), CastingRepositoryError>> + Send {
        (**self).reassign(old, new)
    }
}

/// An opaque failure from a [`TranscriptRepository`]'s backing store.
#[derive(Debug, thiserror::Error)]
#[error("transcript repository error: {0}")]
pub struct TranscriptRepositoryError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Persists and retrieves rendered [`Transcript`]s.
///
/// `save` is only called by `GenerateAudiobook`, once every segment has
/// rendered — `RegenerateSegments`/`CleanSegments` (not yet built) will reuse
/// it to persist a transcript after `Transcript::replace_render`.
pub trait TranscriptRepository {
    /// Creates or updates `transcript`, keyed by [`Transcript::id`].
    ///
    /// # Errors
    /// [`TranscriptRepositoryError`] if the backing store fails.
    fn save(
        &self,
        transcript: &Transcript,
    ) -> impl Future<Output = Result<(), TranscriptRepositoryError>> + Send;

    /// Returns the transcript with `id`, or `None` if there isn't one.
    ///
    /// # Errors
    /// [`TranscriptRepositoryError`] if the backing store fails.
    fn get(
        &self,
        id: TranscriptId,
    ) -> impl Future<Output = Result<Option<Transcript>, TranscriptRepositoryError>> + Send;

    /// Returns every transcript for `book`, in no particular order. A book
    /// can have more than one — e.g. regenerated later with a different
    /// engine — so this is a collection, not an `Option`; an empty `Vec`
    /// means `book` has never been generated.
    ///
    /// # Errors
    /// [`TranscriptRepositoryError`] if the backing store fails.
    fn find_by_book(
        &self,
        book: BookId,
    ) -> impl Future<Output = Result<Vec<Transcript>, TranscriptRepositoryError>> + Send;

    /// Returns a [`TranscriptSummary`] of every stored transcript, in no
    /// particular order. A transcript of a long book holds thousands of
    /// segments, so a listing that only needs to know which transcripts exist
    /// (the books page) asks for this rather than every full [`Transcript`].
    ///
    /// # Errors
    /// [`TranscriptRepositoryError`] if the backing store fails.
    fn list_summaries(
        &self,
    ) -> impl Future<Output = Result<Vec<TranscriptSummary>, TranscriptRepositoryError>> + Send;

    /// Removes the transcript with `id`, if one exists. A no-op if it
    /// doesn't — deleting something already gone isn't a failure.
    ///
    /// # Errors
    /// [`TranscriptRepositoryError`] if the backing store fails.
    fn delete(
        &self,
        id: TranscriptId,
    ) -> impl Future<Output = Result<(), TranscriptRepositoryError>> + Send;
}

/// A stored [`Transcript`]'s identity and edit state, without its segments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranscriptSummary {
    /// [`Transcript::id`].
    pub id: TranscriptId,
    /// [`Transcript::book`].
    pub book: BookId,
    /// [`Transcript::revision`].
    pub revision: u64,
    /// [`Transcript::is_finalized`].
    pub finalized: bool,
}

impl From<&Transcript> for TranscriptSummary {
    fn from(transcript: &Transcript) -> Self {
        Self {
            id: transcript.id(),
            book: transcript.book(),
            revision: transcript.revision(),
            finalized: transcript.is_finalized(),
        }
    }
}

impl<T: TranscriptRepository + Sync> TranscriptRepository for &T {
    fn save(
        &self,
        transcript: &Transcript,
    ) -> impl Future<Output = Result<(), TranscriptRepositoryError>> + Send {
        (**self).save(transcript)
    }

    fn get(
        &self,
        id: TranscriptId,
    ) -> impl Future<Output = Result<Option<Transcript>, TranscriptRepositoryError>> + Send {
        (**self).get(id)
    }

    fn find_by_book(
        &self,
        book: BookId,
    ) -> impl Future<Output = Result<Vec<Transcript>, TranscriptRepositoryError>> + Send {
        (**self).find_by_book(book)
    }

    fn list_summaries(
        &self,
    ) -> impl Future<Output = Result<Vec<TranscriptSummary>, TranscriptRepositoryError>> + Send
    {
        (**self).list_summaries()
    }

    fn delete(
        &self,
        id: TranscriptId,
    ) -> impl Future<Output = Result<(), TranscriptRepositoryError>> + Send {
        (**self).delete(id)
    }
}

/// An opaque failure from an [`AnalysisRepository`]'s backing store.
#[derive(Debug, thiserror::Error)]
#[error("analysis repository error: {0}")]
pub struct AnalysisRepositoryError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Persists and retrieves [`Analysis`]es, keyed by the transcript they're
/// about. A dedicated repository rather than folded into
/// `TranscriptRepository` — see `docs/architecture.md`'s Decisions.
pub trait AnalysisRepository {
    /// Creates or updates `analysis`, keyed by [`Analysis::transcript`].
    ///
    /// # Errors
    /// [`AnalysisRepositoryError`] if the backing store fails.
    fn save(
        &self,
        analysis: &Analysis,
    ) -> impl Future<Output = Result<(), AnalysisRepositoryError>> + Send;

    /// Returns the analysis for `transcript`, or `None` if it's never been
    /// analyzed.
    ///
    /// # Errors
    /// [`AnalysisRepositoryError`] if the backing store fails.
    fn get(
        &self,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<Option<Analysis>, AnalysisRepositoryError>> + Send;

    /// Removes the analysis for `transcript`, if one exists. A no-op if it
    /// doesn't.
    ///
    /// # Errors
    /// [`AnalysisRepositoryError`] if the backing store fails.
    fn delete(
        &self,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<(), AnalysisRepositoryError>> + Send;
}

impl<T: AnalysisRepository + Sync> AnalysisRepository for &T {
    fn save(
        &self,
        analysis: &Analysis,
    ) -> impl Future<Output = Result<(), AnalysisRepositoryError>> + Send {
        (**self).save(analysis)
    }

    fn get(
        &self,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<Option<Analysis>, AnalysisRepositoryError>> + Send {
        (**self).get(transcript)
    }

    fn delete(
        &self,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<(), AnalysisRepositoryError>> + Send {
        (**self).delete(transcript)
    }
}

/// An opaque failure from a [`FinalizedAudioRepository`]'s backing store.
#[derive(Debug, thiserror::Error)]
#[error("finalized audio repository error: {0}")]
pub struct FinalizedAudioRepositoryError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Reads [`FinalizedAudio`], keyed by the transcript it's built from.
///
pub trait FinalizedAudioRepository {
    /// Creates or updates `audio`, keyed by [`FinalizedAudio::transcript`].
    ///
    /// # Errors
    /// [`FinalizedAudioRepositoryError`] if the backing store fails.
    fn save(
        &self,
        audio: &FinalizedAudio,
    ) -> impl Future<Output = Result<(), FinalizedAudioRepositoryError>> + Send;

    /// Returns the finalized audio for `transcript`, or `None` if it's
    /// never been finalized.
    ///
    /// # Errors
    /// [`FinalizedAudioRepositoryError`] if the backing store fails.
    fn get(
        &self,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<Option<FinalizedAudio>, FinalizedAudioRepositoryError>> + Send;

    /// Removes the finalized audio for `transcript`, if any exists. A no-op
    /// if it doesn't.
    ///
    /// # Errors
    /// [`FinalizedAudioRepositoryError`] if the backing store fails.
    fn delete(
        &self,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<(), FinalizedAudioRepositoryError>> + Send;
}

impl<T: FinalizedAudioRepository + Sync> FinalizedAudioRepository for &T {
    fn save(
        &self,
        audio: &FinalizedAudio,
    ) -> impl Future<Output = Result<(), FinalizedAudioRepositoryError>> + Send {
        (**self).save(audio)
    }

    fn get(
        &self,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<Option<FinalizedAudio>, FinalizedAudioRepositoryError>> + Send
    {
        (**self).get(transcript)
    }

    fn delete(
        &self,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<(), FinalizedAudioRepositoryError>> + Send {
        (**self).delete(transcript)
    }
}

/// An opaque failure from a [`LibraryEntryRepository`]'s backing store.
#[derive(Debug, thiserror::Error)]
#[error("library entry repository error: {0}")]
pub struct LibraryEntryRepositoryError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Persists what ties a book to the audiobook library, each keyed by book:
/// its [`LibraryEntry`] (which transcript's audio is there) and its
/// [`LibraryLink`] (which library work the book is). Saving replaces the
/// book's previous record of that kind. One trait for both because every
/// reader of one needs the other, and they share a store.
pub trait LibraryEntryRepository {
    /// Creates or updates `link`, keyed by [`LibraryLink::book`].
    ///
    /// # Errors
    /// [`LibraryEntryRepositoryError`] if the backing store fails.
    fn save_link(
        &self,
        link: &LibraryLink,
    ) -> impl Future<Output = Result<(), LibraryEntryRepositoryError>> + Send;

    /// Returns the link for `book`, or `None` if it isn't linked to a
    /// library work.
    ///
    /// # Errors
    /// [`LibraryEntryRepositoryError`] if the backing store fails.
    fn get_link(
        &self,
        book: BookId,
    ) -> impl Future<Output = Result<Option<LibraryLink>, LibraryEntryRepositoryError>> + Send;

    /// Returns every link, in no particular order.
    ///
    /// # Errors
    /// [`LibraryEntryRepositoryError`] if the backing store fails.
    fn list_links(
        &self,
    ) -> impl Future<Output = Result<Vec<LibraryLink>, LibraryEntryRepositoryError>> + Send;

    /// Creates or updates `entry`, keyed by [`LibraryEntry::book`].
    ///
    /// # Errors
    /// [`LibraryEntryRepositoryError`] if the backing store fails.
    fn save(
        &self,
        entry: &LibraryEntry,
    ) -> impl Future<Output = Result<(), LibraryEntryRepositoryError>> + Send;

    /// Returns the entry for `book`, or `None` if none of its transcripts
    /// is in the library.
    ///
    /// # Errors
    /// [`LibraryEntryRepositoryError`] if the backing store fails.
    fn get(
        &self,
        book: BookId,
    ) -> impl Future<Output = Result<Option<LibraryEntry>, LibraryEntryRepositoryError>> + Send;

    /// Removes the entry for `book`. A no-op if it has none.
    ///
    /// # Errors
    /// [`LibraryEntryRepositoryError`] if the backing store fails.
    fn delete(
        &self,
        book: BookId,
    ) -> impl Future<Output = Result<(), LibraryEntryRepositoryError>> + Send;
}

impl<T: LibraryEntryRepository + Sync> LibraryEntryRepository for &T {
    fn save_link(
        &self,
        link: &LibraryLink,
    ) -> impl Future<Output = Result<(), LibraryEntryRepositoryError>> + Send {
        (**self).save_link(link)
    }

    fn get_link(
        &self,
        book: BookId,
    ) -> impl Future<Output = Result<Option<LibraryLink>, LibraryEntryRepositoryError>> + Send {
        (**self).get_link(book)
    }

    fn list_links(
        &self,
    ) -> impl Future<Output = Result<Vec<LibraryLink>, LibraryEntryRepositoryError>> + Send {
        (**self).list_links()
    }

    fn save(
        &self,
        entry: &LibraryEntry,
    ) -> impl Future<Output = Result<(), LibraryEntryRepositoryError>> + Send {
        (**self).save(entry)
    }

    fn get(
        &self,
        book: BookId,
    ) -> impl Future<Output = Result<Option<LibraryEntry>, LibraryEntryRepositoryError>> + Send
    {
        (**self).get(book)
    }

    fn delete(
        &self,
        book: BookId,
    ) -> impl Future<Output = Result<(), LibraryEntryRepositoryError>> + Send {
        (**self).delete(book)
    }
}

/// An opaque failure from an [`AttributionRepository`]'s backing store.
#[derive(Debug, thiserror::Error)]
#[error("attribution repository error: {0}")]
pub struct AttributionRepositoryError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Persists and retrieves [`Attribution`], keyed by the book it's about.
///
/// Unlike most repositories built so far, this one needs `save` from the
/// start: `ExtractSpeakers` both produces an `Attribution` and must persist
/// it in the same round, so there's no earlier read-only use case to defer
/// `save` past.
pub trait AttributionRepository {
    /// Creates or updates `attribution`, keyed by
    /// [`domain::attribution::Attribution::book`].
    ///
    /// # Errors
    /// [`AttributionRepositoryError`] if the backing store fails.
    fn save(
        &self,
        attribution: &Attribution,
    ) -> impl Future<Output = Result<(), AttributionRepositoryError>> + Send;

    /// Returns the attribution for `book`, or `None` if it's never been
    /// detected.
    ///
    /// # Errors
    /// [`AttributionRepositoryError`] if the backing store fails.
    fn get(
        &self,
        book: BookId,
    ) -> impl Future<Output = Result<Option<Attribution>, AttributionRepositoryError>> + Send;
}

impl<T: AttributionRepository + Sync> AttributionRepository for &T {
    fn save(
        &self,
        attribution: &Attribution,
    ) -> impl Future<Output = Result<(), AttributionRepositoryError>> + Send {
        (**self).save(attribution)
    }

    fn get(
        &self,
        book: BookId,
    ) -> impl Future<Output = Result<Option<Attribution>, AttributionRepositoryError>> + Send {
        (**self).get(book)
    }
}

/// An opaque failure from a [`ReviewRepository`]'s backing store.
#[derive(Debug, thiserror::Error)]
#[error("review repository error: {0}")]
pub struct ReviewRepositoryError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Persists and retrieves [`Review`], keyed by the transcript it's about.
///
/// Needs `save` from the start, like `AttributionRepository`: `SetReviewStatus`
/// both produces and persists a `Review` in the same round.
pub trait ReviewRepository {
    /// Creates or updates `review`, keyed by [`Review::transcript`].
    ///
    /// # Errors
    /// [`ReviewRepositoryError`] if the backing store fails.
    fn save(
        &self,
        review: &Review,
    ) -> impl Future<Output = Result<(), ReviewRepositoryError>> + Send;

    /// Returns the review for `transcript`, or `None` if nothing has been
    /// reviewed yet.
    ///
    /// # Errors
    /// [`ReviewRepositoryError`] if the backing store fails.
    fn get(
        &self,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<Option<Review>, ReviewRepositoryError>> + Send;

    /// Removes the review for `transcript`, if one exists. A no-op if it
    /// doesn't.
    ///
    /// # Errors
    /// [`ReviewRepositoryError`] if the backing store fails.
    fn delete(
        &self,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<(), ReviewRepositoryError>> + Send;
}

impl<T: ReviewRepository + Sync> ReviewRepository for &T {
    fn save(
        &self,
        review: &Review,
    ) -> impl Future<Output = Result<(), ReviewRepositoryError>> + Send {
        (**self).save(review)
    }

    fn get(
        &self,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<Option<Review>, ReviewRepositoryError>> + Send {
        (**self).get(transcript)
    }

    fn delete(
        &self,
        transcript: TranscriptId,
    ) -> impl Future<Output = Result<(), ReviewRepositoryError>> + Send {
        (**self).delete(transcript)
    }
}
