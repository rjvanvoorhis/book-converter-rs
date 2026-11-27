//! `GetTranscript`, `GetClip`, `GetAnalysis`, `GetFinalizedAudio`,
//! `GetReviewStatus`, `SetReviewStatus`, `DeleteTranscript`. Round 6 of the
//! app-layer backlog (`Review` added afterward, alongside
//! `AnalyzeSegments`; `DeleteTranscript` added later still, for the web
//! UI's book page).

use domain::{
    analysis::Analysis,
    finalized_audio::FinalizedAudio,
    ids::{BookId, ClipRef, SegmentId, TranscriptId},
    publication::LibraryEntry,
    review::{Review, ReviewError, ReviewStatus},
    transcript::Transcript,
};

use crate::ports::{
    library::{LibraryPublisher, LibraryPublisherError},
    media::{ClipStore, ClipStoreError},
    persistence::{
        AnalysisRepository, AnalysisRepositoryError, FinalizedAudioRepository,
        FinalizedAudioRepositoryError, LibraryEntryRepository, LibraryEntryRepositoryError,
        ReviewRepository, ReviewRepositoryError, TranscriptRepository, TranscriptRepositoryError,
    },
};

/// Returns a single rendered [`Transcript`].
pub struct GetTranscript<R> {
    repo: R,
}

impl<R: TranscriptRepository> GetTranscript<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns the transcript with `id`, or `None` if there isn't one. Call
    /// [`Transcript::timeline`] on the result for each segment's computed
    /// start time.
    ///
    /// # Errors
    /// [`TranscriptRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::markup::Marks;
    /// use domain::duration::Millis;
    /// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use uuid::Uuid;
    /// use app::testing::InMemoryTranscriptRepository;
    /// use app::use_cases::audit::GetTranscript;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemoryTranscriptRepository::default();
    /// let id = TranscriptId::from_uuid(Uuid::nil());
    /// let segment = Segment {
    ///     id: SegmentId::new(0),
    ///     chapter: ChapterIdx::new(0),
    ///     speaker: SpeakerRef::Narrator,
    ///     text: "Hello, world!".to_owned(),
    ///     marks: Marks::none(),
    ///     spoken: None,
    ///     render: Rendered {
    ///         voice: VoiceId::parse("en-US-Jenny")?,
    ///         utterance: Utterance::plain("Hello, world!"),
    ///         clip: ClipRef::from_uuid(Uuid::nil()),
    ///         duration: Millis::new(1000),
    ///     },
    /// };
    /// repo.seed(Transcript::new(
    ///     id,
    ///     BookId::from_uuid(Uuid::nil()),
    ///     EngineId::parse("azure-tts")?,
    ///     vec![],
    ///     vec![segment],
    /// )?);
    ///
    /// let transcript = GetTranscript::new(&repo).run(id).await?.unwrap();
    /// assert_eq!(transcript.timeline().next().unwrap().start, Millis::ZERO);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        id: TranscriptId,
    ) -> Result<Option<Transcript>, TranscriptRepositoryError> {
        self.repo.get(id).await
    }
}

/// Returns every transcript generated for a given book — the lookup a
/// per-book UI needs to know "has this book been generated yet, and what's
/// its transcript id", since `domain::book::Book` doesn't reference its own
/// transcripts and a transcript's result link from the `GenerateAudiobook`
/// job that produced it isn't durable (see
/// `app::ports::persistence::TranscriptRepository::find_by_book`'s doc).
pub struct ListTranscriptsForBook<R> {
    repo: R,
}

impl<R: TranscriptRepository> ListTranscriptsForBook<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns every transcript for `book`, in no particular order.
    ///
    /// # Errors
    /// [`TranscriptRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::markup::Marks;
    /// use domain::duration::Millis;
    /// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use uuid::Uuid;
    /// use app::testing::InMemoryTranscriptRepository;
    /// use app::use_cases::audit::ListTranscriptsForBook;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let segment = Segment {
    ///     id: SegmentId::new(0),
    ///     chapter: ChapterIdx::new(0),
    ///     speaker: SpeakerRef::Narrator,
    ///     text: "Hello, world!".to_owned(),
    ///     marks: Marks::none(),
    ///     spoken: None,
    ///     render: Rendered {
    ///         voice: VoiceId::parse("en-US-Jenny")?,
    ///         utterance: Utterance::plain("Hello, world!"),
    ///         clip: ClipRef::from_uuid(Uuid::nil()),
    ///         duration: Millis::new(1000),
    ///     },
    /// };
    /// let wanted = BookId::from_uuid(Uuid::from_u128(1));
    /// let other = BookId::from_uuid(Uuid::from_u128(2));
    /// let repo = InMemoryTranscriptRepository::default();
    /// repo.seed(Transcript::new(
    ///     TranscriptId::from_uuid(Uuid::from_u128(10)),
    ///     wanted,
    ///     EngineId::parse("azure-tts")?,
    ///     vec![],
    ///     vec![segment.clone()],
    /// )?);
    /// repo.seed(Transcript::new(
    ///     TranscriptId::from_uuid(Uuid::from_u128(11)),
    ///     other,
    ///     EngineId::parse("azure-tts")?,
    ///     vec![],
    ///     vec![segment],
    /// )?);
    ///
    /// let found = ListTranscriptsForBook::new(&repo).run(wanted).await?;
    /// assert_eq!(found.len(), 1);
    /// assert_eq!(found[0].book(), wanted);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, book: BookId) -> Result<Vec<Transcript>, TranscriptRepositoryError> {
        self.repo.find_by_book(book).await
    }
}

/// Resolves a clip to wherever its audio lives.
pub struct GetClip<C> {
    store: C,
}

impl<C: ClipStore> GetClip<C> {
    /// Creates the use case over `store`.
    pub const fn new(store: C) -> Self {
        Self { store }
    }

    /// Returns `clip`'s handle, or `None` if no such clip exists.
    ///
    /// # Errors
    /// [`ClipStoreError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::ClipRef;
    /// use uuid::Uuid;
    /// use app::testing::InMemoryClipStore;
    /// use app::use_cases::audit::GetClip;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let store = InMemoryClipStore::default();
    /// let clip = ClipRef::from_uuid(Uuid::nil());
    /// store.seed(clip, "/clips/0.wav".to_owned());
    ///
    /// let handle = GetClip::new(&store).run(clip).await?;
    /// assert_eq!(handle.as_deref(), Some("/clips/0.wav"));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, clip: ClipRef) -> Result<Option<String>, ClipStoreError> {
        self.store.get(clip).await
    }
}

/// Returns a transcript's [`Analysis`], if it has one.
pub struct GetAnalysis<R> {
    repo: R,
}

impl<R: AnalysisRepository> GetAnalysis<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns the analysis for `transcript`, or `None` if it's never been
    /// analyzed. Check [`Analysis::is_stale_for`] against the current
    /// transcript before trusting a result that comes back.
    ///
    /// # Errors
    /// [`AnalysisRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::markup::Marks;
    /// use domain::analysis::{Analysis, Finding, IssueKind, SegmentAnalysis};
    /// use domain::duration::Millis;
    /// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use uuid::Uuid;
    /// use app::testing::InMemoryAnalysisRepository;
    /// use app::use_cases::audit::GetAnalysis;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let segment = Segment {
    ///     id: SegmentId::new(0),
    ///     chapter: ChapterIdx::new(0),
    ///     speaker: SpeakerRef::Narrator,
    ///     text: "Hello, world!".to_owned(),
    ///     marks: Marks::none(),
    ///     spoken: None,
    ///     render: Rendered {
    ///         voice: VoiceId::parse("en-US-Jenny")?,
    ///         utterance: Utterance::plain("Hello, world!"),
    ///         clip: ClipRef::from_uuid(Uuid::nil()),
    ///         duration: Millis::new(2000),
    ///     },
    /// };
    /// let transcript_id = TranscriptId::from_uuid(Uuid::nil());
    /// let transcript = Transcript::new(
    ///     transcript_id,
    ///     BookId::from_uuid(Uuid::nil()),
    ///     EngineId::parse("azure-tts")?,
    ///     vec![],
    ///     vec![segment],
    /// )?;
    ///
    /// let analysis = Analysis::new(&transcript, vec![SegmentAnalysis {
    ///     segment: SegmentId::new(0),
    ///     findings: vec![Finding { range: Millis::new(0)..Millis::new(500), kind: IssueKind::DeadAir }],
    /// }])?;
    ///
    /// let repo = InMemoryAnalysisRepository::default();
    /// repo.seed(analysis);
    ///
    /// let found = GetAnalysis::new(&repo).run(transcript_id).await?.unwrap();
    /// assert_eq!(found.flagged().len(), 1);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<Analysis>, AnalysisRepositoryError> {
        self.repo.get(transcript).await
    }
}

/// Returns a transcript's [`FinalizedAudio`], if it has any.
pub struct GetFinalizedAudio<R> {
    repo: R,
}

impl<R: FinalizedAudioRepository> GetFinalizedAudio<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns the finalized audio for `transcript`, or `None` if it's
    /// never been finalized. Check [`FinalizedAudio::is_stale_for`] against
    /// the current transcript before trusting a result that comes back.
    ///
    /// # Errors
    /// [`FinalizedAudioRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::markup::Marks;
    /// use domain::duration::Millis;
    /// use domain::finalized_audio::FinalizedAudio;
    /// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use uuid::Uuid;
    /// use app::testing::InMemoryFinalizedAudioRepository;
    /// use app::use_cases::audit::GetFinalizedAudio;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let segment = Segment {
    ///     id: SegmentId::new(0),
    ///     chapter: ChapterIdx::new(0),
    ///     speaker: SpeakerRef::Narrator,
    ///     text: "Hello, world!".to_owned(),
    ///     marks: Marks::none(),
    ///     spoken: None,
    ///     render: Rendered {
    ///         voice: VoiceId::parse("en-US-Jenny")?,
    ///         utterance: Utterance::plain("Hello, world!"),
    ///         clip: ClipRef::from_uuid(Uuid::nil()),
    ///         duration: Millis::new(1000),
    ///     },
    /// };
    /// let transcript_id = TranscriptId::from_uuid(Uuid::nil());
    /// let transcript = Transcript::new(
    ///     transcript_id,
    ///     BookId::from_uuid(Uuid::nil()),
    ///     EngineId::parse("azure-tts")?,
    ///     vec![],
    ///     vec![segment],
    /// )?;
    ///
    /// let repo = InMemoryFinalizedAudioRepository::default();
    /// repo.seed(FinalizedAudio::new(&transcript, "/library/book-1.m4b")?);
    ///
    /// let found = GetFinalizedAudio::new(&repo).run(transcript_id).await?.unwrap();
    /// assert_eq!(found.path(), "/library/book-1.m4b");
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<FinalizedAudio>, FinalizedAudioRepositoryError> {
        self.repo.get(transcript).await
    }
}

/// Returns a book's [`LibraryEntry`]: which of its transcripts, if any, is
/// in the audiobook library.
pub struct GetLibraryEntry<R> {
    repo: R,
}

impl<R: LibraryEntryRepository> GetLibraryEntry<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns the entry for `book`, or `None` if none of its transcripts
    /// is in the library.
    ///
    /// # Errors
    /// [`LibraryEntryRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::{BookId, TranscriptId};
    /// use domain::publication::LibraryEntry;
    /// use uuid::Uuid;
    /// use app::testing::InMemoryLibraryEntryRepository;
    /// use app::use_cases::audit::GetLibraryEntry;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let book = BookId::from_uuid(Uuid::nil());
    /// let transcript = TranscriptId::from_uuid(Uuid::nil());
    /// let repo = InMemoryLibraryEntryRepository::default();
    /// assert!(GetLibraryEntry::new(&repo).run(book).await?.is_none());
    ///
    /// repo.seed(LibraryEntry::new(book, transcript, "/library/book-1.m4b")?);
    /// let found = GetLibraryEntry::new(&repo).run(book).await?.unwrap();
    /// assert!(found.holds(transcript));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        book: BookId,
    ) -> Result<Option<LibraryEntry>, LibraryEntryRepositoryError> {
        self.repo.get(book).await
    }
}

/// Errors returned by [`LocateFinalizedAudio::run`].
#[derive(Debug, thiserror::Error)]
pub enum LocateFinalizedAudioError {
    /// The audio is in the library but no library is configured.
    #[error(
        "the audio of transcript {0} is in the audiobook library, and no library is configured"
    )]
    NoLibraryConfigured(TranscriptId),
    /// The transcript repository failed.
    #[error(transparent)]
    Transcripts(#[from] TranscriptRepositoryError),
    /// The finalized audio repository failed.
    #[error(transparent)]
    Audio(#[from] FinalizedAudioRepositoryError),
    /// The library entry repository failed.
    #[error(transparent)]
    Entries(#[from] LibraryEntryRepositoryError),
    /// The library publisher failed.
    #[error(transparent)]
    Publisher(#[from] LibraryPublisherError),
}

/// Finds a readable file for a transcript's finished audio, wherever it
/// lives: the local m4b, or the library's copy.
pub struct LocateFinalizedAudio<T, F, E, P> {
    transcripts: T,
    audio: F,
    entries: E,
    publisher: Option<P>,
}

impl<T, F, E, P> LocateFinalizedAudio<T, F, E, P>
where
    T: TranscriptRepository,
    F: FinalizedAudioRepository,
    E: LibraryEntryRepository,
    P: LibraryPublisher,
{
    /// Creates the use case over its repositories and, if one is
    /// configured, the library `publisher`.
    pub const fn new(transcripts: T, audio: F, entries: E, publisher: Option<P>) -> Self {
        Self {
            transcripts,
            audio,
            entries,
            publisher,
        }
    }

    /// Returns a handle this machine can read as a file for `transcript`'s
    /// finished audio, wherever it lives: the local m4b, or the library's
    /// copy through [`LibraryPublisher::download`]. `None` if the transcript
    /// has no finished audio.
    ///
    /// # Errors
    /// See [`LocateFinalizedAudioError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::markup::Marks;
    /// use domain::duration::Millis;
    /// use domain::finalized_audio::FinalizedAudio;
    /// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use uuid::Uuid;
    /// use app::testing::{
    ///     FakeLibraryPublisher, InMemoryFinalizedAudioRepository, InMemoryLibraryEntryRepository,
    ///     InMemoryTranscriptRepository,
    /// };
    /// use app::use_cases::audit::LocateFinalizedAudio;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let segment = Segment {
    ///     id: SegmentId::new(0),
    ///     chapter: ChapterIdx::new(0),
    ///     speaker: SpeakerRef::Narrator,
    ///     text: "Hello, world!".to_owned(),
    ///     marks: Marks::none(),
    ///     spoken: None,
    ///     render: Rendered {
    ///         voice: VoiceId::parse("en-US-Jenny")?,
    ///         utterance: Utterance::plain("Hello, world!"),
    ///         clip: ClipRef::from_uuid(Uuid::nil()),
    ///         duration: Millis::new(1000),
    ///     },
    /// };
    /// let transcript_id = TranscriptId::from_uuid(Uuid::nil());
    /// let transcript = Transcript::new(
    ///     transcript_id,
    ///     BookId::from_uuid(Uuid::nil()),
    ///     EngineId::parse("azure-tts")?,
    ///     vec![],
    ///     vec![segment],
    /// )?;
    /// let transcripts = InMemoryTranscriptRepository::default();
    /// transcripts.seed(transcript.clone());
    /// let audio = InMemoryFinalizedAudioRepository::default();
    /// audio.seed(FinalizedAudio::new(&transcript, "/out/book-1.m4b")?);
    /// let entries = InMemoryLibraryEntryRepository::default();
    ///
    /// // Not in the library: the local file.
    /// let locate = LocateFinalizedAudio::new(&transcripts, &audio, &entries, None::<&FakeLibraryPublisher>);
    /// assert_eq!(locate.run(transcript_id).await?.as_deref(), Some("/out/book-1.m4b"));
    ///
    /// // No finished audio at all.
    /// let other = TranscriptId::from_uuid(Uuid::from_u128(5));
    /// assert_eq!(locate.run(other).await?, None);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<String>, LocateFinalizedAudioError> {
        let Some(audio) = self.audio.get(transcript).await? else {
            return Ok(None);
        };
        let entry = match self.transcripts.get(transcript).await? {
            Some(t) => self.entries.get(t.book()).await?,
            None => None,
        };
        match entry.filter(|e| e.holds(transcript)) {
            None => Ok(Some(audio.path().to_owned())),
            Some(e) => {
                let publisher = self
                    .publisher
                    .as_ref()
                    .ok_or(LocateFinalizedAudioError::NoLibraryConfigured(transcript))?;
                Ok(Some(publisher.download(e.handle()).await?))
            }
        }
    }
}

/// Returns a transcript's [`Review`] (human triage state), if anything has
/// been reviewed yet.
pub struct GetReviewStatus<R> {
    repo: R,
}

impl<R: ReviewRepository> GetReviewStatus<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns the review for `transcript`, or `None` if nothing has been
    /// reviewed yet.
    ///
    /// # Errors
    /// [`ReviewRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::markup::Marks;
    /// use domain::duration::Millis;
    /// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
    /// use domain::review::{Review, ReviewStatus};
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use uuid::Uuid;
    /// use app::ports::persistence::ReviewRepository;
    /// use app::testing::InMemoryReviewRepository;
    /// use app::use_cases::audit::GetReviewStatus;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let segment = Segment {
    ///     id: SegmentId::new(0),
    ///     chapter: ChapterIdx::new(0),
    ///     speaker: SpeakerRef::Narrator,
    ///     text: "Hello, world!".to_owned(),
    ///     marks: Marks::none(),
    ///     spoken: None,
    ///     render: Rendered {
    ///         voice: VoiceId::parse("en-US-Jenny")?,
    ///         utterance: Utterance::plain("Hello, world!"),
    ///         clip: ClipRef::from_uuid(Uuid::nil()),
    ///         duration: Millis::new(1000),
    ///     },
    /// };
    /// let transcript_id = TranscriptId::from_uuid(Uuid::nil());
    /// let transcript = Transcript::new(
    ///     transcript_id,
    ///     BookId::from_uuid(Uuid::nil()),
    ///     EngineId::parse("azure-tts")?,
    ///     vec![],
    ///     vec![segment],
    /// )?;
    ///
    /// let mut review = Review::new(transcript_id);
    /// review.set(&transcript, SegmentId::new(0), ReviewStatus::Flagged, None)?;
    ///
    /// let repo = InMemoryReviewRepository::default();
    /// repo.save(&review).await?;
    ///
    /// let found = GetReviewStatus::new(&repo).run(transcript_id).await?.unwrap();
    /// assert_eq!(found.get(SegmentId::new(0)).unwrap().status, ReviewStatus::Flagged);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<Review>, ReviewRepositoryError> {
        self.repo.get(transcript).await
    }
}

/// Errors returned by [`SetReviewStatus::run`].
#[derive(Debug, thiserror::Error)]
pub enum SetReviewStatusError {
    /// No such transcript.
    #[error("no such transcript: {0}")]
    TranscriptNotFound(TranscriptId),
    /// The transcript repository failed.
    #[error(transparent)]
    Transcripts(#[from] TranscriptRepositoryError),
    /// `segment` doesn't exist in the transcript.
    #[error(transparent)]
    Review(#[from] ReviewError),
    /// The review repository failed.
    #[error(transparent)]
    Reviews(#[from] ReviewRepositoryError),
}

/// Records a human verdict on one segment, creating that transcript's
/// [`Review`] on first use.
pub struct SetReviewStatus<T, R> {
    transcripts: T,
    reviews: R,
}

impl<T: TranscriptRepository, R: ReviewRepository> SetReviewStatus<T, R> {
    /// Creates the use case over `transcripts` (to validate `segment`
    /// exists) and `reviews` (to persist the verdict).
    pub const fn new(transcripts: T, reviews: R) -> Self {
        Self {
            transcripts,
            reviews,
        }
    }

    /// Sets `segment`'s review status within `transcript`'s [`Review`],
    /// creating an empty one first if nothing has been reviewed yet.
    ///
    /// # Errors
    /// See [`SetReviewStatusError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::markup::Marks;
    /// use domain::duration::Millis;
    /// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
    /// use domain::review::ReviewStatus;
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use uuid::Uuid;
    /// use app::ports::persistence::ReviewRepository;
    /// use app::testing::{InMemoryReviewRepository, InMemoryTranscriptRepository};
    /// use app::use_cases::audit::SetReviewStatus;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let segment = Segment {
    ///     id: SegmentId::new(0),
    ///     chapter: ChapterIdx::new(0),
    ///     speaker: SpeakerRef::Narrator,
    ///     text: "Hello, world!".to_owned(),
    ///     marks: Marks::none(),
    ///     spoken: None,
    ///     render: Rendered {
    ///         voice: VoiceId::parse("en-US-Jenny")?,
    ///         utterance: Utterance::plain("Hello, world!"),
    ///         clip: ClipRef::from_uuid(Uuid::nil()),
    ///         duration: Millis::new(1000),
    ///     },
    /// };
    /// let transcript_id = TranscriptId::from_uuid(Uuid::nil());
    /// let transcript = Transcript::new(
    ///     transcript_id,
    ///     BookId::from_uuid(Uuid::nil()),
    ///     EngineId::parse("azure-tts")?,
    ///     vec![],
    ///     vec![segment],
    /// )?;
    ///
    /// let transcripts = InMemoryTranscriptRepository::default();
    /// transcripts.seed(transcript);
    /// let reviews = InMemoryReviewRepository::default();
    ///
    /// SetReviewStatus::new(&transcripts, &reviews)
    ///     .run(transcript_id, SegmentId::new(0), ReviewStatus::Fixed, Some("regenerated".to_owned()))
    ///     .await?;
    ///
    /// let review = reviews.get(transcript_id).await?.unwrap();
    /// assert_eq!(review.get(SegmentId::new(0)).unwrap().status, ReviewStatus::Fixed);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        transcript_id: TranscriptId,
        segment: SegmentId,
        status: ReviewStatus,
        note: Option<String>,
    ) -> Result<(), SetReviewStatusError> {
        let transcript = self
            .transcripts
            .get(transcript_id)
            .await?
            .ok_or(SetReviewStatusError::TranscriptNotFound(transcript_id))?;

        let mut review = self
            .reviews
            .get(transcript_id)
            .await?
            .unwrap_or_else(|| Review::new(transcript_id));

        review.set(&transcript, segment, status, note)?;
        self.reviews.save(&review).await?;
        Ok(())
    }
}

/// Errors returned by [`DeleteTranscript::run`].
#[derive(Debug, thiserror::Error)]
pub enum DeleteTranscriptError {
    /// The analysis repository failed.
    #[error(transparent)]
    Analyses(#[from] AnalysisRepositoryError),
    /// The review repository failed.
    #[error(transparent)]
    Reviews(#[from] ReviewRepositoryError),
    /// The finalized audio repository failed.
    #[error(transparent)]
    FinalizedAudio(#[from] FinalizedAudioRepositoryError),
    /// The transcript repository failed.
    #[error(transparent)]
    Transcripts(#[from] TranscriptRepositoryError),
    /// The library entry repository failed.
    #[error(transparent)]
    Entries(#[from] LibraryEntryRepositoryError),
}

/// Deletes a generated [`Transcript`] — one "Cast & generate audiobook"
/// attempt — along with its [`Analysis`], [`Review`], and
/// [`FinalizedAudio`], if any exist, and its book's [`LibraryEntry`] if that
/// entry is this transcript's. Rendered clips are left on disk; nothing here
/// touches `ClipStore` (see `docs/architecture.md`'s Decisions on
/// content-addressed clips making history nearly free). The library's copy
/// of the audio is left where it is too, like the m4b and clips.
pub struct DeleteTranscript<T, A, F, R, E> {
    transcripts: T,
    analyses: A,
    finalized: F,
    reviews: R,
    entries: E,
}

impl<T, A, F, R, E> DeleteTranscript<T, A, F, R, E>
where
    T: TranscriptRepository,
    A: AnalysisRepository,
    F: FinalizedAudioRepository,
    R: ReviewRepository,
    E: LibraryEntryRepository,
{
    /// Creates the use case over every repository a transcript's deletion
    /// cascades to.
    pub const fn new(transcripts: T, analyses: A, finalized: F, reviews: R, entries: E) -> Self {
        Self {
            transcripts,
            analyses,
            finalized,
            reviews,
            entries,
        }
    }

    /// Deletes `transcript`'s analysis, review, and finalized audio (each
    /// already a no-op if absent), its book's library entry if it holds this
    /// transcript, then the transcript itself. A no-op overall if
    /// `transcript` doesn't exist.
    ///
    /// # Errors
    /// See [`DeleteTranscriptError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::markup::Marks;
    /// use domain::duration::Millis;
    /// use domain::finalized_audio::FinalizedAudio;
    /// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use uuid::Uuid;
    /// use app::ports::persistence::{
    ///     AnalysisRepository, FinalizedAudioRepository, LibraryEntryRepository, ReviewRepository,
    ///     TranscriptRepository,
    /// };
    /// use app::testing::{
    ///     InMemoryAnalysisRepository, InMemoryFinalizedAudioRepository,
    ///     InMemoryLibraryEntryRepository, InMemoryReviewRepository, InMemoryTranscriptRepository,
    /// };
    /// use app::use_cases::audit::DeleteTranscript;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let segment = Segment {
    ///     id: SegmentId::new(0),
    ///     chapter: ChapterIdx::new(0),
    ///     speaker: SpeakerRef::Narrator,
    ///     text: "Hello, world!".to_owned(),
    ///     marks: Marks::none(),
    ///     spoken: None,
    ///     render: Rendered {
    ///         voice: VoiceId::parse("en-US-Jenny")?,
    ///         utterance: Utterance::plain("Hello, world!"),
    ///         clip: ClipRef::from_uuid(Uuid::nil()),
    ///         duration: Millis::new(1000),
    ///     },
    /// };
    /// let transcript_id = TranscriptId::from_uuid(Uuid::nil());
    /// let transcript = Transcript::new(
    ///     transcript_id,
    ///     BookId::from_uuid(Uuid::nil()),
    ///     EngineId::parse("azure-tts")?,
    ///     vec![],
    ///     vec![segment],
    /// )?;
    ///
    /// let transcripts = InMemoryTranscriptRepository::default();
    /// transcripts.seed(transcript.clone());
    /// let analyses = InMemoryAnalysisRepository::default();
    /// analyses.save(&domain::analysis::Analysis::new(&transcript, vec![])?).await?;
    /// let finalized = InMemoryFinalizedAudioRepository::default();
    /// finalized.save(&FinalizedAudio::new(&transcript, "/library/book-1.m4b")?).await?;
    /// let reviews = InMemoryReviewRepository::default();
    /// let entries = InMemoryLibraryEntryRepository::default();
    /// entries.seed(domain::publication::LibraryEntry::new(
    ///     transcript.book(),
    ///     transcript_id,
    ///     "/library/book-1.m4b",
    /// )?);
    ///
    /// DeleteTranscript::new(&transcripts, &analyses, &finalized, &reviews, &entries)
    ///     .run(transcript_id)
    ///     .await?;
    ///
    /// assert!(transcripts.get(transcript_id).await?.is_none());
    /// assert!(analyses.get(transcript_id).await?.is_none());
    /// assert!(finalized.get(transcript_id).await?.is_none());
    /// assert!(entries.get(transcript.book()).await?.is_none());
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, transcript: TranscriptId) -> Result<(), DeleteTranscriptError> {
        if let Some(t) = self.transcripts.get(transcript).await?
            && self
                .entries
                .get(t.book())
                .await?
                .is_some_and(|e| e.holds(transcript))
        {
            self.entries.delete(t.book()).await?;
        }
        self.analyses.delete(transcript).await?;
        self.reviews.delete(transcript).await?;
        self.finalized.delete(transcript).await?;
        self.transcripts.delete(transcript).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use domain::{
        duration::Millis,
        finalized_audio::FinalizedAudio,
        ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId},
        publication::LibraryEntry,
        review::{ReviewError, ReviewStatus},
        transcript::{Rendered, Segment, SpeakerRef, Transcript},
        utterances::Utterance,
    };
    use uuid::Uuid;

    use super::{
        DeleteTranscript, LocateFinalizedAudio, LocateFinalizedAudioError, SetReviewStatus,
        SetReviewStatusError,
    };
    use crate::{
        ports::persistence::{LibraryEntryRepository, ReviewRepository},
        testing::{
            FakeLibraryPublisher, InMemoryAnalysisRepository, InMemoryFinalizedAudioRepository,
            InMemoryLibraryEntryRepository, InMemoryReviewRepository, InMemoryTranscriptRepository,
        },
    };

    /// Two finalized transcripts of the same book (ids 1 and 2).
    struct Pair {
        transcripts: InMemoryTranscriptRepository,
        audio: InMemoryFinalizedAudioRepository,
        entries: InMemoryLibraryEntryRepository,
        a: TranscriptId,
        b: TranscriptId,
    }

    fn pair() -> Pair {
        let transcripts = InMemoryTranscriptRepository::default();
        let audio = InMemoryFinalizedAudioRepository::default();
        let a = TranscriptId::from_uuid(Uuid::from_u128(1));
        let b = TranscriptId::from_uuid(Uuid::from_u128(2));
        for (id, path) in [(a, "a.m4b"), (b, "b.m4b")] {
            let t = transcript_with_one_segment(id);
            audio.seed(FinalizedAudio::new(&t, path).unwrap());
            transcripts.seed(t);
        }
        Pair {
            transcripts,
            audio,
            entries: InMemoryLibraryEntryRepository::default(),
            a,
            b,
        }
    }

    fn book() -> BookId {
        BookId::from_uuid(Uuid::nil())
    }

    #[tokio::test]
    async fn locate_in_the_library_goes_through_the_publisher() {
        let p = pair();
        p.entries
            .seed(LibraryEntry::new(book(), p.a, "lib://a").unwrap());
        let publisher = FakeLibraryPublisher::default();

        let found =
            LocateFinalizedAudio::new(&p.transcripts, &p.audio, &p.entries, Some(&publisher))
                .run(p.a)
                .await
                .unwrap();

        assert_eq!(found.as_deref(), Some("fetched:lib://a"));
    }

    #[tokio::test]
    async fn locate_in_the_library_without_a_library_configured() {
        let p = pair();
        p.entries
            .seed(LibraryEntry::new(book(), p.a, "lib://a").unwrap());

        let err = LocateFinalizedAudio::new(
            &p.transcripts,
            &p.audio,
            &p.entries,
            None::<&FakeLibraryPublisher>,
        )
        .run(p.a)
        .await
        .unwrap_err();

        assert!(matches!(
            err,
            LocateFinalizedAudioError::NoLibraryConfigured(id) if id == p.a
        ));
    }

    #[tokio::test]
    async fn locate_when_another_transcript_is_in_the_library_is_local() {
        let p = pair();
        p.entries
            .seed(LibraryEntry::new(book(), p.a, "lib://a").unwrap());
        let publisher = FakeLibraryPublisher::default();

        let found =
            LocateFinalizedAudio::new(&p.transcripts, &p.audio, &p.entries, Some(&publisher))
                .run(p.b)
                .await
                .unwrap();

        assert_eq!(found.as_deref(), Some("b.m4b"));
    }

    #[tokio::test]
    async fn deleting_a_transcript_keeps_an_entry_held_by_another() {
        let p = pair();
        p.entries
            .seed(LibraryEntry::new(book(), p.a, "lib://a").unwrap());
        let analyses = InMemoryAnalysisRepository::default();
        let reviews = InMemoryReviewRepository::default();

        DeleteTranscript::new(&p.transcripts, &analyses, &p.audio, &reviews, &p.entries)
            .run(p.b)
            .await
            .unwrap();

        let entry = p.entries.get(book()).await.unwrap().unwrap();
        assert!(entry.holds(p.a));
    }

    fn transcript_with_one_segment(id: TranscriptId) -> Transcript {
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
                clip: ClipRef::from_uuid(Uuid::nil()),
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
    async fn set_review_status_transcript_not_found() {
        let transcripts = InMemoryTranscriptRepository::default();
        let reviews = InMemoryReviewRepository::default();
        let missing = TranscriptId::from_uuid(Uuid::nil());

        let err = SetReviewStatus::new(&transcripts, &reviews)
            .run(missing, SegmentId::new(0), ReviewStatus::Ok, None)
            .await
            .unwrap_err();
        assert!(matches!(err, SetReviewStatusError::TranscriptNotFound(id) if id == missing));
    }

    #[tokio::test]
    async fn set_review_status_rejects_unknown_segment() {
        let transcripts = InMemoryTranscriptRepository::default();
        let reviews = InMemoryReviewRepository::default();
        let id = TranscriptId::from_uuid(Uuid::nil());
        transcripts.seed(transcript_with_one_segment(id));

        let err = SetReviewStatus::new(&transcripts, &reviews)
            .run(id, SegmentId::new(99), ReviewStatus::Ok, None)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            SetReviewStatusError::Review(ReviewError::UnknownSegment(segment))
                if segment == SegmentId::new(99)
        ));
    }

    #[tokio::test]
    async fn set_review_status_propagates_review_repository_failure() {
        let transcripts = InMemoryTranscriptRepository::default();
        let reviews = InMemoryReviewRepository::default();
        let id = TranscriptId::from_uuid(Uuid::nil());
        transcripts.seed(transcript_with_one_segment(id));
        reviews.fail_next();

        let err = SetReviewStatus::new(&transcripts, &reviews)
            .run(id, SegmentId::new(0), ReviewStatus::Ok, None)
            .await
            .unwrap_err();
        assert!(matches!(err, SetReviewStatusError::Reviews(_)));
    }

    #[tokio::test]
    async fn set_review_status_overwrites_a_previous_entry() {
        let transcripts = InMemoryTranscriptRepository::default();
        let reviews = InMemoryReviewRepository::default();
        let id = TranscriptId::from_uuid(Uuid::nil());
        transcripts.seed(transcript_with_one_segment(id));

        let use_case = SetReviewStatus::new(&transcripts, &reviews);
        use_case
            .run(
                id,
                SegmentId::new(0),
                ReviewStatus::Flagged,
                Some("noisy".to_owned()),
            )
            .await
            .unwrap();
        use_case
            .run(id, SegmentId::new(0), ReviewStatus::Fixed, None)
            .await
            .unwrap();

        let review = reviews.get(id).await.unwrap().unwrap();
        let entry = review.get(SegmentId::new(0)).unwrap();
        assert_eq!(entry.status, ReviewStatus::Fixed);
        assert_eq!(entry.note, None);
    }
}
