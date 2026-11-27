//! Opt-in live test against the *local test* Audiobookshelf
//! (`scripts/audiobookshelf-compose.yml`). Runs only with
//! `cargo test -p adapter-audiobookshelf -- --ignored`.
//!
//! Reads these env vars, and passes (doing nothing) if a required one is
//! unset, so it is harmless on a machine without the server:
//!
//! - `TEST_AUDIOBOOKSHELF_USER`, `TEST_AUDIOBOOKSHELF_PASS` (required): an
//!   admin's login. Never printed or written anywhere.
//! - `TEST_AUDIOBOOKSHELF_LIBRARY_DIR` (required): the host folder the
//!   container mounts as `/audiobooks`.
//! - `TEST_AUDIOBOOKSHELF_URL` (optional, default `http://localhost:13378`).
//!   Refuses to run (panics) unless its host is `localhost` or `127.0.0.1`:
//!   this test must never touch a production server.

use std::{
    num::NonZeroU32,
    path::{Path, PathBuf},
    time::Duration,
};

use adapter_audiobookshelf::AudiobookshelfLibrary;
use app::ports::library::LibraryPublisher;
use domain::publication::{Placement, ShelfLocation, ShelfSeries};
use serde_json::{Value, json};

const AUTHOR: &str = "Forge Live Test";

fn host_is_local(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split('/').next().unwrap_or_default();
    let host = authority.rsplit_once(':').map_or(authority, |(h, _)| h);
    host == "localhost" || host == "127.0.0.1"
}

/// What the test has created, for cleanup.
#[derive(Default)]
struct Created {
    handle: Option<String>,
    item_ids: Vec<String>,
}

async fn get_json(client: &reqwest::Client, token: &str, url: &str) -> Result<Value, String> {
    let response = client
        .get(url)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| format!("GET {url}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("GET {url}: {}", response.status()));
    }
    response.json().await.map_err(|e| format!("GET {url}: {e}"))
}

async fn search_ids(
    client: &reqwest::Client,
    token: &str,
    base: &str,
    library: &str,
    query: &str,
) -> Result<Vec<String>, String> {
    let response = client
        .get(format!("{base}/api/libraries/{library}/search"))
        .query(&[("q", query)])
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| format!("search: {e}"))?;
    let body: Value = response.json().await.map_err(|e| format!("search: {e}"))?;
    Ok(body["book"]
        .as_array()
        .map(|hits| {
            hits.iter()
                .filter_map(|h| h["libraryItem"]["id"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default())
}

async fn delete_item(client: &reqwest::Client, token: &str, base: &str, id: &str) {
    let _ = client
        .delete(format!("{base}/api/items/{id}"))
        .bearer_auth(token)
        .send()
        .await;
}

async fn make_source(dir: &Path) -> Result<PathBuf, String> {
    let src = dir.join("src.m4b");
    let status = tokio::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=f=440:d=3:r=24000",
        ])
        .args(["-ac", "1", "-c:a", "aac", "-b:a", "48k"])
        .args([
            "-metadata",
            "title=Live Title",
            "-metadata",
            "artist=Forge Live Test",
        ])
        .args(["-f", "ipod"])
        .arg(&src)
        .status()
        .await
        .map_err(|e| format!("running ffmpeg: {e}"))?;
    if status.success() {
        Ok(src)
    } else {
        Err(format!("ffmpeg exited with {status}"))
    }
}

async fn body(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    library_id: &str,
    library_dir: &Path,
    created: &mut Created,
) -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let src = make_source(temp.path()).await?;

    let publisher = AudiobookshelfLibrary::new(
        client.clone(),
        base,
        library_id,
        token,
        library_dir.to_path_buf(),
    );
    let series = ShelfSeries::new("Live Series", NonZeroU32::new(2)).map_err(|e| e.to_string())?;
    let location = Placement::New(
        ShelfLocation::new(AUTHOR, "Live Title", Some(series)).map_err(|e| e.to_string())?,
    );
    let handle = publisher
        .upload(src.to_str().ok_or("non-utf8 temp path")?, &location)
        .await
        .map_err(|e| e.to_string())?;
    created.handle = Some(handle.clone());

    let expected_tail = Path::new(AUTHOR)
        .join("Live Series")
        .join("Vol 2 - Live Title")
        .join("Live Title.m4b");
    if !Path::new(&handle).ends_with(&expected_tail) {
        return Err(format!("unexpected handle {handle}"));
    }

    let mut hit = None;
    for _ in 0..15 {
        let body: Value = client
            .get(format!("{base}/api/libraries/{library_id}/search"))
            .query(&[("q", "Live Title")])
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        if let Some(first) = body["book"].as_array().and_then(|b| b.first()) {
            hit = Some(first["libraryItem"].clone());
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let item = hit.ok_or("ABS never indexed the published book")?;
    if let Some(id) = item["id"].as_str() {
        created.item_ids.push(id.to_owned());
    }

    let rel = item["relPath"]
        .as_str()
        .unwrap_or_default()
        .replace('\\', "/");
    if rel != "Forge Live Test/Live Series/Vol 2 - Live Title" {
        return Err(format!("unexpected relPath {rel}"));
    }
    let metadata = &item["media"]["metadata"];
    let authors: Vec<&str> = metadata["authors"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x["name"].as_str()).collect())
        .unwrap_or_default();
    if authors != [AUTHOR] {
        return Err(format!("unexpected authors {authors:?}"));
    }
    let series: Vec<(&str, &str)> = metadata["series"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| Some((x["name"].as_str()?, x["sequence"].as_str()?)))
                .collect()
        })
        .unwrap_or_default();
    if series != [("Live Series", "2")] {
        return Err(format!("unexpected series {series:?}"));
    }
    Ok(())
}

#[tokio::test]
#[ignore = "needs the local test Audiobookshelf; see docs/plans/007"]
async fn publishes_into_the_test_audiobookshelf() {
    let (Ok(user), Ok(pass), Ok(dir)) = (
        std::env::var("TEST_AUDIOBOOKSHELF_USER"),
        std::env::var("TEST_AUDIOBOOKSHELF_PASS"),
        std::env::var("TEST_AUDIOBOOKSHELF_LIBRARY_DIR"),
    ) else {
        eprintln!(
            "skipping: set TEST_AUDIOBOOKSHELF_USER, TEST_AUDIOBOOKSHELF_PASS and \
             TEST_AUDIOBOOKSHELF_LIBRARY_DIR to run"
        );
        return;
    };
    let base = std::env::var("TEST_AUDIOBOOKSHELF_URL")
        .unwrap_or_else(|_| "http://localhost:13378".to_owned());
    assert!(
        host_is_local(&base),
        "refusing to run against a non-local Audiobookshelf: {base}"
    );
    let base = base.trim_end_matches('/').to_owned();
    let library_dir = PathBuf::from(dir);
    let client = reqwest::Client::new();

    // Login; the access token works as the bearer token for the scan.
    let login: Value = client
        .post(format!("{base}/login"))
        .json(&json!({"username": user, "password": pass}))
        .send()
        .await
        .expect("login request")
        .json()
        .await
        .expect("login response");
    let token = login["user"]["accessToken"]
        .as_str()
        .expect("login returned no access token")
        .to_owned();

    let libraries = get_json(&client, &token, &format!("{base}/api/libraries"))
        .await
        .expect("list libraries");
    let matching: Vec<&Value> = libraries["libraries"]
        .as_array()
        .expect("libraries array")
        .iter()
        .filter(|l| {
            l["folders"]
                .as_array()
                .is_some_and(|f| f.iter().any(|f| f["fullPath"] == "/audiobooks"))
        })
        .collect();
    assert_eq!(
        matching.len(),
        1,
        "expected exactly one /audiobooks library"
    );
    let library_id = matching[0]["id"].as_str().expect("library id").to_owned();

    // Leftovers from a previous failed run.
    for id in search_ids(&client, &token, &base, &library_id, AUTHOR)
        .await
        .unwrap_or_default()
    {
        delete_item(&client, &token, &base, &id).await;
    }
    let _ = std::fs::remove_dir_all(library_dir.join(AUTHOR));

    let mut created = Created::default();
    let outcome = body(
        &client,
        &base,
        &token,
        &library_id,
        &library_dir,
        &mut created,
    )
    .await;

    // Clean up even if an assertion failed.
    let publisher = AudiobookshelfLibrary::new(
        client.clone(),
        base.clone(),
        library_id.clone(),
        token.clone(),
        library_dir.clone(),
    );
    if let Some(handle) = &created.handle {
        let _ = publisher.discard(handle).await;
    }
    let _ = std::fs::remove_dir_all(library_dir.join(AUTHOR));
    for id in &created.item_ids {
        delete_item(&client, &token, &base, id).await;
    }
    let _ = client
        .post(format!("{base}/api/libraries/{library_id}/scan"))
        .bearer_auth(&token)
        .send()
        .await;

    if let Err(message) = outcome {
        panic!("{message}");
    }
}
