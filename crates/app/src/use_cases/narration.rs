//! Pronunciation dict CRUD, `AssignVoice`/`UnassignVoice`/`GetCasting`. Round
//! 3 of the app-layer backlog.

use domain::{
    casting::Casting,
    ids::{DictId, EngineId, SpeakerId, VoiceId},
    pronunciation::{DictContent, PronunciationDict, PronunciationError},
};

use crate::ports::{
    persistence::{
        CastingRepository, CastingRepositoryError, PronunciationDictRepository,
        PronunciationDictRepositoryError,
    },
    system::IdGenerator,
};

/// Creates a new [`PronunciationDict`].
pub struct CreateDict<R, I> {
    repo: R,
    ids: I,
}

/// Errors returned by [`CreateDict::run`].
#[derive(Debug, thiserror::Error)]
pub enum CreateDictError {
    /// `name` or `content` failed [`PronunciationDict::new`]'s validation.
    #[error(transparent)]
    Dict(#[from] PronunciationError),
    /// The repository failed to save the new dict.
    #[error(transparent)]
    Repository(#[from] PronunciationDictRepositoryError),
}

impl<R: PronunciationDictRepository, I: IdGenerator> CreateDict<R, I> {
    /// Creates the use case over `repo` and `ids`.
    pub const fn new(repo: R, ids: I) -> Self {
        Self { repo, ids }
    }

    /// Mints a new [`DictId`], creates a [`PronunciationDict`] named `name`
    /// with `content`, and persists it.
    ///
    /// # Errors
    /// See [`CreateDictError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeMap;
    /// use domain::pronunciation::{DictContent, Respelling, Term};
    /// use app::ports::persistence::PronunciationDictRepository;
    /// use app::testing::{InMemoryPronunciationDictRepository, SequentialIds};
    /// use app::use_cases::narration::CreateDict;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemoryPronunciationDictRepository::default();
    /// let ids = SequentialIds::default();
    ///
    /// let mut entries = BTreeMap::new();
    /// entries.insert(Term::parse("Ruby")?, Respelling::parse("ROO-by")?);
    ///
    /// let id = CreateDict::new(&repo, &ids)
    ///     .run("my respellings", DictContent::Respelling(entries))
    ///     .await?;
    /// assert_eq!(repo.get(id).await?.unwrap().name(), "my respellings");
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, name: &str, content: DictContent) -> Result<DictId, CreateDictError> {
        let id = self.ids.new_dict_id();
        let dict = PronunciationDict::new(id, name, content)?;
        self.repo.save(&dict).await?;
        Ok(id)
    }
}

/// Returns a single [`PronunciationDict`].
pub struct GetDict<R> {
    repo: R,
}

impl<R: PronunciationDictRepository> GetDict<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns the dict with `id`, or `None` if there isn't one.
    ///
    /// # Errors
    /// [`PronunciationDictRepositoryError`] if the backing store fails.
    pub async fn run(
        &self,
        id: DictId,
    ) -> Result<Option<PronunciationDict>, PronunciationDictRepositoryError> {
        self.repo.get(id).await
    }
}

/// Lists every known [`PronunciationDict`].
pub struct ListDicts<R> {
    repo: R,
}

impl<R: PronunciationDictRepository> ListDicts<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns every known dict.
    ///
    /// # Errors
    /// [`PronunciationDictRepositoryError`] if the backing store fails.
    pub async fn run(&self) -> Result<Vec<PronunciationDict>, PronunciationDictRepositoryError> {
        self.repo.list().await
    }
}

/// Replaces an existing [`PronunciationDict`]'s name and content.
pub struct UpdateDict<R> {
    repo: R,
}

/// Errors returned by [`UpdateDict::run`].
#[derive(Debug, thiserror::Error)]
pub enum UpdateDictError {
    /// No dict has the given id.
    #[error("no such pronunciation dict: {0}")]
    NotFound(DictId),
    /// `name` or `content` failed [`PronunciationDict::new`]'s validation.
    #[error(transparent)]
    Dict(#[from] PronunciationError),
    /// The repository failed to read or save the dict.
    #[error(transparent)]
    Repository(#[from] PronunciationDictRepositoryError),
}

impl<R: PronunciationDictRepository> UpdateDict<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Replaces the dict with `id`'s name and content. [`PronunciationDict`]
    /// has no incremental setters, so this rebuilds the whole record with
    /// [`PronunciationDict::new`] and overwrites it.
    ///
    /// # Errors
    /// See [`UpdateDictError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeMap;
    /// use domain::ids::DictId;
    /// use domain::pronunciation::{DictContent, PronunciationDict, Respelling, Term};
    /// use uuid::Uuid;
    /// use app::ports::persistence::PronunciationDictRepository;
    /// use app::testing::InMemoryPronunciationDictRepository;
    /// use app::use_cases::narration::UpdateDict;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemoryPronunciationDictRepository::default();
    /// let id = DictId::from_uuid(Uuid::nil());
    /// repo.save(&PronunciationDict::new(id, "draft", DictContent::Respelling(BTreeMap::new()))?)
    ///     .await?;
    ///
    /// let mut entries = BTreeMap::new();
    /// entries.insert(Term::parse("Ruby")?, Respelling::parse("ROO-by")?);
    /// UpdateDict::new(&repo).run(id, "renamed", DictContent::Respelling(entries)).await?;
    ///
    /// assert_eq!(repo.get(id).await?.unwrap().name(), "renamed");
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        id: DictId,
        name: &str,
        content: DictContent,
    ) -> Result<(), UpdateDictError> {
        if self.repo.get(id).await?.is_none() {
            return Err(UpdateDictError::NotFound(id));
        }
        let dict = PronunciationDict::new(id, name, content)?;
        self.repo.save(&dict).await?;
        Ok(())
    }
}

/// Deletes a [`PronunciationDict`].
pub struct DeleteDict<R> {
    repo: R,
}

impl<R: PronunciationDictRepository> DeleteDict<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Removes the dict with `id`, if one exists. A no-op if it doesn't.
    ///
    /// # Errors
    /// [`PronunciationDictRepositoryError`] if the backing store fails.
    pub async fn run(&self, id: DictId) -> Result<(), PronunciationDictRepositoryError> {
        self.repo.delete(id).await
    }
}

/// Assigns a voice to a speaker, for one engine.
pub struct AssignVoice<R> {
    repo: R,
}

impl<R: CastingRepository> AssignVoice<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Assigns `voice` to `speaker` in `engine`'s casting, creating that
    /// casting first if nothing has been assigned for `engine` yet.
    ///
    /// Doesn't validate that `engine` offers `voice` — per the casting
    /// domain decision, voices are discovered and cached elsewhere and only
    /// validated at use time (`plan_generation`), not when assigned.
    ///
    /// # Errors
    /// [`CastingRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::{EngineId, SpeakerId, VoiceId};
    /// use uuid::Uuid;
    /// use app::ports::persistence::CastingRepository;
    /// use app::testing::InMemoryCastingRepository;
    /// use app::use_cases::narration::AssignVoice;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemoryCastingRepository::default();
    /// let engine = EngineId::parse("azure-tts")?;
    /// let gandalf = SpeakerId::from_uuid(Uuid::nil());
    /// let voice = VoiceId::parse("en-US-Davis")?;
    ///
    /// AssignVoice::new(&repo).run(engine.clone(), gandalf, voice.clone()).await?;
    ///
    /// let casting = repo.get(engine).await?.unwrap();
    /// assert_eq!(casting.assignments().get(&gandalf), Some(&voice));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        engine: EngineId,
        speaker: SpeakerId,
        voice: VoiceId,
    ) -> Result<(), CastingRepositoryError> {
        let mut casting = self
            .repo
            .get(engine.clone())
            .await?
            .unwrap_or_else(|| Casting::new(engine));
        casting.assign(speaker, voice);
        self.repo.save(&casting).await
    }
}

/// Removes a speaker's voice assignment, for one engine.
pub struct UnassignVoice<R> {
    repo: R,
}

impl<R: CastingRepository> UnassignVoice<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Removes `speaker`'s voice assignment from `engine`'s casting, if one
    /// exists. A no-op if `engine` has no casting yet, or `speaker` has no
    /// assignment in it.
    ///
    /// # Errors
    /// [`CastingRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::{EngineId, SpeakerId, VoiceId};
    /// use uuid::Uuid;
    /// use app::ports::persistence::CastingRepository;
    /// use app::testing::InMemoryCastingRepository;
    /// use app::use_cases::narration::{AssignVoice, UnassignVoice};
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemoryCastingRepository::default();
    /// let engine = EngineId::parse("azure-tts")?;
    /// let gandalf = SpeakerId::from_uuid(Uuid::nil());
    /// AssignVoice::new(&repo).run(engine.clone(), gandalf, VoiceId::parse("en-US-Davis")?).await?;
    ///
    /// UnassignVoice::new(&repo).run(engine.clone(), gandalf).await?;
    /// assert!(repo.get(engine).await?.unwrap().assignments().is_empty());
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        engine: EngineId,
        speaker: SpeakerId,
    ) -> Result<(), CastingRepositoryError> {
        if let Some(mut casting) = self.repo.get(engine).await? {
            casting.unassign(speaker);
            self.repo.save(&casting).await?;
        }
        Ok(())
    }
}

/// Returns an engine's [`Casting`].
pub struct GetCasting<R> {
    repo: R,
}

impl<R: CastingRepository> GetCasting<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns `engine`'s casting, or `None` if nothing has been assigned
    /// for it yet.
    ///
    /// # Errors
    /// [`CastingRepositoryError`] if the backing store fails.
    pub async fn run(&self, engine: EngineId) -> Result<Option<Casting>, CastingRepositoryError> {
        self.repo.get(engine).await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use domain::{
        ids::{DictId, EngineId, SpeakerId, VoiceId},
        pronunciation::DictContent,
    };
    use uuid::Uuid;

    use super::{
        AssignVoice, CreateDict, CreateDictError, UnassignVoice, UpdateDict, UpdateDictError,
    };
    use crate::{
        ports::persistence::CastingRepository,
        testing::{InMemoryCastingRepository, InMemoryPronunciationDictRepository, SequentialIds},
    };

    #[tokio::test]
    async fn create_dict_rejects_empty_name() {
        let repo = InMemoryPronunciationDictRepository::default();
        let ids = SequentialIds::default();

        let err = CreateDict::new(&repo, &ids)
            .run("   ", DictContent::Respelling(BTreeMap::new()))
            .await
            .unwrap_err();
        assert!(matches!(err, CreateDictError::Dict(_)));
    }

    #[tokio::test]
    async fn update_dict_not_found() {
        let repo = InMemoryPronunciationDictRepository::default();
        let missing = DictId::from_uuid(Uuid::nil());

        let err = UpdateDict::new(&repo)
            .run(missing, "name", DictContent::Respelling(BTreeMap::new()))
            .await
            .unwrap_err();
        assert!(matches!(err, UpdateDictError::NotFound(id) if id == missing));
    }

    #[tokio::test]
    async fn unassign_voice_is_a_no_op_when_engine_has_no_casting() {
        let repo = InMemoryCastingRepository::default();
        let engine = EngineId::parse("azure-tts").unwrap();
        let speaker = SpeakerId::from_uuid(Uuid::nil());

        UnassignVoice::new(&repo)
            .run(engine, speaker)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn unassign_voice_leaves_other_assignments_intact() {
        let repo = InMemoryCastingRepository::default();
        let engine = EngineId::parse("azure-tts").unwrap();
        let gandalf = SpeakerId::from_uuid(Uuid::from_u128(1));
        let frodo = SpeakerId::from_uuid(Uuid::from_u128(2));
        let voice = VoiceId::parse("en-US-Davis").unwrap();

        AssignVoice::new(&repo)
            .run(engine.clone(), gandalf, voice.clone())
            .await
            .unwrap();
        AssignVoice::new(&repo)
            .run(engine.clone(), frodo, voice)
            .await
            .unwrap();

        UnassignVoice::new(&repo)
            .run(engine.clone(), gandalf)
            .await
            .unwrap();

        let casting = repo.get(engine).await.unwrap().unwrap();
        assert!(!casting.assignments().contains_key(&gandalf));
        assert!(casting.assignments().contains_key(&frodo));
    }
}
