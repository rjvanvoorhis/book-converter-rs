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
//! design). `EngineRegistry`/`VoiceCatalog`
//! use `app::testing`'s in-memory types too, but that's not a
//! simplification: both are documented, process-local caches by design,
//! rebuilt at startup via `RefreshVoices` against the real, live engine.
//!
//! Speaker detection runs `adapter-speakers`'s `QuoteSpeakerDetector`: the
//! optional `--ner-model-dir` flag points it at a `GLiNER` model directory
//! for NER-backed person mentions; without it, detection falls back to the
//! capitalization heuristic (still real quote attribution, just weaker
//! mention-finding).
//!
//! Finished m4b files can be published into an Audiobookshelf library
//! (`adapter-audiobookshelf`): give all of `--library-dir`, `--abs-url`,
//! `--abs-library-id` and `--abs-token` (or the `FORGE_ABS_TOKEN` env var,
//! to keep the token out of shell history), or none to disable publishing.
//! The same flags enable listing and importing that library's epubs that
//! have no audiobook yet.
//! Nothing checks at startup that Audiobookshelf is reachable; publishing
//! failures surface per job, and an unreachable server never stops
//! generation work.

use std::{net::SocketAddr, num::NonZeroUsize, path::PathBuf, sync::Arc};

use adapter_audiobookshelf::AudiobookshelfLibrary;
use adapter_extract::FileBookExtractor;
use adapter_http::AppState;
use adapter_media::{FfmpegM4bWriter, PcmClipAnalyzer};
use adapter_speakers::QuoteSpeakerDetector;
use adapter_store::{FileClipStore, FileVoiceSampleStore, SqliteStore};
use adapter_tts_pockettts::{PocketTtsEngine, Tier};
use anyhow::{Context, bail};
use app::{
    testing::{InMemoryEngineRegistry, InMemoryVoiceCatalog},
    use_cases::{catalog::RefreshVoices, job_control::FailInterruptedJobs},
};
use clap::Parser;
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

/// Audiobook Forge: the REST API and in-process job worker.
#[derive(clap::Parser)]
#[command(version, about)]
struct Cli {
    /// pocket-tts-adapter base URL.
    #[arg(long, default_value = "http://localhost:8000")]
    engine_url: String,
    /// Address the HTTP API listens on.
    #[arg(long, default_value = "127.0.0.1:3000")]
    bind_addr: SocketAddr,
    /// Data directory (database, clips, samples, finished m4b files).
    #[arg(long, default_value = "forge-out")]
    output_dir: PathBuf,
    /// `GLiNER` model directory for NER-backed speaker detection; omitted,
    /// detection is heuristic-only.
    #[arg(long)]
    ner_model_dir: Option<PathBuf>,
    #[command(flatten)]
    library: LibraryArgs,
}

/// Where finished audiobooks are published. All four, or none (publishing
/// disabled).
#[derive(clap::Args)]
struct LibraryArgs {
    /// The Audiobookshelf library folder as this machine sees it, e.g.
    /// Y:ic-library.
    #[arg(long)]
    library_dir: Option<PathBuf>,
    /// Audiobookshelf server URL, e.g. `http://192.168.0.206:13378`.
    #[arg(long)]
    abs_url: Option<String>,
    /// The Audiobookshelf library id (Settings -> Libraries, or GET
    /// /api/libraries).
    #[arg(long)]
    abs_library_id: Option<String>,
    /// An Audiobookshelf admin's API token.
    #[arg(long, env = "FORGE_ABS_TOKEN", hide_env_values = true)]
    abs_token: Option<String>,
}

struct LibraryConfig {
    dir: PathBuf,
    url: String,
    library_id: String,
    token: String,
}

impl LibraryArgs {
    /// Validates the all-or-nothing rule. `Ok(None)` when publishing isn't
    /// configured.
    fn config(self) -> anyhow::Result<Option<LibraryConfig>> {
        let Some(dir) = self.library_dir else {
            if self.abs_url.is_some() || self.abs_library_id.is_some() {
                bail!("--abs-url and --abs-library-id need --library-dir");
            }
            // A lone token may come from a globally exported env var.
            return Ok(None);
        };
        let missing: Vec<&str> = [
            ("--abs-url", self.abs_url.is_none()),
            ("--abs-library-id", self.abs_library_id.is_none()),
            ("--abs-token", self.abs_token.is_none()),
        ]
        .into_iter()
        .filter_map(|(name, absent)| absent.then_some(name))
        .collect();
        match (self.abs_url, self.abs_library_id, self.abs_token) {
            (Some(url), Some(library_id), Some(token)) => Ok(Some(LibraryConfig {
                dir,
                url,
                library_id,
                token,
            })),
            _ => bail!("--library-dir also needs: {}", missing.join(", ")),
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    // Validate the library flags first, so a bad combination fails before
    // anything is created, opened, or contacted.
    let library = cli.library.config()?;
    let engine_base_url = cli.engine_url;
    let output_dir = cli.output_dir;

    std::fs::create_dir_all(&output_dir)
        .with_context(|| format!("creating output directory {}", output_dir.display()))?;
    let uploads_dir = output_dir.join("uploads");
    std::fs::create_dir_all(&uploads_dir)
        .with_context(|| format!("creating uploads directory {}", uploads_dir.display()))?;

    let store = SqliteStore::open(output_dir.join("forge.db")).context("opening the store")?;
    // Jobs run in this process, so any left queued or running by the last
    // one will never finish. Fail them before accepting new work.
    let interrupted = FailInterruptedJobs::new(&store)
        .run_all("interrupted: the server restarted before this job finished")
        .await
        .context("failing jobs interrupted by the last shutdown")?;
    if !interrupted.is_empty() {
        println!(
            "Marked {} job(s) interrupted by the last shutdown as failed",
            interrupted.len()
        );
    }
    let clips = FileClipStore::new(output_dir.join("clips"));
    let samples = FileVoiceSampleStore::new(output_dir.join("samples"));
    let extractor = FileBookExtractor;
    let detector = if let Some(dir) = cli.ner_model_dir {
        QuoteSpeakerDetector::with_ner(&dir)
            .with_context(|| format!("loading GLiNER model from {}", dir.display()))?
    } else {
        println!(
            "No --ner-model-dir given: speaker detection is running heuristic-only. \
             Pass a GLiNER model directory to enable NER-backed person-mention \
             detection."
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
        PcmClipAnalyzer,
        engines,
        voices,
        NonZeroUsize::new(DEFAULT_CONCURRENCY).expect("constant is nonzero"),
        SegmentLimits {
            target_chars: TARGET_SEGMENT_CHARS,
        },
        uploads_dir,
    );
    let state = if let Some(c) = library {
        println!(
            "Publishing to {} (Audiobookshelf {}, library {})",
            c.dir.display(),
            c.url,
            c.library_id
        );
        let library = AudiobookshelfLibrary::new(http.clone(), c.url, c.library_id, c.token, c.dir);
        state.with_publisher(library.clone()).with_catalog(library)
    } else {
        println!(
            "No --library-dir given: publishing to an audiobook library, and importing \
             its ebooks, are disabled."
        );
        state
    };
    let router = adapter_http::router(state);

    let addr = cli.bind_addr;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("binding to {addr}"))?;
    println!("Listening on http://{addr}");
    axum::serve(listener, router)
        .await
        .context("serving the HTTP API")?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::LibraryArgs;

    fn args(
        dir: Option<&str>,
        url: Option<&str>,
        id: Option<&str>,
        token: Option<&str>,
    ) -> LibraryArgs {
        LibraryArgs {
            library_dir: dir.map(PathBuf::from),
            abs_url: url.map(str::to_owned),
            abs_library_id: id.map(str::to_owned),
            abs_token: token.map(str::to_owned),
        }
    }

    #[test]
    fn nothing_set_disables_publishing() {
        assert!(args(None, None, None, None).config().unwrap().is_none());
    }

    #[test]
    fn a_lone_token_is_ignored() {
        assert!(
            args(None, None, None, Some("t"))
                .config()
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn everything_set_configures_publishing() {
        let config = args(Some("lib"), Some("http://abs"), Some("id"), Some("tok"))
            .config()
            .unwrap()
            .unwrap();
        assert_eq!(config.dir, PathBuf::from("lib"));
        assert_eq!(config.url, "http://abs");
        assert_eq!(config.library_id, "id");
        assert_eq!(config.token, "tok");
    }

    #[test]
    fn a_dir_alone_names_everything_missing() {
        let err = args(Some("lib"), None, None, None)
            .config()
            .err()
            .unwrap()
            .to_string();
        assert!(
            err.contains("--abs-url, --abs-library-id, --abs-token"),
            "{err}"
        );
    }

    #[test]
    fn a_url_without_a_dir_is_an_error() {
        let err = args(None, Some("http://abs"), None, None)
            .config()
            .err()
            .unwrap()
            .to_string();
        assert!(err.contains("need --library-dir"), "{err}");
    }
}
