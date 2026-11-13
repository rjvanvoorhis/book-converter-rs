//! `ListEngines`, `ListVoices`, `RefreshVoices`. Round 4 of the app-layer
//! backlog.

use std::collections::BTreeSet;

use domain::{
    engine::Capability,
    ids::{EngineId, VoiceId},
};

use crate::ports::engine::{EngineRegistry, TtsEngineError, VoiceCatalog, VoiceCatalogError};

/// A registered engine's id and the capabilities it supports — an
/// app-layer view, not a `domain` entity; it just combines what
/// [`EngineRegistry`] already knows for [`ListEngines`] to return.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineInfo {
    /// The engine's id.
    pub id: EngineId,
    /// What the engine supports.
    pub capabilities: BTreeSet<Capability>,
}

/// Lists every registered [`TtsEngine`](crate::ports::engine::TtsEngine),
/// with its capabilities.
pub struct ListEngines<R> {
    registry: R,
}

impl<R: EngineRegistry> ListEngines<R> {
    /// Creates the use case over `registry`.
    pub const fn new(registry: R) -> Self {
        Self { registry }
    }

    /// Returns every registered engine's id and capabilities.
    ///
    /// Not `async`, and infallible: looking up what's already registered in
    /// memory can't fail.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeSet;
    /// use std::sync::Arc;
    /// use domain::engine::Capability;
    /// use domain::ids::EngineId;
    /// use app::ports::engine::EngineRegistry;
    /// use app::testing::{FakeTtsEngine, InMemoryEngineRegistry};
    /// use app::use_cases::catalog::ListEngines;
    ///
    /// let registry = InMemoryEngineRegistry::default();
    /// let engine_id = EngineId::parse("azure-tts").unwrap();
    /// registry.register(
    ///     engine_id.clone(),
    ///     Arc::new(FakeTtsEngine::new(BTreeSet::from([Capability::Ipa]), vec![])),
    /// );
    ///
    /// let engines = ListEngines::new(&registry).run();
    /// assert_eq!(engines.len(), 1);
    /// assert_eq!(engines[0].id, engine_id);
    /// assert!(engines[0].capabilities.contains(&Capability::Ipa));
    /// ```
    #[must_use]
    pub fn run(&self) -> Vec<EngineInfo> {
        self.registry
            .entries()
            .into_iter()
            .map(|(id, engine)| EngineInfo {
                id,
                capabilities: engine.capabilities(),
            })
            .collect()
    }
}

/// Returns an engine's cached voice list.
pub struct ListVoices<C> {
    catalog: C,
}

impl<C: VoiceCatalog> ListVoices<C> {
    /// Creates the use case over `catalog`.
    pub const fn new(catalog: C) -> Self {
        Self { catalog }
    }

    /// Returns `engine`'s cached voices, or `None` if it's never been
    /// refreshed (see [`super::catalog::RefreshVoices`]).
    ///
    /// # Errors
    /// [`VoiceCatalogError`] if the backing store fails.
    pub async fn run(&self, engine: EngineId) -> Result<Option<Vec<VoiceId>>, VoiceCatalogError> {
        self.catalog.get(engine).await
    }
}

/// Errors returned by [`RefreshVoices::run`].
#[derive(Debug, thiserror::Error)]
pub enum RefreshVoicesError {
    /// No engine is registered for the given id.
    #[error("no such engine: {0}")]
    UnknownEngine(EngineId),
    /// The engine failed to report its voices.
    #[error(transparent)]
    Engine(#[from] TtsEngineError),
    /// The catalog failed to store the refreshed voices.
    #[error(transparent)]
    Catalog(#[from] VoiceCatalogError),
}

/// Re-queries an engine for its current voices and updates the cache.
pub struct RefreshVoices<R, C> {
    registry: R,
    catalog: C,
}

impl<R: EngineRegistry, C: VoiceCatalog> RefreshVoices<R, C> {
    /// Creates the use case over `registry` and `catalog`.
    pub const fn new(registry: R, catalog: C) -> Self {
        Self { registry, catalog }
    }

    /// Queries `engine` for its current voices and replaces its entry in
    /// the catalog, returning the refreshed list.
    ///
    /// # Errors
    /// See [`RefreshVoicesError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeSet;
    /// use std::sync::Arc;
    /// use domain::ids::{EngineId, VoiceId};
    /// use app::ports::engine::{EngineRegistry, VoiceCatalog};
    /// use app::testing::{FakeTtsEngine, InMemoryEngineRegistry, InMemoryVoiceCatalog};
    /// use app::use_cases::catalog::RefreshVoices;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let registry = InMemoryEngineRegistry::default();
    /// let catalog = InMemoryVoiceCatalog::default();
    /// let engine_id = EngineId::parse("azure-tts")?;
    /// let voice = VoiceId::parse("en-US-Jenny")?;
    /// registry.register(
    ///     engine_id.clone(),
    ///     Arc::new(FakeTtsEngine::new(BTreeSet::new(), vec![voice.clone()])),
    /// );
    ///
    /// let voices = RefreshVoices::new(&registry, &catalog).run(engine_id.clone()).await?;
    /// assert_eq!(voices, vec![voice.clone()]);
    /// assert_eq!(catalog.get(engine_id).await?, Some(vec![voice]));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, engine: EngineId) -> Result<Vec<VoiceId>, RefreshVoicesError> {
        let tts_engine = self
            .registry
            .get(&engine)
            .ok_or_else(|| RefreshVoicesError::UnknownEngine(engine.clone()))?;
        let voices = tts_engine.list_voices().await?;
        self.catalog.store(engine, voices.clone()).await?;
        Ok(voices)
    }
}

#[cfg(test)]
mod tests {
    use domain::ids::EngineId;

    use super::{RefreshVoices, RefreshVoicesError};
    use crate::testing::{InMemoryEngineRegistry, InMemoryVoiceCatalog};

    #[tokio::test]
    async fn refresh_voices_unknown_engine() {
        let registry = InMemoryEngineRegistry::default();
        let catalog = InMemoryVoiceCatalog::default();
        let missing = EngineId::parse("no-such-engine").unwrap();

        let err = RefreshVoices::new(&registry, &catalog)
            .run(missing.clone())
            .await
            .unwrap_err();
        assert!(matches!(err, RefreshVoicesError::UnknownEngine(id) if id == missing));
    }
}
