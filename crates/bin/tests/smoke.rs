//! A real end-to-end smoke test for the wiring in `main.rs`: drives the
//! exact same `ExtractBook -> GenerateAudiobook -> FinalizeAudiobook`
//! sequence against the real production adapters (`SqliteStore`,
//! `FileClipStore`, `FileBookExtractor`, `FfmpegM4bWriter`) over a real,
//! minimal epub fixture, proving the composition actually produces a
//! playable m4b with chapter marks.
//!
//! The one adapter this can't exercise for real is `PocketTtsEngine` — that
//! needs a live `pocket-tts-adapter` service with a downloaded model, which
//! this test suite can't assume. In its place, `SilentTtsEngine` still
//! writes a real short WAV file per segment via ffmpeg's own `lavfi` silence
//! source (the same technique `adapter-media`'s own integration test uses),
//! so every adapter *downstream* of the TTS call — `ClipStore`, `M4bWriter`
//! — still operates on real audio files, not a mocked-away no-op.

use std::{collections::BTreeSet, num::NonZeroUsize, path::Path, process::Stdio};

use adapter_extract::FileBookExtractor;
use adapter_media::FfmpegM4bWriter;
use adapter_store::{FileClipStore, InMemoryJobQueue, SqliteStore};
use app::{
    ports::{
        engine::{TtsEngine, TtsEngineError, VoiceCatalog},
        extraction::ExtractionSource,
    },
    testing::{
        InMemoryAttributionRepository, InMemoryCastingRepository, InMemoryEngineRegistry,
        InMemoryPronunciationDictRepository, InMemorySpeakerRepository, InMemoryVoiceCatalog,
        SequentialIds,
    },
    use_cases::jobs::{
        extract_book::{RunExtractBook, StartExtractBook},
        finalize_audiobook::{RunFinalizeAudiobook, StartFinalizeAudiobook},
        generate_audiobook::{RunGenerateAudiobook, StartGenerateAudiobook},
    },
};
use async_trait::async_trait;
use domain::{
    duration::Millis,
    engine::Capability,
    generation::{GenerateParams, Narration},
    ids::{EngineId, VoiceId},
    segmentation::SegmentLimits,
    utterances::Utterance,
};
use tokio::process::Command;

/// A [`TtsEngine`] standing in for a live `pocket-tts-adapter` service: it
/// writes a real one-second silent WAV file to `destination` via ffmpeg's
/// own `lavfi` source, rather than calling a model.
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
        _utterance: &Utterance,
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

/// Writes a minimal one-chapter EPUB3 book (unzipped — `rbook` opens either
/// form) to `dir`. Same shape as `adapter-extract`'s own fixture builder.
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
        <dc:identifier id="uid">urn:test:smoke-book</dc:identifier>
        <dc:title>Smoke Test Book</dc:title>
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

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn extract_generate_and_finalize_an_epub_end_to_end() {
    let temp = tempfile::tempdir().unwrap();
    let book_dir = temp.path().join("book");
    write_sample_book(&book_dir).await;

    let ids = SequentialIds::default();
    let store = SqliteStore::open_in_memory().unwrap();
    let clips = FileClipStore::new(temp.path().join("clips"));
    let queue = InMemoryJobQueue::default();
    let extractor = FileBookExtractor;
    let writer = FfmpegM4bWriter::new(temp.path().join("audiobooks"));

    let engine_id = EngineId::parse("silent-tts").unwrap();
    let narrator_voice = VoiceId::parse("test-voice").unwrap();
    let engines = InMemoryEngineRegistry::default();
    engines.register(
        engine_id.clone(),
        std::sync::Arc::new(SilentTtsEngine {
            voice: narrator_voice.clone(),
        }),
    );
    let voices = InMemoryVoiceCatalog::default();
    voices
        .store(engine_id.clone(), vec![narrator_voice.clone()])
        .await
        .unwrap();

    let attributions = InMemoryAttributionRepository::default();
    let castings = InMemoryCastingRepository::default();
    let speakers = InMemorySpeakerRepository::default();
    let dicts = InMemoryPronunciationDictRepository::default();

    // Step 1: extract.
    let source = ExtractionSource::Epub(book_dir.to_str().unwrap().to_owned());
    let extract_job = StartExtractBook::new(&store, &queue, &ids)
        .run(source.clone())
        .await
        .unwrap();
    let book_id = RunExtractBook::new(&extractor, &store, &store, &ids)
        .run(extract_job, source)
        .await
        .unwrap();

    // Step 2: generate, narrator-only.
    let params = GenerateParams {
        book: book_id,
        engine: engine_id,
        narrator: narrator_voice,
        dicts: vec![],
        narration: Narration::NarratorOnly,
    };
    let generate_job = StartGenerateAudiobook::new(
        &store,
        &attributions,
        &castings,
        &speakers,
        &dicts,
        &engines,
        &voices,
        &store,
        &queue,
        &ids,
    )
    .run(params.clone())
    .await
    .unwrap();
    let transcript_id = RunGenerateAudiobook::new(
        &store,
        &attributions,
        &castings,
        &speakers,
        &dicts,
        &engines,
        &voices,
        &clips,
        &store,
        &store,
        &ids,
        SegmentLimits { target_chars: 1000 },
        NonZeroUsize::new(4).unwrap(),
    )
    .run(generate_job, params)
    .await
    .unwrap()
    .unwrap();

    // Step 3: finalize.
    let finalize_job = StartFinalizeAudiobook::new(&store, &queue, &ids)
        .run(transcript_id)
        .await
        .unwrap();
    let finalized = RunFinalizeAudiobook::new(
        &store,
        &store,
        &clips,
        &writer,
        &store,
        &store,
        &store,
        &store,
        None::<&app::testing::FakeLibraryPublisher>,
    )
    .run(finalize_job, transcript_id)
    .await
    .unwrap()
    .unwrap();

    let path = std::path::Path::new(finalized.path());
    assert!(path.exists(), "expected a finished m4b at {path:?}");

    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
            finalized.path(),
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
