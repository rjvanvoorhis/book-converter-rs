//! `BookExtractor` (text out of a folder/epub/URL source) and
//! `SpeakerDetector` (dialogue attribution for an extracted book).

use std::{future::Future, ops::Range};

use domain::{
    book::{Book, BookSource},
    ids::ChapterIdx,
    markup::StyleSpan,
};

/// Where to extract a book from, and the real provenance (a path, a URL)
/// that `domain::book::BookSource` deliberately omits — see
/// `docs/architecture.md`'s Decisions on why `BookSource` carries no
/// payload. This is `app`'s equivalent: a `BookExtractor` needs the actual
/// location, even though `domain` never does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractionSource {
    /// A folder of text files, at this path.
    Folder(String),
    /// An EPUB file, at this path.
    Epub(String),
    /// An Archive of Our Own HTML download, at this path.
    Ao3(String),
    /// A URL.
    Url(String),
}

impl ExtractionSource {
    /// Returns the [`BookSource`] variant this source produces.
    #[must_use]
    pub const fn book_source(&self) -> BookSource {
        match self {
            Self::Folder(_) => BookSource::Folder,
            Self::Epub(_) => BookSource::Epub,
            Self::Ao3(_) => BookSource::Ao3,
            Self::Url(_) => BookSource::Url,
        }
    }
}

/// One chapter as extracted, before `domain` validates it into a
/// [`domain::book::Chapter`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedChapter {
    /// The chapter's title, if the source had one.
    pub title: Option<String>,
    /// The chapter's body text.
    pub body: String,
    /// Formatting spans, as byte ranges into `body`; unvalidated, like the
    /// rest of this type.
    pub marks: Vec<StyleSpan>,
}

/// A book's title, author, and chapters, as extracted — before `domain`
/// validates and assigns it an id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedBook {
    /// The book's title.
    pub title: String,
    /// The book's author.
    pub author: String,
    /// The book's chapters, in order.
    pub chapters: Vec<ExtractedChapter>,
    /// Labels the source itself files the book under (an AO3 work's
    /// fandoms); they become the book's first tags. Empty for a source
    /// that has none.
    pub tags: Vec<String>,
}

/// An opaque failure from a [`BookExtractor`].
#[derive(Debug, thiserror::Error)]
#[error("book extractor error: {0}")]
pub struct BookExtractorError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Extracts a book's text from its source.
pub trait BookExtractor {
    /// Extracts `source` into its title, author, and chapters.
    ///
    /// # Errors
    /// [`BookExtractorError`] if the source can't be read or parsed.
    fn extract(
        &self,
        source: &ExtractionSource,
    ) -> impl Future<Output = Result<ExtractedBook, BookExtractorError>> + Send;
}

impl<T: BookExtractor + Sync> BookExtractor for &T {
    fn extract(
        &self,
        source: &ExtractionSource,
    ) -> impl Future<Output = Result<ExtractedBook, BookExtractorError>> + Send {
        (**self).extract(source)
    }
}

/// One detected span of dialogue, before `domain` validates it into a
/// [`domain::attribution::DialogueSpan`] (`label` isn't a
/// [`domain::attribution::SpeakerLabel`] yet — that validation, and
/// resolving it to a known speaker, both happen later).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedSpan {
    /// Which chapter this span is in.
    pub chapter: ChapterIdx,
    /// The byte range, within that chapter's body, this span covers.
    pub range: Range<usize>,
    /// Who said it, as detected, raw.
    pub label: String,
}

/// A book's detected dialogue attribution, before `domain` validates it.
///
/// `content_hash` is computed by the detector, not a separate port: it
/// already reads the whole book's text to find dialogue, so it's well
/// positioned to hash that same text in the same pass, rather than `app`
/// paying for a second full-text read through a dedicated hashing port
/// just for one field. `domain` still never computes this itself — see
/// `docs/architecture.md`'s `ContentHash` decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedAttribution {
    /// A stable hash of the text this attribution was computed against.
    pub content_hash: String,
    /// The detected dialogue spans.
    pub spans: Vec<DetectedSpan>,
}

/// An opaque failure from a [`SpeakerDetector`].
#[derive(Debug, thiserror::Error)]
#[error("speaker detector error: {0}")]
pub struct SpeakerDetectorError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Detects and attributes dialogue in an already-extracted [`Book`].
pub trait SpeakerDetector {
    /// Detects `book`'s dialogue attribution.
    ///
    /// # Errors
    /// [`SpeakerDetectorError`] if detection fails.
    fn detect(
        &self,
        book: &Book,
    ) -> impl Future<Output = Result<DetectedAttribution, SpeakerDetectorError>> + Send;
}

impl<T: SpeakerDetector + Sync> SpeakerDetector for &T {
    fn detect(
        &self,
        book: &Book,
    ) -> impl Future<Output = Result<DetectedAttribution, SpeakerDetectorError>> + Send {
        (**self).detect(book)
    }
}
