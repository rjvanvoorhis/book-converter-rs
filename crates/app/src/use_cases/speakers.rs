//! `RegisterSpeaker`, `LinkAlias`, `RenameSpeaker`, `MergeSpeakers`,
//! `ListSpeakers`. Round 1 of the app-layer backlog. `GetAttribution` was
//! added later, once `AttributionRepository` existed (Round 7's
//! `ExtractSpeakers`) — it's grouped here because architecture.md's
//! Behaviors table lists it under "Speakers", not because its port is
//! related to the others in this module.

use domain::{
    attribution::Attribution,
    ids::{BookId, SpeakerId},
    speaker::{Speaker, SpeakerError},
};

use crate::ports::{
    persistence::{
        AttributionRepository, AttributionRepositoryError, CastingRepository,
        CastingRepositoryError, SpeakerRepository, SpeakerRepositoryError,
    },
    system::IdGenerator,
};

/// Registers a brand-new [`Speaker`].
pub struct RegisterSpeaker<R, I> {
    repo: R,
    ids: I,
}

/// Errors returned by [`RegisterSpeaker::run`].
#[derive(Debug, thiserror::Error)]
pub enum RegisterSpeakerError {
    /// `name` failed [`Speaker::new`]'s validation.
    #[error(transparent)]
    Speaker(#[from] SpeakerError),
    /// The repository failed to save the new speaker.
    #[error(transparent)]
    Repository(#[from] SpeakerRepositoryError),
}

impl<R: SpeakerRepository, I: IdGenerator> RegisterSpeaker<R, I> {
    /// Creates the use case over `repo` and `ids`.
    pub const fn new(repo: R, ids: I) -> Self {
        Self { repo, ids }
    }

    /// Mints a new [`SpeakerId`], creates a [`Speaker`] named `name`, and
    /// persists it.
    ///
    /// # Errors
    /// See [`RegisterSpeakerError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use app::ports::persistence::SpeakerRepository;
    /// use app::testing::{InMemorySpeakerRepository, SequentialIds};
    /// use app::use_cases::speakers::RegisterSpeaker;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemorySpeakerRepository::default();
    /// let ids = SequentialIds::default();
    /// let use_case = RegisterSpeaker::new(&repo, &ids);
    ///
    /// let id = use_case.run("Gandalf").await?;
    /// assert_eq!(repo.get(id).await?.unwrap().name(), "Gandalf");
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, name: &str) -> Result<SpeakerId, RegisterSpeakerError> {
        let id = self.ids.new_speaker_id();
        let speaker = Speaker::new(id, name)?;
        self.repo.save(&speaker).await?;
        Ok(id)
    }
}

/// Adds a known alias to an existing [`Speaker`].
pub struct LinkAlias<R> {
    repo: R,
}

/// Errors returned by [`LinkAlias::run`].
#[derive(Debug, thiserror::Error)]
pub enum LinkAliasError {
    /// No speaker has the given id.
    #[error("no such speaker: {0}")]
    NotFound(SpeakerId),
    /// `alias` failed [`Speaker::add_alias`]'s validation.
    #[error(transparent)]
    Alias(#[from] SpeakerError),
    /// The repository failed to read or save the speaker.
    #[error(transparent)]
    Repository(#[from] SpeakerRepositoryError),
}

impl<R: SpeakerRepository> LinkAlias<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Adds `alias` to the known aliases of the speaker with `speaker`.
    ///
    /// # Errors
    /// See [`LinkAliasError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::SpeakerId;
    /// use domain::speaker::Speaker;
    /// use uuid::Uuid;
    /// use app::ports::persistence::SpeakerRepository;
    /// use app::testing::InMemorySpeakerRepository;
    /// use app::use_cases::speakers::LinkAlias;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemorySpeakerRepository::default();
    /// let id = SpeakerId::from_uuid(Uuid::nil());
    /// repo.save(&Speaker::new(id, "Gandalf")?).await?;
    ///
    /// LinkAlias::new(&repo).run(id, "Mithrandir").await?;
    /// assert!(repo.get(id).await?.unwrap().aliases().contains("Mithrandir"));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, speaker: SpeakerId, alias: &str) -> Result<(), LinkAliasError> {
        let mut record = self
            .repo
            .get(speaker)
            .await?
            .ok_or(LinkAliasError::NotFound(speaker))?;
        record.add_alias(alias)?;
        self.repo.save(&record).await?;
        Ok(())
    }
}

/// Renames an existing [`Speaker`].
pub struct RenameSpeaker<R> {
    repo: R,
}

/// Errors returned by [`RenameSpeaker::run`].
#[derive(Debug, thiserror::Error)]
pub enum RenameSpeakerError {
    /// No speaker has the given id.
    #[error("no such speaker: {0}")]
    NotFound(SpeakerId),
    /// `name` failed [`Speaker::rename`]'s validation.
    #[error(transparent)]
    Rename(#[from] SpeakerError),
    /// The repository failed to read or save the speaker.
    #[error(transparent)]
    Repository(#[from] SpeakerRepositoryError),
}

impl<R: SpeakerRepository> RenameSpeaker<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Renames the speaker with `speaker` to `name`.
    ///
    /// # Errors
    /// See [`RenameSpeakerError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::SpeakerId;
    /// use domain::speaker::Speaker;
    /// use uuid::Uuid;
    /// use app::ports::persistence::SpeakerRepository;
    /// use app::testing::InMemorySpeakerRepository;
    /// use app::use_cases::speakers::RenameSpeaker;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemorySpeakerRepository::default();
    /// let id = SpeakerId::from_uuid(Uuid::nil());
    /// repo.save(&Speaker::new(id, "Gandalf the Grey")?).await?;
    ///
    /// RenameSpeaker::new(&repo).run(id, "Gandalf the White").await?;
    /// assert_eq!(repo.get(id).await?.unwrap().name(), "Gandalf the White");
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, speaker: SpeakerId, name: &str) -> Result<(), RenameSpeakerError> {
        let mut record = self
            .repo
            .get(speaker)
            .await?
            .ok_or(RenameSpeakerError::NotFound(speaker))?;
        record.rename(name)?;
        self.repo.save(&record).await?;
        Ok(())
    }
}

/// Merges one [`Speaker`] into another, discarding the duplicate.
pub struct MergeSpeakers<R, C> {
    repo: R,
    castings: C,
}

/// Errors returned by [`MergeSpeakers::run`].
#[derive(Debug, thiserror::Error)]
pub enum MergeSpeakersError {
    /// No speaker has the given id.
    #[error("no such speaker: {0}")]
    NotFound(SpeakerId),
    /// `primary` and `duplicate` were the same id.
    #[error("cannot merge a speaker into itself")]
    SameSpeaker,
    /// The speaker repository failed to read, save, or delete a speaker.
    #[error(transparent)]
    Speakers(#[from] SpeakerRepositoryError),
    /// The casting repository failed to reassign the duplicate's voice
    /// assignments.
    #[error(transparent)]
    Castings(#[from] CastingRepositoryError),
}

impl<R: SpeakerRepository, C: CastingRepository> MergeSpeakers<R, C> {
    /// Creates the use case over `repo` and `castings`.
    pub const fn new(repo: R, castings: C) -> Self {
        Self { repo, castings }
    }

    /// Absorbs `duplicate` into `primary` (see [`Speaker::absorb`]), moves
    /// `duplicate`'s voice assignments in every engine's casting over to
    /// `primary` (see [`domain::casting::Casting::reassign`]), and removes
    /// `duplicate` from the speaker repository.
    ///
    /// # Errors
    /// See [`MergeSpeakersError`].
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::{EngineId, SpeakerId, VoiceId};
    /// use domain::speaker::Speaker;
    /// use uuid::Uuid;
    /// use app::ports::persistence::{CastingRepository, SpeakerRepository};
    /// use app::testing::{InMemoryCastingRepository, InMemorySpeakerRepository};
    /// use app::use_cases::narration::AssignVoice;
    /// use app::use_cases::speakers::MergeSpeakers;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let speakers = InMemorySpeakerRepository::default();
    /// let castings = InMemoryCastingRepository::default();
    /// let gandalf = SpeakerId::from_uuid(Uuid::nil());
    /// let stormcrow = SpeakerId::from_uuid(Uuid::from_u128(1));
    /// speakers.save(&Speaker::new(gandalf, "Gandalf")?).await?;
    /// speakers.save(&Speaker::new(stormcrow, "Stormcrow")?).await?;
    ///
    /// let engine = EngineId::parse("azure-tts")?;
    /// let voice = VoiceId::parse("en-US-Davis")?;
    /// AssignVoice::new(&castings).run(engine.clone(), stormcrow, voice.clone()).await?;
    ///
    /// MergeSpeakers::new(&speakers, &castings).run(gandalf, stormcrow).await?;
    ///
    /// let merged = speakers.get(gandalf).await?.unwrap();
    /// assert!(merged.aliases().contains("Stormcrow"));
    /// assert!(speakers.get(stormcrow).await?.is_none());
    ///
    /// // Stormcrow's voice assignment moved to Gandalf.
    /// let casting = castings.get(engine).await?.unwrap();
    /// assert_eq!(casting.assignments().get(&gandalf), Some(&voice));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        primary: SpeakerId,
        duplicate: SpeakerId,
    ) -> Result<(), MergeSpeakersError> {
        if primary == duplicate {
            return Err(MergeSpeakersError::SameSpeaker);
        }

        let mut primary_record = self
            .repo
            .get(primary)
            .await?
            .ok_or(MergeSpeakersError::NotFound(primary))?;
        let duplicate_record = self
            .repo
            .get(duplicate)
            .await?
            .ok_or(MergeSpeakersError::NotFound(duplicate))?;

        primary_record.absorb(duplicate_record);
        self.repo.save(&primary_record).await?;
        self.castings.reassign(duplicate, primary).await?;
        self.repo.delete(duplicate).await?;
        Ok(())
    }
}

/// Returns a single [`Speaker`].
pub struct GetSpeaker<R> {
    repo: R,
}

impl<R: SpeakerRepository> GetSpeaker<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns the speaker with `id`, or `None` if there isn't one.
    ///
    /// # Errors
    /// [`SpeakerRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::SpeakerId;
    /// use domain::speaker::Speaker;
    /// use uuid::Uuid;
    /// use app::ports::persistence::SpeakerRepository;
    /// use app::testing::InMemorySpeakerRepository;
    /// use app::use_cases::speakers::GetSpeaker;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemorySpeakerRepository::default();
    /// let id = SpeakerId::from_uuid(Uuid::nil());
    /// repo.save(&Speaker::new(id, "Gandalf")?).await?;
    ///
    /// let speaker = GetSpeaker::new(&repo).run(id).await?;
    /// assert_eq!(speaker.unwrap().name(), "Gandalf");
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, id: SpeakerId) -> Result<Option<Speaker>, SpeakerRepositoryError> {
        self.repo.get(id).await
    }
}

/// Lists every known [`Speaker`].
pub struct ListSpeakers<R> {
    repo: R,
}

impl<R: SpeakerRepository> ListSpeakers<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns every known speaker.
    ///
    /// # Errors
    /// [`SpeakerRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::SpeakerId;
    /// use domain::speaker::Speaker;
    /// use uuid::Uuid;
    /// use app::ports::persistence::SpeakerRepository;
    /// use app::testing::InMemorySpeakerRepository;
    /// use app::use_cases::speakers::ListSpeakers;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let repo = InMemorySpeakerRepository::default();
    /// repo.save(&Speaker::new(SpeakerId::from_uuid(Uuid::nil()), "Gandalf")?).await?;
    ///
    /// let speakers = ListSpeakers::new(&repo).run().await?;
    /// assert_eq!(speakers.len(), 1);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self) -> Result<Vec<Speaker>, SpeakerRepositoryError> {
        self.repo.list().await
    }
}

/// Returns a book's [`Attribution`], if it has one.
pub struct GetAttribution<R> {
    repo: R,
}

impl<R: AttributionRepository> GetAttribution<R> {
    /// Creates the use case over `repo`.
    pub const fn new(repo: R) -> Self {
        Self { repo }
    }

    /// Returns the attribution for `book`, or `None` if it's never been
    /// detected. Check [`Attribution::is_stale`] against the book's current
    /// content hash before trusting a result that comes back.
    ///
    /// # Errors
    /// [`AttributionRepositoryError`] if the backing store fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::attribution::{Attribution, ContentHash, DialogueSpan, SpeakerLabel};
    /// use domain::book::{Book, BookSource, Chapter};
    /// use domain::ids::{BookId, ChapterIdx};
    /// use uuid::Uuid;
    /// use app::ports::persistence::AttributionRepository;
    /// use app::testing::InMemoryAttributionRepository;
    /// use app::use_cases::speakers::GetAttribution;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let book_id = BookId::from_uuid(Uuid::nil());
    /// let chapters = vec![Chapter::new(None, "\"Hello,\" she said.".to_owned())?];
    /// let spans = vec![DialogueSpan {
    ///     chapter: ChapterIdx::new(0),
    ///     range: 0..8,
    ///     label: SpeakerLabel::parse("SHE")?,
    /// }];
    /// let attribution = Attribution::new(book_id, &chapters, ContentHash::new("hash-v1")?, spans)?;
    ///
    /// let repo = InMemoryAttributionRepository::default();
    /// repo.save(&attribution).await?;
    ///
    /// let found = GetAttribution::new(&repo).run(book_id).await?.unwrap();
    /// assert_eq!(found.spans().len(), 1);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        book: BookId,
    ) -> Result<Option<Attribution>, AttributionRepositoryError> {
        self.repo.get(book).await
    }
}

#[cfg(test)]
mod tests {
    use domain::ids::SpeakerId;
    use uuid::Uuid;

    use super::{
        LinkAlias, LinkAliasError, MergeSpeakers, MergeSpeakersError, RegisterSpeaker,
        RegisterSpeakerError, RenameSpeaker, RenameSpeakerError,
    };
    use crate::{
        ports::persistence::SpeakerRepository,
        testing::{InMemoryCastingRepository, InMemorySpeakerRepository, SequentialIds},
    };

    #[tokio::test]
    async fn register_speaker_rejects_empty_name() {
        let repo = InMemorySpeakerRepository::default();
        let ids = SequentialIds::default();

        let err = RegisterSpeaker::new(&repo, &ids)
            .run("   ")
            .await
            .unwrap_err();
        assert!(matches!(err, RegisterSpeakerError::Speaker(_)));
        assert!(repo.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn register_speaker_propagates_repository_failure() {
        let repo = InMemorySpeakerRepository::default();
        let ids = SequentialIds::default();
        repo.fail_next();

        let err = RegisterSpeaker::new(&repo, &ids)
            .run("Gandalf")
            .await
            .unwrap_err();
        assert!(matches!(err, RegisterSpeakerError::Repository(_)));
    }

    #[tokio::test]
    async fn link_alias_not_found() {
        let repo = InMemorySpeakerRepository::default();
        let missing = SpeakerId::from_uuid(Uuid::nil());

        let err = LinkAlias::new(&repo)
            .run(missing, "Mithrandir")
            .await
            .unwrap_err();
        assert!(matches!(err, LinkAliasError::NotFound(id) if id == missing));
    }

    #[tokio::test]
    async fn rename_speaker_not_found() {
        let repo = InMemorySpeakerRepository::default();
        let missing = SpeakerId::from_uuid(Uuid::nil());

        let err = RenameSpeaker::new(&repo)
            .run(missing, "New Name")
            .await
            .unwrap_err();
        assert!(matches!(err, RenameSpeakerError::NotFound(id) if id == missing));
    }

    #[tokio::test]
    async fn merge_speakers_rejects_self_merge() {
        let repo = InMemorySpeakerRepository::default();
        let castings = InMemoryCastingRepository::default();
        let id = SpeakerId::from_uuid(Uuid::nil());

        let err = MergeSpeakers::new(&repo, &castings)
            .run(id, id)
            .await
            .unwrap_err();
        assert!(matches!(err, MergeSpeakersError::SameSpeaker));
    }

    #[tokio::test]
    async fn merge_speakers_not_found() {
        let repo = InMemorySpeakerRepository::default();
        let castings = InMemoryCastingRepository::default();
        let primary = SpeakerId::from_uuid(Uuid::nil());
        let duplicate = SpeakerId::from_uuid(Uuid::from_u128(1));

        let err = MergeSpeakers::new(&repo, &castings)
            .run(primary, duplicate)
            .await
            .unwrap_err();
        assert!(matches!(err, MergeSpeakersError::NotFound(id) if id == primary));
    }
}
