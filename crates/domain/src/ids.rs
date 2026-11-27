//! Strongly-typed identifiers, so a [`BookId`] and a [`SpeakerId`] can never
//! be swapped by accident even though both wrap a [`Uuid`].

use std::fmt;

use uuid::Uuid;

/// Defines one or more `Uuid`-backed id types, each with `from_uuid`,
/// `as_uuid`, and a [`fmt::Display`] impl that defers to the inner `Uuid`.
macro_rules! uuid_id {
    ($($(#[$meta:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(Uuid);

        impl $name {
            #[must_use]
            pub const fn from_uuid(uuid: Uuid) -> Self { Self(uuid) }

            #[must_use]
            pub const fn as_uuid(self) -> Uuid { self.0 }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { self.0.fmt(f) }
        }
    )+};
}

uuid_id! {
    /// Identifies a book.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::BookId;
    /// use uuid::Uuid;
    ///
    /// let id = BookId::from_uuid(Uuid::nil());
    /// assert_eq!(id.as_uuid(), Uuid::nil());
    /// assert_eq!(id.to_string(), Uuid::nil().to_string());
    /// ```
    BookId,
    /// Identifies a series of books.
    SeriesId,
    /// Identifies a speaker.
    SpeakerId,
    /// Identifies a [`crate::pronunciation::PronunciationDict`].
    DictId,
    /// Identifies a transcript.
    TranscriptId,
    /// References an audio clip.
    ClipRef,
    /// Identifies a job.
    JobId,
}

/// Error returned when parsing an opaque, string-backed id from an empty or
/// all-whitespace string.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{kind} id must not be empty")]
pub struct EmptyId {
    kind: &'static str,
}

/// Defines one or more `String`-backed id types, each with a validating
/// `parse`, `as_str`, and a [`fmt::Display`] impl that defers to the inner
/// string.
macro_rules! opaque_id {
    ($($(#[$meta:meta])* $name:ident => $kind:literal),+ $(,)?) => {$(
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            /// # Errors
            /// Returns [`EmptyId`] if `raw` is empty or whitespace.
            pub fn parse(raw: impl Into<String>) -> Result<Self, EmptyId> {
                let raw = raw.into();
                if raw.trim().is_empty() {
                    Err(EmptyId { kind: $kind })
                } else {
                    Ok(Self(raw))
                }
            }

            #[must_use]
            pub fn as_str(&self) -> &str { &self.0 }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(&self.0) }
        }
    )+};
}

opaque_id! {
    /// Identifies a registered TTS engine.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::{EmptyId, EngineId};
    ///
    /// let id = EngineId::parse("azure-tts")?;
    /// assert_eq!(id.as_str(), "azure-tts");
    ///
    /// assert!(matches!(EngineId::parse("   "), Err(EmptyId { .. })));
    /// # Ok::<(), EmptyId>(())
    /// ```
    EngineId => "engine",
    /// Identifies a voice. Scoped to an engine and published by it.
    VoiceId => "voice",
}

/// Identifies a segment, ordered by index within its parent transcript or
/// clip.
///
/// # Examples
///
/// ```
/// use domain::ids::SegmentId;
///
/// let id = SegmentId::new(2);
/// assert_eq!(id.get(), 2);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SegmentId(u32);

impl SegmentId {
    #[must_use]
    pub const fn new(index: u32) -> Self {
        Self(index)
    }

    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Display for SegmentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// The zero-based index of a chapter within a book.
///
/// # Examples
///
/// ```
/// use domain::ids::ChapterIdx;
///
/// let idx = ChapterIdx::new(3);
/// assert_eq!(idx.get(), 3);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChapterIdx(u32);

impl ChapterIdx {
    #[must_use]
    pub const fn new(index: u32) -> Self {
        Self(index)
    }

    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Display for ChapterIdx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
