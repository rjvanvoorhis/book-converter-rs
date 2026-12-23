//! A real end-to-end smoke test for `adapter_http`'s router as wired up
//! by `main.rs`: drives `POST /jobs` (`extract_book` ->
//! `generate_audiobook` -> `finalize_audiobook` -> `regenerate_segments` ->
//! `publish_audiobook`, the last against a `wiremock` Audiobookshelf; and a
//! second test that updates a published book with a new chapter
//! (`update_book`, `extend_transcript`, an appending `finalize_audiobook`)),
//! polling `GET /jobs/{id}`
//! between each the same way a real HTTP client would, against the real
//! production adapters (`SqliteStore`, `FileClipStore`, `FileBookExtractor`,
//! `FfmpegM4bWriter`) over a real, minimal epub fixture — proving the whole
//! REST layer (routing, JSON (de)serialization, status codes, the
//! `_links`-based result discovery in `adapter_http::state::JobResults`,
//! background job execution) actually works, not just the use cases it
//! calls (already proven directly by `tests/smoke.rs`).
//!
//! Requests are driven via `tower::ServiceExt::oneshot` straight against
//! the `axum::Router` — the standard way to integration-test an axum
//! service without binding a real socket; everything downstream of
//! routing (extractors, handlers, background `tokio::spawn`s) still runs
//! for real.
//!
//! The one adapter this can't exercise for real is `PocketTtsEngine` (needs
//! a live `pocket-tts-adapter` service + downloaded model) — a test-local
//! `SilentTtsEngine` stands in, but still writes a real WAV per segment via
//! ffmpeg's `lavfi` source, so `ClipStore`/`FfmpegM4bWriter` still operate
//! on real audio files.

use std::{
    collections::BTreeSet,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use adapter_audiobookshelf::AudiobookshelfLibrary;
use adapter_extract::FileBookExtractor;
use adapter_http::AppState;
use adapter_media::FfmpegM4bWriter;
use adapter_speakers::QuoteSpeakerDetector;
use adapter_store::{FileClipStore, FileVoiceSampleStore, SqliteStore};
use app::{
    ports::engine::{TtsEngine, TtsEngineError, VoiceCatalog},
    testing::{FakeM4bWriter, InMemoryEngineRegistry, InMemoryVoiceCatalog},
};
use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use domain::{duration::Millis, engine::Capability, ids::VoiceId, segmentation::SegmentLimits};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tokio::process::Command;
use tower::ServiceExt;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path as url_path},
};

/// A [`TtsEngine`] standing in for a live `pocket-tts-adapter` service —
/// see `tests/smoke.rs`'s copy of the same type for why it still writes a
/// real WAV via ffmpeg rather than a no-op.
struct SilentTtsEngine {
    voice: VoiceId,
}

#[async_trait]
impl TtsEngine for SilentTtsEngine {
    fn capabilities(&self) -> BTreeSet<Capability> {
        BTreeSet::new()
    }

    async fn list_voices(&self) -> Result<Vec<VoiceId>, TtsEngineError> {
        Ok(vec![self.voice.clone()])
    }

    async fn max_concurrency(&self) -> Result<Option<NonZeroUsize>, TtsEngineError> {
        Ok(None)
    }

    async fn render(
        &self,
        _utterance: &domain::utterances::Utterance,
        _voice: &VoiceId,
        destination: &str,
    ) -> Result<Millis, TtsEngineError> {
        let status = Command::new("ffmpeg")
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=16000:cl=mono:d=1",
                destination,
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map_err(|e| TtsEngineError(Box::new(e)))?;
        if !status.success() {
            return Err(TtsEngineError(
                std::io::Error::other("ffmpeg failed to synthesize a fixture clip").into(),
            ));
        }
        Ok(Millis::new(1000))
    }
}

async fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await.unwrap();
    }
    tokio::fs::write(path, contents).await.unwrap();
}

/// Writes a minimal one-chapter EPUB3 book (unzipped — `rbook` opens
/// either form) to `dir`. Same shape as `tests/smoke.rs`'s fixture.
async fn write_sample_book(dir: &Path) {
    write_book(dir, &[("Chapter One", "It was a dark and stormy night.")]).await;
}

/// Writes a minimal EPUB3 book (unzipped — `rbook` opens either form) to
/// `dir`: one `chapterN.xhtml` per `(title, paragraph text)` entry, listed in
/// the manifest, the spine and the table of contents.
async fn write_book(dir: &Path, chapters: &[(&str, &str)]) {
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

    let manifest = (1..=chapters.len())
        .map(|n| {
            format!(
                r#"        <item id="chapter{n}" href="chapter{n}.xhtml" media-type="application/xhtml+xml"/>"#
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let spine = (1..=chapters.len())
        .map(|n| format!(r#"        <itemref idref="chapter{n}"/>"#))
        .collect::<Vec<_>>()
        .join("\n");
    write(
        &dir.join("EPUB/package.opf"),
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" unique-identifier="uid" version="3.0">
    <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
        <dc:identifier id="uid">urn:test:http-smoke-book</dc:identifier>
        <dc:title>HTTP Smoke Test Book</dc:title>
        <dc:creator>Test Author</dc:creator>
        <dc:language>en</dc:language>
        <meta property="dcterms:modified">2026-01-01T00:00:00Z</meta>
    </metadata>
    <manifest>
        <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
{manifest}
    </manifest>
    <spine>
{spine}
    </spine>
</package>"#
        ),
    )
    .await;

    let toc = chapters
        .iter()
        .enumerate()
        .map(|(i, (title, _))| {
            format!(
                r#"<li><a href="chapter{n}.xhtml">{title}</a></li>"#,
                n = i + 1
            )
        })
        .collect::<Vec<_>>()
        .concat();
    write(
        &dir.join("EPUB/nav.xhtml"),
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>Table of Contents</title></head>
<body>
<nav epub:type="toc">
    <ol>{toc}</ol>
</nav>
</body>
</html>"#
        ),
    )
    .await;

    for (i, (title, text)) in chapters.iter().enumerate() {
        write(
            &dir.join(format!("EPUB/chapter{}.xhtml", i + 1)),
            &format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>{title}</title></head>
<body>
<p>{text}</p>
</body>
</html>"#
            ),
        )
        .await;
    }
}

/// Sends one request through `router` (cloning it first — `oneshot`
/// consumes the service) and returns its status and parsed JSON body.
async fn send(
    router: &Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let body = body.map_or_else(Body::empty, |v| Body::from(v.to_string()));
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(body)
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, json)
}

/// Polls `GET /jobs/{id}` every 20ms (up to 10s) until the job leaves
/// `queued`/`running`, returning the final job resource.
async fn await_job(router: &Router, job_id: &str) -> Value {
    for _ in 0..500 {
        let (status, job) = send(router, "GET", &format!("/jobs/{job_id}"), None).await;
        assert_eq!(status, StatusCode::OK);
        match job["status"]["status"].as_str().unwrap() {
            "queued" | "running" => tokio::time::sleep(Duration::from_millis(20)).await,
            _ => return job,
        }
    }
    panic!("job {job_id} did not finish within the test's timeout");
}

fn result_href<'a>(job: &'a Value, rel: &str) -> &'a str {
    job["_links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|link| link["rel"] == rel)
        .unwrap_or_else(|| panic!("expected a {rel:?} link in {job}"))["href"]
        .as_str()
        .unwrap()
}

/// Builds a raw `multipart/form-data` body by hand — no multipart-building
/// dependency exists in this crate's `[dev-dependencies]`, and the format
/// is simple enough not to need one. Each field is `(name, filename,
/// bytes)`; `filename: None` makes it a plain form field (e.g. `kind`),
/// `Some(_)` makes it a file part, matching what a browser's `FormData`
/// sends and what `routes::uploads::create_upload` parses.
fn multipart_body(fields: &[(&str, Option<&str>, &[u8])]) -> (String, Vec<u8>) {
    const BOUNDARY: &str = "----http-smoke-test-boundary";
    let mut body = Vec::new();
    for (name, filename, bytes) in fields {
        body.extend_from_slice(format!("--{BOUNDARY}\r\n").as_bytes());
        match filename {
            Some(f) => body.extend_from_slice(
                format!(
                    "Content-Disposition: form-data; name=\"{name}\"; filename=\"{f}\"\r\n\
                     Content-Type: application/octet-stream\r\n\r\n"
                )
                .as_bytes(),
            ),
            None => body.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
            ),
        }
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={BOUNDARY}"), body)
}

/// Like [`send`], but for a pre-built `multipart/form-data` body rather
/// than a JSON one.
async fn send_multipart(
    router: &Router,
    uri: &str,
    content_type: &str,
    body: Vec<u8>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", content_type)
        .body(Body::from(body))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, json)
}

/// Every file named `name` under `dir`, at any depth.
fn files_named(dir: &Path, name: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_named(&path, name));
        } else if path.file_name().and_then(|n| n.to_str()) == Some(name) {
            found.push(path);
        }
    }
    found
}

/// Generates a narrator-only transcript of `book_id`, finalizes it, and
/// returns its id and its `/transcripts/{id}/audio` href.
async fn generate_and_finalize(
    router: &Router,
    book_id: &str,
    engine_id: &str,
    narrator_voice: &VoiceId,
) -> (String, String) {
    let (status, created) = send(
        router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "generate_audiobook",
            "book": book_id,
            "engine": engine_id,
            "narrator_voice": narrator_voice.as_str(),
            "dicts": [],
            "narration": { "type": "narrator_only" },
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let finished = await_job(router, created["id"].as_str().unwrap()).await;
    assert_eq!(finished["status"]["status"], "succeeded", "{finished}");
    let transcript_href = result_href(&finished, "transcript").to_owned();
    let (status, transcript) = send(router, "GET", &transcript_href, None).await;
    assert_eq!(status, StatusCode::OK);
    let transcript_id = transcript["id"].as_str().unwrap().to_owned();

    let (status, created) = send(
        router,
        "POST",
        "/jobs",
        Some(json!({ "kind": "finalize_audiobook", "transcript": transcript_id })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let finished = await_job(router, created["id"].as_str().unwrap()).await;
    assert_eq!(finished["status"]["status"], "succeeded", "{finished}");
    let audio_href = result_href(&finished, "audio").to_owned();
    (transcript_id, audio_href)
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn extract_generate_and_finalize_an_epub_over_http() {
    let temp = tempfile::tempdir().unwrap();
    let book_dir = temp.path().join("book");
    write_sample_book(&book_dir).await;

    // A stand-in Audiobookshelf: each publish below rescans once and then
    // finds the audio in its item list.
    let abs = MockServer::start().await;
    mount_abs(&abs, true, 1).await;

    let store = SqliteStore::open_in_memory().unwrap();
    let clips = FileClipStore::new(temp.path().join("clips"));
    let samples = FileVoiceSampleStore::new(temp.path().join("samples"));
    let extractor = FileBookExtractor;
    let writer = FfmpegM4bWriter::new(temp.path().join("audiobooks"));

    let engine_id = "silent-tts";
    let narrator_voice = VoiceId::parse("test-voice").unwrap();
    let engines = InMemoryEngineRegistry::default();
    engines.register(
        domain::ids::EngineId::parse(engine_id).unwrap(),
        std::sync::Arc::new(SilentTtsEngine {
            voice: narrator_voice.clone(),
        }),
    );
    let voices = InMemoryVoiceCatalog::default();
    voices
        .store(
            domain::ids::EngineId::parse(engine_id).unwrap(),
            vec![narrator_voice.clone()],
        )
        .await
        .unwrap();

    let state = AppState::new(
        store,
        clips,
        samples,
        writer,
        extractor,
        QuoteSpeakerDetector::new(),
        app::testing::FakeAudioProcessor::default(),
        engines,
        voices,
        NonZeroUsize::new(4).unwrap(),
        SegmentLimits { target_chars: 1000 },
        temp.path().join("uploads"),
    )
    .with_publisher(
        AudiobookshelfLibrary::new(
            reqwest::Client::new(),
            abs.uri(),
            "lib-1",
            "tok",
            temp.path().join("library"),
        )
        .with_scan_poll(Duration::from_millis(20)),
    );
    let router = adapter_http::router(state);

    // Step 1: extract, over HTTP.
    let (status, created) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "extract_book",
            "source": { "type": "epub", "path": book_dir.to_str().unwrap() },
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let extract_job_id = created["id"].as_str().unwrap().to_owned();

    let finished = await_job(&router, &extract_job_id).await;
    assert_eq!(finished["status"]["status"], "succeeded");
    let book_href = result_href(&finished, "book").to_owned();

    let (status, book) = send(&router, "GET", &book_href, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(book["title"], "HTTP Smoke Test Book");
    let book_id = book["id"].as_str().unwrap().to_owned();

    // Confirm the collection endpoint's wrapper shape, too.
    let (status, books) = send(&router, "GET", "/books", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(books["total"], 1);
    assert_eq!(books["page"], 1);
    assert_eq!(books["data"][0]["id"], book_id);

    // The finished extract job lists with its times, and can be deleted.
    let (status, jobs) = send(&router, "GET", "/jobs", None).await;
    assert_eq!(status, StatusCode::OK);
    let listed = jobs["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["id"] == extract_job_id.as_str())
        .expect("the extract job is listed");
    assert!(listed["created_ms"].is_u64());
    assert!(listed["finished_ms"].is_u64());
    assert_eq!(listed["book"]["id"], book_id);
    assert_eq!(finished["book"]["title"], "HTTP Smoke Test Book");
    assert!(
        listed["_links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["rel"] == "delete" && l["method"] == "DELETE")
    );
    let job_href = format!("/jobs/{extract_job_id}");
    let (status, _) = send(&router, "DELETE", &job_href, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = send(&router, "GET", &job_href, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(&router, "DELETE", &job_href, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Step 2: generate, narrator-only, over HTTP.
    let (status, created) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "generate_audiobook",
            "book": book_id,
            "engine": engine_id,
            "narrator_voice": narrator_voice.as_str(),
            "dicts": [],
            "narration": { "type": "narrator_only" },
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(created["book"]["id"], book_id);
    assert_eq!(created["book"]["title"], "HTTP Smoke Test Book");
    let generate_job_id = created["id"].as_str().unwrap().to_owned();

    let finished = await_job(&router, &generate_job_id).await;
    assert_eq!(finished["status"]["status"], "succeeded");
    assert_eq!(finished["book"]["id"], book_id);
    let transcript_href = result_href(&finished, "transcript").to_owned();

    let (status, transcript) = send(&router, "GET", &transcript_href, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(transcript["segments"].as_array().unwrap().len(), 1);
    let transcript_id = transcript["id"].as_str().unwrap().to_owned();
    let original_clip = transcript["segments"][0]["render"]["clip"]
        .as_str()
        .unwrap()
        .to_owned();

    // Step 3: regenerate segment 0, over HTTP -- the fix-up pass that
    // happens before finalizing.
    let (status, created) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "regenerate_segments",
            "transcript": transcript_id,
            "segments": [{ "id": 0 }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let regenerate_job_id = created["id"].as_str().unwrap().to_owned();

    let finished = await_job(&router, &regenerate_job_id).await;
    assert_eq!(finished["status"]["status"], "succeeded");
    assert_eq!(result_href(&finished, "transcript"), transcript_href);

    let (status, regenerated) = send(&router, "GET", &transcript_href, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(regenerated["revision"], 1);
    let new_clip = regenerated["segments"][0]["render"]["clip"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(new_clip, original_clip);

    // `/clips/{id}/audio` serves raw bytes, not JSON, so `send` can't be used.
    let request = Request::builder()
        .method("GET")
        .uri(format!("/clips/{new_clip}/audio"))
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // An unknown segment fails preflight.
    let (status, _) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "regenerate_segments",
            "transcript": transcript_id,
            "segments": [{ "id": 99 }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // An unknown transcript is a 404.
    let (status, _) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "regenerate_segments",
            "transcript": "7f3c2a9e-5b1d-4e8a-9c64-0d2b8f1a6e35",
            "segments": [{ "id": 0 }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A spoken-text edit: the segment reports the override, keeps its text.
    let original_text = regenerated["segments"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, created) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "regenerate_segments",
            "transcript": transcript_id,
            "segments": [{ "id": 0, "spoken": { "set": "Said another way." } }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let edit_job_id = created["id"].as_str().unwrap().to_owned();
    let finished = await_job(&router, &edit_job_id).await;
    assert_eq!(finished["status"]["status"], "succeeded");
    let (_, edited) = send(&router, "GET", &transcript_href, None).await;
    assert_eq!(edited["segments"][0]["spoken"], "Said another way.");
    assert_eq!(edited["segments"][0]["text"], original_text.as_str());
    // The edit replaced the clip again; later checks follow the current one.
    let new_clip = edited["segments"][0]["render"]["clip"]
        .as_str()
        .unwrap()
        .to_owned();

    // Renaming a chapter shows up in the chapter list.
    let (status, renamed) = send(
        &router,
        "PUT",
        &format!("/books/{book_id}/chapters/0"),
        Some(json!({ "title": "A New Name" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(renamed["title"], "A New Name");
    let (status, chapters) =
        send(&router, "GET", &format!("/books/{book_id}/chapters"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(chapters["data"][0]["index"], 0);
    assert_eq!(chapters["data"][0]["title"], "A New Name");
    let (status, _) = send(
        &router,
        "PUT",
        &format!("/books/{book_id}/chapters/99"),
        Some(json!({ "title": "x" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Tags: set over HTTP, normalized, and shown on the book and the listing.
    let (status, tagged) = send(
        &router,
        "PUT",
        &format!("/books/{book_id}/tags"),
        Some(json!({ "tags": [" travel ", "Star Trek", "Travel"] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(tagged["tags"], json!(["Star Trek", "travel"]));
    let (_, fetched) = send(&router, "GET", &format!("/books/{book_id}"), None).await;
    assert_eq!(fetched["tags"], json!(["Star Trek", "travel"]));
    let (_, listed) = send(&router, "GET", "/books", None).await;
    assert_eq!(listed["data"][0]["tags"], json!(["Star Trek", "travel"]));
    let (status, _) = send(
        &router,
        "PUT",
        "/books/00000000-0000-0000-0000-000000000404/tags",
        Some(json!({ "tags": [] })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Step 4: finalize, over HTTP.
    let (status, created) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "finalize_audiobook",
            "transcript": transcript_id,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let finalize_job_id = created["id"].as_str().unwrap().to_owned();

    let finished = await_job(&router, &finalize_job_id).await;
    assert_eq!(finished["status"]["status"], "succeeded");
    let audio_href = result_href(&finished, "audio").to_owned();

    let (status, audio) = send(&router, "GET", &audio_href, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(audio["library"]["state"], "not_in_library");
    assert!(
        audio.get("published").is_none(),
        "unexpected published in {audio}"
    );
    assert!(
        audio["_links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| { l["rel"] == "publish" && l["href"] == "/jobs" && l["method"] == "POST" }),
        "expected a publish link in {audio}"
    );
    let path = audio["path"].as_str().unwrap();
    let local_m4b = path.to_owned();
    assert!(
        std::path::Path::new(path).exists(),
        "expected a finished m4b at {path}"
    );

    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
            path,
        ])
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "ffprobe failed to read the m4b");
    let duration: f64 = String::from_utf8(output.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(duration > 0.0, "expected nonzero audio, got {duration}");

    // The m4b's bytes are served as an attachment named after the book, so
    // a browser downloads it rather than opening its media player.
    let request = Request::builder()
        .method("GET")
        .uri(format!("/transcripts/{transcript_id}/audio/file"))
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "audio/mp4");
    assert_eq!(
        response.headers()["content-disposition"],
        "attachment; filename=\"HTTP Smoke Test Book.m4b\"; \
         filename*=UTF-8''HTTP%20Smoke%20Test%20Book.m4b"
    );

    // A `Range` request gets just that slice, which is what lets a player
    // seek in a long book without fetching all of it.
    let request = Request::builder()
        .method("GET")
        .uri(format!("/transcripts/{transcript_id}/audio/file"))
        .header("range", "bytes=4-11")
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert!(
        response.headers()["content-range"]
            .to_str()
            .unwrap()
            .starts_with("bytes 4-11/")
    );
    let slice = response.into_body().collect().await.unwrap().to_bytes();
    // Bytes 4..12 of any mp4-family file: the `ftyp` box tag, then the
    // major brand ffmpeg's `ipod` muxer writes for audio.
    assert_eq!(&slice[..], b"ftypM4A ");

    // Finalizing is the end of editing: the transcript says so, its clips
    // are deleted, and regenerating is refused. Its text stays readable.
    let (status, finalized) = send(&router, "GET", &transcript_href, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(finalized["finalized"], true);
    assert!(finalized["segments"][0]["text"].is_string());

    let request = Request::builder()
        .method("GET")
        .uri(format!("/clips/{new_clip}/audio"))
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let (status, _) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "regenerate_segments",
            "transcript": transcript_id,
            "segments": [{ "id": 0 }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Step 5: publish into the (mock-rescanned) library folder.
    let library_root = std::path::absolute(temp.path().join("library")).unwrap();
    let publish_body = json!({ "kind": "publish_audiobook", "transcript": transcript_id });
    let (status, created) = send(&router, "POST", "/jobs", Some(publish_body.clone())).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let publish_job_id = created["id"].as_str().unwrap().to_owned();
    let finished = await_job(&router, &publish_job_id).await;
    assert_eq!(finished["status"]["status"], "succeeded", "{finished}");
    let audio_href = result_href(&finished, "audio").to_owned();

    // In the library: the badge state changes and there is nothing left to
    // offer; the record's `path` is still the local home, though the file
    // is gone.
    let (status, published) = send(&router, "GET", &audio_href, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(published["library"]["state"], "in_library");
    assert!(
        !published["_links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["rel"] == "publish"),
        "unexpected publish link in {published}"
    );
    assert_eq!(published["path"].as_str().unwrap(), local_m4b);
    assert!(
        !Path::new(&local_m4b).exists(),
        "expected the local m4b {local_m4b} to be deleted"
    );
    let library_files = files_named(&library_root, "HTTP Smoke Test Book.m4b");
    assert_eq!(library_files.len(), 1, "{library_files:?}");

    // The books listing agrees, because the library confirms the audio.
    let (status, books) = send(&router, "GET", "/books", None).await;
    assert_eq!(status, StatusCode::OK);
    let listed_book = books["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == book_id)
        .unwrap()
        .clone();
    assert_eq!(listed_book["library"], "in_library");
    assert_eq!(listed_book["in_library"], transcript_id);

    // The server stops listing the audio (say, its folder was moved): the
    // record stays, but nothing says "in library" any more, and sending is
    // offered again.
    abs.reset().await;
    mount_abs(&abs, false, 0).await;
    let (status, missing) = send(&router, "GET", &audio_href, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(missing["library"]["state"], "missing");
    assert!(
        missing["_links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["rel"] == "publish"),
        "expected a publish link in {missing}"
    );
    let (status, books) = send(&router, "GET", "/books", None).await;
    assert_eq!(status, StatusCode::OK);
    let missing_book = books["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == book_id)
        .unwrap()
        .clone();
    assert_eq!(missing_book["library"], "missing");
    assert!(missing_book["in_library"].is_null());
    assert_eq!(missing_book["library_transcript"], transcript_id);
    abs.reset().await;
    mount_abs(&abs, true, 1).await;

    // Served from the library, with Range support.
    let request = Request::builder()
        .method("GET")
        .uri(format!("/transcripts/{transcript_id}/audio/file"))
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let request = Request::builder()
        .method("GET")
        .uri(format!("/transcripts/{transcript_id}/audio/file"))
        .header("range", "bytes=4-11")
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    let slice = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&slice[..], b"ftypM4A ");

    // Publishing the transcript that already is in the library is refused.
    let (status, _) = send(&router, "POST", "/jobs", Some(publish_body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A second transcript of the same book, finalized.
    let (second_id, second_audio_href) =
        generate_and_finalize(&router, &book_id, engine_id, &narrator_voice).await;
    let (status, second) = send(&router, "GET", &second_audio_href, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(second["library"]["state"], "other_transcript");
    assert_eq!(second["library"]["transcript"], transcript_id);
    assert!(
        second["_links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["rel"] == "publish"),
        "expected a publish link in {second}"
    );
    let second_local = second["path"].as_str().unwrap().to_owned();
    assert!(Path::new(&second_local).exists());

    // Replacing is explicit: without `replace` it is a 400.
    let (status, _) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({ "kind": "publish_audiobook", "transcript": second_id })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, created) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "publish_audiobook",
            "transcript": second_id,
            "replace": true,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let replace_job_id = created["id"].as_str().unwrap().to_owned();
    let finished = await_job(&router, &replace_job_id).await;
    assert_eq!(finished["status"]["status"], "succeeded", "{finished}");

    // The roles swap: the new transcript is in the library and its local
    // file is gone; the previous one is back on local disk.
    let (status, second) = send(&router, "GET", &second_audio_href, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(second["library"]["state"], "in_library");
    assert!(
        !Path::new(&second_local).exists(),
        "expected the local m4b {second_local} to be deleted"
    );
    let (status, first) = send(&router, "GET", &audio_href, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["library"]["state"], "other_transcript");
    assert_eq!(first["library"]["transcript"], second_id);
    assert!(
        first["_links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["rel"] == "publish"),
        "expected a publish link in {first}"
    );
    assert!(
        Path::new(&local_m4b).exists(),
        "expected the local m4b {local_m4b} to be back"
    );
    let request = Request::builder()
        .method("GET")
        .uri(format!("/transcripts/{transcript_id}/audio/file"))
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let library_files = files_named(&library_root, "HTTP Smoke Test Book.m4b");
    assert_eq!(library_files.len(), 1, "{library_files:?}");

    // Deleting the transcript that is in the library clears the entry.
    let (status, _) = send(
        &router,
        "DELETE",
        &format!("/transcripts/{second_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, first) = send(&router, "GET", &audio_href, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["library"]["state"], "not_in_library");

    // Preflight failures never reach the library: an unknown transcript is
    // a 404, an unknown series a 400.
    let (status, _) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "publish_audiobook",
            "transcript": "7f3c2a9e-5b1d-4e8a-9c64-0d2b8f1a6e35",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "publish_audiobook",
            "transcript": transcript_id,
            "series": "0b6e4c1a-8d2f-4a57-b3c9-5e7f1a2d4c68",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// Mounts the stand-in Audiobookshelf's scan endpoint (which must be hit
/// exactly `scans` times) and its item list, which shows audio in the sample
/// book's library folder only when `listed`.
async fn mount_abs(abs: &MockServer, listed: bool, scans: u64) {
    Mock::given(method("POST"))
        .and(url_path("/api/libraries/lib-1/scan"))
        .and(header("authorization", "Bearer tok"))
        .respond_with(ResponseTemplate::new(200).set_body_string("OK"))
        .expect(scans)
        .mount(abs)
        .await;
    let results = if listed {
        json!([{
            "id": "li-1",
            "relPath": "Test Author/HTTP Smoke Test Book",
            "isFile": false,
            "isMissing": false,
            "media": { "numAudioFiles": 1, "numTracks": 1 },
        }])
    } else {
        json!([])
    };
    Mock::given(method("GET"))
        .and(url_path("/api/libraries/lib-1/items"))
        .and(header("authorization", "Bearer tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": results })))
        .mount(abs)
        .await;
}

/// Exercises `POST /uploads` — the only way the web UI feeds `ExtractBook`
/// a source file, so a user never has to type a server-side path (see
/// `adapter_http::routes::uploads`'s doc). No real TTS engine or ffmpeg is
/// needed for this one (it never renders or finalizes anything), so this
/// uses `FakeM4bWriter` instead of `FfmpegM4bWriter` and leaves the engine
/// registry/voice catalog empty.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn uploads_a_source_and_extracts_a_book_over_http() {
    let temp = tempfile::tempdir().unwrap();
    let store = SqliteStore::open_in_memory().unwrap();
    let clips = FileClipStore::new(temp.path().join("clips"));
    let samples = FileVoiceSampleStore::new(temp.path().join("samples"));
    let extractor = FileBookExtractor;
    let writer = FakeM4bWriter::default();
    let engines = InMemoryEngineRegistry::default();
    let voices = InMemoryVoiceCatalog::default();

    let state = AppState::new(
        store,
        clips,
        samples,
        writer,
        extractor,
        QuoteSpeakerDetector::new(),
        app::testing::FakeAudioProcessor::default(),
        engines,
        voices,
        NonZeroUsize::new(4).unwrap(),
        SegmentLimits { target_chars: 1000 },
        temp.path().join("uploads"),
    );
    let router = adapter_http::router(state);

    // No library is configured here, so publishing is refused up front
    // (before preflight, so the transcript needn't exist).
    let (status, _) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "publish_audiobook",
            "transcript": "7f3c2a9e-5b1d-4e8a-9c64-0d2b8f1a6e35",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // An epub upload writes the file's bytes verbatim under the returned
    // path.
    let (content_type, body) = multipart_body(&[
        ("kind", None, b"epub"),
        ("file", Some("mybook.epub"), b"fake epub bytes"),
    ]);
    let (status, resp) = send_multipart(&router, "/uploads", &content_type, body).await;
    assert_eq!(status, StatusCode::OK);
    let epub_path = resp["path"].as_str().unwrap().to_owned();
    assert!(epub_path.ends_with("mybook.epub"), "got {epub_path}");
    assert_eq!(
        tokio::fs::read(&epub_path).await.unwrap(),
        b"fake epub bytes"
    );

    // A file over axum's 2 MB default body limit uploads too: a long AO3
    // HTML download is several megabytes.
    let large = vec![b'x'; 5 * 1024 * 1024];
    let (content_type, body) =
        multipart_body(&[("kind", None, b"ao3"), ("file", Some("long.html"), &large)]);
    let (status, resp) = send_multipart(&router, "/uploads", &content_type, body).await;
    assert_eq!(status, StatusCode::OK, "{resp}");
    let large_path = resp["path"].as_str().unwrap().to_owned();
    assert_eq!(
        tokio::fs::metadata(&large_path).await.unwrap().len(),
        5 * 1024 * 1024
    );

    // A folder upload's files arrive named by their `webkitRelativePath`
    // (e.g. "MyBook/01 intro.txt") — the leading "picked directory" segment
    // must be stripped so the files land flat under the returned path,
    // since `FileBookExtractor`'s folder mode reads one level, no
    // recursion (see `resolve_relative`'s doc in `routes::uploads`).
    let (content_type, body) = multipart_body(&[
        ("kind", None, b"folder"),
        ("files", Some("MyBook/01 intro.txt"), b"Once upon a time."),
        ("files", Some("MyBook/02 end.txt"), b"The end."),
    ]);
    let (status, resp) = send_multipart(&router, "/uploads", &content_type, body).await;
    assert_eq!(status, StatusCode::OK);
    let folder_path = resp["path"].as_str().unwrap().to_owned();
    let mut names: Vec<String> = std::fs::read_dir(&folder_path)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["01 intro.txt", "02 end.txt"],
        "expected the files flattened directly under {folder_path}, not nested under the picked directory's own name"
    );

    // And prove the composition actually works end to end: `ExtractBook`
    // against the uploaded folder succeeds and sees both chapters.
    let (status, created) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "extract_book",
            "source": { "type": "folder", "path": folder_path },
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let job_id = created["id"].as_str().unwrap().to_owned();
    let finished = await_job(&router, &job_id).await;
    assert_eq!(finished["status"]["status"], "succeeded");
    let book_href = result_href(&finished, "book").to_owned();
    let (status, book) = send(&router, "GET", &book_href, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(book["chapters"].as_array().unwrap().len(), 2);

    // A relative path trying to escape the upload's own directory is
    // rejected rather than silently written somewhere else.
    let (content_type, body) = multipart_body(&[
        ("kind", None, b"folder"),
        ("files", Some("MyBook/../../evil.txt"), b"nope"),
    ]);
    let (status, _resp) = send_multipart(&router, "/uploads", &content_type, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // No library is configured here, so its ebooks can't be listed or
    // imported either.
    let (status, _) = send(&router, "GET", "/library/ebooks", None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = send(&router, "POST", "/library/ebooks/item-1/imports", None).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

/// `GET /library/ebooks` and `POST /library/ebooks/{id}/imports`: routing,
/// the DTO and its `import` link, the 202-with-a-job answer, and the error
/// mapping. The library and the extractor are `app::testing` fakes (the real
/// Audiobookshelf calls are covered by `adapter-audiobookshelf`'s own tests,
/// and real epub extraction by the test above), so this needs no epub file.
#[tokio::test]
async fn lists_and_imports_a_library_ebook_over_http() {
    use app::ports::{
        extraction::{ExtractedBook, ExtractedChapter},
        library::LibraryEbook,
    };
    use app::testing::{FakeBookExtractor, FakeLibraryCatalog};

    let temp = tempfile::tempdir().unwrap();
    let uploads = temp.path().join("uploads");
    let extractor = FakeBookExtractor::new(ExtractedBook {
        title: "First Light".to_owned(),
        author: "Jane Doe".to_owned(),
        tags: Vec::new(),
        chapters: vec![ExtractedChapter {
            title: None,
            body: "Once upon a time.".to_owned(),
            marks: Vec::new(),
        }],
    });
    let state = AppState::new(
        SqliteStore::open_in_memory().unwrap(),
        FileClipStore::new(temp.path().join("clips")),
        FileVoiceSampleStore::new(temp.path().join("samples")),
        FakeM4bWriter::default(),
        extractor,
        QuoteSpeakerDetector::new(),
        app::testing::FakeAudioProcessor::default(),
        InMemoryEngineRegistry::default(),
        InMemoryVoiceCatalog::default(),
        NonZeroUsize::new(4).unwrap(),
        SegmentLimits { target_chars: 1000 },
        uploads.clone(),
    )
    .with_catalog(FakeLibraryCatalog::new(vec![LibraryEbook {
        id: "item-1".to_owned(),
        title: "First Light".to_owned(),
        author: "Jane Doe".to_owned(),
        series: Some("The Saga #2".to_owned()),
    }]));
    let router = adapter_http::router(state);

    let (status, listed) = send(&router, "GET", "/library/ebooks", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed["total"], 1);
    let ebook = &listed["data"][0];
    assert_eq!(ebook["id"], "item-1");
    assert_eq!(ebook["title"], "First Light");
    assert_eq!(ebook["author"], "Jane Doe");
    assert_eq!(ebook["series"], "The Saga #2");
    let import_href = result_href(ebook, "import").to_owned();
    assert_eq!(import_href, "/library/ebooks/item-1/imports");

    let (status, created) = send(&router, "POST", &import_href, None).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(created["kind"], "extract_book");
    let finished = await_job(&router, created["id"].as_str().unwrap()).await;
    assert_eq!(finished["status"]["status"], "succeeded");
    let (status, book) = send(&router, "GET", result_href(&finished, "book"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(book["title"], "First Light");

    // The new book is linked to the library work it came from, which is
    // what later publishes its audio beside that ebook.
    let (_, books) = send(&router, "GET", "/books", None).await;
    assert_eq!(books["data"][0]["id"], book["id"]);
    assert_eq!(books["data"][0]["library_work"], "item-1");

    // `GET /books` is a paged listing of stored summaries: counts come from
    // what was recorded at save, and the envelope says where the page sits.
    assert_eq!(books["total"], 1);
    assert_eq!(books["page"], 1);
    assert_eq!(books["per_page"], 50);
    assert_eq!(books["data"][0]["chapters"], 1);
    assert_eq!(books["data"][0]["words"], 4);
    assert!(books["data"][0].get("body").is_none());
    let rels = |listing: &Value| -> Vec<String> {
        listing["_links"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["rel"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(rels(&books), ["self"]);

    // Past the end: empty, with the total intact and a way back.
    let (status, beyond) = send(&router, "GET", "/books?page=2&per_page=1", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(beyond["total"], 1);
    assert_eq!(beyond["per_page"], 1);
    assert!(beyond["data"].as_array().unwrap().is_empty());
    assert_eq!(rels(&beyond), ["self", "prev"]);

    for bad in ["page=0", "per_page=0", "per_page=201", "page=x"] {
        let (status, _) = send(&router, "GET", &format!("/books?{bad}"), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }

    // A work the library can't supply is the library's failure (502), and
    // no job is left behind for it.
    let (status, error) = send(&router, "POST", "/library/ebooks/nope/imports", None).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(error["error"].as_str().unwrap().contains("nope"), "{error}");
    let (_, jobs) = send(&router, "GET", "/jobs", None).await;
    assert_eq!(jobs["total"], 1);
}

/// Every chapter of the m4b at `path` as `(title, start in seconds)`, as
/// `ffprobe` reads it back from the file.
async fn probe_chapters(path: &str) -> Vec<(String, f64)> {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-show_chapters", "-of", "json", path])
        .output()
        .await
        .expect("ffprobe must be installed to run this test");
    assert!(output.status.success(), "ffprobe failed to read {path}");
    let probed: Value = serde_json::from_slice(&output.stdout).unwrap();
    probed["chapters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|chapter| {
            (
                chapter["tags"]["title"].as_str().unwrap().to_owned(),
                chapter["start_time"].as_str().unwrap().parse().unwrap(),
            )
        })
        .collect()
}

/// The titles in one list of a finished `update_book` job's `report`.
fn report_titles(report: &Value, list: &str) -> Vec<String> {
    report[list]
        .as_array()
        .unwrap()
        .iter()
        .map(|chapter| chapter["title"].as_str().unwrap().to_owned())
        .collect()
}

/// Starts an `update_book` job for `book_id` from the epub folder `source`
/// and returns its finished job resource, `report` included. The report is
/// recorded just after the job is marked finished, so this waits for it.
async fn update_book(router: &Router, book_id: &str, source: &Path, dry_run: bool) -> Value {
    let (status, created) = send(
        router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "update_book",
            "book": book_id,
            "source": { "type": "epub", "path": source.to_str().unwrap() },
            "dry_run": dry_run,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let job_id = created["id"].as_str().unwrap().to_owned();
    let mut finished = await_job(router, &job_id).await;
    for _ in 0..100 {
        if !finished["report"].is_null() || finished["status"]["status"] != "succeeded" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        let (_, job) = send(router, "GET", &format!("/jobs/{job_id}"), None).await;
        finished = job;
    }
    finished
}

/// Runs `kind` (`finalize_audiobook`, `extend_transcript`, ...) on
/// `transcript_id` and returns the finished job resource.
async fn run_transcript_job(router: &Router, kind: &str, transcript_id: &str) -> Value {
    let (status, created) = send(
        router,
        "POST",
        "/jobs",
        Some(json!({ "kind": kind, "transcript": transcript_id })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{created}");
    await_job(router, created["id"].as_str().unwrap()).await
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn update_extend_and_append_over_http() {
    let temp = tempfile::tempdir().unwrap();
    let first_dir = temp.path().join("book");
    write_book(
        &first_dir,
        &[
            ("Chapter One", "The first chapter text."),
            ("Chapter Two", "The second chapter text."),
            ("Notes", "Some closing notes."),
        ],
    )
    .await;

    // A stand-in Audiobookshelf that lists this book's folder, so both
    // publishes below are confirmed: each rescans once.
    let abs = MockServer::start().await;
    mount_abs(&abs, true, 2).await;

    let store = SqliteStore::open_in_memory().unwrap();
    let clips = FileClipStore::new(temp.path().join("clips"));
    let samples = FileVoiceSampleStore::new(temp.path().join("samples"));
    let writer = FfmpegM4bWriter::new(temp.path().join("audiobooks"));

    let engine_id = "silent-tts";
    let narrator_voice = VoiceId::parse("test-voice").unwrap();
    let engines = InMemoryEngineRegistry::default();
    engines.register(
        domain::ids::EngineId::parse(engine_id).unwrap(),
        std::sync::Arc::new(SilentTtsEngine {
            voice: narrator_voice.clone(),
        }),
    );
    let voices = InMemoryVoiceCatalog::default();
    voices
        .store(
            domain::ids::EngineId::parse(engine_id).unwrap(),
            vec![narrator_voice.clone()],
        )
        .await
        .unwrap();

    let state = AppState::new(
        store,
        clips,
        samples,
        writer,
        FileBookExtractor,
        QuoteSpeakerDetector::new(),
        app::testing::FakeAudioProcessor::default(),
        engines,
        voices,
        NonZeroUsize::new(4).unwrap(),
        SegmentLimits { target_chars: 1000 },
        temp.path().join("uploads"),
    )
    .with_publisher(
        AudiobookshelfLibrary::new(
            reqwest::Client::new(),
            abs.uri(),
            "lib-1",
            "tok",
            temp.path().join("library"),
        )
        .with_scan_poll(Duration::from_millis(20)),
    );
    let router = adapter_http::router(state);
    let library_root = std::path::absolute(temp.path().join("library")).unwrap();

    // Step 1: a finished, published book of three chapters.
    let (status, created) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "extract_book",
            "source": { "type": "epub", "path": first_dir.to_str().unwrap() },
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let finished = await_job(&router, created["id"].as_str().unwrap()).await;
    assert_eq!(finished["status"]["status"], "succeeded", "{finished}");
    let (_, book) = send(&router, "GET", result_href(&finished, "book"), None).await;
    let book_id = book["id"].as_str().unwrap().to_owned();
    assert_eq!(book["chapters"].as_array().unwrap().len(), 3);

    let (transcript_id, audio_href) =
        generate_and_finalize(&router, &book_id, engine_id, &narrator_voice).await;
    let (_, audio) = send(&router, "GET", &audio_href, None).await;
    let local_m4b = audio["path"].as_str().unwrap().to_owned();
    let original = probe_chapters(&local_m4b).await;
    assert_eq!(original.len(), 3);

    let (status, created) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({ "kind": "publish_audiobook", "transcript": transcript_id })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let finished = await_job(&router, created["id"].as_str().unwrap()).await;
    assert_eq!(finished["status"]["status"], "succeeded", "{finished}");
    assert!(
        !Path::new(&local_m4b).exists(),
        "the m4b moved to the library"
    );
    let in_library = files_named(&library_root, "HTTP Smoke Test Book.m4b");
    assert_eq!(in_library.len(), 1, "{in_library:?}");

    // The library-link resource, on a second book that is never published:
    // a linked, published book would ask the library about its work.
    let (status, created) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({
            "kind": "extract_book",
            "source": { "type": "epub", "path": first_dir.to_str().unwrap() },
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let finished = await_job(&router, created["id"].as_str().unwrap()).await;
    let (_, other_book) = send(&router, "GET", result_href(&finished, "book"), None).await;
    let other_id = other_book["id"].as_str().unwrap().to_owned();
    let link_href = format!("/books/{other_id}/library-link");
    let (status, _) = send(&router, "GET", &link_href, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, put) = send(
        &router,
        "PUT",
        &link_href,
        Some(json!({ "work": "work-9" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{put}");
    assert_eq!(put["work"], "work-9");
    let (status, got) = send(&router, "GET", &link_href, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(got["work"], "work-9");
    let (status, _) = send(&router, "PUT", &link_href, Some(json!({ "work": "" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let missing = "/books/00000000-0000-0000-0000-000000000001/library-link";
    let (status, _) = send(&router, "GET", missing, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Step 2: the story was updated. Chapter One's text changed, a Chapter
    // Three arrived before the notes. A dry run reports and saves nothing.
    let updated_dir = temp.path().join("updated");
    write_book(
        &updated_dir,
        &[
            ("Chapter One", "The first chapter text, revised."),
            ("Chapter Two", "The second chapter text."),
            ("Chapter Three", "The third chapter text."),
            ("Notes", "Some closing notes."),
        ],
    )
    .await;
    let finished = update_book(&router, &book_id, &updated_dir, true).await;
    assert_eq!(finished["status"]["status"], "succeeded", "{finished}");
    let report = &finished["report"];
    assert_eq!(report["applied"], false, "{finished}");
    assert_eq!(report["kept"], 2);
    assert_eq!(report_titles(report, "edited"), ["Chapter One"]);
    assert_eq!(report_titles(report, "dropped"), ["Notes"]);
    assert_eq!(report_titles(report, "added"), ["Chapter Three", "Notes"]);
    assert_eq!(report["transcripts_trimmed"], 1);
    let (_, book) = send(&router, "GET", &format!("/books/{book_id}"), None).await;
    assert_eq!(book["chapters"].as_array().unwrap().len(), 3);

    // Step 3: applying it keeps the first two chapters exactly as they were
    // (Chapter One's text is still the old text) and adds the rest.
    let finished = update_book(&router, &book_id, &updated_dir, false).await;
    assert_eq!(finished["status"]["status"], "succeeded", "{finished}");
    let report = &finished["report"];
    assert_eq!(report["applied"], true, "{finished}");
    assert_eq!(report["kept"], 2);
    assert_eq!(report_titles(report, "edited"), ["Chapter One"]);
    assert_eq!(report_titles(report, "dropped"), ["Notes"]);
    assert_eq!(report_titles(report, "added"), ["Chapter Three", "Notes"]);
    let (_, book) = send(&router, "GET", &format!("/books/{book_id}"), None).await;
    assert_eq!(book["chapters"].as_array().unwrap().len(), 4);
    assert_eq!(book["chapters"][0]["body"], "The first chapter text.");
    let (status, listed) = send(
        &router,
        "GET",
        &format!("/books/{book_id}/transcripts"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let summary = &listed["data"][0];
    assert_eq!(summary["chapters"], 2, "{listed}");
    assert_eq!(summary["finalized"], true);
    assert_eq!(summary["sealed_segments"], 2);

    // Step 4: narrate what is new. It is not finalized again until asked,
    // and there is then nothing left to narrate.
    let finished = run_transcript_job(&router, "extend_transcript", &transcript_id).await;
    assert_eq!(finished["status"]["status"], "succeeded", "{finished}");
    let (_, transcript) = send(
        &router,
        "GET",
        &format!("/transcripts/{transcript_id}"),
        None,
    )
    .await;
    assert_eq!(transcript["segments"].as_array().unwrap().len(), 4);
    assert_eq!(transcript["sealed_segments"], 2);
    assert_eq!(transcript["finalized"], false);
    let new_clip = transcript["segments"][3]["render"]["clip"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, _) = send(
        &router,
        "POST",
        "/jobs",
        Some(json!({ "kind": "extend_transcript", "transcript": transcript_id })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Step 5: finalizing brings the m4b home from the library, appends the
    // new chapters to it, and puts the updated copy back in the library.
    let finished = run_transcript_job(&router, "finalize_audiobook", &transcript_id).await;
    assert_eq!(finished["status"]["status"], "succeeded", "{finished}");
    let (status, audio) = send(&router, "GET", &audio_href, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(audio["library"]["state"], "in_library", "{audio}");
    assert!(
        !audio["_links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["rel"] == "publish"),
        "unexpected publish link in {audio}"
    );
    let in_library = files_named(&library_root, "HTTP Smoke Test Book.m4b");
    assert_eq!(in_library.len(), 1, "{in_library:?}");
    assert!(
        !Path::new(&local_m4b).exists(),
        "the m4b moved back to the library"
    );
    let appended = probe_chapters(in_library[0].to_str().unwrap()).await;
    let titles: Vec<&str> = appended.iter().map(|(title, _)| title.as_str()).collect();
    assert_eq!(
        titles,
        ["Chapter One", "Chapter Two", "Chapter Three", "Notes"]
    );
    for kept in 0..2 {
        assert!(
            (appended[kept].1 - original[kept].1).abs() < 0.001,
            "chapter {kept} moved: {} then {}",
            original[kept].1,
            appended[kept].1
        );
    }
    let (_, transcript) = send(
        &router,
        "GET",
        &format!("/transcripts/{transcript_id}"),
        None,
    )
    .await;
    assert_eq!(transcript["finalized"], true);
    let request = Request::builder()
        .method("GET")
        .uri(format!("/clips/{new_clip}/audio"))
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // Step 7: a source that shares nothing with the book is refused.
    let other_dir = temp.path().join("other");
    write_book(
        &other_dir,
        &[
            ("Elsewhere", "Nothing in common."),
            ("Beyond", "Still nothing."),
        ],
    )
    .await;
    let finished = update_book(&router, &book_id, &other_dir, false).await;
    assert_eq!(finished["status"]["status"], "failed", "{finished}");
    assert!(
        finished["status"]["reason"]
            .as_str()
            .unwrap()
            .contains("shares no leading chapter"),
        "{finished}"
    );
}
