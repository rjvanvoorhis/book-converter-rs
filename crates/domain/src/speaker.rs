//! A global speaker (narrator or character) that can be referenced from any
//! book's transcript.

use std::collections::BTreeSet;

use crate::ids::SpeakerId;

/// Errors returned by [`Speaker::new`], [`Speaker::rename`], and
/// [`Speaker::add_alias`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpeakerError {
    /// The speaker name was empty after trimming.
    #[error("speaker name must not be empty")]
    EmptyName,
    /// An alias was empty after trimming.
    #[error("speaker alias must not be empty")]
    EmptyAlias,
}

/// A named speaker, global to the library, with any known aliases.
///
/// Speakers are referenced from a transcript via
/// [`crate::transcript::SpeakerRef::Character`]; the narrator is a variant of
/// that enum, not a `Speaker` row.
///
/// # Examples
///
/// ```
/// use domain::ids::SpeakerId;
/// use domain::speaker::{Speaker, SpeakerError};
/// use uuid::Uuid;
///
/// let mut speaker = Speaker::new(SpeakerId::from_uuid(Uuid::nil()), "Gandalf")?;
/// assert_eq!(speaker.name(), "Gandalf");
/// assert!(speaker.aliases().is_empty());
///
/// speaker.add_alias("Mithrandir")?;
/// assert!(speaker.aliases().contains("Mithrandir"));
///
/// // Adding the same alias again is a harmless no-op.
/// speaker.add_alias("Mithrandir")?;
/// assert_eq!(speaker.aliases().len(), 1);
///
/// assert!(matches!(speaker.add_alias("   "), Err(SpeakerError::EmptyAlias)));
/// # Ok::<(), SpeakerError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Speaker {
    id: SpeakerId,
    name: String,
    aliases: BTreeSet<String>,
}

impl Speaker {
    /// Creates a speaker with the given `id` and `name`, with no aliases.
    ///
    /// # Errors
    /// [`SpeakerError::EmptyName`] if `name` is empty after trimming.
    pub fn new(id: SpeakerId, name: &str) -> Result<Self, SpeakerError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(SpeakerError::EmptyName);
        }

        Ok(Self {
            id,
            name: name.to_owned(),
            aliases: BTreeSet::new(),
        })
    }

    /// Returns the speaker's identifier.
    #[must_use]
    pub const fn id(&self) -> SpeakerId {
        self.id
    }

    /// Returns the speaker's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the speaker's known aliases.
    #[must_use]
    pub const fn aliases(&self) -> &BTreeSet<String> {
        &self.aliases
    }

    /// Adds `alias` to the speaker's known aliases. A no-op if the alias is
    /// already present.
    ///
    /// # Errors
    /// [`SpeakerError::EmptyAlias`] if `alias` is empty after trimming.
    pub fn add_alias(&mut self, alias: &str) -> Result<(), SpeakerError> {
        let alias = alias.trim();
        if alias.is_empty() {
            return Err(SpeakerError::EmptyAlias);
        }

        self.aliases.insert(alias.to_owned());
        Ok(())
    }

    /// Renames the speaker.
    ///
    /// # Errors
    /// [`SpeakerError::EmptyName`] if `name` is empty after trimming. `self`
    /// is left unchanged in that case.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::SpeakerId;
    /// use domain::speaker::{Speaker, SpeakerError};
    /// use uuid::Uuid;
    ///
    /// let mut speaker = Speaker::new(SpeakerId::from_uuid(Uuid::nil()), "Gandalf the Grey")?;
    /// speaker.rename("Gandalf the White")?;
    /// assert_eq!(speaker.name(), "Gandalf the White");
    ///
    /// assert!(matches!(speaker.rename("   "), Err(SpeakerError::EmptyName)));
    /// assert_eq!(speaker.name(), "Gandalf the White");
    /// # Ok::<(), SpeakerError>(())
    /// ```
    pub fn rename(&mut self, name: &str) -> Result<(), SpeakerError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(SpeakerError::EmptyName);
        }

        name.clone_into(&mut self.name);
        Ok(())
    }

    /// Absorbs `other` into `self`: `other`'s name and aliases all become
    /// aliases of `self`. `other` is consumed — it's the caller's job to
    /// remove it from storage and re-point anything that still refers to its
    /// [`SpeakerId`] (this type has no way to reach those from here).
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::SpeakerId;
    /// use domain::speaker::Speaker;
    /// use uuid::Uuid;
    ///
    /// let mut gandalf = Speaker::new(SpeakerId::from_uuid(Uuid::nil()), "Gandalf")?;
    /// gandalf.add_alias("Mithrandir")?;
    ///
    /// let mut stormcrow = Speaker::new(SpeakerId::from_uuid(Uuid::from_u128(1)), "Stormcrow")?;
    /// stormcrow.add_alias("Grey Pilgrim")?;
    ///
    /// gandalf.absorb(stormcrow);
    /// assert_eq!(gandalf.name(), "Gandalf");
    /// assert_eq!(
    ///     gandalf.aliases(),
    ///     &["Grey Pilgrim", "Mithrandir", "Stormcrow"]
    ///         .map(str::to_owned)
    ///         .into_iter()
    ///         .collect(),
    /// );
    /// # Ok::<(), domain::speaker::SpeakerError>(())
    /// ```
    pub fn absorb(&mut self, other: Self) {
        self.aliases.insert(other.name);
        self.aliases.extend(other.aliases);
    }
}
