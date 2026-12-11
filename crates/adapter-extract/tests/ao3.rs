//! Integration tests for AO3 HTML extraction, through `FileBookExtractor`.

use adapter_extract::FileBookExtractor;
use app::ports::extraction::{BookExtractor, ExtractedBook, ExtractedChapter, ExtractionSource};
use domain::markup::TextStyle;

const WORK: &str = r##"<html><body>
<div id="preface">
  <h2 class="toc-heading">Preface</h2>
  <p class="message"><b>The Work</b><br />Posted originally on the <a href="x">Archive of Our Own</a></p>
  <div class="meta">
    <dl class="tags">
      <dt>Rating:</dt><dd><a href="r">RATINGWORD</a></dd>
      <dt>Fandom:</dt>
      <dd><a href="f1">First Fandom - Some Author</a>, <a href="f2">Second
        Fandom (TV)</a></dd>
      <dt>Additional Tags:</dt><dd><a href="t">TAGWORD</a></dd>
    </dl>
    <h1>The Work</h1>
    <div class="byline">by <a rel="author" href="w">Writer</a></div>
    <p>Summary</p>
    <blockquote class="userstuff"><p>A <em>short</em> summary.</p></blockquote>
    <p>Notes</p>
    <blockquote class="userstuff"><p>WORKNOTE</p></blockquote>
  </div>
</div>
<div id="chapters" class="userstuff">
  <div class="meta group">
    <h2 class="heading">Chapter 1</h2>
    <p>Chapter Notes</p>
    <blockquote class="userstuff"><p>CHAPNOTE</p></blockquote>
    <div class="endnote-link">See the end of the chapter for <a href="#endnotes1">notes</a></div>
  </div>
  <!--chapter content-->
  <div class="userstuff"><p>First <em>words</em> here.</p><p>Second paragraph.</p></div>
  <!--/chapter content-->
  <div class="meta" id="endnotes1"><p>Chapter End Notes</p><blockquote class="userstuff"><p>ENDNOTE</p></blockquote></div>
  <div class="meta group">
    <h2 class="heading">
      Chapter 2: The Middle
  </h2>
  </div>
  <div class="userstuff"><p>More text.</p></div>
  <div class="meta group"><h2 class="heading">Chapter 3</h2></div>
  <div class="userstuff"><p><img src="art.png" /></p></div>
</div>
<div id="afterword"><h2 class="toc-heading">Afterword</h2><p>AFTERWORD</p></div>
</body></html>"##;

async fn extract(html: &str) -> Result<ExtractedBook, String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("work.html");
    std::fs::write(&path, html).unwrap();
    FileBookExtractor
        .extract(&ExtractionSource::Ao3(path.to_string_lossy().into_owned()))
        .await
        .map_err(|e| e.to_string())
}

fn italics(chapter: &ExtractedChapter) -> Vec<String> {
    chapter
        .marks
        .iter()
        .filter(|m| m.style == TextStyle::Italic)
        .map(|m| chapter.body[m.range.clone()].to_owned())
        .collect()
}

#[tokio::test]
async fn extracts_title_author_summary_and_chapters() {
    let book = extract(WORK).await.unwrap();
    assert_eq!(book.title, "The Work");
    assert_eq!(book.author, "Writer");
    // Only the fandoms are kept from the tag list.
    assert_eq!(
        book.tags,
        ["First Fandom - Some Author", "Second Fandom (TV)"]
    );

    let titles: Vec<_> = book.chapters.iter().map(|c| c.title.as_deref()).collect();
    assert_eq!(
        titles,
        [
            Some("Summary"),
            Some("Chapter 1"),
            Some("Chapter 2: The Middle")
        ]
    );

    assert_eq!(italics(&book.chapters[0]), ["short"]);
    let one = &book.chapters[1];
    assert_eq!(one.body, "First words here.\n\nSecond paragraph.");
    assert_eq!(italics(one), ["words"]);

    for chapter in &book.chapters {
        for bad in [
            "TAGWORD",
            "WORKNOTE",
            "CHAPNOTE",
            "ENDNOTE",
            "AFTERWORD",
            "Chapter Notes",
            "See the end",
            "Archive of Our Own",
        ] {
            assert!(!chapter.body.contains(bad), "{bad} in {:?}", chapter.body);
        }
    }
}

#[tokio::test]
async fn single_chapter_work_without_headings() {
    let book = extract(
        r#"<html><body><div id="preface"><div class="meta"><h1>Solo</h1></div></div>
<div id="chapters"><p>Only chapter.</p></div></body></html>"#,
    )
    .await
    .unwrap();
    assert_eq!(book.chapters.len(), 1);
    assert_eq!(book.chapters[0].title, None);
    assert_eq!(book.chapters[0].body, "Only chapter.");
    assert!(book.tags.is_empty());
}

#[tokio::test]
async fn rejects_html_without_chapters() {
    assert!(
        extract("<html><body><p>Hi</p></body></html>")
            .await
            .is_err()
    );
}
