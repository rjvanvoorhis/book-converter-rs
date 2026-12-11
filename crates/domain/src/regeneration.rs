//! Preflighting a request to re-render specific segments of an existing
//! transcript.

use std::collections::BTreeMap;

use crate::{
    ids::{SegmentId, TranscriptId, VoiceId},
    transcript::Transcript,
};

/// How a regeneration changes what a segment says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SpokenEdit {
    /// Keep the segment's current override (or none).
    #[default]
    Keep,
    /// Say this instead of the segment's text.
    Set(String),
    /// Drop any override: say the segment's text again.
    Clear,
}

/// What to change about one segment when re-rendering it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TargetEdit {
    /// The voice to render with; `None` keeps the recorded voice.
    pub voice: Option<VoiceId>,
    /// What to say.
    pub spoken: SpokenEdit,
}

/// A request to re-render some of a transcript's segments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegenerateParams {
    /// The transcript to repair.
    pub transcript: TranscriptId,
    /// The segments to re-render, each with what to change about it: an
    /// optional voice override (`None` keeps the voice the segment was last
    /// rendered with) and an optional spoken-text edit.
    pub targets: BTreeMap<SegmentId, TargetEdit>,
}

/// A problem found while preflighting a regeneration request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegenerateProblem {
    /// `targets` was empty.
    #[error("no segments were requested")]
    NoSegments,
    /// A requested segment isn't in the transcript.
    #[error("no such segment: {0}")]
    UnknownSegment(SegmentId),
    /// The segment is already in the finished audiobook: its clip is gone and
    /// its audio can no longer change.
    #[error("segment {0} is already in the finished audiobook and can no longer be edited")]
    Sealed(SegmentId),
    /// A requested spoken-text override is empty or blank.
    #[error("segment {0}: spoken text must not be empty")]
    EmptySpokenText(SegmentId),
}

/// One segment to re-render, with its voice resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegenerationTarget {
    /// The segment to replace.
    pub segment: SegmentId,
    /// The voice to render with: the override, or the recorded voice.
    pub voice: VoiceId,
    /// The segment's source text, before pronunciation overrides.
    pub text: String,
    /// The override to render from and store; `None` speaks `text`.
    pub spoken: Option<String>,
}

impl RegenerationTarget {
    /// The text to send through pronunciation and on to the engine:
    /// [`Self::spoken`] if set, otherwise [`Self::text`].
    #[must_use]
    pub fn spoken_text(&self) -> &str {
        self.spoken.as_deref().unwrap_or(&self.text)
    }
}

/// Resolves `params.targets` against `transcript`, returning one
/// [`RegenerationTarget`] per requested segment in ascending segment order.
///
/// The caller passes the transcript it fetched by `params.transcript`; this
/// function does not compare the two ids.
///
/// # Errors
/// Returns every problem found, not just the first:
/// - [`RegenerateProblem::NoSegments`] if `params.targets` is empty.
/// - [`RegenerateProblem::UnknownSegment`] for each requested segment that
///   isn't in `transcript`.
/// - [`RegenerateProblem::Sealed`] for each requested segment that is
///   already sealed into the finished audiobook.
/// - [`RegenerateProblem::EmptySpokenText`] for each [`SpokenEdit::Set`]
///   that is blank.
///
/// A [`SpokenEdit::Set`] is trimmed, and one equal to the segment's own text
/// resolves to no override. [`SpokenEdit::Keep`] carries the segment's
/// current override; [`SpokenEdit::Clear`] drops it.
///
/// # Examples
///
/// ```
/// use std::collections::BTreeMap;
/// use domain::duration::Millis;
/// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
/// use domain::regeneration::{
///     plan_regeneration, RegenerateParams, RegenerateProblem, SpokenEdit, TargetEdit,
/// };
/// use domain::markup::Marks;
/// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
/// use domain::utterances::Utterance;
/// use uuid::Uuid;
///
/// fn segment(id: u32, text: &str) -> Segment {
///     Segment {
///         id: SegmentId::new(id),
///         chapter: ChapterIdx::new(0),
///         speaker: SpeakerRef::Narrator,
///         text: text.to_owned(),
///         marks: Marks::none(),
///         spoken: None,
///         render: Rendered {
///             voice: VoiceId::parse("en-US-Jenny").unwrap(),
///             utterance: Utterance::plain(text),
///             clip: ClipRef::from_uuid(Uuid::nil()),
///             duration: Millis::new(1000),
///         },
///     }
/// }
///
/// let id = TranscriptId::from_uuid(Uuid::nil());
/// let transcript = Transcript::new(
///     id,
///     BookId::from_uuid(Uuid::nil()),
///     EngineId::parse("azure-tts")?,
///     vec![],
///     vec![segment(0, "Zero."), segment(1, "One."), segment(2, "Two.")],
/// )?;
///
/// // One default-voice target and one overridden target, reported in
/// // ascending segment order regardless of insertion order.
/// let override_voice = VoiceId::parse("en-US-Guy")?;
/// let mut targets = BTreeMap::new();
/// targets.insert(
///     SegmentId::new(2),
///     TargetEdit { voice: Some(override_voice.clone()), spoken: SpokenEdit::Keep },
/// );
/// targets.insert(SegmentId::new(0), TargetEdit::default());
/// let planned = plan_regeneration(&RegenerateParams { transcript: id, targets }, &transcript)
///     .map_err(|problems| format!("{problems:?}"))?;
/// assert_eq!(planned.len(), 2);
/// assert_eq!(planned[0].segment, SegmentId::new(0));
/// assert_eq!(planned[0].voice, VoiceId::parse("en-US-Jenny")?);
/// assert_eq!(planned[0].text, "Zero.");
/// assert_eq!(planned[1].segment, SegmentId::new(2));
/// assert_eq!(planned[1].voice, override_voice);
/// assert_eq!(planned[1].spoken, None);
/// assert_eq!(planned[1].spoken_text(), "Two.");
///
/// // A `Set` is trimmed and resolved; one equal to the text is no override.
/// let set = |s: &str| TargetEdit { voice: None, spoken: SpokenEdit::Set(s.to_owned()) };
/// let mut targets = BTreeMap::new();
/// targets.insert(SegmentId::new(0), set("  ZEE-ro.  "));
/// targets.insert(SegmentId::new(1), set(" One. "));
/// let planned = plan_regeneration(&RegenerateParams { transcript: id, targets }, &transcript)
///     .map_err(|problems| format!("{problems:?}"))?;
/// assert_eq!(planned[0].spoken.as_deref(), Some("ZEE-ro."));
/// assert_eq!(planned[0].spoken_text(), "ZEE-ro.");
/// assert_eq!(planned[1].spoken, None);
///
/// // `Keep` carries an existing override; `Clear` drops it.
/// let mut edited = transcript.clone();
/// edited.replace_render(
///     SegmentId::new(1),
///     edited.segments()[1].render.clone(),
///     Some("WUN.".to_owned()),
/// )?;
/// let mut targets = BTreeMap::new();
/// targets.insert(SegmentId::new(1), TargetEdit::default());
/// let planned = plan_regeneration(&RegenerateParams { transcript: id, targets }, &edited)
///     .map_err(|problems| format!("{problems:?}"))?;
/// assert_eq!(planned[0].spoken.as_deref(), Some("WUN."));
/// let mut targets = BTreeMap::new();
/// targets.insert(SegmentId::new(1), TargetEdit { voice: None, spoken: SpokenEdit::Clear });
/// let planned = plan_regeneration(&RegenerateParams { transcript: id, targets }, &edited)
///     .map_err(|problems| format!("{problems:?}"))?;
/// assert_eq!(planned[0].spoken, None);
///
/// // A blank override is reported.
/// let mut targets = BTreeMap::new();
/// targets.insert(SegmentId::new(0), set("   "));
/// assert_eq!(
///     plan_regeneration(&RegenerateParams { transcript: id, targets }, &transcript),
///     Err(vec![RegenerateProblem::EmptySpokenText(SegmentId::new(0))]),
/// );
///
/// // No targets at all.
/// let empty = RegenerateParams { transcript: id, targets: BTreeMap::new() };
/// assert_eq!(
///     plan_regeneration(&empty, &transcript),
///     Err(vec![RegenerateProblem::NoSegments]),
/// );
///
/// // Every unknown segment is reported, not just the first.
/// let mut targets = BTreeMap::new();
/// targets.insert(SegmentId::new(7), TargetEdit::default());
/// targets.insert(SegmentId::new(9), TargetEdit::default());
/// assert_eq!(
///     plan_regeneration(&RegenerateParams { transcript: id, targets }, &transcript),
///     Err(vec![
///         RegenerateProblem::UnknownSegment(SegmentId::new(7)),
///         RegenerateProblem::UnknownSegment(SegmentId::new(9)),
///     ]),
/// );
///
/// // Sealed segments can't be regenerated; each one is reported.
/// let mut finalized = transcript.clone();
/// finalized.mark_finalized();
/// let mut targets = BTreeMap::new();
/// targets.insert(SegmentId::new(0), TargetEdit::default());
/// targets.insert(SegmentId::new(1), TargetEdit::default());
/// assert_eq!(
///     plan_regeneration(&RegenerateParams { transcript: id, targets }, &finalized),
///     Err(vec![
///         RegenerateProblem::Sealed(SegmentId::new(0)),
///         RegenerateProblem::Sealed(SegmentId::new(1)),
///     ]),
/// );
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn plan_regeneration(
    params: &RegenerateParams,
    transcript: &Transcript,
) -> Result<Vec<RegenerationTarget>, Vec<RegenerateProblem>> {
    if params.targets.is_empty() {
        return Err(vec![RegenerateProblem::NoSegments]);
    }

    let mut planned = Vec::with_capacity(params.targets.len());
    let mut problems = Vec::new();
    for (&id, edit) in &params.targets {
        let Some(segment) = transcript.segment(id) else {
            problems.push(RegenerateProblem::UnknownSegment(id));
            continue;
        };
        if transcript.is_sealed(id) {
            problems.push(RegenerateProblem::Sealed(id));
            continue;
        }
        let spoken = match &edit.spoken {
            SpokenEdit::Keep => segment.spoken.clone(),
            SpokenEdit::Clear => None,
            SpokenEdit::Set(text) => {
                let text = text.trim();
                if text.is_empty() {
                    problems.push(RegenerateProblem::EmptySpokenText(id));
                    continue;
                }
                (text != segment.text.trim()).then(|| text.to_owned())
            }
        };
        planned.push(RegenerationTarget {
            segment: id,
            voice: edit
                .voice
                .clone()
                .unwrap_or_else(|| segment.render.voice.clone()),
            text: segment.text.clone(),
            spoken,
        });
    }

    if problems.is_empty() {
        Ok(planned)
    } else {
        Err(problems)
    }
}
