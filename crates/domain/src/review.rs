//! Per-segment human triage state: a reviewer's own record of which
//! segments they've looked at and what they decided, kept separate from
//! [`crate::analysis::Analysis`]'s automated findings.

use std::collections::BTreeMap;

use crate::{
    ids::{SegmentId, TranscriptId},
    transcript::Transcript,
};

/// A human reviewer's verdict on one segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStatus {
    /// Looked at, no issue found.
    Ok,
    /// Looked at, needs attention.
    Flagged,
    /// Looked at, and a fix (e.g. a regeneration) has already been staged.
    Fixed,
}

/// One segment's review entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentReview {
    /// The reviewer's verdict.
    pub status: ReviewStatus,
    /// An optional free-text note. Never `Some("")`: see [`Review::set`].
    pub note: Option<String>,
}

/// Errors returned by [`Review::set`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReviewError {
    /// `set` was called for a segment the transcript doesn't have.
    #[error("no such segment: {0}")]
    UnknownSegment(SegmentId),
}

/// Which of a transcript's segments a human has reviewed, and what they
/// decided.
///
/// Absence from the review is "unreviewed" — only explicit decisions are
/// recorded, nothing defaults to [`ReviewStatus::Ok`]. Unlike
/// [`crate::analysis::Analysis`] or [`crate::finalized_audio::FinalizedAudio`],
/// this has no staleness-by-revision concept: a [`SegmentId`] is a stable
/// position, and nothing in this codebase re-segments an already-rendered
/// [`Transcript`], so a review entry never needs invalidating out from under
/// the segment it describes.
///
/// # Examples
///
/// ```
/// use domain::ids::{BookId, ChapterIdx, ClipRef, DictId, EngineId, SegmentId, TranscriptId, VoiceId};
/// use domain::review::{Review, ReviewError, ReviewStatus};
/// use domain::markup::Marks;
/// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
/// use domain::utterances::Utterance;
/// use domain::duration::Millis;
/// use uuid::Uuid;
///
/// fn segment(id: u32) -> Segment {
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
///             clip: ClipRef::from_uuid(Uuid::nil()),
///             duration: Millis::new(1000),
///         },
///     }
/// }
///
/// let transcript = Transcript::new(
///     TranscriptId::from_uuid(Uuid::nil()),
///     BookId::from_uuid(Uuid::nil()),
///     EngineId::parse("azure-tts").unwrap(),
///     vec![DictId::from_uuid(Uuid::nil())],
///     vec![segment(0), segment(1)],
/// )
/// .unwrap();
///
/// let mut review = Review::new(transcript.id());
/// assert_eq!(review.get(SegmentId::new(0)), None);
///
/// review.set(&transcript, SegmentId::new(0), ReviewStatus::Flagged, Some("garbled".to_owned()))?;
/// assert_eq!(review.get(SegmentId::new(0)).unwrap().status, ReviewStatus::Flagged);
/// assert_eq!(review.get(SegmentId::new(1)), None);
///
/// // An empty note is treated the same as no note.
/// review.set(&transcript, SegmentId::new(1), ReviewStatus::Ok, Some(String::new()))?;
/// assert_eq!(review.get(SegmentId::new(1)).unwrap().note, None);
///
/// // Setting again replaces the previous entry outright.
/// review.set(&transcript, SegmentId::new(0), ReviewStatus::Fixed, None)?;
/// assert_eq!(review.get(SegmentId::new(0)).unwrap().status, ReviewStatus::Fixed);
/// assert_eq!(review.entries().len(), 2);
///
/// // A segment the transcript doesn't have is rejected.
/// assert_eq!(
///     review.set(&transcript, SegmentId::new(99), ReviewStatus::Ok, None),
///     Err(ReviewError::UnknownSegment(SegmentId::new(99))),
/// );
/// # Ok::<(), ReviewError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    transcript: TranscriptId,
    entries: BTreeMap<SegmentId, SegmentReview>,
}

impl Review {
    /// Creates an empty review for `transcript` — every segment starts
    /// unreviewed.
    #[must_use]
    pub const fn new(transcript: TranscriptId) -> Self {
        Self {
            transcript,
            entries: BTreeMap::new(),
        }
    }

    /// Returns the id of the transcript this review is about.
    #[must_use]
    pub const fn transcript(&self) -> TranscriptId {
        self.transcript
    }

    /// Reconstructs a previously-persisted [`Review`] from its stored
    /// fields, trusting it was already validated once by [`Self::set`]
    /// before being saved — no re-validation against a live [`Transcript`]
    /// happens here (a repository's `get` has no `&Transcript` to validate
    /// against). For a repository adapter reconstructing a stored row;
    /// everything else should use [`Self::new`]/[`Self::set`], for the same
    /// reason [`crate::analysis::Analysis::from_stored`] exists instead of
    /// re-deriving validation from a possibly-unavailable live aggregate.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeMap;
    ///
    /// use domain::ids::{SegmentId, TranscriptId};
    /// use domain::review::{Review, ReviewStatus, SegmentReview};
    /// use uuid::Uuid;
    ///
    /// let mut entries = BTreeMap::new();
    /// entries.insert(
    ///     SegmentId::new(0),
    ///     SegmentReview { status: ReviewStatus::Ok, note: None },
    /// );
    ///
    /// let reloaded = Review::from_stored(TranscriptId::from_uuid(Uuid::nil()), entries);
    /// assert_eq!(reloaded.entries().len(), 1);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub const fn from_stored(
        transcript: TranscriptId,
        entries: BTreeMap<SegmentId, SegmentReview>,
    ) -> Self {
        Self {
            transcript,
            entries,
        }
    }

    /// Records a human verdict on `segment`, replacing any previous entry
    /// for it outright. An empty `note` is stored as `None`.
    ///
    /// # Errors
    /// [`ReviewError::UnknownSegment`] if `transcript` has no segment with
    /// this id.
    pub fn set(
        &mut self,
        transcript: &Transcript,
        segment: SegmentId,
        status: ReviewStatus,
        note: Option<String>,
    ) -> Result<(), ReviewError> {
        if transcript.segment(segment).is_none() {
            return Err(ReviewError::UnknownSegment(segment));
        }
        let note = note.filter(|n| !n.is_empty());
        self.entries.insert(segment, SegmentReview { status, note });
        Ok(())
    }

    /// Returns `segment`'s review entry, or `None` if it hasn't been
    /// reviewed yet.
    #[must_use]
    pub fn get(&self, segment: SegmentId) -> Option<&SegmentReview> {
        self.entries.get(&segment)
    }

    /// Returns every reviewed segment's entry.
    #[must_use]
    pub const fn entries(&self) -> &BTreeMap<SegmentId, SegmentReview> {
        &self.entries
    }
}
