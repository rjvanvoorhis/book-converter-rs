//! `BookExtractor` support for Archive of Our Own HTML downloads: one
//! `.html` file per work, laid out as `#preface` (tags, title, byline,
//! summary, notes), `#chapters` (per chapter: a `.meta.group` heading block,
//! a `.userstuff` body, an optional `.meta` end-notes block), and
//! `#afterword`. Only the title, the byline's authors, the fandoms, the work
//! summary, and the chapter bodies are kept; see `docs/architecture.md`.

use app::ports::extraction::{BookExtractorError, ExtractedBook, ExtractedChapter};
use scraper::{ElementRef, Html, Selector};

use crate::html::to_marked_text;

/// Errors specific to reading an AO3 download.
#[derive(Debug, thiserror::Error)]
enum Ao3Error {
    #[error("not an AO3 HTML download: it has no #chapters element")]
    NoChapters,
}

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> BookExtractorError {
    BookExtractorError(Box::new(e))
}

/// Parses a constant selector; a failure is an invariant violation, surfaced
/// as an error rather than a panic.
fn selector(css: &str) -> Result<Selector, BookExtractorError> {
    Selector::parse(css).map_err(|e| err(std::io::Error::other(e.to_string())))
}

fn collapsed(element: ElementRef) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn has_class(element: ElementRef, class: &str) -> bool {
    element.value().classes().any(|c| c == class)
}

/// The work's fandoms, from the preface's tag list: the entries of the
/// `<dd>` after a `<dt>` reading "Fandom:" (or "Fandoms:"). Each link in it
/// is one fandom; with no links, its whole text is one. Every other row of
/// the list (rating, warnings, relationships, ...) is ignored.
fn fandoms(doc: &Html) -> Result<Vec<String>, BookExtractorError> {
    let link = selector("a")?;
    let mut found = Vec::new();
    for list in doc.select(&selector("#preface dl.tags")?) {
        let mut in_fandoms = false;
        for child in list.children().filter_map(ElementRef::wrap) {
            match child.value().name() {
                "dt" => {
                    let label = collapsed(child).to_lowercase();
                    in_fandoms = matches!(label.trim_end_matches(':'), "fandom" | "fandoms");
                }
                "dd" if in_fandoms => {
                    let linked: Vec<String> = child.select(&link).map(collapsed).collect();
                    if linked.is_empty() {
                        found.push(collapsed(child));
                    } else {
                        found.extend(linked);
                    }
                }
                _ => {}
            }
        }
    }
    found.retain(|fandom| !fandom.is_empty());
    Ok(found)
}

/// Extracts `path` (a local AO3 `.html` download) into its title, author,
/// and chapters.
///
/// Blocking — callers on an async runtime should run this via
/// `tokio::task::spawn_blocking`.
///
/// # Errors
/// [`BookExtractorError`] if the file can't be read or has no `#chapters`
/// element.
pub fn extract(path: &str) -> Result<ExtractedBook, BookExtractorError> {
    let html = std::fs::read_to_string(path).map_err(err)?;
    parse(&html)
}

fn parse(html: &str) -> Result<ExtractedBook, BookExtractorError> {
    let doc = Html::parse_document(html);

    // Title.
    let title = doc
        .select(&selector("#preface h1")?)
        .next()
        .map(collapsed)
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "Untitled".to_owned());

    // Author: the byline's author links, else the byline's own text.
    let author = match doc.select(&selector("#preface .byline")?).next() {
        None => String::new(),
        Some(byline) => {
            let authors: Vec<String> = byline
                .select(&selector(r#"a[rel="author"]"#)?)
                .map(collapsed)
                .collect();
            if authors.is_empty() {
                let text = collapsed(byline);
                match text.strip_prefix("by ") {
                    Some(rest) => rest.to_owned(),
                    None => text,
                }
            } else {
                authors.join(", ")
            }
        }
    };

    let mut chapters = Vec::new();

    // Summary.
    if let Some(meta) = doc.select(&selector("#preface .meta")?).next() {
        let children: Vec<ElementRef> = meta.children().filter_map(ElementRef::wrap).collect();
        let summary = children
            .iter()
            .position(|e| e.value().name() == "p" && collapsed(*e) == "Summary")
            .and_then(|i| children.get(i + 1))
            .filter(|e| e.value().name() == "blockquote");
        if let Some(summary) = summary {
            let (body, marks) = to_marked_text(&summary.inner_html())?;
            if !body.is_empty() {
                chapters.push(ExtractedChapter {
                    title: Some("Summary".to_owned()),
                    body,
                    marks,
                });
            }
        }
    }

    // Chapters.
    let chapters_el = doc
        .select(&selector("#chapters")?)
        .next()
        .ok_or_else(|| err(Ao3Error::NoChapters))?;
    let heading = selector("h2.heading")?;
    let mut pending_title: Option<String> = None;
    let mut found_body = false;
    for child in chapters_el.children().filter_map(ElementRef::wrap) {
        if child.value().name() != "div" {
            continue;
        }
        if has_class(child, "meta") && has_class(child, "group") {
            pending_title = child
                .select(&heading)
                .next()
                .map(collapsed)
                .filter(|t| !t.is_empty());
        } else if has_class(child, "userstuff") {
            found_body = true;
            let (body, marks) = to_marked_text(&child.inner_html())?;
            if body.is_empty() {
                pending_title = None;
            } else {
                chapters.push(ExtractedChapter {
                    title: pending_title.take(),
                    body,
                    marks,
                });
            }
        }
    }

    // Single-chapter fallback.
    if !found_body {
        let (body, marks) = to_marked_text(&chapters_el.inner_html())?;
        if !body.is_empty() {
            chapters.push(ExtractedChapter {
                title: None,
                body,
                marks,
            });
        }
    }

    Ok(ExtractedBook {
        title,
        author,
        chapters,
        tags: fandoms(&doc)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(preface: &str, extra: &str) -> String {
        format!(
            r#"<html><body><div id="preface"><div class="meta"><h1>T</h1>{preface}</div></div>
<div id="chapters"><p>x</p></div>{extra}</body></html>"#
        )
    }

    #[test]
    fn joins_every_byline_author() {
        let html = doc(
            r#"<div class="byline">by <a rel="author" href="a">A</a>, <a rel="author" href="b">B</a></div>"#,
            "",
        );
        assert_eq!(parse(&html).unwrap().author, "A, B");
    }

    #[test]
    fn anonymous_byline_falls_back_to_its_text() {
        let html = doc(r#"<div class="byline">by Anonymous</div>"#, "");
        assert_eq!(parse(&html).unwrap().author, "Anonymous");
    }

    #[test]
    fn author_links_outside_the_byline_are_ignored() {
        let html = doc(
            r#"<div class="byline">by <a rel="author" href="a">A</a></div>"#,
            r#"<div id="afterword"><a rel="author" href="z">Z</a></div>"#,
        );
        assert_eq!(parse(&html).unwrap().author, "A");
    }
}
