//! Epub extraction via `rbook` (container/spine/toc/metadata); each chapter's
//! raw XHTML goes through `crate::html::to_marked_text`.
//!
//! `rbook`, not the more obvious `epub` crate: `epub` is GPL-3.0-or-later,
//! which would impose copyleft obligations on this (MIT-licensed) binary —
//! `rbook` (Apache-2.0) and `html2text` (MIT) avoid that entirely.

use std::collections::HashMap;

use app::ports::extraction::{BookExtractorError, ExtractedBook, ExtractedChapter};
use rbook::Epub;
use scraper::{Html, Selector};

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

/// The `epub:type` tokens (EPUB structural semantics) on a page's `<body>`
/// and `<section>` elements, which is where publishers say what a page is.
fn page_semantics(xhtml: &str) -> Vec<String> {
    let Ok(selector) = Selector::parse("body, section") else {
        return Vec::new();
    };
    Html::parse_document(xhtml)
        .select(&selector)
        .filter_map(|element| element.value().attr("epub:type"))
        .flat_map(str::split_whitespace)
        .map(str::to_owned)
        .collect()
}

/// Whether a spine item is publisher matter nobody wants narrated: the
/// copyright page, or a catalog ad.
///
/// - A copyright page is marked `copyright-page`, or (for an epub with no
///   semantics) listed in the toc under a title starting with "Copyright".
/// - An ad has nothing more specific to say about itself than generic
///   `backmatter`, and isn't in the toc. Acknowledgments, an afterword or an
///   author's note carry their own type or a toc entry, so they are kept; so
///   is unlisted *front* matter, such as an untitled foreword.
fn is_publisher_matter(xhtml: &str, title: Option<&str>) -> bool {
    let semantics = page_semantics(xhtml);
    let copyright = semantics.iter().any(|t| t == "copyright-page")
        || title.is_some_and(|t| {
            t.trim_start()
                .get(..9)
                .is_some_and(|head| head.eq_ignore_ascii_case("copyright"))
        });
    let unlisted_ad = title.is_none()
        && semantics.iter().any(|t| t == "backmatter")
        && semantics.iter().all(|t| t == "backmatter");
    copyright || unlisted_ad
}

/// Extracts `path` (a local `.epub` file) into its title, author, and
/// chapters, in spine (reading) order.
///
/// A spine item with no text (a cover, a title page, or a back cover that is
/// only an image) is skipped rather than becoming an empty chapter, which
/// `domain` would reject and so fail the whole book. The copyright page and
/// publisher ads are skipped too (see [`is_publisher_matter`]).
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
        if is_publisher_matter(content.content(), chapter_title.as_deref()) {
            continue;
        }
        let (body, marks) = to_marked_text(content.content())?;
        if body.is_empty() {
            continue;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn page(body_type: &str, section_type: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body epub:type="{body_type}"><section epub:type="{section_type}"><p>Text <span epub:type="pagebreak"/></p></section></body></html>"#
        )
    }

    #[test]
    fn copyright_page_by_semantics_or_toc_title() {
        assert!(is_publisher_matter(
            &page("frontmatter", "copyright-page"),
            Some("Rights")
        ));
        assert!(is_publisher_matter(
            "<p>All rights reserved.</p>",
            Some("Copyright Page")
        ));
        assert!(is_publisher_matter(
            "<p>All rights reserved.</p>",
            Some(" COPYRIGHT")
        ));
        assert!(!is_publisher_matter("<p>Text</p>", Some("Copy")));
    }

    #[test]
    fn unlisted_generic_back_matter_is_an_ad() {
        assert!(is_publisher_matter(&page("backmatter", "backmatter"), None));
        // Listed in the toc, or saying what it is, or front matter: kept.
        assert!(!is_publisher_matter(
            &page("backmatter", "backmatter"),
            Some("Afterword")
        ));
        assert!(!is_publisher_matter(
            &page("backmatter", "acknowledgments"),
            None
        ));
        assert!(!is_publisher_matter(
            &page("frontmatter", "frontmatter"),
            None
        ));
        assert!(!is_publisher_matter("<p>Chapter text</p>", None));
    }
}
