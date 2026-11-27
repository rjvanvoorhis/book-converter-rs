//! Flagging a transcript's rendered segments for human review.

use std::{collections::BTreeSet, ops::Range};

use crate::{
    duration::Millis,
    ids::{SegmentId, TranscriptId},
    transcript::Transcript,
};

/// A kind of audio issue a [`Finding`] can flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueKind {
    /// An unexpectedly long stretch of silence.
    DeadAir,
    /// A noise artifact (clipping, static, a mouth click, ...).
    NoiseArtifact,
}

/// One flagged time range within a segment's rendered clip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The time range, relative to the start of the segment's clip, that
    /// this finding covers.
    pub range: Range<Millis>,
    /// What kind of issue was found.
    pub kind: IssueKind,
}

/// A segment's findings. Constructed as plain data; [`Analysis::new`]
/// enforces that it's never empty, in bounds, and well-ordered — the same
/// split [`crate::utterances::IpaSpan`] and [`crate::utterances::Utterance`]
/// use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentAnalysis {
    /// Which segment this is about.
    pub segment: SegmentId,
    /// The issues found in that segment's clip.
    pub findings: Vec<Finding>,
}

/// Errors returned by [`Analysis::new`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AnalysisError {
    /// A `SegmentAnalysis` referenced a segment not in the transcript.
    #[error("no such segment: {0}")]
    UnknownSegment(SegmentId),
    /// The same segment was flagged more than once.
    #[error("segment {0} is flagged more than once")]
    DuplicateSegment(SegmentId),
    /// A `SegmentAnalysis` had no findings.
    #[error("segment {0} has no findings")]
    NoFindings(SegmentId),
    /// A finding's range is empty or extends past its segment's clip
    /// duration.
    #[error("finding {index} for segment {segment} is empty or exceeds its clip duration")]
    OutOfBounds {
        /// The segment the offending finding belongs to.
        segment: SegmentId,
        /// The finding's index within that segment's findings.
        index: usize,
    },
    /// A finding starts before the previous finding (for the same segment)
    /// ended.
    #[error("finding {index} for segment {segment} overlaps or precedes the previous finding")]
    Unordered {
        /// The segment the offending finding belongs to.
        segment: SegmentId,
        /// The finding's index within that segment's findings.
        index: usize,
    },
}

/// Which segments of a transcript's render were flagged for review, and why.
///
/// Tied to the transcript's `revision` at the time it was computed, the same
/// way `FinalizedAudio` is: regenerating a segment invalidates any analysis
/// of its old audio, so [`Self::is_stale_for`] tells you when to recompute.
///
/// # Examples
///
/// ```
/// use domain::analysis::{Analysis, AnalysisError, Finding, IssueKind, SegmentAnalysis};
/// use domain::duration::Millis;
/// use domain::ids::{BookId, ChapterIdx, ClipRef, DictId, EngineId, SegmentId, TranscriptId, VoiceId};
/// use domain::markup::Marks;
/// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
/// use domain::utterances::Utterance;
/// use uuid::Uuid;
///
/// fn segment(id: u32, duration_ms: u64) -> Segment {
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
///     vec![segment(0, 2000), segment(1, 1500)],
/// )
/// .unwrap();
///
/// let flagged = vec![SegmentAnalysis {
///     segment: SegmentId::new(0),
///     findings: vec![Finding {
///         range: Millis::new(500)..Millis::new(800),
///         kind: IssueKind::DeadAir,
///     }],
/// }];
/// let analysis = Analysis::new(&transcript, flagged)?;
///
/// assert_eq!(analysis.flagged().len(), 1);
/// assert!(!analysis.is_stale_for(&transcript));
///
/// // A finding past the segment's clip duration is rejected.
/// let too_long = vec![SegmentAnalysis {
///     segment: SegmentId::new(0),
///     findings: vec![Finding {
///         range: Millis::new(1_900)..Millis::new(2_500),
///         kind: IssueKind::DeadAir,
///     }],
/// }];
/// assert!(matches!(
///     Analysis::new(&transcript, too_long),
///     Err(AnalysisError::OutOfBounds { index: 0, .. })
/// ));
///
/// // `from_stored` reconstructs a persisted value directly, without a live
/// // `Transcript` to validate against or derive `revision` from — for a
/// // repository adapter loading a saved row back, not for everyday use.
/// let reloaded = Analysis::from_stored(transcript.id(), 7, vec![]);
/// assert_eq!(reloaded.revision(), 7);
/// assert!(reloaded.flagged().is_empty());
/// # Ok::<(), AnalysisError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Analysis {
    transcript: TranscriptId,
    revision: u64,
    flagged: Vec<SegmentAnalysis>,
}

impl Analysis {
    /// Validates `flagged` against `transcript` and records the transcript's
    /// current revision.
    ///
    /// # Errors
    /// See [`AnalysisError`]'s variants.
    pub fn new(
        transcript: &Transcript,
        flagged: Vec<SegmentAnalysis>,
    ) -> Result<Self, AnalysisError> {
        let mut seen = BTreeSet::new();

        for sa in &flagged {
            let segment = transcript
                .segment(sa.segment)
                .ok_or(AnalysisError::UnknownSegment(sa.segment))?;

            if !seen.insert(sa.segment) {
                return Err(AnalysisError::DuplicateSegment(sa.segment));
            }

            if sa.findings.is_empty() {
                return Err(AnalysisError::NoFindings(sa.segment));
            }

            let duration = segment.render.duration;
            let mut prev_end = Millis::ZERO;
            for (index, finding) in sa.findings.iter().enumerate() {
                let Range { start, end } = finding.range;
                if start >= end || end > duration {
                    return Err(AnalysisError::OutOfBounds {
                        segment: sa.segment,
                        index,
                    });
                }
                if start < prev_end {
                    return Err(AnalysisError::Unordered {
                        segment: sa.segment,
                        index,
                    });
                }
                prev_end = end;
            }
        }

        Ok(Self {
            transcript: transcript.id(),
            revision: transcript.revision(),
            flagged,
        })
    }

    /// Reconstructs a previously-persisted [`Analysis`] from its stored
    /// fields, trusting it was already validated once by [`Self::new`]
    /// before being saved — no re-validation against a transcript happens
    /// here. For a repository adapter reconstructing a stored row; everything
    /// else should use [`Self::new`], for the same reason
    /// [`crate::finalized_audio::FinalizedAudio::from_stored`] exists instead
    /// of re-deriving `revision` from a possibly-not-matching live
    /// transcript.
    #[must_use]
    pub const fn from_stored(
        transcript: TranscriptId,
        revision: u64,
        flagged: Vec<SegmentAnalysis>,
    ) -> Self {
        Self {
            transcript,
            revision,
            flagged,
        }
    }

    /// Returns the id of the transcript this analysis is about.
    #[must_use]
    pub const fn transcript(&self) -> TranscriptId {
        self.transcript
    }

    /// Returns the transcript revision this analysis was computed against.
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// Returns the flagged segments and their findings.
    #[must_use]
    pub fn flagged(&self) -> &[SegmentAnalysis] {
        &self.flagged
    }

    /// Returns `true` if `current`'s revision has moved past the one this
    /// analysis was computed against, meaning the flagged audio may no
    /// longer exist.
    #[must_use]
    pub fn is_stale_for(&self, current: &Transcript) -> bool {
        current.revision() != self.revision
    }
}
