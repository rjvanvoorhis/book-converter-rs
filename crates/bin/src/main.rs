//! Composition root: wires concrete adapters to `adapter_http`'s router
//! and serves the REST API described in `docs/architecture.md`'s
//! Behaviors table.
//!
//! Per the one-process decision, there's no separate worker process:
//! `adapter_http`'s `POST /jobs` handler persists a `Queued` job and
//! enqueues it, then `tokio::spawn`s the matching `Run*` directly in this
//! same process — an in-process worker pool, not a separate crate.
//!
//! Every repository port in `app::ports::persistence` is now SQLite-backed
//! by the one `SqliteStore` opened below (`forge.db` under the output
//! dir) — `Series`/`Speaker`/`Attribution`/`Casting`/`PronunciationDict`/
//! `Analysis`/`Review` included, so nothing registered, cast, flagged, or
//! reviewed is lost across a restart. The remaining in-memory pieces are
//! the job queue (`InMemoryJobQueue`, in-memory by the one-process
//! design) and audio analysis (`FakeAudioProcessor`, since no real
//! `AudioProcessor` adapter exists yet). `EngineRegistry`/`VoiceCatalog`
//! use `app::testing`'s in-memory types too, but that's not a
//! simplification: both are documented, process-local caches by design,
//! rebuilt at startup via `RefreshVoices` against the real, live engine.
//!
//! Speaker detection runs `adapter-speakers`'s `QuoteSpeakerDetector`: an
//! optional 4th positional arg points it at a `GLiNER` model directory for
//! NER-backed person mentions; without it, detection falls back to the
//! capitalization heuristic (still real quote attribution, just weaker
//! mention-finding).

use std::{net::SocketAddr, num::NonZeroUsize, path::PathBuf, sync::Arc};

use adapter_extract::FileBookExtractor;
use adapter_http::AppState;
use adapter_media::FfmpegM4bWriter;
use adapter_speakers::QuoteSpeakerDetector;
use adapter_store::{FileClipStore, FileVoiceSampleStore, SqliteStore};
use adapter_tts_pockettts::{PocketTtsEngine, Tier};
use anyhow::{Context, bail};
use app::{
    testing::{InMemoryEngineRegistry, InMemoryVoiceCatalog},
    use_cases::catalog::RefreshVoices,
};
use domain::{ids::EngineId, segmentation::SegmentLimits};

/// How many segments `RunGenerateAudiobook` renders concurrently when the
/// engine itself reports no fixed capacity (see
/// `app::ports::engine::TtsEngine::max_concurrency`'s doc).
const DEFAULT_CONCURRENCY: usize = 4;

/// A soft target for how many characters a rendered segment aims for (see
/// `domain::segmentation::SegmentLimits`'s doc for why this is soft, not a
/// hard cap).
const TARGET_SEGMENT_CHARS: usize = 1000;

const FAST_ENGINE_ID: &str = "pocket-tts-fast";
const QUALITY_ENGINE_ID: &str = "pocket-tts-quality";
const DEFAULT_BIND_ADDR: &str = "127.0.0.1:3000";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let Some(engine_base_url) = args.next() else {
        bail!("usage: bin <pocket-tts-adapter-base-url> [bind-addr] [output-dir] [ner-model-dir]");
    };
    let bind_addr = args.next().unwrap_or_else(|| DEFAULT_BIND_ADDR.to_owned());
    let output_dir = args
        .next()
        .map_or_else(|| PathBuf::from("forge-out"), PathBuf::from);
    let ner_model_dir = args.next();

    std::fs::create_dir_all(&output_dir)
        .with_context(|| format!("creating output directory {}", output_dir.display()))?;
    let uploads_dir = output_dir.join("uploads");
    std::fs::create_dir_all(&uploads_dir)
        .with_context(|| format!("creating uploads directory {}", uploads_dir.display()))?;

    let store = SqliteStore::open(output_dir.join("forge.db")).context("opening the store")?;
    let clips = FileClipStore::new(output_dir.join("clips"));
    let samples = FileVoiceSampleStore::new(output_dir.join("samples"));
    let extractor = FileBookExtractor;
    let detector = if let Some(dir) = ner_model_dir {
        QuoteSpeakerDetector::with_ner(&dir)
            .with_context(|| format!("loading GLiNER model from {dir:?}"))?
    } else {
        println!(
            "No ner-model-dir given: speaker detection is running heuristic-only. \
             Pass a GLiNER model directory as the 4th argument to enable NER-backed \
             person-mention detection."
        );
        QuoteSpeakerDetector::new()
    };
    let writer = FfmpegM4bWriter::new(output_dir.join("audiobooks"));

    let http = reqwest::Client::new();
    let engines = InMemoryEngineRegistry::default();
    let voices = InMemoryVoiceCatalog::default();
    for (id, tier) in [
        (FAST_ENGINE_ID, Tier::Fast),
        (QUALITY_ENGINE_ID, Tier::Quality),
    ] {
        let engine_id = EngineId::parse(id).expect("non-empty literal");
        engines.register(
            engine_id.clone(),
            Arc::new(PocketTtsEngine::new(
                http.clone(),
                engine_base_url.clone(),
                tier,
            )),
        );
        RefreshVoices::new(&engines, &voices)
            .run(engine_id)
            .await
            .with_context(|| format!("refreshing {id}'s voice list"))?;
    }

    let state = AppState::new(
        store,
        clips,
        samples,
        writer,
        extractor,
        detector,
        engines,
        voices,
        NonZeroUsize::new(DEFAULT_CONCURRENCY).expect("constant is nonzero"),
        SegmentLimits {
            target_chars: TARGET_SEGMENT_CHARS,
        },
        uploads_dir,
    );
    let router = adapter_http::router(state);

    let addr: SocketAddr = bind_addr
        .parse()
        .with_context(|| format!("parsing bind address {bind_addr:?}"))?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("binding to {addr}"))?;
    println!("Listening on http://{addr}");
    axum::serve(listener, router)
        .await
        .context("serving the HTTP API")?;

    Ok(())
}
