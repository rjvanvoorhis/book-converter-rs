//! `AudioProcessor` (probe clips for issues, clean dead air/artifacts),
//! `M4bWriter` (render an `M4bSpec` to an actual m4b file), `ClipStore`
//! (read/write audio clips by `ClipRef`), and `VoiceSampleStore` (read/write
//! a rendered sample clip per voice).

use std::future::Future;

use domain::{
    analysis::Finding,
    ids::{ClipRef, EngineId, TranscriptId, VoiceId},
    m4b::M4bSpec,
};

/// An opaque failure from a [`ClipStore`]'s backing store.
#[derive(Debug, thiserror::Error)]
#[error("clip store error: {0}")]
pub struct ClipStoreError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Resolves a [`ClipRef`] to wherever its audio actually lives.
///
/// Returns an opaque handle (a path, a URL, whatever `adapter-media` chose),
/// never the clip's bytes — large data crosses a port by handle, per
/// `docs/architecture.md`'s Decisions, the same treatment
/// `domain::finalized_audio::FinalizedAudio::path` gets.
pub trait ClipStore {
    /// Returns the handle for `clip`, or `None` if no such clip exists.
    ///
    /// # Errors
    /// [`ClipStoreError`] if the backing store fails.
    fn get(
        &self,
        clip: ClipRef,
    ) -> impl Future<Output = Result<Option<String>, ClipStoreError>> + Send;

    /// Reserves storage for `clip` (minted by
    /// [`crate::ports::system::IdGenerator::new_clip_ref`]), returning the
    /// handle a [`crate::ports::engine::TtsEngine`] should render its audio
    /// into.
    ///
    /// Takes a pre-minted [`ClipRef`] rather than minting its own — every
    /// other entity id in this codebase comes from `IdGenerator`, and a clip
    /// is no different.
    ///
    /// # Errors
    /// [`ClipStoreError`] if the backing store fails.
    fn reserve(&self, clip: ClipRef)
    -> impl Future<Output = Result<String, ClipStoreError>> + Send;
}

impl<T: ClipStore + Sync> ClipStore for &T {
    fn get(
        &self,
        clip: ClipRef,
    ) -> impl Future<Output = Result<Option<String>, ClipStoreError>> + Send {
        (**self).get(clip)
    }

    fn reserve(
        &self,
        clip: ClipRef,
    ) -> impl Future<Output = Result<String, ClipStoreError>> + Send {
        (**self).reserve(clip)
    }
}

/// An opaque failure from a [`VoiceSampleStore`]'s backing store.
#[derive(Debug, thiserror::Error)]
#[error("voice sample store error: {0}")]
pub struct VoiceSampleStoreError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Resolves a `(engine, voice)` pair to wherever its rendered sample clip
/// actually lives. Mirrors [`ClipStore`] exactly, but keyed by voice rather
/// than [`ClipRef`] — a sample has no staleness concept the way a
/// `Transcript`/`Analysis`/`FinalizedAudio` does: a voice, once it exists at
/// all (built-in, cloned, or added outside this app), is treated as
/// immutable, so a rendered sample is good forever.
pub trait VoiceSampleStore {
    /// Returns the handle for `engine`'s `voice` sample, or `None` if it
    /// hasn't been rendered yet.
    ///
    /// # Errors
    /// [`VoiceSampleStoreError`] if the backing store fails.
    fn get(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> impl Future<Output = Result<Option<String>, VoiceSampleStoreError>> + Send;

    /// Reserves storage for `engine`'s `voice` sample, returning the handle
    /// a [`crate::ports::engine::TtsEngine`] should render its audio into.
    ///
    /// Unlike [`ClipStore::reserve`], this takes no pre-minted id: `(engine,
    /// voice)` is already a stable key, so there's nothing for
    /// [`crate::ports::system::IdGenerator`] to mint.
    ///
    /// # Errors
    /// [`VoiceSampleStoreError`] if the backing store fails.
    fn reserve(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> impl Future<Output = Result<String, VoiceSampleStoreError>> + Send;
}

impl<T: VoiceSampleStore + Sync> VoiceSampleStore for &T {
    fn get(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> impl Future<Output = Result<Option<String>, VoiceSampleStoreError>> + Send {
        (**self).get(engine, voice)
    }

    fn reserve(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> impl Future<Output = Result<String, VoiceSampleStoreError>> + Send {
        (**self).reserve(engine, voice)
    }
}

/// An opaque failure from an [`AudioProcessor`].
#[derive(Debug, thiserror::Error)]
#[error("audio processor error: {0}")]
pub struct AudioProcessorError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Scans rendered clips for audio issues.
///
/// Grown one method at a time: only `probe` exists so far, for
/// `AnalyzeSegments`. A `clean` method (trim dead air, remove an artifact at
/// a given timestamp) is planned for `CleanSegments` but not built yet — see
/// `docs/architecture.md`'s Decisions.
pub trait AudioProcessor {
    /// Scans the audio at `clip` (a handle from [`ClipStore::get`]) and
    /// returns every issue found, if any — empty if the clip is clean.
    ///
    /// # Errors
    /// [`AudioProcessorError`] if the clip can't be read or scanning fails.
    fn probe(
        &self,
        clip: &str,
    ) -> impl Future<Output = Result<Vec<Finding>, AudioProcessorError>> + Send;
}

impl<T: AudioProcessor + Sync> AudioProcessor for &T {
    fn probe(
        &self,
        clip: &str,
    ) -> impl Future<Output = Result<Vec<Finding>, AudioProcessorError>> + Send {
        (**self).probe(clip)
    }
}

/// An opaque failure from an [`M4bWriter`].
#[derive(Debug, thiserror::Error)]
#[error("m4b writer error: {0}")]
pub struct M4bWriterError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Muxes a rendered transcript's clips into a finished m4b file.
///
/// `FinalizeAudiobook` is scoped to a **full rebuild only**: every call muxes
/// every one of `clips` from scratch per `spec`'s chapter marks, never a
/// partial splice of just what changed (see `docs/architecture.md`'s
/// Decisions — that needs `RegenerateSegments`/`CleanSegments` to exist
/// first, to produce something to splice around, and the exact mechanism is
/// still an open question).
pub trait M4bWriter {
    /// Writes `clips` (one handle per segment, in segment order — the same
    /// order [`M4bSpec::build`] was given its transcript's segments in,
    /// resolved via [`ClipStore::get`]) into a single m4b file for
    /// `transcript`, with `spec`'s chapter marks embedded.
    ///
    /// `spec` carries chapter boundaries only, not clip audio or ordering —
    /// `clips` supplies that half, kept separate the same way `M4bSpec`
    /// itself never references a [`ClipRef`].
    ///
    /// Returns the opaque handle to the finished file. There's no separate
    /// "reserve a destination" step the way [`ClipStore::reserve`] has: an
    /// m4b's destination is a pure function of `transcript` (the same
    /// "handle computed from an id" treatment `FileClipStore` gives a clip's
    /// path from its [`ClipRef`]), so a concrete adapter can compute it
    /// without needing one minted ahead of time.
    ///
    /// # Errors
    /// [`M4bWriterError`] if muxing fails — e.g. the backing tool is
    /// missing, a clip handle doesn't resolve to readable audio, or the
    /// mux itself fails.
    fn write(
        &self,
        transcript: TranscriptId,
        spec: &M4bSpec,
        clips: &[String],
    ) -> impl Future<Output = Result<String, M4bWriterError>> + Send;
}

impl<T: M4bWriter + Sync> M4bWriter for &T {
    fn write(
        &self,
        transcript: TranscriptId,
        spec: &M4bSpec,
        clips: &[String],
    ) -> impl Future<Output = Result<String, M4bWriterError>> + Send {
        (**self).write(transcript, spec, clips)
    }
}
