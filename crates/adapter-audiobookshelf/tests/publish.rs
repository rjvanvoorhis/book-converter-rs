//! Integration tests for `AudiobookshelfLibrary` against a temp library
//! folder and a `wiremock` stand-in for the Audiobookshelf server.

use std::{
    num::NonZeroU32,
    path::{Path, PathBuf},
    time::Duration,
};

use adapter_audiobookshelf::AudiobookshelfLibrary;
use app::ports::library::LibraryPublisher;
use domain::publication::{Placement, ShelfLocation, ShelfSeries};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path},
};

struct Fixture {
    _temp: tempfile::TempDir,
    source: PathBuf,
    library: PathBuf,
    server: MockServer,
}

async fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let local = temp.path().join("local");
    std::fs::create_dir_all(&local).unwrap();
    let source = local.join("book.m4b");
    let bytes: Vec<u8> = (0..64 * 1024).map(|i: u32| (i % 251) as u8).collect();
    std::fs::write(&source, bytes).unwrap();
    let library = temp.path().join("library");
    std::fs::create_dir_all(&library).unwrap();
    Fixture {
        _temp: temp,
        source,
        library,
        server: MockServer::start().await,
    }
}

async fn mount_scan(server: &MockServer, status: u16, expect: u64) {
    Mock::given(method("POST"))
        .and(path("/api/libraries/lib-1/scan"))
        .and(header("authorization", "Bearer tok"))
        .respond_with(ResponseTemplate::new(status).set_body_string("OK"))
        .expect(expect)
        .mount(server)
        .await;
}

fn publisher(f: &Fixture) -> AudiobookshelfLibrary {
    AudiobookshelfLibrary::new(
        reqwest::Client::new(),
        f.server.uri(),
        "lib-1",
        "tok",
        &f.library,
    )
    .with_scan_wait(Duration::from_secs(2))
    .with_scan_poll(Duration::from_millis(20))
}

fn items_body(rel_paths: &[&str], audio_files: u64, missing: bool) -> serde_json::Value {
    let results: Vec<_> = rel_paths
        .iter()
        .enumerate()
        .map(|(i, rel)| {
            serde_json::json!({
                "id": format!("li-{i}"),
                "relPath": rel,
                "isFile": false,
                "isMissing": missing,
                "media": { "numAudioFiles": audio_files, "numTracks": audio_files },
            })
        })
        .collect();
    serde_json::json!({ "results": results })
}

/// Answers `GET /api/libraries/lib-1/items` listing an item with audio at
/// each of `rel_paths`.
async fn mount_items(server: &MockServer, rel_paths: &[&str]) {
    Mock::given(method("GET"))
        .and(path("/api/libraries/lib-1/items"))
        .and(header("authorization", "Bearer tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(items_body(rel_paths, 1, false)))
        .mount(server)
        .await;
}

const ORDERED_DIR: &str = "Jane Doe/The Saga/Vol 2 - First Light";
const PLAIN_DIR: &str = "Jane Doe/First Light";

fn ordered() -> Placement {
    Placement::New(
        ShelfLocation::new(
            "Jane Doe",
            "First Light",
            Some(ShelfSeries::new("The Saga", NonZeroU32::new(2)).unwrap()),
        )
        .unwrap(),
    )
}

fn no_series() -> Placement {
    Placement::New(ShelfLocation::new("Jane Doe", "First Light", None).unwrap())
}

fn existing(work: &str) -> Placement {
    Placement::Existing {
        work: work.to_owned(),
        title: "First Light".to_owned(),
    }
}

/// Answers `GET /api/items/{work}` as the server describes a library item.
async fn mount_item(server: &MockServer, work: &str, body: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path(format!("/api/items/{work}")))
        .and(header("authorization", "Bearer tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

fn no_part_files(dir: &Path) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let p = entry.unwrap().path();
        if p.is_dir() {
            no_part_files(&p);
        } else {
            assert_ne!(
                p.extension().and_then(|e| e.to_str()),
                Some("part"),
                "leftover {}",
                p.display()
            );
        }
    }
}

#[tokio::test]
async fn publishes_into_an_ordered_series_folder() {
    let f = fixture().await;
    mount_items(&f.server, &[ORDERED_DIR]).await;
    mount_scan(&f.server, 200, 1).await;

    let handle = publisher(&f)
        .upload(f.source.to_str().unwrap(), &ordered())
        .await
        .unwrap();

    let expected = std::path::absolute(&f.library)
        .unwrap()
        .join("Jane Doe")
        .join("The Saga")
        .join("Vol 2 - First Light")
        .join("First Light.m4b");
    assert_eq!(Path::new(&handle), expected);
    assert_eq!(
        std::fs::read(&expected).unwrap(),
        std::fs::read(&f.source).unwrap()
    );
    assert!(f.source.exists());
    no_part_files(&f.library);
}

#[tokio::test]
async fn publishes_without_a_series() {
    let f = fixture().await;
    mount_items(&f.server, &[PLAIN_DIR]).await;
    mount_scan(&f.server, 200, 1).await;

    publisher(&f)
        .upload(f.source.to_str().unwrap(), &no_series())
        .await
        .unwrap();

    assert!(
        f.library
            .join("Jane Doe")
            .join("First Light")
            .join("First Light.m4b")
            .is_file()
    );
}

#[tokio::test]
async fn republishing_the_library_copy_only_rescans() {
    let f = fixture().await;
    mount_items(&f.server, &[ORDERED_DIR]).await;
    mount_scan(&f.server, 200, 2).await;
    let lib = publisher(&f);

    let first = lib
        .upload(f.source.to_str().unwrap(), &ordered())
        .await
        .unwrap();
    let second = lib.upload(&first, &ordered()).await.unwrap();

    assert_eq!(first, second);
    assert_eq!(
        std::fs::read(&second).unwrap(),
        std::fs::read(&f.source).unwrap()
    );
    no_part_files(&f.library);
}

#[tokio::test]
async fn a_rejected_scan_fails_but_the_file_is_already_in_place() {
    let f = fixture().await;
    mount_scan(&f.server, 403, 1).await;

    let err = publisher(&f)
        .upload(f.source.to_str().unwrap(), &no_series())
        .await
        .unwrap_err();

    assert!(err.to_string().contains("403"), "{err}");
    assert!(
        f.library
            .join("Jane Doe")
            .join("First Light")
            .join("First Light.m4b")
            .is_file()
    );
}

#[tokio::test]
async fn a_missing_source_fails_without_scanning() {
    let f = fixture().await;
    mount_scan(&f.server, 200, 0).await;
    let missing = f.source.with_file_name("nope.m4b");

    let result = publisher(&f)
        .upload(missing.to_str().unwrap(), &no_series())
        .await;

    assert!(result.is_err());
}

#[tokio::test]
async fn discard_deletes_and_tolerates_missing() {
    let f = fixture().await;
    let lib = publisher(&f);

    lib.discard(f.source.to_str().unwrap()).await.unwrap();
    assert!(!f.source.exists());

    lib.discard(f.source.to_str().unwrap()).await.unwrap();
}

#[tokio::test]
async fn download_returns_the_library_path_without_copying() {
    let f = fixture().await;
    mount_items(&f.server, &[PLAIN_DIR]).await;
    mount_scan(&f.server, 200, 1).await;
    let lib = publisher(&f);
    let handle = lib
        .upload(f.source.to_str().unwrap(), &no_series())
        .await
        .unwrap();

    let readable = lib.download(&handle).await.unwrap();

    assert_eq!(readable, handle);
    assert_eq!(
        std::fs::read(&readable).unwrap(),
        std::fs::read(&f.source).unwrap()
    );
    no_part_files(&f.library);
}

#[tokio::test]
async fn download_of_a_missing_copy_fails() {
    let f = fixture().await;
    let missing = f.library.join("nope.m4b");

    let result = publisher(&f).download(missing.to_str().unwrap()).await;

    assert!(result.is_err());
}

#[tokio::test]
async fn retrieve_copies_the_library_copy_home() {
    let f = fixture().await;
    mount_items(&f.server, &[PLAIN_DIR]).await;
    mount_scan(&f.server, 200, 1).await;
    let lib = publisher(&f);
    let handle = lib
        .upload(f.source.to_str().unwrap(), &no_series())
        .await
        .unwrap();
    let back = f
        .library
        .parent()
        .unwrap()
        .join("back")
        .join("again")
        .join("book.m4b");

    lib.retrieve(&handle, back.to_str().unwrap()).await.unwrap();

    assert_eq!(
        std::fs::read(&back).unwrap(),
        std::fs::read(&f.source).unwrap()
    );
    assert!(Path::new(&handle).is_file());
    no_part_files(&f.library);
    no_part_files(&f.library.parent().unwrap().join("back"));
}

#[tokio::test]
async fn retrieve_of_a_missing_copy_fails() {
    let f = fixture().await;
    let missing = f.library.join("nope.m4b");
    let back = f.library.parent().unwrap().join("back.m4b");

    let result = publisher(&f)
        .retrieve(missing.to_str().unwrap(), back.to_str().unwrap())
        .await;

    assert!(result.is_err());
    assert!(!back.exists());
}

#[tokio::test]
async fn remove_deletes_the_copy_and_its_empty_folder() {
    let f = fixture().await;
    mount_items(&f.server, &[PLAIN_DIR]).await;
    mount_scan(&f.server, 200, 1).await;
    let lib = publisher(&f);
    let handle = lib
        .upload(f.source.to_str().unwrap(), &no_series())
        .await
        .unwrap();
    let book_dir = Path::new(&handle).parent().unwrap().to_owned();

    lib.remove(&handle).await.unwrap();

    assert!(!Path::new(&handle).exists());
    assert!(!book_dir.exists());
    lib.remove(&handle).await.unwrap();
}

#[tokio::test]
async fn remove_leaves_a_folder_that_holds_something_else() {
    let f = fixture().await;
    mount_items(&f.server, &[PLAIN_DIR]).await;
    mount_scan(&f.server, 200, 1).await;
    let lib = publisher(&f);
    let handle = lib
        .upload(f.source.to_str().unwrap(), &no_series())
        .await
        .unwrap();
    let book_dir = Path::new(&handle).parent().unwrap().to_owned();
    std::fs::write(book_dir.join("cover.jpg"), b"jpg").unwrap();

    lib.remove(&handle).await.unwrap();

    assert!(!Path::new(&handle).exists());
    assert!(book_dir.join("cover.jpg").is_file());
}

#[tokio::test]
async fn remove_refuses_a_path_outside_the_library() {
    let f = fixture().await;

    let result = publisher(&f).remove(f.source.to_str().unwrap()).await;

    assert!(result.is_err());
    assert!(f.source.exists());
}

#[tokio::test]
async fn an_existing_work_gets_the_audio_beside_its_ebook() {
    let f = fixture().await;
    mount_scan(&f.server, 200, 1).await;
    mount_items(&f.server, &["Some Shelf/first-light (epub)"]).await;
    // The ebook sits in a folder that follows no layout of ours.
    let folder = f.library.join("Some Shelf").join("first-light (epub)");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("book.epub"), b"epub").unwrap();
    mount_item(
        &f.server,
        "item-1",
        serde_json::json!({ "id": "item-1", "relPath": "Some Shelf/first-light (epub)", "isFile": false }),
    )
    .await;

    let handle = publisher(&f)
        .upload(f.source.to_str().unwrap(), &existing("item-1"))
        .await
        .unwrap();

    let expected = std::path::absolute(&folder)
        .unwrap()
        .join("First Light.m4b");
    assert_eq!(Path::new(&handle), expected);
    assert_eq!(
        std::fs::read(&expected).unwrap(),
        std::fs::read(&f.source).unwrap()
    );
    assert!(folder.join("book.epub").exists());
    // Nothing was filed under the author/title layout.
    assert!(!f.library.join("Jane Doe").exists());
    no_part_files(&f.library);
}

/// Every way an existing work can't take the audio fails without copying
/// anything, scanning, or falling back to the author/title layout.
async fn assert_refused(f: &Fixture, work: &str, expect: &str) {
    mount_scan(&f.server, 200, 0).await;
    let error = publisher(f)
        .upload(f.source.to_str().unwrap(), &existing(work))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains(expect), "{error}");
    assert_eq!(std::fs::read_dir(&f.library).unwrap().count(), 0);
}

#[tokio::test]
async fn a_work_that_is_gone_is_refused() {
    let f = fixture().await;
    Mock::given(method("GET"))
        .and(path("/api/items/item-1"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&f.server)
        .await;
    assert_refused(&f, "item-1", "no longer in Audiobookshelf").await;
}

#[tokio::test]
async fn a_work_that_is_one_loose_file_is_refused() {
    let f = fixture().await;
    mount_item(
        &f.server,
        "item-1",
        serde_json::json!({ "relPath": "book.epub", "isFile": true }),
    )
    .await;
    assert_refused(&f, "item-1", "single file").await;
}

#[tokio::test]
async fn a_work_whose_folder_is_not_under_the_library_folder_is_refused() {
    let f = fixture().await;
    mount_item(
        &f.server,
        "item-1",
        serde_json::json!({ "relPath": "Not/Mounted Here", "isFile": false }),
    )
    .await;
    assert_refused(&f, "item-1", "not a folder under").await;
}

#[tokio::test]
async fn a_work_path_that_climbs_out_of_the_library_is_refused() {
    let f = fixture().await;
    mount_item(
        &f.server,
        "item-1",
        serde_json::json!({ "relPath": "..", "isFile": false }),
    )
    .await;
    assert_refused(&f, "item-1", "not a folder under").await;
}

/// The handle an upload of `no_series()` returns: a path under the library
/// folder, built without involving the server.
fn plain_handle(f: &Fixture) -> String {
    std::path::absolute(&f.library)
        .unwrap()
        .join("Jane Doe")
        .join("First Light")
        .join("First Light.m4b")
        .to_string_lossy()
        .into_owned()
}

async fn mount_list(server: &MockServer, status: u16, body: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path("/api/libraries/lib-1/items"))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(server)
        .await;
}

#[tokio::test]
async fn present_confirms_audio_the_server_lists() {
    let f = fixture().await;
    mount_items(&f.server, &[PLAIN_DIR]).await;

    let answers = publisher(&f).present(&[plain_handle(&f)]).await.unwrap();

    assert_eq!(answers, [true]);
}

#[tokio::test]
async fn present_denies_a_folder_with_no_audio() {
    let f = fixture().await;
    mount_list(&f.server, 200, items_body(&[PLAIN_DIR], 0, false)).await;

    let answers = publisher(&f).present(&[plain_handle(&f)]).await.unwrap();

    assert_eq!(answers, [false]);
}

#[tokio::test]
async fn present_denies_a_missing_item() {
    let f = fixture().await;
    mount_list(&f.server, 200, items_body(&[PLAIN_DIR], 1, true)).await;

    let answers = publisher(&f).present(&[plain_handle(&f)]).await.unwrap();

    assert_eq!(answers, [false]);
}

#[tokio::test]
async fn present_denies_a_handle_outside_the_library() {
    let f = fixture().await;
    mount_items(&f.server, &[PLAIN_DIR]).await;

    let answers = publisher(&f)
        .present(&[f.source.to_str().unwrap().to_owned()])
        .await
        .unwrap();

    assert_eq!(answers, [false]);
    let requests = f.server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
}

#[tokio::test]
async fn present_fails_when_the_server_refuses() {
    let f = fixture().await;
    mount_list(&f.server, 401, serde_json::json!({})).await;

    let result = publisher(&f).present(&[plain_handle(&f)]).await;

    assert!(result.is_err());
}

#[tokio::test]
async fn upload_waits_for_the_scan() {
    let f = fixture().await;
    mount_scan(&f.server, 200, 1).await;
    Mock::given(method("GET"))
        .and(path("/api/libraries/lib-1/items"))
        .respond_with(ResponseTemplate::new(200).set_body_json(items_body(&[], 1, false)))
        .up_to_n_times(2)
        .mount(&f.server)
        .await;
    mount_items(&f.server, &[PLAIN_DIR]).await;

    let handle = publisher(&f)
        .upload(f.source.to_str().unwrap(), &no_series())
        .await
        .unwrap();

    assert!(Path::new(&handle).is_file());
    let lists = f
        .server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.method.as_str() == "GET")
        .count();
    assert_eq!(lists, 3);
}

#[tokio::test]
async fn upload_fails_when_the_scan_never_shows_the_audio() {
    let f = fixture().await;
    mount_scan(&f.server, 200, 1).await;
    mount_list(&f.server, 200, items_body(&[], 1, false)).await;

    let err = publisher(&f)
        .with_scan_wait(Duration::from_millis(200))
        .upload(f.source.to_str().unwrap(), &no_series())
        .await
        .unwrap_err();

    assert!(err.to_string().contains("did not list audio"), "{err}");
    assert!(
        f.library
            .join("Jane Doe")
            .join("First Light")
            .join("First Light.m4b")
            .is_file()
    );
}

fn abs_in_library(f: &Fixture, rel: &str) -> String {
    std::path::absolute(&f.library)
        .unwrap()
        .join(rel)
        .to_string_lossy()
        .into_owned()
}

/// Answers the item list with one item at `rel_path`.
async fn mount_one_item(server: &MockServer, rel_path: &str, missing: bool, expect: u64) {
    let body = serde_json::json!({ "results": [{
        "id": "li-old",
        "relPath": rel_path,
        "isFile": false,
        "isMissing": missing,
        "media": { "numAudioFiles": 0, "numTracks": 0 },
    }] });
    Mock::given(method("GET"))
        .and(path("/api/libraries/lib-1/items"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .expect(expect)
        .mount(server)
        .await;
}

async fn mount_delete(server: &MockServer, expect: u64) {
    Mock::given(method("DELETE"))
        .and(path("/api/items/li-old"))
        .and(header("authorization", "Bearer tok"))
        .and(wiremock::matchers::query_param_is_missing("hard"))
        .respond_with(ResponseTemplate::new(200))
        .expect(expect)
        .mount(server)
        .await;
}

#[tokio::test]
async fn moved_drops_the_missing_item_left_behind() {
    let f = fixture().await;
    mount_one_item(&f.server, "A/Old", true, 1).await;
    mount_delete(&f.server, 1).await;

    publisher(&f)
        .moved(
            &abs_in_library(&f, "A/Old/X.m4b"),
            &abs_in_library(&f, "A/New/X.m4b"),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn moved_in_place_asks_nothing() {
    let f = fixture().await;
    mount_one_item(&f.server, "A/Old", true, 0).await;
    mount_delete(&f.server, 0).await;

    publisher(&f)
        .moved(
            &abs_in_library(&f, "A/Old/X.m4b"),
            &abs_in_library(&f, "A/Old/X.m4b"),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn moved_keeps_an_item_whose_folder_still_exists() {
    let f = fixture().await;
    std::fs::create_dir_all(f.library.join("A/Old")).unwrap();
    std::fs::write(f.library.join("A/Old/X.epub"), b"epub").unwrap();
    mount_one_item(&f.server, "A/Old", true, 0).await;
    mount_delete(&f.server, 0).await;

    publisher(&f)
        .moved(
            &abs_in_library(&f, "A/Old/X.m4b"),
            &abs_in_library(&f, "A/New/X.m4b"),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn moved_keeps_an_item_the_library_does_not_report_missing() {
    let f = fixture().await;
    mount_one_item(&f.server, "A/Old", false, 1).await;
    mount_delete(&f.server, 0).await;

    publisher(&f)
        .moved(
            &abs_in_library(&f, "A/Old/X.m4b"),
            &abs_in_library(&f, "A/New/X.m4b"),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn moved_outside_the_library_is_a_no_op() {
    let f = fixture().await;
    mount_one_item(&f.server, "A/Old", true, 0).await;
    mount_delete(&f.server, 0).await;

    publisher(&f)
        .moved("/elsewhere/A/Old/X.m4b", &abs_in_library(&f, "A/New/X.m4b"))
        .await
        .unwrap();
}
