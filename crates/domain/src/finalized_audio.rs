//! The finished, derived m4b audio for a transcript. Versioned by the
//! transcript's `revision`, the same stale-by-comparison idea
//! [`crate::analysis::Analysis`] uses: regenerating or editing a segment
//! bumps the transcript's revision, which leaves any previously finalized
//! audio stale until it's rebuilt. The record points at where
//! `adapter-media` wrote the file. That stays true while the audio is in the
//! audiobook library: the local file is then gone, and this is where it
//! returns to if another transcript of the book replaces it (see
//! `crate::publication::LibraryEntry`).

use crate::{ids::TranscriptId, transcript::Transcript};

/// Errors returned by [`FinalizedAudio::new`] and [`FinalizedAudio::from_stored`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FinalizedAudioError {
    /// The path was empty after trimming.
    #[error("finalized audio path must not be empty")]
    EmptyPath,
}

/// The finished m4b for one transcript, as it stood at build time.
///
/// `path` is an opaque handle to wherever `adapter-media` wrote the file —
/// `domain` doesn't know or care whether that's a filesystem path, a URL, or
/// something else; it's passed in, stored, and returned as-is.
///
/// # Examples
///
/// ```
/// use domain::duration::Millis;
/// use domain::finalized_audio::{FinalizedAudio, FinalizedAudioError};
/// use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
/// use domain::markup::Marks;
/// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
/// use domain::utterances::Utterance;
/// use uuid::Uuid;
///
/// fn segment(id: u32) -> Segment {
///     Segment {
///         id: SegmentId::new(id),
///         chapter: ChapterIdx::new(0),
///         speaker: SpeakerRef::Narrator,
///         text: "Hello, world!".to_owned(),
///         marks: Marks::none(),
///         spoken: None,
///         render: Rendered {
///             voice: VoiceId::parse("en-US-Jenny").unwrap(),
///             utterance: Utterance::plain("Hello, world!"),
///             clip: ClipRef::from_uuid(Uuid::nil()),
///             duration: Millis::new(1000),
///         },
///     }
/// }
///
/// let transcript = Transcript::new(
///     TranscriptId::from_uuid(Uuid::nil()),
///     BookId::from_uuid(Uuid::nil()),
///     EngineId::parse("azure-tts").unwrap(),
///     vec![],
///     vec![segment(0)],
/// )?;
///
/// let finalized = FinalizedAudio::new(&transcript, "/library/book-1.m4b")?;
/// assert_eq!(finalized.transcript(), transcript.id());
/// assert_eq!(finalized.revision(), transcript.revision());
/// assert_eq!(finalized.path(), "/library/book-1.m4b");
/// assert!(!finalized.is_stale_for(&transcript));
///
/// // An empty path is rejected.
/// assert!(matches!(FinalizedAudio::new(&transcript, "   "), Err(FinalizedAudioError::EmptyPath)));
///
/// // `from_stored` reconstructs a persisted value directly, without a live
/// // `Transcript` to derive `revision` from — for a repository adapter
/// // loading a saved row back, not for everyday use.
/// let reloaded = FinalizedAudio::from_stored(transcript.id(), 3, "/library/book-1.m4b")?;
/// assert_eq!(reloaded.revision(), 3);
///
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalizedAudio {
    transcript: TranscriptId,
    revision: u64,
    path: String,
}

impl FinalizedAudio {
    /// Records a finalized build of `transcript`'s audio at `path`,
    /// capturing `transcript`'s current revision.
    ///
    /// # Errors
    /// [`FinalizedAudioError::EmptyPath`] if `path` is empty after trimming.
    pub fn new(transcript: &Transcript, path: &str) -> Result<Self, FinalizedAudioError> {
        let path = path.trim();
        if path.is_empty() {
            return Err(FinalizedAudioError::EmptyPath);
        }

        Ok(Self {
            transcript: transcript.id(),
            revision: transcript.revision(),
            path: path.to_owned(),
        })
    }

    /// Reconstructs a previously-persisted [`FinalizedAudio`] from its
    /// stored fields, trusting it was already validated once by [`Self::new`]
    /// before being saved. For a repository adapter reconstructing a stored
    /// row — a bare `get()` has no live, exactly-matching-revision
    /// [`Transcript`] on hand to derive `revision` from the way `new` does,
    /// and re-deriving it from the *current* transcript would silently
    /// stamp the wrong (current, not historical) revision, defeating
    /// [`Self::is_stale_for`]. Everything else
    /// should use [`Self::new`].
    ///
    /// # Errors
    /// [`FinalizedAudioError::EmptyPath`] if `path` is empty after trimming.
    pub fn from_stored(
        transcript: TranscriptId,
        revision: u64,
        path: &str,
    ) -> Result<Self, FinalizedAudioError> {
        let path = path.trim();
        if path.is_empty() {
            return Err(FinalizedAudioError::EmptyPath);
        }

        Ok(Self {
            transcript,
            revision,
            path: path.to_owned(),
        })
    }

    /// Returns the id of the transcript this audio was built from.
    #[must_use]
    pub const fn transcript(&self) -> TranscriptId {
        self.transcript
    }

    /// Returns the transcript revision this audio was built against.
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// Returns the opaque handle to where the finished audio lives.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Returns `true` if `current`'s revision has moved past the one this
    /// audio was built against, meaning it no longer reflects the
    /// transcript's current segments.
    #[must_use]
    pub fn is_stale_for(&self, current: &Transcript) -> bool {
        current.revision() != self.revision
    }
}
