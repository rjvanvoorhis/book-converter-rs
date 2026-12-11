//! `AudioProcessor` (probe clips for issues, clean dead air/artifacts),
//! `M4bWriter` (render an `M4bSpec` to an actual m4b file), `ClipStore`
//! (read/write audio clips by `ClipRef`), and `VoiceSampleStore` (read/write
//! a rendered sample clip per voice).

use std::future::Future;

use async_trait::async_trait;
use domain::{
    analysis::Finding,
    duration::Millis,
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

    /// Deletes `clip`'s audio, once nothing will ever read it again (its
    /// transcript has been finalized into an m4b). Deleting a clip that
    /// doesn't exist succeeds and does nothing.
    ///
    /// # Errors
    /// [`ClipStoreError`] if the backing store fails.
    fn delete(&self, clip: ClipRef) -> impl Future<Output = Result<(), ClipStoreError>> + Send;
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

    fn delete(&self, clip: ClipRef) -> impl Future<Output = Result<(), ClipStoreError>> + Send {
        (**self).delete(clip)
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

/// One segment's rendered clip, as [`M4bWriter::write`] needs it: where the
/// audio lives and how long it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuxClip {
    /// The clip's handle, from [`ClipStore::get`].
    pub handle: String,
    /// The clip's recorded duration.
    pub duration: Millis,
}

/// What a [`MuxProgress`] tells the writer to do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MuxControl {
    /// Keep muxing.
    Continue,
    /// Abandon the mux: stop any work in flight and return without a
    /// finished file.
    Stop,
}

/// Receives progress from an [`M4bWriter::write`] call while it runs.
///
/// `#[async_trait]`, like `TtsEngine`, because a writer is `dyn`-dispatched
/// behind `adapter-http`'s handles and so cannot take a generic parameter.
#[async_trait]
pub trait MuxProgress: Send + Sync {
    /// Reports that `count` of the clips passed to [`M4bWriter::write`] have
    /// had their audio encoded so far. Cumulative and non-decreasing, but
    /// not necessarily a prefix of the clip list: a writer may encode
    /// several stretches of the book at once.
    async fn clips_encoded(&self, count: usize) -> MuxControl;

    /// Reports that the audio of the first `count` clips has been written
    /// into the finished file — the second pass, after encoding, for a
    /// writer that assembles the file as a separate step. Cumulative and
    /// non-decreasing; reaches the full clip count just before
    /// [`M4bWriter::write`] returns.
    async fn clips_written(&self, count: usize) -> MuxControl;
}

/// Muxes a rendered transcript's clips into a finished m4b file.
///
/// Every call produces the whole file for `clips` per `spec`'s chapter
/// marks. A writer is free to reuse encoded audio it kept from an earlier
/// call for stretches whose clips have not changed; that is invisible here.
pub trait M4bWriter {
    /// Writes `clips` (one per segment, in segment order — the same order
    /// [`M4bSpec::build`] was given its transcript's segments in, resolved
    /// via [`ClipStore::get`]) into a single m4b file for `transcript`, with
    /// `spec`'s chapter marks embedded, reporting to `progress` as it goes.
    ///
    /// `spec` carries chapter boundaries only, not clip audio or ordering —
    /// `clips` supplies that half, kept separate the same way `M4bSpec`
    /// itself never references a [`ClipRef`].
    ///
    /// Returns the opaque handle to the finished file, or `None` if
    /// `progress` answered [`MuxControl::Stop`] and the mux was abandoned.
    /// There's no separate "reserve a destination" step the way
    /// [`ClipStore::reserve`] has: an m4b's destination is a pure function
    /// of `transcript` (the same "handle computed from an id" treatment
    /// `FileClipStore` gives a clip's path from its [`ClipRef`]), so a
    /// concrete adapter can compute it without needing one minted ahead of
    /// time.
    ///
    /// # Errors
    /// [`M4bWriterError`] if muxing fails — e.g. the backing tool is
    /// missing, a clip handle doesn't resolve to readable audio, or the
    /// mux itself fails.
    fn write(
        &self,
        transcript: TranscriptId,
        spec: &M4bSpec,
        clips: &[MuxClip],
        progress: &dyn MuxProgress,
    ) -> impl Future<Output = Result<Option<String>, M4bWriterError>> + Send;

    /// Like [`Self::write`], but keeps `base`'s first `base.chapters` chapters
    /// (copied, not re-encoded) and appends `clips` after them. `spec` covers
    /// the whole transcript: its first `base.chapters` marks are the kept
    /// chapters (their titles are used; their positions come from the file),
    /// and `clips` begin exactly at mark `base.chapters`. `clips` may be
    /// empty, which just cuts the file after the kept chapters. Reports
    /// progress and honors `MuxControl::Stop` as `write` does.
    ///
    /// # Errors
    /// [`M4bWriterError`] if the base can't be read, has fewer than
    /// `base.chapters` chapters, its audio format differs from the new clips',
    /// or anything `write` can fail on.
    fn append(
        &self,
        transcript: TranscriptId,
        base: &M4bBase,
        spec: &M4bSpec,
        clips: &[MuxClip],
        progress: &dyn MuxProgress,
    ) -> impl Future<Output = Result<Option<String>, M4bWriterError>> + Send;
}

/// An existing m4b to build on: its first `chapters` chapters stay exactly
/// as they are, and everything after them is replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M4bBase {
    /// A handle this machine can read as a file, normally
    /// `FinalizedAudio::path`.
    pub handle: String,
    /// How many of its leading chapters to keep.
    pub chapters: usize,
}

impl<T: M4bWriter + Sync> M4bWriter for &T {
    fn write(
        &self,
        transcript: TranscriptId,
        spec: &M4bSpec,
        clips: &[MuxClip],
        progress: &dyn MuxProgress,
    ) -> impl Future<Output = Result<Option<String>, M4bWriterError>> + Send {
        (**self).write(transcript, spec, clips, progress)
    }

    fn append(
        &self,
        transcript: TranscriptId,
        base: &M4bBase,
        spec: &M4bSpec,
        clips: &[MuxClip],
        progress: &dyn MuxProgress,
    ) -> impl Future<Output = Result<Option<String>, M4bWriterError>> + Send {
        (**self).append(transcript, base, spec, clips, progress)
    }
}
