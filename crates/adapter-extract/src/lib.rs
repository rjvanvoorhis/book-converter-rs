//! `BookExtractor` for local epub files (via `rbook` + `html2text`), Archive
//! of Our Own HTML downloads (via `scraper`), and folders of plain-text files
//! (one `.txt` per chapter).
//!
//! `ExtractionSource::Url` isn't supported yet — no use case needs it, and
//! there's no fetching/caching story designed for it (see
//! `docs/architecture.md`'s open questions).

mod ao3;
mod epub;
mod folder;
mod html;

use app::ports::extraction::{BookExtractor, BookExtractorError, ExtractedBook, ExtractionSource};

/// An opaque failure specifically for an unsupported [`ExtractionSource`]
/// variant.
#[derive(Debug, thiserror::Error)]
#[error("unsupported extraction source: {0:?}")]
struct UnsupportedSource(ExtractionSource);

/// A [`BookExtractor`] over local epub files and folders of text files.
#[derive(Debug, Default, Clone, Copy)]
pub struct FileBookExtractor;

impl BookExtractor for FileBookExtractor {
    async fn extract(
        &self,
        source: &ExtractionSource,
    ) -> Result<ExtractedBook, BookExtractorError> {
        match source {
            ExtractionSource::Epub(path) => {
                // `rbook`/`html2text` are synchronous and CPU-bound; run off
                // the async runtime's own worker threads.
                let path = path.clone();
                tokio::task::spawn_blocking(move || epub::extract(&path))
                    .await
                    .map_err(|e| BookExtractorError(Box::new(e)))?
            }
            ExtractionSource::Ao3(path) => {
                let path = path.clone();
                tokio::task::spawn_blocking(move || ao3::extract(&path))
                    .await
                    .map_err(|e| BookExtractorError(Box::new(e)))?
            }
            ExtractionSource::Folder(path) => folder::extract(path).await,
            ExtractionSource::Url(_) => Err(BookExtractorError(Box::new(UnsupportedSource(
                source.clone(),
            )))),
        }
    }
}
