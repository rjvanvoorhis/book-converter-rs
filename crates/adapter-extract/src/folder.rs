//! Extraction from a folder of plain-text files: one `.txt` file per
//! chapter, in sorted filename order.

use std::path::Path;

use app::ports::extraction::{BookExtractorError, ExtractedBook, ExtractedChapter};

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> BookExtractorError {
    BookExtractorError(Box::new(e))
}

/// Extracts `folder` (a local directory) into a book: every `.txt` file in
/// it becomes one chapter, in sorted filename order, titled after its own
/// filename (sans extension). The folder's own name becomes the book's
/// title; this source has no notion of an author, so it's left empty —
/// `domain::book::Book::author` doesn't require one.
///
/// # Errors
/// [`BookExtractorError`] if the folder or any chapter file can't be read.
pub async fn extract(folder: &str) -> Result<ExtractedBook, BookExtractorError> {
    let dir = Path::new(folder);
    let title = dir.file_name().map_or_else(
        || "Untitled".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );

    let mut paths = Vec::new();
    let mut entries = tokio::fs::read_dir(dir).await.map_err(err)?;
    while let Some(entry) = entries.next_entry().await.map_err(err)? {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
        {
            paths.push(path);
        }
    }
    paths.sort();

    let mut chapters = Vec::with_capacity(paths.len());
    for path in paths {
        let body = tokio::fs::read_to_string(&path).await.map_err(err)?;
        let chapter_title = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned());
        chapters.push(ExtractedChapter {
            title: chapter_title,
            body,
            marks: Vec::new(),
        });
    }

    Ok(ExtractedBook {
        title,
        author: String::new(),
        chapters,
        tags: Vec::new(),
    })
}
