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

/// Front and back matter as a retail publisher marks it up: the copyright
/// page and the catalog ad are dropped; the foreword (front matter missing
/// from the toc) and the acknowledgments (back matter in the toc) are kept.
/// The cover is an image and nothing else, so it has no text at all.
async fn write_matter_pages(dir: &Path) {
    write(
        &dir.join("EPUB/cover.xhtml"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>Cover</title></head>
<body>
<div style="display:none;"><a id="anchor"/></div>
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 600 906"><image alt="Test Book" xlink:href="cover.jpg"/></svg>
<figure><img alt="Images" src="cover.jpg"/><figcaption/></figure>
</body>
</html>"#,
    )
    .await;

    for (file, body_type, section_type, text) in [
        (
            "copy",
            "frontmatter",
            "copyright-page",
            "Copyright 2026 by Test Author.",
        ),
        (
            "foreword",
            "frontmatter",
            "frontmatter",
            "A word before we begin.",
        ),
        (
            "ack",
            "backmatter",
            "acknowledgments",
            "Thanks to everyone.",
        ),
        (
            "ad",
            "backmatter",
            "backmatter",
            "Loved the book? Check out our catalog!",
        ),
    ] {
        write(
            &dir.join(format!("EPUB/{file}.xhtml")),
            &format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>Test Book</title></head>
<body epub:type="{body_type}">
<section epub:type="{section_type}"><p>{text}</p></section>
</body>
</html>"#
            ),
        )
        .await;
    }
}

/// Writes a minimal two-chapter EPUB3 book to `dir`: one metadata/manifest/
/// spine package document, a nav document (for chapter titles), and two
/// chapter XHTML files — one with two paragraphs, to prove paragraph
/// boundaries survive HTML stripping as blank-line-separated text. The spine
/// opens with an image-only cover page, and chapter two has a decorative
/// image whose alt text is a publisher's placeholder, as real retail epubs do.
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
        <item id="cover" href="cover.xhtml" media-type="application/xhtml+xml"/>
        <item id="cover-image" href="cover.jpg" media-type="image/jpeg"/>
        <item id="copy" href="copy.xhtml" media-type="application/xhtml+xml"/>
        <item id="foreword" href="foreword.xhtml" media-type="application/xhtml+xml"/>
        <item id="ack" href="ack.xhtml" media-type="application/xhtml+xml"/>
        <item id="ad" href="ad.xhtml" media-type="application/xhtml+xml"/>
        <item id="chapter1" href="chapter1.xhtml" media-type="application/xhtml+xml"/>
        <item id="chapter2" href="chapter2.xhtml" media-type="application/xhtml+xml"/>
    </manifest>
    <spine>
        <itemref idref="cover" linear="yes"/>
        <itemref idref="copy"/>
        <itemref idref="foreword"/>
        <itemref idref="chapter1"/>
        <itemref idref="chapter2"/>
        <itemref idref="ack"/>
        <itemref idref="ad"/>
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
        <li><a href="cover.xhtml">Cover</a></li>
        <li><a href="copy.xhtml">Copyright Page</a></li>
        <li><a href="chapter1.xhtml">Chapter One</a></li>
        <li><a href="chapter2.xhtml">Chapter Two</a></li>
        <li><a href="ack.xhtml">Acknowledgments</a></li>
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

    write_matter_pages(dir).await;

    write(
        &dir.join("EPUB/chapter2.xhtml"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>Chapter Two</title></head>
<body>
<figure><img alt="Images" src="cover.jpg"/><figcaption/></figure>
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
    let chapter = |title: &str| {
        book.chapters
            .iter()
            .find(|c| c.title.as_deref() == Some(title))
            .unwrap()
    };

    assert_eq!(
        chapter("Chapter One").body,
        "It was a dark and stormy night.\n\nThe rain fell in torrents."
    );
    assert!(!chapter("Chapter One").body.contains('*'));
    let marks = &chapter("Chapter One").marks;
    assert_eq!(marks.len(), 1);
    assert_eq!(
        &chapter("Chapter One").body[marks[0].range.clone()],
        "torrents"
    );

    assert_eq!(chapter("Chapter Two").body, "The end.");
}

#[tokio::test]
async fn skips_image_only_spine_items_and_image_alt_text() {
    let dir = tempfile::tempdir().unwrap();
    write_sample_book(dir.path()).await;

    let source = ExtractionSource::Epub(dir.path().to_str().unwrap().to_owned());
    let book = FileBookExtractor.extract(&source).await.unwrap();

    // The cover page is in the spine and the toc, but has no text: it is
    // not a chapter (an empty chapter would fail the whole book later).
    assert!(
        book.chapters
            .iter()
            .all(|c| c.title.as_deref() != Some("Cover"))
    );
    assert!(book.chapters.iter().all(|c| !c.body.contains("Images")));
}

#[tokio::test]
async fn drops_the_copyright_page_and_publisher_ads_but_keeps_other_matter() {
    let dir = tempfile::tempdir().unwrap();
    write_sample_book(dir.path()).await;

    let source = ExtractionSource::Epub(dir.path().to_str().unwrap().to_owned());
    let book = FileBookExtractor.extract(&source).await.unwrap();

    let chapters: Vec<_> = book
        .chapters
        .iter()
        .map(|c| (c.title.as_deref(), c.body.as_str()))
        .collect();
    assert_eq!(
        chapters,
        vec![
            (None, "A word before we begin."),
            (
                Some("Chapter One"),
                "It was a dark and stormy night.\n\nThe rain fell in torrents."
            ),
            (Some("Chapter Two"), "The end."),
            (Some("Acknowledgments"), "Thanks to everyone."),
        ]
    );
}

#[tokio::test]
async fn rejects_a_missing_epub_path() {
    let source = ExtractionSource::Epub("/no/such/path.epub".to_owned());
    let err = FileBookExtractor.extract(&source).await.unwrap_err();
    assert!(!err.to_string().is_empty());
}
