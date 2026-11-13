//! Per-engine speaker-to-voice assignments.

use std::collections::BTreeMap;

use crate::{
    ids::{EngineId, SpeakerId, VoiceId},
    transcript::SpeakerRef,
};

/// What [`Casting::resolve`] should do when a [`SpeakerRef::Character`] has
/// no assigned voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UncastPolicy {
    /// Fail with [`CastingError::Uncast`].
    Reject,
    /// Fall back to the narrator's voice.
    UseNarrator,
}

/// Errors returned by [`Casting::resolve`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CastingError {
    /// The speaker has no assigned voice, and [`UncastPolicy::Reject`] was in
    /// effect.
    #[error("speaker {0} has no assigned voice")]
    Uncast(SpeakerId),
}

/// One engine's `speaker -> voice` assignments.
///
/// Assigning a voice doesn't validate that the engine actually offers it —
/// per the project's voice-handling decision, `VoiceId`s are discovered and
/// cached elsewhere and only validated at use time, not when a casting is
/// built. The narrator's voice is a job parameter, not part of a casting;
/// see [`Casting::resolve`].
///
/// # Examples
///
/// ```
/// use domain::casting::{Casting, CastingError, UncastPolicy};
/// use domain::ids::{EngineId, SpeakerId, VoiceId};
/// use domain::transcript::SpeakerRef;
/// use uuid::Uuid;
///
/// let gandalf = SpeakerId::from_uuid(Uuid::nil());
/// let narrator_voice = VoiceId::parse("en-US-Guy")?;
/// let gandalf_voice = VoiceId::parse("en-US-Davis")?;
///
/// let mut casting = Casting::new(EngineId::parse("azure-tts")?);
/// casting.assign(gandalf, gandalf_voice.clone());
///
/// assert_eq!(
///     casting.resolve(&SpeakerRef::Character(gandalf), narrator_voice.clone(), UncastPolicy::Reject)?,
///     gandalf_voice,
/// );
/// assert_eq!(
///     casting.resolve(&SpeakerRef::Narrator, narrator_voice.clone(), UncastPolicy::Reject)?,
///     narrator_voice,
/// );
///
/// // An uncast speaker fails under `Reject`...
/// let other = SpeakerId::from_uuid(Uuid::from_u128(1));
/// assert!(matches!(
///     casting.resolve(&SpeakerRef::Character(other), narrator_voice.clone(), UncastPolicy::Reject),
///     Err(CastingError::Uncast(_))
/// ));
/// // ...but falls back to the narrator under `UseNarrator`.
/// assert_eq!(
///     casting.resolve(&SpeakerRef::Character(other), narrator_voice.clone(), UncastPolicy::UseNarrator)?,
///     narrator_voice,
/// );
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Casting {
    engine: EngineId,
    assignments: BTreeMap<SpeakerId, VoiceId>,
}

impl Casting {
    /// Creates an empty casting for `engine`.
    #[must_use]
    pub fn new(engine: EngineId) -> Self {
        Self {
            engine,
            assignments: BTreeMap::new(),
        }
    }

    /// Returns the engine this casting is for.
    #[must_use]
    pub const fn engine(&self) -> &EngineId {
        &self.engine
    }

    /// Returns the current speaker-to-voice assignments.
    #[must_use]
    pub const fn assignments(&self) -> &BTreeMap<SpeakerId, VoiceId> {
        &self.assignments
    }

    /// Assigns `voice` to `speaker`, replacing any previous assignment.
    pub fn assign(&mut self, speaker: SpeakerId, voice: VoiceId) {
        self.assignments.insert(speaker, voice);
    }

    /// Removes `speaker`'s voice assignment, if any, returning the previous
    /// voice.
    pub fn unassign(&mut self, speaker: SpeakerId) -> Option<VoiceId> {
        self.assignments.remove(&speaker)
    }

    /// Moves `old`'s voice assignment to `new`, as when two speakers are
    /// merged. A no-op if `old` has no assignment. If `new` already has one,
    /// it's kept — merging shouldn't silently override a deliberate choice
    /// already made for the surviving speaker — and `old`'s is just dropped.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::casting::Casting;
    /// use domain::ids::{EngineId, SpeakerId, VoiceId};
    /// use uuid::Uuid;
    ///
    /// let old = SpeakerId::from_uuid(Uuid::from_u128(1));
    /// let new = SpeakerId::from_uuid(Uuid::from_u128(2));
    /// let voice = VoiceId::parse("en-US-Davis")?;
    ///
    /// let mut casting = Casting::new(EngineId::parse("azure-tts")?);
    /// casting.assign(old, voice.clone());
    /// casting.reassign(old, new);
    /// assert_eq!(casting.assignments().get(&new), Some(&voice));
    /// assert!(!casting.assignments().contains_key(&old));
    ///
    /// // If `new` already has a voice, `old`'s is dropped rather than
    /// // overriding it.
    /// let other_voice = VoiceId::parse("en-US-Guy")?;
    /// casting.assign(old, other_voice.clone());
    /// casting.reassign(old, new);
    /// assert_eq!(casting.assignments().get(&new), Some(&voice));
    /// # Ok::<(), domain::ids::EmptyId>(())
    /// ```
    pub fn reassign(&mut self, old: SpeakerId, new: SpeakerId) {
        if let Some(voice) = self.assignments.remove(&old) {
            self.assignments.entry(new).or_insert(voice);
        }
    }

    /// Resolves `speaker` to a voice: the narrator always gets `narrator`; a
    /// character gets their assigned voice, or — per `uncast` — either an
    /// error or `narrator` if they have none.
    ///
    /// # Errors
    /// [`CastingError::Uncast`] if `speaker` is an unassigned character and
    /// `uncast` is [`UncastPolicy::Reject`].
    pub fn resolve(
        &self,
        speaker: &SpeakerRef,
        narrator: VoiceId,
        uncast: UncastPolicy,
    ) -> Result<VoiceId, CastingError> {
        let character = match speaker {
            SpeakerRef::Narrator => return Ok(narrator),
            SpeakerRef::Character(id) => *id,
        };

        match self.assignments.get(&character) {
            Some(voice) => Ok(voice.clone()),
            None => match uncast {
                UncastPolicy::Reject => Err(CastingError::Uncast(character)),
                UncastPolicy::UseNarrator => Ok(narrator),
            },
        }
    }
}
