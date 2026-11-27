//! Publishing a finished audiobook into an audiobook library: which audio to
//! move and where on the shelf it belongs. Pure; the actual copy and the
//! folder naming are the library adapter's job.

use std::num::NonZeroU32;

use crate::{
    book::Book,
    finalized_audio::FinalizedAudio,
    ids::{BookId, SeriesId, TranscriptId},
    series::{Membership, Series},
    transcript::Transcript,
};

/// The author folder used when a book has no author.
pub const UNKNOWN_AUTHOR: &str = "Unknown Author";

/// What a `PublishAudiobook` job was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishParams {
    /// The transcript whose finished audio is published.
    pub transcript: TranscriptId,
    /// Which series to file the book under; `None` = decide automatically.
    pub series: Option<SeriesId>,
    /// Take the place of another transcript of the same book that is in the
    /// library.
    pub replace: bool,
}

/// Errors returned by [`ShelfSeries::new`] and [`ShelfLocation::new`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ShelfError {
    /// The title was empty after trimming.
    #[error("shelf title must not be empty")]
    EmptyTitle,
    /// The series name was empty after trimming.
    #[error("shelf series name must not be empty")]
    EmptySeriesName,
}

/// The series part of a shelf location.
///
/// # Examples
///
/// ```
/// use domain::publication::{ShelfError, ShelfSeries};
/// use std::num::NonZeroU32;
///
/// let series = ShelfSeries::new(" The Saga ", NonZeroU32::new(2))?;
/// assert_eq!(series.name(), "The Saga");
/// assert_eq!(series.sequence(), NonZeroU32::new(2));
///
/// assert_eq!(ShelfSeries::new("  ", None), Err(ShelfError::EmptySeriesName));
/// # Ok::<(), ShelfError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfSeries {
    name: String,
    sequence: Option<NonZeroU32>,
}

impl ShelfSeries {
    /// Creates a series part with `name` (trimmed) and the book's 1-based
    /// `sequence` in it, if the series is ordered.
    ///
    /// # Errors
    /// [`ShelfError::EmptySeriesName`] if `name` is empty after trimming.
    pub fn new(name: &str, sequence: Option<NonZeroU32>) -> Result<Self, ShelfError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(ShelfError::EmptySeriesName);
        }
        Ok(Self {
            name: name.to_owned(),
            sequence,
        })
    }

    /// Returns the series name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the book's 1-based position in the series, if it is ordered.
    #[must_use]
    pub const fn sequence(&self) -> Option<NonZeroU32> {
        self.sequence
    }
}

/// Where a book belongs in an audiobook library, as logical parts. Turning
/// it into folder names is the library adapter's job.
///
/// # Examples
///
/// ```
/// use domain::publication::{ShelfError, ShelfLocation, UNKNOWN_AUTHOR};
///
/// let location = ShelfLocation::new("", " First Light ", None)?;
/// assert_eq!(location.author(), UNKNOWN_AUTHOR);
/// assert_eq!(location.title(), "First Light");
/// assert!(location.series().is_none());
///
/// assert_eq!(ShelfLocation::new("Jane", "  ", None), Err(ShelfError::EmptyTitle));
/// # Ok::<(), ShelfError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfLocation {
    author: String,
    series: Option<ShelfSeries>,
    title: String,
}

impl ShelfLocation {
    /// Creates a location. `author` and `title` are trimmed; an empty
    /// author becomes [`UNKNOWN_AUTHOR`].
    ///
    /// # Errors
    /// [`ShelfError::EmptyTitle`] if `title` is empty after trimming.
    pub fn new(author: &str, title: &str, series: Option<ShelfSeries>) -> Result<Self, ShelfError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(ShelfError::EmptyTitle);
        }
        let author = author.trim();
        let author = if author.is_empty() {
            UNKNOWN_AUTHOR
        } else {
            author
        };
        Ok(Self {
            author: author.to_owned(),
            series,
            title: title.to_owned(),
        })
    }

    /// Returns the author.
    #[must_use]
    pub fn author(&self) -> &str {
        &self.author
    }

    /// Returns the title.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Returns the series part, if the book is filed under one.
    #[must_use]
    pub const fn series(&self) -> Option<&ShelfSeries> {
        self.series.as_ref()
    }
}

/// Errors returned by [`LibraryEntry::new`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LibraryEntryError {
    /// The handle was empty after trimming.
    #[error("library handle must not be empty")]
    EmptyHandle,
}

/// The one transcript of a book whose finished audio is in the audiobook
/// library, and the library's handle for it. Stored per book, so a book
/// can never have two transcripts in the library.
///
/// `handle` is opaque, like `FinalizedAudio::path`: whatever the library
/// adapter returned from its upload.
///
/// # Examples
///
/// ```
/// use domain::ids::{BookId, TranscriptId};
/// use domain::publication::{LibraryEntry, LibraryEntryError};
/// use uuid::Uuid;
///
/// let book = BookId::from_uuid(Uuid::from_u128(1));
/// let transcript = TranscriptId::from_uuid(Uuid::from_u128(2));
/// let entry = LibraryEntry::new(book, transcript, " /lib/a.m4b ")?;
/// assert_eq!(entry.book(), book);
/// assert_eq!(entry.transcript(), transcript);
/// assert_eq!(entry.handle(), "/lib/a.m4b");
/// assert!(entry.holds(transcript));
/// assert!(!entry.holds(TranscriptId::from_uuid(Uuid::from_u128(3))));
///
/// assert_eq!(
///     LibraryEntry::new(book, transcript, "  "),
///     Err(LibraryEntryError::EmptyHandle)
/// );
/// # Ok::<(), LibraryEntryError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryEntry {
    book: BookId,
    transcript: TranscriptId,
    handle: String,
}

impl LibraryEntry {
    /// Creates an entry; `handle` is trimmed.
    ///
    /// # Errors
    /// [`LibraryEntryError::EmptyHandle`] if `handle` is empty after trimming.
    pub fn new(
        book: BookId,
        transcript: TranscriptId,
        handle: &str,
    ) -> Result<Self, LibraryEntryError> {
        let handle = handle.trim();
        if handle.is_empty() {
            return Err(LibraryEntryError::EmptyHandle);
        }
        Ok(Self {
            book,
            transcript,
            handle: handle.to_owned(),
        })
    }

    /// Returns the book.
    #[must_use]
    pub const fn book(&self) -> BookId {
        self.book
    }

    /// Returns the transcript whose audio is in the library.
    #[must_use]
    pub const fn transcript(&self) -> TranscriptId {
        self.transcript
    }

    /// Returns the library's opaque handle for the audio.
    #[must_use]
    pub fn handle(&self) -> &str {
        &self.handle
    }

    /// Whether `transcript` is the one in the library.
    #[must_use]
    pub fn holds(&self, transcript: TranscriptId) -> bool {
        self.transcript == transcript
    }
}

/// Errors returned by [`LibraryLink::new`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LibraryLinkError {
    /// The work reference was empty after trimming.
    #[error("library work reference must not be empty")]
    EmptyWork,
}

/// The work in the audiobook library that a book is the same work as: the
/// library already holds something for it (its ebook, say), and the book's
/// audio belongs beside that. Stored per book, so a book is linked to at
/// most one work.
///
/// `work` is opaque, like [`LibraryEntry::handle`]: the library adapter's
/// own reference to the work, whatever form that takes.
///
/// # Examples
///
/// ```
/// use domain::ids::BookId;
/// use domain::publication::{LibraryLink, LibraryLinkError};
/// use uuid::Uuid;
///
/// let book = BookId::from_uuid(Uuid::from_u128(1));
/// let link = LibraryLink::new(book, " work-7 ")?;
/// assert_eq!(link.book(), book);
/// assert_eq!(link.work(), "work-7");
///
/// assert_eq!(LibraryLink::new(book, "  "), Err(LibraryLinkError::EmptyWork));
/// # Ok::<(), LibraryLinkError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryLink {
    book: BookId,
    work: String,
}

impl LibraryLink {
    /// Creates a link; `work` is trimmed.
    ///
    /// # Errors
    /// [`LibraryLinkError::EmptyWork`] if `work` is empty after trimming.
    pub fn new(book: BookId, work: &str) -> Result<Self, LibraryLinkError> {
        let work = work.trim();
        if work.is_empty() {
            return Err(LibraryLinkError::EmptyWork);
        }
        Ok(Self {
            book,
            work: work.to_owned(),
        })
    }

    /// Returns the book.
    #[must_use]
    pub const fn book(&self) -> BookId {
        self.book
    }

    /// Returns the library's opaque reference to the work.
    #[must_use]
    pub fn work(&self) -> &str {
        &self.work
    }
}

/// Where published audio goes: beside a work the library already holds, or
/// at a new place described by the book's own details. Exactly one of the
/// two, so a linked book can't also be filed somewhere else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Placement {
    /// Join the linked work. Where that is, is the library's to know.
    Existing {
        /// The library's opaque reference to the work ([`LibraryLink::work`]).
        work: String,
        /// The book's title, for naming the audio within the work.
        title: String,
    },
    /// The library holds nothing for this book: file it here.
    New(ShelfLocation),
}

impl Placement {
    /// The new shelf location, if this isn't joining an existing work.
    #[must_use]
    pub const fn location(&self) -> Option<&ShelfLocation> {
        match self {
            Self::New(location) => Some(location),
            Self::Existing { .. } => None,
        }
    }
}

/// Something wrong with a publish request; [`plan_publication`] returns
/// every one it finds.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PublishProblem {
    /// The transcript has no finished audio.
    #[error("the transcript has no finished audio yet; finalize it first")]
    NotFinalized,
    /// The finished audio was built against an older revision.
    #[error(
        "the finished audio is out of date (built at revision {built}, transcript is at {current}); finalize again"
    )]
    Stale {
        /// Revision the audio was built at.
        built: u64,
        /// The transcript's current revision.
        current: u64,
    },
    /// This transcript is the one already in the library.
    #[error("this transcript is already in the library")]
    AlreadyInLibrary,
    /// Another transcript of the book is in the library and the request
    /// didn't ask to replace it.
    #[error("another transcript of this book ({0}) is in the library; ask to replace it")]
    OtherInLibrary(TranscriptId),
    /// The requested series doesn't exist.
    #[error("no such series: {0}")]
    UnknownSeries(SeriesId),
    /// The requested series exists but doesn't contain the book.
    #[error("the book is not in series {0}")]
    NotInSeries(SeriesId),
    /// No series was requested and the book is in several.
    #[error("the book is in several series ({}); choose one", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "))]
    AmbiguousSeries(Vec<SeriesId>),
}

/// A preflighted publish: the audio to move and where it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishPlan {
    audio: FinalizedAudio,
    placement: Placement,
    book: BookId,
    replaces: Option<LibraryEntry>,
}

impl PublishPlan {
    /// Returns the audio to publish.
    #[must_use]
    pub const fn audio(&self) -> &FinalizedAudio {
        &self.audio
    }

    /// Returns where the audio goes.
    #[must_use]
    pub const fn placement(&self) -> &Placement {
        &self.placement
    }

    /// The entry of another transcript that must leave the library first.
    #[must_use]
    pub const fn replaces(&self) -> Option<&LibraryEntry> {
        self.replaces.as_ref()
    }

    /// The entry to record once the audio is in the library at `handle`.
    ///
    /// # Errors
    /// [`LibraryEntryError::EmptyHandle`] if `handle` is empty after trimming.
    pub fn entry_at(&self, handle: &str) -> Result<LibraryEntry, LibraryEntryError> {
        LibraryEntry::new(self.book, self.audio.transcript(), handle)
    }
}

fn contains(series: &Series, book: BookId) -> bool {
    match series.members() {
        Membership::Ordered(v) => v.contains(&book),
        Membership::Unordered(s) => s.contains(&book),
    }
}

fn sequence_of(series: &Series, book: BookId) -> Option<NonZeroU32> {
    match series.members() {
        Membership::Ordered(v) => {
            let idx = v.iter().position(|&b| b == book)?;
            NonZeroU32::new(u32::try_from(idx).ok()?.checked_add(1)?)
        }
        Membership::Unordered(_) => None,
    }
}

/// Preflights publishing `transcript`'s finished audio for `book`, given
/// every known `series`. Returns *every* problem found, like
/// `plan_generation`.
///
/// Series choice: an explicit `params.series` must contain the book;
/// otherwise the book's only series is used, none if it is in none, and
/// several is [`PublishProblem::AmbiguousSeries`]. The sequence is the
/// book's 1-based position in an ordered series.
///
/// Placement: with a `link`, the audio joins that work
/// ([`Placement::Existing`]) and series play no part, so `params.series` is
/// not consulted and no series problem is raised. Without one, the series
/// choice above gives a [`Placement::New`].
///
/// Library rule: `entry` is the book's current library entry. If it holds
/// this transcript that is [`PublishProblem::AlreadyInLibrary`]; if it holds
/// another one, the request must have `replace` set or it is
/// [`PublishProblem::OtherInLibrary`]. `replace` with no entry just
/// publishes.
///
/// Does not check [`Transcript::is_finalized`]: transcripts finalized
/// before that flag existed have an m4b but no flag and must still publish
/// if not stale.
///
/// # Errors
/// A non-empty list of [`PublishProblem`]s: [`PublishProblem::NotFinalized`],
/// [`PublishProblem::Stale`], [`PublishProblem::AlreadyInLibrary`],
/// [`PublishProblem::OtherInLibrary`], [`PublishProblem::UnknownSeries`],
/// [`PublishProblem::NotInSeries`], [`PublishProblem::AmbiguousSeries`].
///
/// # Panics
/// Never in practice: `Book` and `Series` guarantee the non-empty names the
/// shelf types need.
///
/// # Examples
///
/// ```
/// use domain::book::{Book, BookSource, Chapter};
/// use domain::duration::Millis;
/// use domain::finalized_audio::FinalizedAudio;
/// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, SeriesId, TranscriptId, VoiceId};
/// use domain::publication::{plan_publication, LibraryEntry, PublishParams};
/// use domain::series::{Membership, Series};
/// use domain::markup::Marks;
/// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
/// use domain::utterances::Utterance;
/// use std::collections::BTreeSet;
/// use uuid::Uuid;
///
/// let book_id = BookId::from_uuid(Uuid::from_u128(3));
/// let other = |n| BookId::from_uuid(Uuid::from_u128(n));
/// let book = Book::new(
///     book_id,
///     "First Light",
///     "Jane Doe",
///     BookSource::Epub,
///     vec![Chapter::new(None, "Once.".to_owned())?],
/// )?;
/// let transcript = Transcript::new(
///     TranscriptId::from_uuid(Uuid::nil()),
///     book_id,
///     EngineId::parse("azure-tts").unwrap(),
///     vec![],
///     vec![Segment {
///         id: SegmentId::new(0),
///         chapter: ChapterIdx::new(0),
///         speaker: SpeakerRef::Narrator,
///         text: "Once.".to_owned(),
///         marks: Marks::none(),
///         spoken: None,
///         render: Rendered {
///             voice: VoiceId::parse("en-US-Jenny").unwrap(),
///             utterance: Utterance::plain("Once."),
///             clip: ClipRef::from_uuid(Uuid::nil()),
///             duration: Millis::new(1000),
///         },
///     }],
/// )?;
/// let audio = FinalizedAudio::new(&transcript, "local.m4b")?;
/// let params = PublishParams { transcript: transcript.id(), series: None, replace: false };
/// let plan = |series: &[Series]| {
///     plan_publication(&params, &transcript, Some(&audio), &book, series, None, None)
/// };
///
/// // In no series.
/// let located = plan(&[]).unwrap();
/// assert_eq!(located.placement().location().unwrap().author(), "Jane Doe");
/// assert!(located.placement().location().unwrap().series().is_none());
/// assert_eq!(located.audio().path(), "local.m4b");
///
/// // Third in an ordered series.
/// let saga = Series::new(
///     SeriesId::from_uuid(Uuid::from_u128(10)),
///     "The Saga",
///     Membership::Ordered(vec![other(1), other(2), book_id]),
/// )?;
/// let placed = plan(std::slice::from_ref(&saga)).unwrap();
/// let shelf = placed.placement().location().unwrap().series().unwrap();
/// assert_eq!(shelf.name(), "The Saga");
/// assert_eq!(shelf.sequence().map(u32::from), Some(3));
///
/// // In an unordered series: named, but no sequence.
/// let loose = Series::new(
///     SeriesId::from_uuid(Uuid::from_u128(11)),
///     "Loose",
///     Membership::Unordered(BTreeSet::from([book_id])),
/// )?;
/// let placed = plan(&[loose]).unwrap();
/// assert_eq!(placed.placement().location().unwrap().series().unwrap().sequence(), None);
///
/// // Another transcript of the book is in the library: replacing it is
/// // explicit.
/// let theirs = LibraryEntry::new(book_id, TranscriptId::from_uuid(Uuid::from_u128(9)), "lib://x")?;
/// assert!(plan_publication(&params, &transcript, Some(&audio), &book, &[], Some(&theirs), None).is_err());
/// let replacing = PublishParams { replace: true, ..params.clone() };
/// let replaced =
///     plan_publication(&replacing, &transcript, Some(&audio), &book, &[], Some(&theirs), None).unwrap();
/// assert_eq!(replaced.replaces(), Some(&theirs));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn plan_publication(
    params: &PublishParams,
    transcript: &Transcript,
    finalized: Option<&FinalizedAudio>,
    book: &Book,
    series: &[Series],
    entry: Option<&LibraryEntry>,
    link: Option<&LibraryLink>,
) -> Result<PublishPlan, Vec<PublishProblem>> {
    if let Some(l) = link {
        debug_assert_eq!(l.book(), book.id(), "library link is of another book");
    }
    debug_assert_eq!(
        transcript.book(),
        book.id(),
        "transcript is of another book"
    );
    if let Some(e) = entry {
        debug_assert_eq!(e.book(), book.id(), "library entry is of another book");
    }
    if let Some(f) = finalized {
        debug_assert_eq!(
            f.transcript(),
            transcript.id(),
            "finalized audio is of another transcript"
        );
    }

    let mut problems = Vec::new();

    match finalized {
        None => problems.push(PublishProblem::NotFinalized),
        Some(f) if f.is_stale_for(transcript) => problems.push(PublishProblem::Stale {
            built: f.revision(),
            current: transcript.revision(),
        }),
        Some(_) => {}
    }

    let replaces = match entry {
        None => None,
        Some(e) if e.holds(transcript.id()) => {
            problems.push(PublishProblem::AlreadyInLibrary);
            None
        }
        Some(e) if !params.replace => {
            problems.push(PublishProblem::OtherInLibrary(e.transcript()));
            None
        }
        Some(e) => Some(e.clone()),
    };

    let chosen: Option<&Series> = if link.is_some() {
        None
    } else if let Some(id) = params.series {
        match series.iter().find(|s| s.id() == id) {
            None => {
                problems.push(PublishProblem::UnknownSeries(id));
                None
            }
            Some(s) if !contains(s, book.id()) => {
                problems.push(PublishProblem::NotInSeries(id));
                None
            }
            Some(s) => Some(s),
        }
    } else {
        let mut holding: Vec<&Series> = series.iter().filter(|s| contains(s, book.id())).collect();
        holding.sort_by_key(|s| s.id());
        match holding.as_slice() {
            [] => None,
            [one] => Some(*one),
            many => {
                problems.push(PublishProblem::AmbiguousSeries(
                    many.iter().map(|s| s.id()).collect(),
                ));
                None
            }
        }
    };

    let (Some(audio), true) = (finalized, problems.is_empty()) else {
        return Err(problems);
    };

    let placement = if let Some(link) = link {
        Placement::Existing {
            work: link.work().to_owned(),
            title: book.title().to_owned(),
        }
    } else {
        let shelf_series = chosen.map(|s| {
            ShelfSeries::new(s.name(), sequence_of(s, book.id()))
                .expect("Book/Series guarantee non-empty names")
        });
        Placement::New(
            ShelfLocation::new(book.author(), book.title(), shelf_series)
                .expect("Book/Series guarantee non-empty names"),
        )
    };

    Ok(PublishPlan {
        audio: audio.clone(),
        placement,
        book: book.id(),
        replaces,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use uuid::Uuid;

    use super::*;
    use crate::{
        book::{BookSource, Chapter},
        duration::Millis,
        ids::{ChapterIdx, ClipRef, EngineId, SegmentId, VoiceId},
        markup::Marks,
        transcript::{Rendered, Segment, SpeakerRef},
        utterances::Utterance,
    };

    fn book_id() -> BookId {
        BookId::from_uuid(Uuid::from_u128(3))
    }

    fn sid(n: u128) -> SeriesId {
        SeriesId::from_uuid(Uuid::from_u128(n))
    }

    fn book() -> Book {
        Book::new(
            book_id(),
            "First Light",
            "Jane Doe",
            BookSource::Epub,
            vec![Chapter::new(None, "Once.".to_owned()).unwrap()],
        )
        .unwrap()
    }

    fn rendered(clip: u128) -> Rendered {
        Rendered {
            voice: VoiceId::parse("en-US-Jenny").unwrap(),
            utterance: Utterance::plain("Once."),
            clip: ClipRef::from_uuid(Uuid::from_u128(clip)),
            duration: Millis::new(1000),
        }
    }

    fn transcript() -> Transcript {
        Transcript::new(
            TranscriptId::from_uuid(Uuid::nil()),
            book_id(),
            EngineId::parse("azure-tts").unwrap(),
            vec![],
            vec![Segment {
                id: SegmentId::new(0),
                chapter: ChapterIdx::new(0),
                speaker: SpeakerRef::Narrator,
                text: "Once.".to_owned(),
                marks: Marks::none(),
                spoken: None,
                render: rendered(0),
            }],
        )
        .unwrap()
    }

    fn unordered(n: u128, with_book: bool) -> Series {
        let members = if with_book {
            BTreeSet::from([book_id()])
        } else {
            BTreeSet::new()
        };
        Series::new(sid(n), "S", Membership::Unordered(members)).unwrap()
    }

    fn params(series: Option<SeriesId>) -> PublishParams {
        PublishParams {
            transcript: TranscriptId::from_uuid(Uuid::nil()),
            series,
            replace: false,
        }
    }

    fn entry(transcript: u128) -> LibraryEntry {
        LibraryEntry::new(
            book_id(),
            TranscriptId::from_uuid(Uuid::from_u128(transcript)),
            "h",
        )
        .unwrap()
    }

    #[test]
    fn not_finalized_and_ambiguous_are_both_reported_in_order() {
        let t = transcript();
        let all = [unordered(2, true), unordered(1, true)];
        let err = plan_publication(&params(None), &t, None, &book(), &all, None, None).unwrap_err();
        assert_eq!(
            err,
            vec![
                PublishProblem::NotFinalized,
                PublishProblem::AmbiguousSeries(vec![sid(1), sid(2)])
            ]
        );
    }

    #[test]
    fn explicit_unknown_series() {
        let t = transcript();
        let audio = FinalizedAudio::new(&t, "a.m4b").unwrap();
        let err = plan_publication(
            &params(Some(sid(9))),
            &t,
            Some(&audio),
            &book(),
            &[],
            None,
            None,
        )
        .unwrap_err();
        assert_eq!(err, vec![PublishProblem::UnknownSeries(sid(9))]);
    }

    #[test]
    fn explicit_series_without_the_book() {
        let t = transcript();
        let audio = FinalizedAudio::new(&t, "a.m4b").unwrap();
        let all = [unordered(1, false)];
        let err = plan_publication(
            &params(Some(sid(1))),
            &t,
            Some(&audio),
            &book(),
            &all,
            None,
            None,
        )
        .unwrap_err();
        assert_eq!(err, vec![PublishProblem::NotInSeries(sid(1))]);
    }

    #[test]
    fn explicit_series_resolves_ambiguity() {
        let t = transcript();
        let audio = FinalizedAudio::new(&t, "a.m4b").unwrap();
        let all = [unordered(1, true), unordered(2, true)];
        let plan = plan_publication(
            &params(Some(sid(2))),
            &t,
            Some(&audio),
            &book(),
            &all,
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            plan.placement()
                .location()
                .unwrap()
                .series()
                .unwrap()
                .name(),
            "S"
        );
    }

    fn link() -> LibraryLink {
        LibraryLink::new(book_id(), "work-7").unwrap()
    }

    #[test]
    fn a_linked_book_joins_its_work_whatever_its_series() {
        let t = transcript();
        let audio = FinalizedAudio::new(&t, "a.m4b").unwrap();
        // Two series would be ambiguous for an unlinked book.
        let all = [unordered(1, true), unordered(2, true)];
        let plan = plan_publication(
            &params(None),
            &t,
            Some(&audio),
            &book(),
            &all,
            None,
            Some(&link()),
        )
        .unwrap();
        assert_eq!(
            plan.placement(),
            &Placement::Existing {
                work: "work-7".to_owned(),
                title: "First Light".to_owned(),
            }
        );
        assert!(plan.placement().location().is_none());
    }

    #[test]
    fn a_linked_book_ignores_a_requested_series() {
        let t = transcript();
        let audio = FinalizedAudio::new(&t, "a.m4b").unwrap();
        let plan = plan_publication(
            &params(Some(sid(9))),
            &t,
            Some(&audio),
            &book(),
            &[],
            None,
            Some(&link()),
        )
        .unwrap();
        assert!(matches!(plan.placement(), Placement::Existing { .. }));
    }

    #[test]
    fn a_linked_book_still_gets_the_audio_and_library_checks() {
        let t = transcript();
        let e = entry(7);
        let err = plan_publication(
            &params(None),
            &t,
            None,
            &book(),
            &[],
            Some(&e),
            Some(&link()),
        )
        .unwrap_err();
        assert_eq!(
            err,
            vec![
                PublishProblem::NotFinalized,
                PublishProblem::OtherInLibrary(e.transcript())
            ]
        );
    }

    #[test]
    fn stale_audio() {
        let mut t = transcript();
        let audio = FinalizedAudio::new(&t, "a.m4b").unwrap();
        t.replace_render(SegmentId::new(0), rendered(5), None)
            .unwrap();
        let err = plan_publication(&params(None), &t, Some(&audio), &book(), &[], None, None)
            .unwrap_err();
        assert_eq!(
            err,
            vec![PublishProblem::Stale {
                built: 0,
                current: 1
            }]
        );
    }

    #[test]
    fn already_in_library() {
        let t = transcript();
        let audio = FinalizedAudio::new(&t, "a.m4b").unwrap();
        let e = entry(0);
        let err = plan_publication(
            &params(None),
            &t,
            Some(&audio),
            &book(),
            &[],
            Some(&e),
            None,
        )
        .unwrap_err();
        assert_eq!(err, vec![PublishProblem::AlreadyInLibrary]);
    }

    #[test]
    fn other_in_library_needs_replace() {
        let t = transcript();
        let audio = FinalizedAudio::new(&t, "a.m4b").unwrap();
        let e = entry(7);
        let err = plan_publication(
            &params(None),
            &t,
            Some(&audio),
            &book(),
            &[],
            Some(&e),
            None,
        )
        .unwrap_err();
        assert_eq!(err, vec![PublishProblem::OtherInLibrary(e.transcript())]);
    }

    #[test]
    fn other_in_library_with_replace() {
        let t = transcript();
        let audio = FinalizedAudio::new(&t, "a.m4b").unwrap();
        let e = entry(7);
        let p = PublishParams {
            replace: true,
            ..params(None)
        };
        let plan = plan_publication(&p, &t, Some(&audio), &book(), &[], Some(&e), None).unwrap();
        assert_eq!(plan.replaces(), Some(&e));
        assert!(plan.entry_at("h").unwrap().holds(t.id()));
    }
}
