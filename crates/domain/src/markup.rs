//! Inline formatting kept beside text, as byte-range spans: the same shape
//! as `attribution::DialogueSpan` and `utterances::IpaSpan`. The text
//! itself stays plain, so nothing here reaches a TTS engine.

use std::ops::Range;

/// A kind of inline formatting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TextStyle {
    /// Emphasis, usually rendered in italics.
    Italic,
    /// Strong emphasis, usually rendered in bold.
    Bold,
    /// Struck-through text.
    Strikethrough,
}

impl TextStyle {
    const fn slot(self) -> usize {
        match self {
            Self::Italic => 0,
            Self::Bold => 1,
            Self::Strikethrough => 2,
        }
    }
}

/// One styled stretch of text: a byte range and its style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleSpan {
    /// The styled byte range.
    pub range: Range<usize>,
    /// How it is styled.
    pub style: TextStyle,
}

/// Errors returned by [`Marks::new`] and [`Marks::fits`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MarkupError {
    /// A span covered no text.
    #[error("formatting span at {start} is empty")]
    EmptySpan {
        /// The span's start.
        start: usize,
    },
    /// A span started before the one preceding it.
    #[error("formatting span at {start} starts before the one preceding it")]
    Unordered {
        /// The span's start.
        start: usize,
    },
    /// A span overlapped an earlier span of the same style.
    #[error("formatting span at {start} overlaps an earlier span of the same style")]
    Overlap {
        /// The span's start.
        start: usize,
    },
    /// A span ended past the end of the text.
    #[error("formatting span ends at {end}, past the text's {len} bytes")]
    OutOfBounds {
        /// The span's end.
        end: usize,
        /// The text's length in bytes.
        len: usize,
    },
    /// A span boundary fell inside a multi-byte character.
    #[error("formatting span boundary {offset} is not on a character boundary")]
    NotCharBoundary {
        /// The offending offset.
        offset: usize,
    },
}

/// A text's formatting spans: sorted by start, none empty, and no two
/// spans of the same style overlapping. Spans of different styles may
/// overlap or nest (bold italic).
///
/// # Examples
///
/// ```
/// use domain::markup::{Marks, MarkupError, StyleSpan, TextStyle};
///
/// // Bold nested inside italic is fine.
/// let marks = Marks::new(vec![
///     StyleSpan { range: 0..9, style: TextStyle::Italic },
///     StyleSpan { range: 4..9, style: TextStyle::Bold },
/// ])?;
/// assert_eq!(marks.spans().len(), 2);
/// assert!(!marks.is_empty());
/// assert!(Marks::none().is_empty());
///
/// // Each way to be invalid.
/// assert_eq!(
///     Marks::new(vec![StyleSpan { range: 3..3, style: TextStyle::Bold }]),
///     Err(MarkupError::EmptySpan { start: 3 })
/// );
/// assert_eq!(
///     Marks::new(vec![
///         StyleSpan { range: 5..8, style: TextStyle::Bold },
///         StyleSpan { range: 2..4, style: TextStyle::Italic },
///     ]),
///     Err(MarkupError::Unordered { start: 2 })
/// );
/// assert_eq!(
///     Marks::new(vec![
///         StyleSpan { range: 0..5, style: TextStyle::Bold },
///         StyleSpan { range: 3..8, style: TextStyle::Bold },
///     ]),
///     Err(MarkupError::Overlap { start: 3 })
/// );
/// assert_eq!(
///     Marks::new(vec![StyleSpan { range: 0..9, style: TextStyle::Bold }])?.fits("short"),
///     Err(MarkupError::OutOfBounds { end: 9, len: 5 })
/// );
/// assert_eq!(
///     Marks::new(vec![StyleSpan { range: 0..1, style: TextStyle::Bold }])?.fits("\u{e9}a"),
///     Err(MarkupError::NotCharBoundary { offset: 1 })
/// );
///
/// // `window` clips one span and drops another.
/// let marks = Marks::new(vec![
///     StyleSpan { range: 0..4, style: TextStyle::Italic },
///     StyleSpan { range: 6..9, style: TextStyle::Bold },
/// ])?;
/// assert_eq!(
///     marks.window(2..6, 0),
///     vec![StyleSpan { range: 0..2, style: TextStyle::Italic }]
/// );
/// # Ok::<(), MarkupError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Marks(Vec<StyleSpan>);

impl Marks {
    /// No formatting at all.
    #[must_use]
    pub const fn none() -> Self {
        Self(Vec::new())
    }

    /// Validates `spans` into a [`Marks`].
    ///
    /// # Errors
    /// - [`MarkupError::EmptySpan`] if a span's range is empty.
    /// - [`MarkupError::Unordered`] if a span starts before the previous one.
    /// - [`MarkupError::Overlap`] if a span overlaps an earlier span of the
    ///   same style.
    pub fn new(spans: Vec<StyleSpan>) -> Result<Self, MarkupError> {
        let mut last_end = [0usize; 3];
        let mut prev_start = 0;
        for span in &spans {
            let start = span.range.start;
            if start >= span.range.end {
                return Err(MarkupError::EmptySpan { start });
            }
            if start < prev_start {
                return Err(MarkupError::Unordered { start });
            }
            let slot = span.style.slot();
            if start < last_end[slot] {
                return Err(MarkupError::Overlap { start });
            }
            last_end[slot] = span.range.end;
            prev_start = start;
        }
        Ok(Self(spans))
    }

    /// Checks every span lies inside `text`, on character boundaries.
    ///
    /// # Errors
    /// - [`MarkupError::OutOfBounds`] if a span ends past `text`.
    /// - [`MarkupError::NotCharBoundary`] if a boundary splits a character.
    pub fn fits(&self, text: &str) -> Result<(), MarkupError> {
        for span in &self.0 {
            if span.range.end > text.len() {
                return Err(MarkupError::OutOfBounds {
                    end: span.range.end,
                    len: text.len(),
                });
            }
            for offset in [span.range.start, span.range.end] {
                if !text.is_char_boundary(offset) {
                    return Err(MarkupError::NotCharBoundary { offset });
                }
            }
        }
        Ok(())
    }

    /// The spans, sorted by start.
    #[must_use]
    pub fn spans(&self) -> &[StyleSpan] {
        &self.0
    }

    /// Whether there are no spans.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The spans inside `range`, clipped to it and re-based so that
    /// `range.start` becomes `at`. A span only touching `range` is left out.
    #[must_use]
    pub fn window(&self, range: Range<usize>, at: usize) -> Vec<StyleSpan> {
        self.0
            .iter()
            .filter_map(|span| {
                let s = span.range.start.max(range.start);
                let e = span.range.end.min(range.end);
                (s < e).then(|| StyleSpan {
                    range: (s - range.start + at)..(e - range.start + at),
                    style: span.style,
                })
            })
            .collect()
    }

    /// For spans this crate derived from already-valid marks.
    pub(crate) const fn from_trusted(spans: Vec<StyleSpan>) -> Self {
        Self(spans)
    }
}
