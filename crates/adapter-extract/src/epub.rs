//! Epub extraction via `rbook` (container/spine/toc/metadata); each chapter's
//! raw XHTML goes through `crate::html::to_marked_text`.
//!
//! `rbook`, not the more obvious `epub` crate: `epub` is GPL-3.0-or-later,
//! which would impose copyleft obligations on this (MIT-licensed) binary —
//! `rbook` (Apache-2.0) and `html2text` (MIT) avoid that entirely.

use std::collections::HashMap;

use app::ports::extraction::{BookExtractorError, ExtractedBook, ExtractedChapter};
use rbook::Epub;

use crate::html::to_marked_text;

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> BookExtractorError {
    BookExtractorError(Box::new(e))
}

/// Builds a resource-path -> title lookup by flattening the epub's main
/// table of contents. A chapter with no matching toc entry gets no title —
/// `ExtractedChapter::title` (and `domain::book::Chapter::title`) already
/// treat that as a normal case, not an error.
fn titles_by_path(epub: &Epub) -> HashMap<String, String> {
    let Some(root) = epub.toc().contents() else {
        return HashMap::new();
    };
    root.flatten()
        .filter_map(|entry| {
            let path = entry.resource()?.key().value()?.to_owned();
            Some((path, entry.label().to_owned()))
        })
        .collect()
}

/// Extracts `path` (a local `.epub` file) into its title, author, and
/// chapters, in spine (reading) order.
///
/// Blocking/CPU-bound throughout — callers on an async runtime should run
/// this via `tokio::task::spawn_blocking`.
///
/// # Errors
/// [`BookExtractorError`] if the file can't be opened or parsed.
pub fn extract(path: &str) -> Result<ExtractedBook, BookExtractorError> {
    let epub = Epub::open(path).map_err(err)?;

    let title = epub
        .metadata()
        .title()
        .map_or_else(|| "Untitled".to_owned(), |t| t.value().to_owned());
    let author = epub
        .metadata()
        .creators()
        .next()
        .map(|c| c.value().to_owned())
        .unwrap_or_default();

    let titles = titles_by_path(&epub);

    let mut reader = epub.reader();
    let mut chapters = Vec::with_capacity(reader.len());
    while let Some(result) = reader.read_next() {
        let content = result.map_err(err)?;
        let chapter_title = content
            .manifest_entry()
            .resource()
            .key()
            .value()
            .and_then(|path| titles.get(path))
            .cloned();
        let (body, marks) = to_marked_text(content.content())?;
        chapters.push(ExtractedChapter {
            title: chapter_title,
            body,
            marks,
        });
    }

    Ok(ExtractedBook {
        title,
        author,
        chapters,
        tags: Vec::new(),
    })
}
