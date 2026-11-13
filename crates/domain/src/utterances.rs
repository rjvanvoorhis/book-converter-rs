//! What is actually sent to a TTS engine for one segment.

use std::ops::Range;

use crate::pronunciation::Ipa;

/// An IPA pronunciation override applying to a byte range of an
/// [`Utterance`]'s text. The range must land on UTF-8 character boundaries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpaSpan {
    /// The byte range of the utterance's text that this override applies to.
    pub range: Range<usize>,
    /// The IPA transcription to use for the covered text.
    pub ipa: Ipa,
}

/// Errors returned by [`Utterance::new`] when IPA spans are malformed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UtteranceError {
    /// The span at this index is empty, or extends past the end of the text.
    #[error("span {0} is empty or out of bounds")]
    OutOfBounds(usize),
    /// The span at this index starts or ends inside a multi-byte character.
    #[error("span {0} does not fall on character boundaries")]
    NotCharBoundary(usize),
    /// The span at this index starts before the previous span ended.
    #[error("span {0} overlaps or precedes the previous span")]
    Unordered(usize),
}

/// Text as prepared for a TTS engine, together with any IPA pronunciation
/// overrides for spans of that text.
///
/// # Examples
///
/// ```
/// use domain::utterances::Utterance;
///
/// let utterance = Utterance::plain("Hello, world!");
/// assert_eq!(utterance.text(), "Hello, world!");
/// assert!(utterance.ipa_spans().is_empty());
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Utterance {
    text: String,
    ipa_spans: Vec<IpaSpan>,
}

impl Utterance {
    /// Creates an utterance with no IPA overrides.
    #[must_use]
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ipa_spans: Vec::new(),
        }
    }

    /// Creates an utterance from `text` and a set of IPA overrides, each
    /// scoped to a byte range of `text`.
    ///
    /// Spans must be non-empty, fall on UTF-8 character boundaries, lie
    /// within the bounds of `text`, and appear in non-overlapping order.
    ///
    /// # Errors
    /// - [`UtteranceError::OutOfBounds`] if a span is empty or extends past
    ///   the end of `text`.
    /// - [`UtteranceError::NotCharBoundary`] if a span's start or end falls
    ///   inside a multi-byte character.
    /// - [`UtteranceError::Unordered`] if a span starts before the previous
    ///   span ended.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::pronunciation::Ipa;
    /// use domain::utterances::{IpaSpan, Utterance, UtteranceError};
    ///
    /// let ipa = Ipa::parse("/ɹʌst/").unwrap();
    /// let utterance = Utterance::new(
    ///     "Rust is fun".to_owned(),
    ///     vec![IpaSpan { range: 0..4, ipa }],
    /// )?;
    /// assert_eq!(utterance.ipa_spans().len(), 1);
    ///
    /// // Spans must be in order and non-overlapping.
    /// let overlapping = Utterance::new(
    ///     "Rust is fun".to_owned(),
    ///     vec![
    ///         IpaSpan { range: 0..4, ipa: Ipa::parse("/ɹʌst/").unwrap() },
    ///         IpaSpan { range: 2..6, ipa: Ipa::parse("/ɪz/").unwrap() },
    ///     ],
    /// );
    /// assert!(matches!(overlapping, Err(UtteranceError::Unordered(_))));
    /// # Ok::<(), UtteranceError>(())
    /// ```
    pub fn new(text: String, ipa_spans: Vec<IpaSpan>) -> Result<Self, UtteranceError> {
        let mut prev_end: usize = 0;
        for (i, span) in ipa_spans.iter().enumerate() {
            let Range { start, end } = span.range;
            if start >= end || end > text.len() {
                return Err(UtteranceError::OutOfBounds(i));
            }

            if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
                return Err(UtteranceError::NotCharBoundary(i));
            }

            if start < prev_end {
                return Err(UtteranceError::Unordered(i));
            }

            prev_end = end;
        }
        Ok(Self { text, ipa_spans })
    }

    /// Builds an utterance from parts the caller has already validated via
    /// [`Self::new`], skipping re-validation. Debug builds still assert the
    /// invariant holds.
    pub(crate) fn from_valid_parts(text: String, ipa_spans: Vec<IpaSpan>) -> Self {
        debug_assert!(Self::new(text.clone(), ipa_spans.clone()).is_ok());
        Self { text, ipa_spans }
    }

    /// Returns the utterance text.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the IPA overrides for this utterance.
    #[must_use]
    pub fn ipa_spans(&self) -> &[IpaSpan] {
        &self.ipa_spans
    }
}
