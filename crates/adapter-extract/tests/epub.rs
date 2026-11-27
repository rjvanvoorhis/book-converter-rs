//! Builds a minimal, real EPUB3 book (as an unzipped directory — `rbook`
//! supports opening either form) at test time, so there's no binary
//! fixture to vendor, and exercises `FileBookExtractor` through its real
//! public contract rather than reaching into private modules.

use std::path::Path;

use adapter_extract::FileBookExtractor;
use app::ports::extraction::{BookExtractor, ExtractionSource};
use tokio::fs;

async fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).await.unwrap();
    }
    fs::write(path, contents).await.unwrap();
}

/// Writes a minimal two-chapter EPUB3 book to `dir`: one metadata/manifest/
/// spine package document, a nav document (for chapter titles), and two
/// chapter XHTML files — one with two paragraphs, to prove paragraph
/// boundaries survive HTML stripping as blank-line-separated text.
async fn write_sample_book(dir: &Path) {
    write(
        &dir.join("META-INF/container.xml"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
    <rootfiles>
        <rootfile full-path="EPUB/package.opf" media-type="application/oebps-package+xml"/>
    </rootfiles>
</container>"#,
    )
    .await;

    write(
        &dir.join("EPUB/package.opf"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" unique-identifier="uid" version="3.0">
    <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
        <dc:identifier id="uid">urn:test:sample-book</dc:identifier>
        <dc:title>Test Book</dc:title>
        <dc:creator>Test Author</dc:creator>
        <dc:language>en</dc:language>
        <meta property="dcterms:modified">2026-01-01T00:00:00Z</meta>
    </metadata>
    <manifest>
        <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
        <item id="chapter1" href="chapter1.xhtml" media-type="application/xhtml+xml"/>
        <item id="chapter2" href="chapter2.xhtml" media-type="application/xhtml+xml"/>
    </manifest>
    <spine>
        <itemref idref="chapter1"/>
        <itemref idref="chapter2"/>
    </spine>
</package>"#,
    )
    .await;

    write(
        &dir.join("EPUB/nav.xhtml"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>Table of Contents</title></head>
<body>
<nav epub:type="toc">
    <ol>
        <li><a href="chapter1.xhtml">Chapter One</a></li>
        <li><a href="chapter2.xhtml">Chapter Two</a></li>
    </ol>
</nav>
</body>
</html>"#,
    )
    .await;

    write(
        &dir.join("EPUB/chapter1.xhtml"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>Chapter One</title></head>
<body>
<p>It was a dark and stormy night.</p>
<p>The rain fell in <em>torrents</em>.</p>
</body>
</html>"#,
    )
    .await;

    write(
        &dir.join("EPUB/chapter2.xhtml"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>Chapter Two</title></head>
<body>
<p>The end.</p>
</body>
</html>"#,
    )
    .await;
}

#[tokio::test]
async fn extracts_title_author_and_chapters_in_spine_order() {
    let dir = tempfile::tempdir().unwrap();
    write_sample_book(dir.path()).await;

    let source = ExtractionSource::Epub(dir.path().to_str().unwrap().to_owned());
    let book = FileBookExtractor.extract(&source).await.unwrap();

    assert_eq!(book.title, "Test Book");
    assert_eq!(book.author, "Test Author");
    assert_eq!(book.chapters.len(), 2);

    assert_eq!(book.chapters[0].title.as_deref(), Some("Chapter One"));
    assert_eq!(
        book.chapters[0].body,
        "It was a dark and stormy night.\n\nThe rain fell in torrents."
    );
    assert!(!book.chapters[0].body.contains('*'));
    let marks = &book.chapters[0].marks;
    assert_eq!(marks.len(), 1);
    assert_eq!(&book.chapters[0].body[marks[0].range.clone()], "torrents");

    assert_eq!(book.chapters[1].title.as_deref(), Some("Chapter Two"));
    assert_eq!(book.chapters[1].body, "The end.");
}

#[tokio::test]
async fn rejects_a_missing_epub_path() {
    let source = ExtractionSource::Epub("/no/such/path.epub".to_owned());
    let err = FileBookExtractor.extract(&source).await.unwrap_err();
    assert!(!err.to_string().is_empty());
}
