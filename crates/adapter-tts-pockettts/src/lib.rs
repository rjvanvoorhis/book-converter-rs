//! [`app::ports::engine::TtsEngine`] implemented by calling a running
//! `pocket-tts-adapter` REST service (see the `pocket-tts-adapter` Python
//! project): `GET /voices` and `GET /health` together for
//! [`TtsEngine::list_voices`] (the service lists voices per tier, so
//! filtering needs the tier's `model_key` from `/health`), `GET /health`
//! alone for [`TtsEngine::max_concurrency`], and `POST /synthesize` for
//! [`TtsEngine::render`].
//!
//! The service now loads two model tiers at once — a distilled "fast" model
//! and a higher-quality "quality" model, see [`Tier`] — and picks between
//! them per `/synthesize` call. This adapter requires that tiered service
//! version; the pre-tiering `/health`/`/voices` response shapes are not
//! supported.
//!
//! The service has no phoneme/IPA input, so this engine reports no
//! [`Capability`] and [`TtsEngine::render`] rejects any [`Utterance`] that
//! carries IPA spans rather than silently speaking the plain text instead.
//!
//! `destination` in [`TtsEngine::render`] is treated as a local filesystem
//! path: nothing in this workspace produces any other kind of handle yet
//! (`adapter-media`/`ClipStore` aren't built), so this is the simplest
//! interpretation available today, not a deliberate restriction on future
//! handle kinds.

use std::{collections::BTreeSet, num::NonZeroUsize};

use app::ports::engine::{TtsEngine, TtsEngineError};
use async_trait::async_trait;
use domain::{duration::Millis, engine::Capability, ids::VoiceId, utterances::Utterance};
use serde::{Deserialize, Serialize};

/// Failure modes specific to talking to a `pocket-tts-adapter` instance,
/// wrapped into a [`TtsEngineError`] at the [`TtsEngine`] boundary.
#[derive(Debug, thiserror::Error)]
enum PocketTtsError {
    #[error("request to pocket-tts-adapter failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("pocket-tts-adapter returned {status}: {detail}")]
    Api {
        status: reqwest::StatusCode,
        detail: String,
    },
    #[error("pocket-tts-adapter response is missing a usable X-Duration-Ms header")]
    MissingDuration,
    #[error("pocket-tts-adapter response had a non-numeric X-Duration-Ms header: {0}")]
    InvalidDuration(std::num::ParseIntError),
    #[error("pocket-tts-adapter returned an invalid voice id: {0}")]
    InvalidVoiceId(domain::ids::EmptyId),
    #[error("failed to write the rendered clip to {path}: {source}")]
    Write {
        path: String,
        source: std::io::Error,
    },
    #[error(
        "pocket-tts-adapter has no IPA markup support, but the utterance has {0} IPA override(s)"
    )]
    IpaUnsupported(usize),
    #[error("pocket-tts-adapter /health has no \"{0}\" tier entry")]
    MissingTier(&'static str),
}

fn engine_error(error: PocketTtsError) -> TtsEngineError {
    TtsEngineError(Box::new(error))
}

/// Which of the service's two model tiers this engine renders with.
///
/// One `pocket-tts-adapter` instance serves both tiers; register two
/// [`PocketTtsEngine`]s against the same base URL, one per tier, to
/// expose both as separate engines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// The distilled 18M-parameter model: ~2.5x the throughput, weaker
    /// prosody.
    Fast,
    /// The 100M-parameter model: better prosody, slower.
    Quality,
}

impl Tier {
    /// The wire name the service uses for this tier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Quality => "quality",
        }
    }
}

#[derive(Serialize)]
struct SynthesizeRequest<'a> {
    text: &'a str,
    voice: &'a str,
    model: &'static str,
}

#[derive(Deserialize)]
struct VoiceEntry {
    id: String,
    models: Vec<String>,
}

#[derive(Deserialize)]
struct VoicesResponse {
    voices: Vec<VoiceEntry>,
}

#[derive(Deserialize)]
struct ErrorBody {
    detail: String,
}

#[derive(Deserialize)]
struct HealthResponse {
    models: std::collections::HashMap<String, ModelInfo>,
}

#[derive(Deserialize)]
struct ModelInfo {
    model_key: String,
    workers: WorkersInfo,
}

#[derive(Deserialize)]
struct WorkersInfo {
    total: usize,
}

/// Turns a non-success response into a [`PocketTtsError::Api`], reading the
/// service's `{"detail": "..."}` body for a human-readable reason.
async fn into_success(response: reqwest::Response) -> Result<reqwest::Response, PocketTtsError> {
    if response.status().is_success() {
        return Ok(response);
    }
    let status = response.status();
    let detail = response
        .json::<ErrorBody>()
        .await
        .map_or_else(|_| "<no detail>".to_owned(), |body| body.detail);
    Err(PocketTtsError::Api { status, detail })
}

/// A [`TtsEngine`] that renders by calling a `pocket-tts-adapter` REST
/// service.
///
/// # Examples
///
/// ```no_run
/// use adapter_tts_pockettts::{PocketTtsEngine, Tier};
///
/// let engine = PocketTtsEngine::new(reqwest::Client::new(), "http://localhost:8000", Tier::Fast);
/// ```
pub struct PocketTtsEngine {
    http: reqwest::Client,
    base_url: String,
    tier: Tier,
}

impl PocketTtsEngine {
    /// Creates an engine that talks to the `pocket-tts-adapter` instance at
    /// `base_url` (e.g. `http://localhost:8000`) using `http`, rendering
    /// with the given `tier`.
    ///
    /// `http` is taken rather than constructed internally so callers can
    /// share one [`reqwest::Client`] (and its connection pool) across
    /// several engines, and configure timeouts themselves. Registering two
    /// [`PocketTtsEngine`]s against the same `base_url`, one per [`Tier`],
    /// should likewise share one cloned `http` client rather than build two.
    #[must_use]
    pub fn new(http: reqwest::Client, base_url: impl Into<String>, tier: Tier) -> Self {
        let base_url = base_url.into();
        let base_url = base_url
            .strip_suffix('/')
            .map_or_else(|| base_url.clone(), str::to_owned);
        Self {
            http,
            base_url,
            tier,
        }
    }

    /// `GET /health`, returning this engine's tier entry.
    async fn tier_info(&self) -> Result<ModelInfo, PocketTtsError> {
        let response = self
            .http
            .get(format!("{}/health", self.base_url))
            .send()
            .await?;
        let response = into_success(response).await?;
        let mut body: HealthResponse = response.json().await?;

        body.models
            .remove(self.tier.as_str())
            .ok_or(PocketTtsError::MissingTier(self.tier.as_str()))
    }
}

#[async_trait]
impl TtsEngine for PocketTtsEngine {
    fn capabilities(&self) -> BTreeSet<Capability> {
        BTreeSet::new()
    }

    async fn list_voices(&self) -> Result<Vec<VoiceId>, TtsEngineError> {
        let model_key = self.tier_info().await.map_err(engine_error)?.model_key;

        let response = self
            .http
            .get(format!("{}/voices", self.base_url))
            .send()
            .await
            .map_err(PocketTtsError::from)
            .map_err(engine_error)?;
        let response = into_success(response).await.map_err(engine_error)?;
        let body: VoicesResponse = response
            .json()
            .await
            .map_err(PocketTtsError::from)
            .map_err(engine_error)?;

        body.voices
            .into_iter()
            .filter(|entry| entry.models.contains(&model_key))
            .map(|entry| {
                VoiceId::parse(entry.id)
                    .map_err(PocketTtsError::InvalidVoiceId)
                    .map_err(engine_error)
            })
            .collect()
    }

    async fn max_concurrency(&self) -> Result<Option<NonZeroUsize>, TtsEngineError> {
        let info = self.tier_info().await.map_err(engine_error)?;

        // A pool can never actually have zero replicas (`ModelPool::load`
        // requires at least one), but treat a server that somehow reports
        // zero the same as "no opinion" rather than inventing an error for
        // an edge case the real service can't produce.
        Ok(NonZeroUsize::new(info.workers.total))
    }

    async fn render(
        &self,
        utterance: &Utterance,
        voice: &VoiceId,
        destination: &str,
    ) -> Result<Millis, TtsEngineError> {
        if !utterance.ipa_spans().is_empty() {
            return Err(engine_error(PocketTtsError::IpaUnsupported(
                utterance.ipa_spans().len(),
            )));
        }

        let response = self
            .http
            .post(format!("{}/synthesize", self.base_url))
            .json(&SynthesizeRequest {
                text: utterance.text(),
                voice: voice.as_str(),
                model: self.tier.as_str(),
            })
            .send()
            .await
            .map_err(PocketTtsError::from)
            .map_err(engine_error)?;
        let response = into_success(response).await.map_err(engine_error)?;

        let duration_ms: u64 = response
            .headers()
            .get("X-Duration-Ms")
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| engine_error(PocketTtsError::MissingDuration))?
            .parse()
            .map_err(PocketTtsError::InvalidDuration)
            .map_err(engine_error)?;

        let bytes = response
            .bytes()
            .await
            .map_err(PocketTtsError::from)
            .map_err(engine_error)?;
        tokio::fs::write(destination, &bytes)
            .await
            .map_err(|source| {
                engine_error(PocketTtsError::Write {
                    path: destination.to_owned(),
                    source,
                })
            })?;

        Ok(Millis::new(duration_ms))
    }
}
