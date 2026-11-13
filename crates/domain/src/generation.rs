//! Preflighting an audiobook generation request before any rendering work
//! starts.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    attribution::{Attribution, ContentHash, SpeakerLabel},
    casting::{Casting, CastingError, UncastPolicy},
    engine::Capability,
    ids::{BookId, DictId, EngineId, SpeakerId, VoiceId},
    lexicon::Lexicon,
    pronunciation::PronunciationDict,
    speaker::Speaker,
    transcript::SpeakerRef,
};

/// How speakers other than the narrator should be voiced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Narration {
    /// Every line is read by the narrator.
    NarratorOnly,
    /// Attributed dialogue uses its speaker's cast voice.
    Cast {
        /// What to do with a speaker who has no assigned voice.
        uncast: UncastPolicy,
    },
}

/// A request to generate an audiobook from an already-extracted book.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerateParams {
    /// The book to generate.
    pub book: BookId,
    /// The TTS engine to render with.
    pub engine: EngineId,
    /// The narrator's voice.
    pub narrator: VoiceId,
    /// Pronunciation dictionaries to apply, in precedence order (later
    /// overrides earlier).
    pub dicts: Vec<DictId>,
    /// How to voice non-narrator speakers.
    pub narration: Narration,
}

/// A read-only snapshot of everything [`plan_generation`] needs to validate a
/// request. `domain` can't query a voice catalog, engine registry, or
/// repository itself, so the caller assembles this once up front.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationContext {
    /// Registered engines and the capabilities each supports. An engine's
    /// mere presence as a key means it's known to exist.
    pub engines: BTreeMap<EngineId, BTreeSet<Capability>>,
    /// The voices each engine offers.
    pub voices: BTreeMap<EngineId, BTreeSet<VoiceId>>,
    /// Available pronunciation dictionaries, by id.
    pub dicts: BTreeMap<DictId, PronunciationDict>,
    /// Known speakers, for resolving raw labels.
    pub speakers: Vec<Speaker>,
    /// The book's current content hash, for checking attribution staleness.
    pub content_hash: ContentHash,
    /// The book's attribution, if it has one.
    pub attribution: Option<Attribution>,
    /// The casting for `GenerateParams::engine`, if one exists.
    pub casting: Option<Casting>,
}

/// A problem found while preflighting a generation request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    /// The requested engine isn't registered.
    #[error("no such engine: {0}")]
    UnknownEngine(EngineId),
    /// The requested narrator voice isn't offered by the engine.
    #[error("engine {engine} does not offer voice {voice}")]
    UnknownVoice {
        /// The requested engine.
        engine: EngineId,
        /// The voice it doesn't offer.
        voice: VoiceId,
    },
    /// A requested dictionary doesn't exist.
    #[error("no such pronunciation dict: {0}")]
    UnknownDict(DictId),
    /// A dictionary requires a capability the engine doesn't support.
    #[error("dict {dict} requires {capability:?}, which the engine doesn't support")]
    MissingCapability {
        /// The dict requiring the capability.
        dict: DictId,
        /// The unsupported capability.
        capability: Capability,
    },
    /// A raw speaker label didn't match any known speaker's name or alias.
    #[error("no speaker matches label {0:?}")]
    UnresolvedLabel(SpeakerLabel),
    /// A resolved speaker has no assigned voice, under
    /// [`UncastPolicy::Reject`].
    #[error("speaker {0} has no assigned voice")]
    UncastSpeaker(SpeakerId),
}

/// A validated, ready-to-run generation plan.
#[derive(Debug, Clone)]
pub struct Plan {
    book: BookId,
    engine: EngineId,
    narrator: VoiceId,
    lexicon: Lexicon,
    narration: Narration,
}

impl Plan {
    /// Returns the id of the book to generate.
    #[must_use]
    pub const fn book(&self) -> BookId {
        self.book
    }

    /// Returns the engine to render with.
    #[must_use]
    pub const fn engine(&self) -> &EngineId {
        &self.engine
    }

    /// Returns the narrator's voice.
    #[must_use]
    pub const fn narrator(&self) -> &VoiceId {
        &self.narrator
    }

    /// Returns the compiled pronunciation lexicon.
    #[must_use]
    pub const fn lexicon(&self) -> &Lexicon {
        &self.lexicon
    }

    /// Returns the effective narration — may differ from what was
    /// requested: a [`Narration::Cast`] request falls back to
    /// [`Narration::NarratorOnly`] when the book has no attribution, or a
    /// stale one.
    #[must_use]
    pub const fn narration(&self) -> &Narration {
        &self.narration
    }
}

/// Resolves `label` to a known speaker by exact (case-sensitive) match on
/// name or alias.
fn resolve_label(label: &SpeakerLabel, speakers: &[Speaker]) -> Option<SpeakerId> {
    speakers
        .iter()
        .find(|s| s.name() == label.as_str() || s.aliases().contains(label.as_str()))
        .map(Speaker::id)
}

/// Resolves one segment's raw speaker label to who actually speaks it and
/// the voice to render it with, under `narration`.
///
/// `label` is `None` for narrator text. Under [`Narration::NarratorOnly`] —
/// whether requested outright or produced by [`plan_generation`]'s
/// no-attribution fallback — every segment is read by the narrator
/// regardless of `label`. Under [`Narration::Cast`], a `Some` label is
/// resolved against `speakers` by exact name/alias match and then against
/// `casting` (if any) via [`Casting::resolve`]; a missing `casting` is
/// treated the same as an empty one.
///
/// [`plan_generation`] uses this same function to validate an attribution's
/// spans, so the two never drift apart.
///
/// # Errors
/// - [`Problem::UnresolvedLabel`] if `label` doesn't match any speaker's
///   name or alias.
/// - [`Problem::UncastSpeaker`] if the resolved speaker has no assigned
///   voice and `uncast` is [`UncastPolicy::Reject`].
///
/// # Examples
///
/// ```
/// use domain::casting::{Casting, UncastPolicy};
/// use domain::generation::{Narration, Problem, resolve_speaker};
/// use domain::attribution::SpeakerLabel;
/// use domain::ids::{EngineId, SpeakerId, VoiceId};
/// use domain::speaker::Speaker;
/// use domain::transcript::SpeakerRef;
/// use uuid::Uuid;
///
/// let narrator_voice = VoiceId::parse("en-US-Guy")?;
///
/// // Narrator text (no label) is always the narrator, in any narration mode.
/// assert_eq!(
///     resolve_speaker(None, &Narration::Cast { uncast: UncastPolicy::Reject }, &[], None, &narrator_voice)?,
///     (SpeakerRef::Narrator, narrator_voice.clone()),
/// );
///
/// // Under `NarratorOnly`, even a labeled line is read by the narrator.
/// let label = SpeakerLabel::parse("Gandalf")?;
/// assert_eq!(
///     resolve_speaker(Some(&label), &Narration::NarratorOnly, &[], None, &narrator_voice)?,
///     (SpeakerRef::Narrator, narrator_voice.clone()),
/// );
///
/// // Under `Cast`, a resolved, cast speaker gets their assigned voice.
/// let gandalf_id = SpeakerId::from_uuid(Uuid::nil());
/// let gandalf = Speaker::new(gandalf_id, "Gandalf")?;
/// let gandalf_voice = VoiceId::parse("en-US-Davis")?;
/// let mut casting = Casting::new(EngineId::parse("azure-tts")?);
/// casting.assign(gandalf_id, gandalf_voice.clone());
///
/// let cast = Narration::Cast { uncast: UncastPolicy::Reject };
/// assert_eq!(
///     resolve_speaker(Some(&label), &cast, &[gandalf], Some(&casting), &narrator_voice)?,
///     (SpeakerRef::Character(gandalf_id), gandalf_voice),
/// );
///
/// // An unknown label fails to resolve at all...
/// let stranger = SpeakerLabel::parse("A STRANGER")?;
/// assert_eq!(
///     resolve_speaker(Some(&stranger), &cast, &[], None, &narrator_voice),
///     Err(Problem::UnresolvedLabel(stranger)),
/// );
///
/// // ...and a known but uncast speaker fails under `Reject`.
/// let bilbo_id = SpeakerId::from_uuid(Uuid::from_u128(1));
/// let bilbo = Speaker::new(bilbo_id, "Bilbo")?;
/// let bilbo_label = SpeakerLabel::parse("Bilbo")?;
/// assert_eq!(
///     resolve_speaker(Some(&bilbo_label), &cast, &[bilbo], None, &narrator_voice),
///     Err(Problem::UncastSpeaker(bilbo_id)),
/// );
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn resolve_speaker(
    label: Option<&SpeakerLabel>,
    narration: &Narration,
    speakers: &[Speaker],
    casting: Option<&Casting>,
    narrator: &VoiceId,
) -> Result<(SpeakerRef, VoiceId), Problem> {
    let Narration::Cast { uncast } = *narration else {
        return Ok((SpeakerRef::Narrator, narrator.clone()));
    };
    let Some(label) = label else {
        return Ok((SpeakerRef::Narrator, narrator.clone()));
    };

    let speaker_id =
        resolve_label(label, speakers).ok_or_else(|| Problem::UnresolvedLabel(label.clone()))?;
    let voice = match casting {
        Some(casting) => {
            casting.resolve(&SpeakerRef::Character(speaker_id), narrator.clone(), uncast)
        }
        None if uncast == UncastPolicy::UseNarrator => Ok(narrator.clone()),
        None => Err(CastingError::Uncast(speaker_id)),
    }
    .map_err(|CastingError::Uncast(id)| Problem::UncastSpeaker(id))?;

    Ok((SpeakerRef::Character(speaker_id), voice))
}

/// Validates `params` against `ctx`, returning a ready-to-run [`Plan`] or
/// every [`Problem`] found (not just the first).
///
/// Checks: the engine exists; the narrator voice exists; every dict exists
/// and the engine supports its required capabilities; and, only when the
/// effective narration is [`Narration::Cast`] (see [`Plan::narration`] for
/// when it isn't), that every attributed label resolves to a known speaker
/// and every resolved speaker has a voice.
///
/// # Errors
/// Returns every [`Problem`] found, rather than stopping at the first, so a
/// caller can show a complete report.
///
/// # Examples
///
/// ```
/// use std::collections::{BTreeMap, BTreeSet};
/// use domain::attribution::ContentHash;
/// use domain::casting::UncastPolicy;
/// use domain::generation::{GenerateParams, GenerationContext, Narration, Problem, plan_generation};
/// use domain::ids::{BookId, DictId, EngineId, VoiceId};
/// use uuid::Uuid;
///
/// let mut voices = BTreeMap::new();
/// voices.insert(
///     EngineId::parse("azure-tts").unwrap(),
///     BTreeSet::from([VoiceId::parse("en-US-Jenny").unwrap()]),
/// );
/// let mut engines = BTreeMap::new();
/// engines.insert(EngineId::parse("azure-tts").unwrap(), BTreeSet::new());
///
/// let ctx = GenerationContext {
///     engines,
///     voices,
///     dicts: BTreeMap::new(),
///     speakers: Vec::new(),
///     content_hash: ContentHash::new("hash-v1").unwrap(),
///     attribution: None,
///     casting: None,
/// };
///
/// // A clean narrator-only request succeeds.
/// let params = GenerateParams {
///     book: BookId::from_uuid(Uuid::nil()),
///     engine: EngineId::parse("azure-tts").unwrap(),
///     narrator: VoiceId::parse("en-US-Jenny").unwrap(),
///     dicts: vec![],
///     narration: Narration::NarratorOnly,
/// };
/// let plan = plan_generation(&params, &ctx).unwrap();
/// assert_eq!(plan.narration(), &Narration::NarratorOnly);
///
/// // Requesting Cast with no attribution silently falls back to narrator-only.
/// let cast_params = GenerateParams {
///     narration: Narration::Cast { uncast: UncastPolicy::Reject },
///     ..params
/// };
/// let plan = plan_generation(&cast_params, &ctx).unwrap();
/// assert_eq!(plan.narration(), &Narration::NarratorOnly);
///
/// // A request with multiple problems reports all of them, not just the first.
/// let broken = GenerateParams {
///     book: BookId::from_uuid(Uuid::nil()),
///     engine: EngineId::parse("no-such-engine").unwrap(),
///     narrator: VoiceId::parse("en-US-Jenny").unwrap(),
///     dicts: vec![DictId::from_uuid(Uuid::nil())],
///     narration: Narration::NarratorOnly,
/// };
/// let problems = plan_generation(&broken, &ctx).unwrap_err();
/// assert!(problems.contains(&Problem::UnknownEngine(EngineId::parse("no-such-engine").unwrap())));
/// assert!(problems.contains(&Problem::UnknownDict(DictId::from_uuid(Uuid::nil()))));
/// ```
pub fn plan_generation(
    params: &GenerateParams,
    ctx: &GenerationContext,
) -> Result<Plan, Vec<Problem>> {
    let mut problems = Vec::new();

    let engine_caps = ctx.engines.get(&params.engine);
    if engine_caps.is_none() {
        problems.push(Problem::UnknownEngine(params.engine.clone()));
    }

    let voice_known = ctx
        .voices
        .get(&params.engine)
        .is_some_and(|vs| vs.contains(&params.narrator));
    if !voice_known {
        problems.push(Problem::UnknownVoice {
            engine: params.engine.clone(),
            voice: params.narrator.clone(),
        });
    }

    let mut found_dicts = Vec::new();
    for dict_id in &params.dicts {
        match ctx.dicts.get(dict_id) {
            Some(dict) => {
                if let Some(caps) = engine_caps {
                    for required in dict.required_capabilities() {
                        if !caps.contains(&required) {
                            problems.push(Problem::MissingCapability {
                                dict: *dict_id,
                                capability: required,
                            });
                        }
                    }
                }
                found_dicts.push(dict.clone());
            }
            None => problems.push(Problem::UnknownDict(*dict_id)),
        }
    }

    let narration = match params.narration {
        Narration::NarratorOnly => Narration::NarratorOnly,
        Narration::Cast { uncast } => match &ctx.attribution {
            Some(attribution) if !attribution.is_stale(&ctx.content_hash) => {
                let effective = Narration::Cast { uncast };
                for span in attribution.spans() {
                    if let Err(problem) = resolve_speaker(
                        Some(&span.label),
                        &effective,
                        &ctx.speakers,
                        ctx.casting.as_ref(),
                        &params.narrator,
                    ) {
                        problems.push(problem);
                    }
                }

                effective
            }
            // No attribution, or a stale one: silently fall back to
            // narrator-only, per the documented generation semantics.
            _ => Narration::NarratorOnly,
        },
    };

    if problems.is_empty() {
        Ok(Plan {
            book: params.book,
            engine: params.engine.clone(),
            narrator: params.narrator.clone(),
            lexicon: Lexicon::compile(&found_dicts),
            narration,
        })
    } else {
        Err(problems)
    }
}
