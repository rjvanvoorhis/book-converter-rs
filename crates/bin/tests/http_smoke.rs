//! A real end-to-end smoke test for `adapter_http`'s router as wired up
//! by `main.rs`: drives `POST /jobs` (`extract_book` ->
//! `generate_audiobook` -> `finalize_audiobook`), polling `GET /jobs/{id}`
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

use std::{collections::BTreeSet, num::NonZeroUsize, path::Path, process::Stdio, time::Duration};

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
        <dc:identifier id="uid">urn:test:http-smoke-book</dc:identifier>
        <dc:title>HTTP Smoke Test Book</dc:title>
        <dc:creator>Test Author</dc:creator>
        <dc:language>en</dc:language>
        <meta property="dcterms:modified">2026-01-01T00:00:00Z</meta>
    </metadata>
    <manifest>
        <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
        <item id="chapter1" href="chapter1.xhtml" media-type="application/xhtml+xml"/>
    </manifest>
    <spine>
        <itemref idref="chapter1"/>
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
    <ol><li><a href="chapter1.xhtml">Chapter One</a></li></ol>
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
</body>
</html>"#,
    )
    .await;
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

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn extract_generate_and_finalize_an_epub_over_http() {
    let temp = tempfile::tempdir().unwrap();
    let book_dir = temp.path().join("book");
    write_sample_book(&book_dir).await;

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
        engines,
        voices,
        NonZeroUsize::new(4).unwrap(),
        SegmentLimits { target_chars: 1000 },
        temp.path().join("uploads"),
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
    let generate_job_id = created["id"].as_str().unwrap().to_owned();

    let finished = await_job(&router, &generate_job_id).await;
    assert_eq!(finished["status"]["status"], "succeeded");
    let transcript_href = result_href(&finished, "transcript").to_owned();

    let (status, transcript) = send(&router, "GET", &transcript_href, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(transcript["segments"].as_array().unwrap().len(), 1);
    let transcript_id = transcript["id"].as_str().unwrap().to_owned();

    // Step 3: finalize, over HTTP.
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
    let path = audio["path"].as_str().unwrap();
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
}

/// Exercises `POST /uploads` — the only way the web UI feeds `ExtractBook`
/// a source file, so a user never has to type a server-side path (see
/// `adapter_http::routes::uploads`'s doc). No real TTS engine or ffmpeg is
/// needed for this one (it never renders or finalizes anything), so this
/// uses `FakeM4bWriter` instead of `FfmpegM4bWriter` and leaves the engine
/// registry/voice catalog empty.
#[tokio::test]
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
        engines,
        voices,
        NonZeroUsize::new(4).unwrap(),
        SegmentLimits { target_chars: 1000 },
        temp.path().join("uploads"),
    );
    let router = adapter_http::router(state);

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
}
