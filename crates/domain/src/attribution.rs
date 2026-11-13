//! Dialogue attribution: which raw speaker label said what, as byte ranges
//! into a book's chapter bodies. Text outside any span is the narrator.
//!
//! Labels are resolved to [`crate::speaker::Speaker`]s later, at plan time —
//! this module never looks one up, so renaming or merging speakers never
//! rewrites attribution.

use std::ops::Range;

use crate::{
    book::Chapter,
    ids::{BookId, ChapterIdx},
};

/// Errors returned when parsing or constructing attribution types.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AttributionError {
    /// A [`SpeakerLabel`] was empty after trimming, or contained a control
    /// character.
    #[error("speaker label must not be empty")]
    EmptyLabel,
    /// A [`ContentHash`] was empty after trimming.
    #[error("content hash must not be empty")]
    EmptyContentHash,
    /// A span's chapter index doesn't exist in the book.
    #[error("span {index} references chapter {chapter:?}, which doesn't exist")]
    UnknownChapter {
        /// The span's index within the attribution.
        index: usize,
        /// The nonexistent chapter it referenced.
        chapter: ChapterIdx,
    },
    /// A span is empty, or extends past the end of its chapter's body.
    #[error("span {0} is empty or out of bounds")]
    OutOfBounds(usize),
    /// A span's start or end falls inside a multi-byte character.
    #[error("span {0} does not fall on character boundaries")]
    NotCharBoundary(usize),
    /// A span's chapter precedes the previous span's, or it starts before
    /// the previous span (in the same chapter) ended.
    #[error("span {0} overlaps or precedes the previous span")]
    Unordered(usize),
}

/// A raw, unresolved speaker label (e.g. `"MS. SMITH"`), as detected in the
/// text — not yet matched to a [`crate::speaker::Speaker`].
///
/// # Examples
///
/// ```
/// use domain::attribution::{AttributionError, SpeakerLabel};
///
/// let label = SpeakerLabel::parse("Ms. Smith")?;
/// assert_eq!(label.as_str(), "Ms. Smith");
///
/// assert!(matches!(SpeakerLabel::parse(""), Err(AttributionError::EmptyLabel)));
/// # Ok::<(), AttributionError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeakerLabel(String);

impl SpeakerLabel {
    /// Parses and validates `raw` as a [`SpeakerLabel`].
    ///
    /// # Errors
    /// Returns [`AttributionError::EmptyLabel`] if, after trimming, `raw` is
    /// empty or contains a control character.
    pub fn parse(raw: &str) -> Result<Self, AttributionError> {
        let t = raw.trim();
        if t.is_empty() || t.chars().any(char::is_control) {
            Err(AttributionError::EmptyLabel)
        } else {
            Ok(Self(t.to_owned()))
        }
    }

    /// Returns the label text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An opaque, externally-computed fingerprint of a book's chapter text.
///
/// `domain` never computes this itself — the same reason it never generates
/// ids or timestamps: a real, stable hash needs a specific algorithm choice,
/// and that's an adapter concern, not a domain one. This type only stores
/// and compares whatever value the caller already computed.
///
/// # Examples
///
/// ```
/// use domain::attribution::{AttributionError, ContentHash};
///
/// let hash = ContentHash::new("9f86d081...")?;
/// assert_eq!(hash.as_str(), "9f86d081...");
///
/// assert!(matches!(ContentHash::new("   "), Err(AttributionError::EmptyContentHash)));
/// # Ok::<(), AttributionError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentHash(String);

impl ContentHash {
    /// Wraps `raw` as a [`ContentHash`].
    ///
    /// # Errors
    /// Returns [`AttributionError::EmptyContentHash`] if, after trimming,
    /// `raw` is empty.
    pub fn new(raw: impl Into<String>) -> Result<Self, AttributionError> {
        let raw = raw.into();
        if raw.trim().is_empty() {
            Err(AttributionError::EmptyContentHash)
        } else {
            Ok(Self(raw))
        }
    }

    /// Returns the hash value.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One span of dialogue: a byte range into a chapter's body, labeled with
/// who (raw, unresolved) said it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogueSpan {
    /// Which chapter this span is in.
    pub chapter: ChapterIdx,
    /// The byte range, within that chapter's body, that this span covers.
    pub range: Range<usize>,
    /// Who said it, as detected — not yet resolved to a
    /// [`crate::speaker::Speaker`].
    pub label: SpeakerLabel,
}

/// A book's dialogue attribution: which spans of which chapters are
/// dialogue, and by whom, with everything else implicitly the narrator.
///
/// # Examples
///
/// ```
/// use domain::attribution::{Attribution, AttributionError, ContentHash, DialogueSpan, SpeakerLabel};
/// use domain::book::Chapter;
/// use domain::ids::{BookId, ChapterIdx};
/// use uuid::Uuid;
///
/// let chapters = vec![
///     Chapter::new(Some("Chapter 1"), "\"Hello,\" she said.".to_owned()).unwrap(),
///     Chapter::new(Some("Chapter 2"), "\"Goodbye,\" he replied.".to_owned()).unwrap(),
/// ];
///
/// let spans = vec![
///     DialogueSpan { chapter: ChapterIdx::new(0), range: 0..8, label: SpeakerLabel::parse("SHE")? },
///     DialogueSpan { chapter: ChapterIdx::new(1), range: 0..10, label: SpeakerLabel::parse("HE")? },
/// ];
///
/// let attribution = Attribution::new(
///     BookId::from_uuid(Uuid::nil()),
///     &chapters,
///     ContentHash::new("abc123")?,
///     spans,
/// )?;
///
/// assert_eq!(attribution.spans().len(), 2);
/// assert!(!attribution.is_stale(&ContentHash::new("abc123")?));
/// assert!(attribution.is_stale(&ContentHash::new("a-different-hash")?));
///
/// // A span referencing a chapter that doesn't exist is rejected.
/// let bad_spans = vec![DialogueSpan {
///     chapter: ChapterIdx::new(5),
///     range: 0..1,
///     label: SpeakerLabel::parse("X")?,
/// }];
/// assert!(matches!(
///     Attribution::new(BookId::from_uuid(Uuid::nil()), &chapters, ContentHash::new("abc123")?, bad_spans),
///     Err(AttributionError::UnknownChapter { index: 0, .. })
/// ));
/// # Ok::<(), AttributionError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribution {
    book: BookId,
    content_hash: ContentHash,
    spans: Vec<DialogueSpan>,
}

impl Attribution {
    /// Creates an attribution for `book`, validating `spans` against
    /// `chapters`.
    ///
    /// # Errors
    /// - [`AttributionError::UnknownChapter`] if a span's chapter isn't in
    ///   `chapters`.
    /// - [`AttributionError::Unordered`] if a span's chapter precedes the
    ///   previous span's, or it starts before the previous span (in the same
    ///   chapter) ended.
    /// - [`AttributionError::OutOfBounds`] if a span is empty or extends
    ///   past its chapter's body.
    /// - [`AttributionError::NotCharBoundary`] if a span's start or end
    ///   falls inside a multi-byte character.
    pub fn new(
        book: BookId,
        chapters: &[Chapter],
        content_hash: ContentHash,
        spans: Vec<DialogueSpan>,
    ) -> Result<Self, AttributionError> {
        let mut prev: Option<(ChapterIdx, usize)> = None;

        for (index, span) in spans.iter().enumerate() {
            let body = usize::try_from(span.chapter.get())
                .ok()
                .and_then(|i| chapters.get(i))
                .map(Chapter::body)
                .ok_or(AttributionError::UnknownChapter {
                    index,
                    chapter: span.chapter,
                })?;

            if let Some((prev_chapter, prev_end)) = prev {
                let same_chapter = span.chapter == prev_chapter;
                if span.chapter < prev_chapter || (same_chapter && span.range.start < prev_end) {
                    return Err(AttributionError::Unordered(index));
                }
            }

            if span.range.start >= span.range.end || span.range.end > body.len() {
                return Err(AttributionError::OutOfBounds(index));
            }

            if !body.is_char_boundary(span.range.start) || !body.is_char_boundary(span.range.end) {
                return Err(AttributionError::NotCharBoundary(index));
            }

            prev = Some((span.chapter, span.range.end));
        }

        Ok(Self {
            book,
            content_hash,
            spans,
        })
    }

    /// Reconstructs a previously-persisted [`Attribution`] from its stored
    /// fields, trusting it was already validated once by [`Self::new`]
    /// before being saved — no re-validation against a book's chapters
    /// happens here (a repository's `get` has no `&[Chapter]` to validate
    /// against). For a repository adapter reconstructing a stored row;
    /// everything else should use [`Self::new`], for the same reason
    /// [`crate::analysis::Analysis::from_stored`] exists instead of
    /// re-deriving validation from a possibly-unavailable live aggregate.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::attribution::{Attribution, ContentHash};
    /// use domain::ids::BookId;
    /// use uuid::Uuid;
    ///
    /// let reloaded = Attribution::from_stored(
    ///     BookId::from_uuid(Uuid::nil()),
    ///     ContentHash::new("abc123")?,
    ///     vec![],
    /// );
    /// assert_eq!(reloaded.spans().len(), 0);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub const fn from_stored(
        book: BookId,
        content_hash: ContentHash,
        spans: Vec<DialogueSpan>,
    ) -> Self {
        Self {
            book,
            content_hash,
            spans,
        }
    }

    /// Returns the id of the book this attribution is about.
    #[must_use]
    pub const fn book(&self) -> BookId {
        self.book
    }

    /// Returns the content hash this attribution was built against.
    #[must_use]
    pub const fn content_hash(&self) -> &ContentHash {
        &self.content_hash
    }

    /// Returns the dialogue spans, in order.
    #[must_use]
    pub fn spans(&self) -> &[DialogueSpan] {
        &self.spans
    }

    /// Returns `true` if `current` no longer matches the hash this
    /// attribution was built against — the book's text may have changed, so
    /// the recorded byte offsets may no longer line up.
    #[must_use]
    pub fn is_stale(&self, current: &ContentHash) -> bool {
        current != &self.content_hash
    }
}
