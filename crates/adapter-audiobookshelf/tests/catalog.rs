//! Integration tests for `AudiobookshelfLibrary`'s `LibraryCatalog` half,
//! against a `wiremock` stand-in for the Audiobookshelf server. The response
//! bodies follow the server's minified library-item JSON.

use adapter_audiobookshelf::AudiobookshelfLibrary;
use app::ports::library::{LibraryCatalog, LibraryEbook};
use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path, query_param},
};

fn catalog(server: &MockServer) -> AudiobookshelfLibrary {
    AudiobookshelfLibrary::new(
        reqwest::Client::new(),
        server.uri(),
        "lib-1",
        "tok",
        "unused-library-dir",
    )
}

fn item(id: &str, title: &str, author: &str, media: &Value) -> Value {
    let mut media = media.clone();
    media["metadata"] = json!({ "title": title, "authorName": author, "seriesName": "" });
    json!({ "id": id, "mediaType": "book", "media": media })
}

async fn mount_items(server: &MockServer, results: Value) {
    Mock::given(method("GET"))
        .and(path("/api/libraries/lib-1/items"))
        .and(query_param("limit", "0"))
        .and(header("authorization", "Bearer tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": results,
            "total": 0,
            "limit": 0,
            "page": 0,
        })))
        .mount(server)
        .await;
}

#[tokio::test]
async fn lists_only_epubs_with_no_audio_sorted_by_author_then_title() {
    let server = MockServer::start().await;
    let epub_only = json!({ "numAudioFiles": 0, "numTracks": 0, "ebookFormat": "epub" });
    let mut with_series = item("e3", "Second Dawn", "amy Roe", &epub_only);
    with_series["media"]["metadata"]["seriesName"] = json!("The Saga #2");
    mount_items(
        &server,
        json!([
            item("e1", "Zebra", "Jane Doe", &epub_only),
            item("e2", "Apple", "Jane Doe", &json!({ "ebookFormat": "EPUB" })),
            with_series,
            item(
                "a1",
                "Has Audio",
                "Jane Doe",
                &json!({ "numAudioFiles": 3, "numTracks": 3, "ebookFormat": "epub" })
            ),
            item(
                "a2",
                "Audio Only",
                "Jane Doe",
                &json!({ "numAudioFiles": 1, "numTracks": 1 })
            ),
            item(
                "p1",
                "A Pdf",
                "Jane Doe",
                &json!({ "numAudioFiles": 0, "ebookFormat": "pdf" })
            ),
            { "id": "pod", "mediaType": "podcast" },
        ]),
    )
    .await;

    let ebooks = catalog(&server).ebooks_without_audio().await.unwrap();

    let ebook = |id: &str, title: &str, author: &str, series: Option<&str>| LibraryEbook {
        id: id.to_owned(),
        title: title.to_owned(),
        author: author.to_owned(),
        series: series.map(str::to_owned),
    };
    assert_eq!(
        ebooks,
        vec![
            ebook("e3", "Second Dawn", "amy Roe", Some("The Saga #2")),
            ebook("e2", "Apple", "Jane Doe", None),
            ebook("e1", "Zebra", "Jane Doe", None),
        ]
    );
}

#[tokio::test]
async fn a_refused_listing_is_an_error_naming_the_status() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/libraries/lib-1/items"))
        .respond_with(ResponseTemplate::new(401).set_body_string("Unauthorized"))
        .mount(&server)
        .await;

    let error = catalog(&server)
        .ebooks_without_audio()
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains("401"), "{error}");
}

#[tokio::test]
async fn fetch_writes_the_ebook_and_leaves_no_part_file() {
    let server = MockServer::start().await;
    let bytes: Vec<u8> = (0..200_000).map(|i: u32| (i % 251) as u8).collect();
    Mock::given(method("GET"))
        .and(path("/api/items/e1/ebook"))
        .and(header("authorization", "Bearer tok"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.clone()))
        .mount(&server)
        .await;
    let temp = tempfile::tempdir().unwrap();
    let dest = temp.path().join("new-dir").join("book.epub");

    catalog(&server)
        .fetch_ebook("e1", dest.to_str().unwrap())
        .await
        .unwrap();

    assert_eq!(std::fs::read(&dest).unwrap(), bytes);
    let names: Vec<_> = std::fs::read_dir(dest.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["book.epub"]);
}

#[tokio::test]
async fn fetching_an_item_with_no_ebook_fails_and_writes_nothing() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/items/e1/ebook"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let temp = tempfile::tempdir().unwrap();
    let dest = temp.path().join("book.epub");

    let error = catalog(&server)
        .fetch_ebook("e1", dest.to_str().unwrap())
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains("e1") && error.contains("404"), "{error}");
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn an_id_that_is_not_a_plain_token_is_refused_without_a_request() {
    let server = MockServer::start().await;
    let temp = tempfile::tempdir().unwrap();
    let dest = temp.path().join("book.epub");

    for bad in ["", "../users", "a/b", "a?b=c"] {
        let result = catalog(&server)
            .fetch_ebook(bad, dest.to_str().unwrap())
            .await;
        assert!(result.is_err(), "{bad:?} was accepted");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}
