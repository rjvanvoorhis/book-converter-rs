use adapter_extract::FileBookExtractor;
use app::ports::extraction::{BookExtractor, ExtractionSource};
use tokio::fs;

#[tokio::test]
async fn extracts_txt_files_in_sorted_order_as_chapters() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("01-intro.txt"), "Once upon a time.")
        .await
        .unwrap();
    fs::write(dir.path().join("02-middle.txt"), "Things happened.")
        .await
        .unwrap();
    // A non-.txt file in the same folder should be ignored.
    fs::write(dir.path().join("notes.md"), "ignore me")
        .await
        .unwrap();

    let source = ExtractionSource::Folder(dir.path().to_str().unwrap().to_owned());
    let book = FileBookExtractor.extract(&source).await.unwrap();

    assert_eq!(book.author, "");
    assert_eq!(book.chapters.len(), 2);
    assert_eq!(book.chapters[0].title.as_deref(), Some("01-intro"));
    assert_eq!(book.chapters[0].body, "Once upon a time.");
    assert_eq!(book.chapters[1].title.as_deref(), Some("02-middle"));
    assert_eq!(book.chapters[1].body, "Things happened.");
}

#[tokio::test]
async fn rejects_a_missing_folder() {
    let source = ExtractionSource::Folder("/no/such/folder".to_owned());
    let err = FileBookExtractor.extract(&source).await.unwrap_err();
    assert!(!err.to_string().is_empty());
}
