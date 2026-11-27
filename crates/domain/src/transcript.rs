//! A rendered audiobook transcript: an ordered, internally consistent
//! sequence of spoken segments for one book, produced by one TTS engine.

use crate::{
    duration::Millis,
    ids::{
        BookId, ChapterIdx, ClipRef, DictId, EngineId, SegmentId, SpeakerId, TranscriptId, VoiceId,
    },
    markup::{Marks, MarkupError},
    utterances::Utterance,
};

/// Who speaks a [`Segment`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeakerRef {
    /// The book's narrator.
    Narrator,
    /// A specific character.
    Character(SpeakerId),
}

/// The rendered audio for a [`Segment`]'s utterance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    /// The voice used to render the utterance.
    pub voice: VoiceId,
    /// The text (and any IPA overrides) sent to the TTS engine.
    pub utterance: Utterance,
    /// The audio clip produced by the engine.
    pub clip: ClipRef,
    /// The clip's duration.
    pub duration: Millis,
}

/// One spoken unit of a [`Transcript`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// This segment's position in its transcript. Must equal the segment's
    /// index in [`Transcript::segments`].
    pub id: SegmentId,
    /// The chapter this segment belongs to.
    pub chapter: ChapterIdx,
    /// Who speaks this segment.
    pub speaker: SpeakerRef,
    /// The segment's source text, before pronunciation overrides.
    pub text: String,
    /// Formatting spans, as byte ranges into `text`. Never sent to a TTS
    /// engine.
    pub marks: Marks,
    /// What the engine is asked to say instead of `text`, when someone edited
    /// it (a respelled name, a tidied scream). `None`: `text` is spoken.
    /// Pronunciation dicts apply on top of either. Never empty or blank.
    pub spoken: Option<String>,
    /// The rendered audio for this segment.
    pub render: Rendered,
}

impl Segment {
    /// The text to send through pronunciation and on to the engine:
    /// [`Segment::spoken`] if set, otherwise [`Segment::text`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::duration::Millis;
    /// use domain::ids::{ChapterIdx, ClipRef, SegmentId, VoiceId};
    /// use domain::markup::Marks;
    /// use domain::transcript::{Rendered, Segment, SpeakerRef};
    /// use domain::utterances::Utterance;
    /// use uuid::Uuid;
    ///
    /// let mut segment = Segment {
    ///     id: SegmentId::new(0),
    ///     chapter: ChapterIdx::new(0),
    ///     speaker: SpeakerRef::Narrator,
    ///     text: "Tarrlok spoke.".to_owned(),
    ///     marks: Marks::none(),
    ///     spoken: None,
    ///     render: Rendered {
    ///         voice: VoiceId::parse("en-US-Jenny")?,
    ///         utterance: Utterance::plain("Tarrlok spoke."),
    ///         clip: ClipRef::from_uuid(Uuid::nil()),
    ///         duration: Millis::new(1000),
    ///     },
    /// };
    /// assert_eq!(segment.spoken_text(), "Tarrlok spoke.");
    ///
    /// segment.spoken = Some("TAR-lock spoke.".to_owned());
    /// assert_eq!(segment.spoken_text(), "TAR-lock spoke.");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn spoken_text(&self) -> &str {
        self.spoken.as_deref().unwrap_or(&self.text)
    }
}

/// Errors returned by [`Transcript::new`] and [`Transcript::replace_render`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TranscriptError {
    /// `segments` was empty; a transcript needs at least one segment.
    #[error("a transcript needs at least one segment")]
    Empty,
    /// A segment's `id` didn't match its position in `segments`.
    #[error("segment at index {index} has id {found}; ids must equal position")]
    IdMismatch { index: usize, found: SegmentId },
    /// A segment's chapter is earlier than the previous segment's.
    #[error("segment {0} goes back to an earlier chapter")]
    ChapterOrder(SegmentId),
    /// A segment's rendered duration is zero.
    #[error("segment {0} has zero duration")]
    ZeroDuration(SegmentId),
    /// No segment has the given id.
    #[error("no such segment: {0}")]
    UnknownSegment(SegmentId),
    /// The transcript has been finalized, so its audio can no longer change.
    #[error("the transcript has been finalized and can no longer be edited")]
    Finalized,
    /// A segment's spoken-text override is empty or blank.
    #[error("segment {0}: spoken text must not be empty")]
    EmptySpoken(SegmentId),
    /// A segment's formatting spans don't fit its text.
    #[error("segment {segment}: {source}")]
    Markup {
        /// The offending segment.
        segment: SegmentId,
        /// What was wrong with its spans.
        source: MarkupError,
    },
}

/// A [`Segment`] together with its start time within the transcript's
/// timeline, as produced by [`Transcript::timeline`].
///
/// A `TimelineEntry` cannot outlive the [`Segment`] it describes: `'a` is
/// borrowed directly from that segment (which in turn lives inside the
/// [`Transcript`] that produced this entry).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineEntry<'a> {
    /// The segment this entry describes, borrowed from the transcript.
    pub segment: &'a Segment,
    /// When this segment starts, relative to the start of the transcript.
    pub start: Millis,
}

impl TimelineEntry<'_> {
    /// Returns when this segment ends, relative to the start of the
    /// transcript.
    #[must_use]
    pub fn end(&self) -> Millis {
        self.start + self.segment.render.duration
    }
}

/// An ordered, internally consistent transcript for one book, rendered by
/// one TTS engine.
///
/// # Examples
///
/// ```
/// use domain::duration::Millis;
/// use domain::ids::{
///     BookId, ChapterIdx, ClipRef, DictId, EngineId, SegmentId, TranscriptId, VoiceId,
/// };
/// use domain::markup::{Marks, StyleSpan, TextStyle};
/// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript, TranscriptError};
/// use domain::utterances::Utterance;
/// use uuid::Uuid;
///
/// fn segment(id: u32, chapter: u32, duration_ms: u64) -> Segment {
///     Segment {
///         id: SegmentId::new(id),
///         chapter: ChapterIdx::new(chapter),
///         speaker: SpeakerRef::Narrator,
///         text: "Hello, world!".to_owned(),
///         marks: Marks::none(),
///         spoken: None,
///         render: Rendered {
///             voice: VoiceId::parse("en-US-Jenny").unwrap(),
///             utterance: Utterance::plain("Hello, world!"),
///             clip: ClipRef::from_uuid(Uuid::nil()),
///             duration: Millis::new(duration_ms),
///         },
///     }
/// }
///
/// let transcript = Transcript::new(
///     TranscriptId::from_uuid(Uuid::nil()),
///     BookId::from_uuid(Uuid::nil()),
///     EngineId::parse("azure-tts").unwrap(),
///     vec![DictId::from_uuid(Uuid::nil())],
///     vec![segment(0, 0, 1000), segment(1, 0, 500)],
/// )?;
///
/// assert_eq!(transcript.segments().len(), 2);
/// assert_eq!(transcript.total_duration(), Millis::new(1500));
///
/// let starts: Vec<u64> = transcript.timeline().map(|e| e.start.get()).collect();
/// assert_eq!(starts, vec![0, 1000]);
/// assert_eq!(transcript.timeline().last().unwrap().end(), transcript.total_duration());
///
/// // Segment ids must equal their position in the list.
/// let out_of_order = Transcript::new(
///     TranscriptId::from_uuid(Uuid::nil()),
///     BookId::from_uuid(Uuid::nil()),
///     EngineId::parse("azure-tts").unwrap(),
///     vec![],
///     vec![segment(1, 0, 1000)],
/// );
/// assert!(matches!(
///     out_of_order,
///     Err(TranscriptError::IdMismatch { index: 0, .. })
/// ));
///
/// // Formatting spans must fit the segment's text.
/// let mut styled = segment(0, 0, 1000);
/// styled.marks = Marks::new(vec![StyleSpan { range: 0..5, style: TextStyle::Italic }]).unwrap();
/// assert!(Transcript::new(
///     TranscriptId::from_uuid(Uuid::nil()),
///     BookId::from_uuid(Uuid::nil()),
///     EngineId::parse("azure-tts").unwrap(),
///     vec![],
///     vec![styled],
/// )
/// .is_ok());
///
/// let mut overlong = segment(0, 0, 1000);
/// overlong.marks = Marks::new(vec![StyleSpan { range: 0..99, style: TextStyle::Bold }]).unwrap();
/// assert!(matches!(
///     Transcript::new(
///         TranscriptId::from_uuid(Uuid::nil()),
///         BookId::from_uuid(Uuid::nil()),
///         EngineId::parse("azure-tts").unwrap(),
///         vec![],
///         vec![overlong],
///     ),
///     Err(TranscriptError::Markup { .. })
/// ));
/// # Ok::<(), TranscriptError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    id: TranscriptId,
    book: BookId,
    engine: EngineId,
    dicts: Vec<DictId>,
    segments: Vec<Segment>,
    revision: u64,
    finalized: bool,
}

impl Transcript {
    /// Creates a transcript, validating `segments`.
    ///
    /// # Errors
    /// - [`TranscriptError::Empty`] if `segments` is empty.
    /// - [`TranscriptError::IdMismatch`] if a segment's `id` doesn't equal
    ///   its index in `segments`.
    /// - [`TranscriptError::ChapterOrder`] if a segment's chapter is earlier
    ///   than the previous segment's.
    /// - [`TranscriptError::ZeroDuration`] if a segment's rendered duration
    ///   is zero.
    /// - [`TranscriptError::Markup`] if a segment's formatting spans don't
    ///   fit its text.
    /// - [`TranscriptError::EmptySpoken`] if a segment's spoken override is
    ///   blank.
    pub fn new(
        id: TranscriptId,
        book: BookId,
        engine: EngineId,
        dicts: Vec<DictId>,
        segments: Vec<Segment>,
    ) -> Result<Self, TranscriptError> {
        if segments.is_empty() {
            return Err(TranscriptError::Empty);
        }

        let mut prev_chapter = segments[0].chapter;
        for (idx, segment) in segments.iter().enumerate() {
            if usize::try_from(segment.id.get()).ok() != Some(idx) {
                return Err(TranscriptError::IdMismatch {
                    index: idx,
                    found: segment.id,
                });
            }

            if segment.chapter < prev_chapter {
                return Err(TranscriptError::ChapterOrder(segment.id));
            }

            if segment.render.duration.is_zero() {
                return Err(TranscriptError::ZeroDuration(segment.id));
            }

            segment
                .marks
                .fits(&segment.text)
                .map_err(|source| TranscriptError::Markup {
                    segment: segment.id,
                    source,
                })?;
            if segment
                .spoken
                .as_deref()
                .is_some_and(|s| s.trim().is_empty())
            {
                return Err(TranscriptError::EmptySpoken(segment.id));
            }
            prev_chapter = segment.chapter;
        }

        Ok(Self {
            id,
            book,
            engine,
            dicts,
            segments,
            revision: 0,
            finalized: false,
        })
    }

    /// Reconstructs a previously-persisted transcript, with an explicit
    /// `revision` instead of resetting it to `0` the way [`Self::new`] does
    /// for a freshly rendered one. Runs the exact same validation as `new`
    /// otherwise — for a repository adapter reconstructing a stored row;
    /// everything else (a freshly rendered transcript always starts at
    /// revision `0`) should use `new`. Without this, reloading an edited
    /// transcript (anything that called [`Self::replace_render`]) would
    /// silently lose its revision history, breaking every staleness check
    /// (`Analysis`/`FinalizedAudio`) made against it.
    ///
    /// # Errors
    /// See [`Self::new`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::duration::Millis;
    /// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
    /// use domain::markup::Marks;
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
    /// use domain::utterances::Utterance;
    /// use uuid::Uuid;
    ///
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
    ///
    /// let reloaded = Transcript::from_stored(
    ///     TranscriptId::from_uuid(Uuid::nil()),
    ///     BookId::from_uuid(Uuid::nil()),
    ///     EngineId::parse("azure-tts")?,
    ///     vec![],
    ///     vec![segment],
    ///     3,
    /// )?;
    /// assert_eq!(reloaded.revision(), 3);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn from_stored(
        id: TranscriptId,
        book: BookId,
        engine: EngineId,
        dicts: Vec<DictId>,
        segments: Vec<Segment>,
        revision: u64,
    ) -> Result<Self, TranscriptError> {
        let mut transcript = Self::new(id, book, engine, dicts, segments)?;
        transcript.revision = revision;
        Ok(transcript)
    }

    /// Returns the transcript's identifier.
    #[must_use]
    pub const fn id(&self) -> TranscriptId {
        self.id
    }

    /// Returns the id of the book this transcript renders.
    #[must_use]
    pub const fn book(&self) -> BookId {
        self.book
    }

    /// Returns the TTS engine used to render this transcript.
    #[must_use]
    pub const fn engine(&self) -> &EngineId {
        &self.engine
    }

    /// Returns the pronunciation dictionaries used to render this
    /// transcript.
    #[must_use]
    pub fn dicts(&self) -> &[DictId] {
        &self.dicts
    }

    /// Returns the transcript's segments, in order.
    #[must_use]
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    /// Returns the transcript's revision number, starting at `0`.
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether the transcript has been finalized: its m4b is the finished
    /// product and its per-segment clips have been (or are being) released,
    /// so its audio can no longer be edited. Its text stays readable.
    #[must_use]
    pub const fn is_finalized(&self) -> bool {
        self.finalized
    }

    /// Marks the transcript finalized, after which
    /// [`Self::replace_render`] refuses every edit. There is no way back:
    /// finalizing releases the clips an edit would need. Marking an
    /// already-finalized transcript again changes nothing.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::duration::Millis;
    /// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
    /// use domain::markup::Marks;
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript, TranscriptError};
    /// use domain::utterances::Utterance;
    /// use uuid::Uuid;
    ///
    /// let render = |duration_ms| Rendered {
    ///     voice: VoiceId::parse("en-US-Jenny").unwrap(),
    ///     utterance: Utterance::plain("Hello, world!"),
    ///     clip: ClipRef::from_uuid(Uuid::nil()),
    ///     duration: Millis::new(duration_ms),
    /// };
    /// let mut transcript = Transcript::new(
    ///     TranscriptId::from_uuid(Uuid::nil()),
    ///     BookId::from_uuid(Uuid::nil()),
    ///     EngineId::parse("azure-tts")?,
    ///     vec![],
    ///     vec![Segment {
    ///         id: SegmentId::new(0),
    ///         chapter: ChapterIdx::new(0),
    ///         speaker: SpeakerRef::Narrator,
    ///         text: "Hello, world!".to_owned(),
    ///         marks: Marks::none(),
    ///         spoken: None,
    ///         render: render(1000),
    ///     }],
    /// )?;
    /// assert!(!transcript.is_finalized());
    ///
    /// transcript.mark_finalized();
    /// assert!(transcript.is_finalized());
    ///
    /// // Its audio can no longer change, and nothing about it moves.
    /// let err = transcript.replace_render(SegmentId::new(0), render(2000), None);
    /// assert_eq!(err, Err(TranscriptError::Finalized));
    /// assert_eq!(transcript.total_duration(), Millis::new(1000));
    /// assert_eq!(transcript.revision(), 0);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn mark_finalized(&mut self) {
        self.finalized = true;
    }

    /// Returns the segment with the given `id`, if any.
    #[must_use]
    pub fn segment(&self, id: SegmentId) -> Option<&Segment> {
        self.segments.get(usize::try_from(id.get()).ok()?)
    }

    /// Returns the transcript's segments in order, each paired with its
    /// start time relative to the start of the transcript.
    ///
    /// The elided lifetime on `TimelineEntry<'_>` is `self`'s: each entry
    /// borrows its segment out of `self.segments`, so no entry can outlive
    /// the transcript it was computed from.
    pub fn timeline(&self) -> impl Iterator<Item = TimelineEntry<'_>> {
        self.segments.iter().scan(Millis::ZERO, |clock, segment| {
            let start = *clock;
            *clock = start + segment.render.duration;
            Some(TimelineEntry { segment, start })
        })
    }

    /// Returns the sum of every segment's rendered duration.
    #[must_use]
    pub fn total_duration(&self) -> Millis {
        self.segments
            .iter()
            .map(|segment| segment.render.duration)
            .sum()
    }

    /// Replaces segment `id`'s render with `render`, returning the previous
    /// one and bumping [`Self::revision`]. `spoken` is the override this
    /// render was made from; pass the segment's current [`Segment::spoken`]
    /// to keep it. The render and the override change together.
    ///
    /// # Errors
    /// - [`TranscriptError::Finalized`] if the transcript has been
    ///   finalized (see [`Self::mark_finalized`]).
    /// - [`TranscriptError::UnknownSegment`] if no segment has `id`.
    /// - [`TranscriptError::ZeroDuration`] if `render`'s duration is zero
    ///   (the same rule [`Self::new`] enforces; without it a saved transcript
    ///   could never be reloaded via [`Self::from_stored`]).
    /// - [`TranscriptError::EmptySpoken`] if `spoken` is a blank string.
    ///
    /// `self` is left unchanged in every case.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::duration::Millis;
    /// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
    /// use domain::markup::Marks;
    /// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript, TranscriptError};
    /// use domain::utterances::Utterance;
    /// use uuid::Uuid;
    ///
    /// fn render(duration_ms: u64) -> Rendered {
    ///     Rendered {
    ///         voice: VoiceId::parse("en-US-Jenny").unwrap(),
    ///         utterance: Utterance::plain("Hello, world!"),
    ///         clip: ClipRef::from_uuid(Uuid::nil()),
    ///         duration: Millis::new(duration_ms),
    ///     }
    /// }
    ///
    /// let mut transcript = Transcript::new(
    ///     TranscriptId::from_uuid(Uuid::nil()),
    ///     BookId::from_uuid(Uuid::nil()),
    ///     EngineId::parse("azure-tts").unwrap(),
    ///     vec![],
    ///     vec![Segment {
    ///         id: SegmentId::new(0),
    ///         chapter: ChapterIdx::new(0),
    ///         speaker: SpeakerRef::Narrator,
    ///         text: "Hello, world!".to_owned(),
    ///         marks: Marks::none(),
    ///         spoken: None,
    ///         render: render(1000),
    ///     }],
    /// )?;
    ///
    /// let old = transcript.replace_render(SegmentId::new(0), render(2000), None)?;
    /// assert_eq!(old.duration, Millis::new(1000));
    /// assert_eq!(transcript.total_duration(), Millis::new(2000));
    /// assert_eq!(transcript.revision(), 1);
    ///
    /// // An override is stored with the render; the text is untouched.
    /// transcript.replace_render(SegmentId::new(0), render(2000), Some("Hi, world.".to_owned()))?;
    /// assert_eq!(transcript.segments()[0].spoken.as_deref(), Some("Hi, world."));
    /// assert_eq!(transcript.segments()[0].text, "Hello, world!");
    /// assert_eq!(transcript.revision(), 2);
    ///
    /// // A blank override fails, leaving the transcript unchanged.
    /// let err = transcript.replace_render(SegmentId::new(0), render(500), Some("  ".to_owned()));
    /// assert!(matches!(err, Err(TranscriptError::EmptySpoken(_))));
    /// assert_eq!(transcript.revision(), 2);
    ///
    /// // An unknown segment id fails, leaving the transcript unchanged.
    /// let err = transcript.replace_render(SegmentId::new(1), render(500), None);
    /// assert!(matches!(err, Err(TranscriptError::UnknownSegment(_))));
    /// assert_eq!(transcript.total_duration(), Millis::new(2000));
    /// assert_eq!(transcript.revision(), 2);
    ///
    /// // A zero-duration render fails too, leaving the transcript unchanged.
    /// let err = transcript.replace_render(SegmentId::new(0), render(0), None);
    /// assert!(matches!(err, Err(TranscriptError::ZeroDuration(_))));
    /// assert_eq!(transcript.total_duration(), Millis::new(2000));
    /// assert_eq!(transcript.revision(), 2);
    /// # Ok::<(), TranscriptError>(())
    /// ```
    pub fn replace_render(
        &mut self,
        id: SegmentId,
        render: Rendered,
        spoken: Option<String>,
    ) -> Result<Rendered, TranscriptError> {
        if self.finalized {
            return Err(TranscriptError::Finalized);
        }
        let idx = usize::try_from(id.get())
            .ok()
            .filter(|&i| i < self.segments.len())
            .ok_or(TranscriptError::UnknownSegment(id))?;
        if render.duration.is_zero() {
            return Err(TranscriptError::ZeroDuration(id));
        }
        if spoken.as_deref().is_some_and(|s| s.trim().is_empty()) {
            return Err(TranscriptError::EmptySpoken(id));
        }
        let segment = &mut self.segments[idx];
        segment.spoken = spoken;
        let old = std::mem::replace(&mut segment.render, render);
        self.revision += 1;
        Ok(old)
    }
}
