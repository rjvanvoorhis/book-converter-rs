//! `TtsEngine` (rendering text to audio; `#[async_trait]` and `dyn`-dispatched
//! since the engine is chosen per request), `EngineRegistry` (`EngineId ->
//! Arc<dyn TtsEngine>`), and `VoiceCatalog` (a cache over each engine's voice
//! list).

use std::{collections::BTreeSet, future::Future, num::NonZeroUsize, sync::Arc};

use async_trait::async_trait;
use domain::{
    duration::Millis,
    engine::Capability,
    ids::{EngineId, VoiceId},
    utterances::Utterance,
};

/// An opaque failure from a [`TtsEngine`].
#[derive(Debug, thiserror::Error)]
#[error("tts engine error: {0}")]
pub struct TtsEngineError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// A registered text-to-speech engine. `dyn`-dispatched (selected at
/// runtime by [`EngineRegistry`], per request), so this is the one port in
/// the app layer that needs `#[async_trait]` rather than a native `async fn`
/// — see `docs/architecture.md`'s Decisions.
#[async_trait]
pub trait TtsEngine: Send + Sync {
    /// Returns the optional features this engine supports (e.g. IPA
    /// overrides). Plain metadata about the implementation — not I/O.
    fn capabilities(&self) -> BTreeSet<Capability>;

    /// Queries the engine for its current list of available voices.
    ///
    /// # Errors
    /// [`TtsEngineError`] if the engine can't be reached or errors.
    async fn list_voices(&self) -> Result<Vec<VoiceId>, TtsEngineError>;

    /// Returns a hint for how many [`Self::render`] calls this engine can
    /// usefully run in parallel right now, or `None` if it has no fixed
    /// notion of capacity (e.g. a cloud API billed by rate limit rather
    /// than a worker count).
    ///
    /// This is a hint, not a hard cap: a caller that exceeds it is still
    /// correct, just wasteful. An engine backed by a bounded pool of
    /// workers is expected to queue excess calls internally rather than
    /// reject them, so callers don't need to treat this as a permit they
    /// must acquire first.
    ///
    /// # Errors
    /// [`TtsEngineError`] if the engine can't be reached or errors.
    async fn max_concurrency(&self) -> Result<Option<NonZeroUsize>, TtsEngineError>;

    /// Renders `utterance` in `voice`, writing the resulting audio to
    /// `destination` (a handle from
    /// [`crate::ports::media::ClipStore::reserve`]), and returns the
    /// rendered clip's duration.
    ///
    /// `destination` is a handle (a path, a URL, whatever `adapter-media`
    /// chose), not a byte buffer — large audio data crosses a port by
    /// handle, per `docs/architecture.md`'s Decisions, so the engine writes
    /// its output there directly rather than returning bytes for the use
    /// case to store.
    ///
    /// # Errors
    /// [`TtsEngineError`] if the engine can't render the utterance, or can't
    /// write to `destination`.
    async fn render(
        &self,
        utterance: &Utterance,
        voice: &VoiceId,
        destination: &str,
    ) -> Result<Millis, TtsEngineError>;
}

/// Looks up registered [`TtsEngine`]s by [`EngineId`].
///
/// Not `async`: looking up an entry already held in memory isn't I/O — only
/// what the engine itself does (behind the `Arc<dyn TtsEngine>`) is.
pub trait EngineRegistry: Send + Sync {
    /// Returns every registered engine, with its id.
    fn entries(&self) -> Vec<(EngineId, Arc<dyn TtsEngine>)>;

    /// Returns the engine registered for `id`, if any.
    fn get(&self, id: &EngineId) -> Option<Arc<dyn TtsEngine>>;
}

impl<T: EngineRegistry> EngineRegistry for &T {
    fn entries(&self) -> Vec<(EngineId, Arc<dyn TtsEngine>)> {
        (**self).entries()
    }

    fn get(&self, id: &EngineId) -> Option<Arc<dyn TtsEngine>> {
        (**self).get(id)
    }
}

/// An opaque failure from a [`VoiceCatalog`]'s backing store.
#[derive(Debug, thiserror::Error)]
#[error("voice catalog error: {0}")]
pub struct VoiceCatalogError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// A cache over each engine's voice list, populated by `RefreshVoices` and
/// read by `ListVoices` so a request doesn't have to call out to the live
/// engine every time.
pub trait VoiceCatalog {
    /// Returns `engine`'s cached voices, or `None` if it's never been
    /// refreshed.
    ///
    /// # Errors
    /// [`VoiceCatalogError`] if the backing store fails.
    fn get(
        &self,
        engine: EngineId,
    ) -> impl Future<Output = Result<Option<Vec<VoiceId>>, VoiceCatalogError>> + Send;

    /// Replaces `engine`'s cached voice list with `voices`.
    ///
    /// # Errors
    /// [`VoiceCatalogError`] if the backing store fails.
    fn store(
        &self,
        engine: EngineId,
        voices: Vec<VoiceId>,
    ) -> impl Future<Output = Result<(), VoiceCatalogError>> + Send;
}

impl<T: VoiceCatalog + Sync> VoiceCatalog for &T {
    fn get(
        &self,
        engine: EngineId,
    ) -> impl Future<Output = Result<Option<Vec<VoiceId>>, VoiceCatalogError>> + Send {
        (**self).get(engine)
    }

    fn store(
        &self,
        engine: EngineId,
        voices: Vec<VoiceId>,
    ) -> impl Future<Output = Result<(), VoiceCatalogError>> + Send {
        (**self).store(engine, voices)
    }
}
