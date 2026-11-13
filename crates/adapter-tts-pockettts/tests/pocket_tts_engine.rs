use std::num::NonZeroUsize;

use adapter_tts_pockettts::{PocketTtsEngine, Tier};
use app::ports::engine::TtsEngine;
use domain::{
    ids::VoiceId,
    pronunciation::Ipa,
    utterances::{IpaSpan, Utterance},
};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

fn voice(id: &str) -> VoiceId {
    VoiceId::parse(id).expect("valid voice id")
}

/// A `/health` response with both tiers present, letting each tier report
/// its own distinct worker count and `model_key`.
fn health_body(fast_total: usize, quality_total: usize) -> serde_json::Value {
    serde_json::json!({
        "status": "ok",
        "language": "english_18m_2026-10",
        "workers": {"total": fast_total, "busy": 0},
        "models": {
            "fast": {
                "language": "english_18m_2026-10",
                "model_key": "english_18m_2026-10",
                "workers": {"total": fast_total, "busy": 0},
            },
            "quality": {
                "language": "english",
                "model_key": "english",
                "workers": {"total": quality_total, "busy": 0},
            },
        },
    })
}

#[tokio::test]
async fn lists_voices_reported_by_the_service() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(ResponseTemplate::new(200).set_body_json(health_body(8, 8)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/voices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "voices": [
                {"id": "alba", "source": "builtin", "models": ["english_18m_2026-10", "english"]},
                {"id": "ryan", "source": "cloned", "models": ["english_18m_2026-10"]},
            ]
        })))
        .mount(&server)
        .await;

    let fast = PocketTtsEngine::new(reqwest::Client::new(), server.uri(), Tier::Fast);
    let quality = PocketTtsEngine::new(reqwest::Client::new(), server.uri(), Tier::Quality);

    assert_eq!(
        fast.list_voices().await.unwrap(),
        vec![voice("alba"), voice("ryan")]
    );
    assert_eq!(quality.list_voices().await.unwrap(), vec![voice("alba")]);
}

#[tokio::test]
async fn list_voices_surfaces_a_non_success_response() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(ResponseTemplate::new(200).set_body_json(health_body(8, 8)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/voices"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;

    let engine = PocketTtsEngine::new(reqwest::Client::new(), server.uri(), Tier::Fast);

    let error = engine.list_voices().await.unwrap_err();
    assert!(error.to_string().contains("500"));
}

#[tokio::test]
async fn list_voices_errors_when_health_is_missing_the_engines_tier() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "status": "ok",
            "language": "english",
            "workers": {"total": 8, "busy": 0},
            "models": {
                "fast": {
                    "language": "english_18m_2026-10",
                    "model_key": "english_18m_2026-10",
                    "workers": {"total": 8, "busy": 0},
                },
            },
        })))
        .mount(&server)
        .await;

    let engine = PocketTtsEngine::new(reqwest::Client::new(), server.uri(), Tier::Quality);

    let error = engine.list_voices().await.unwrap_err();
    assert!(error.to_string().contains("quality"));
}

#[tokio::test]
async fn reports_max_concurrency_from_the_services_worker_count() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(ResponseTemplate::new(200).set_body_json(health_body(4, 6)))
        .mount(&server)
        .await;

    let fast = PocketTtsEngine::new(reqwest::Client::new(), server.uri(), Tier::Fast);
    let quality = PocketTtsEngine::new(reqwest::Client::new(), server.uri(), Tier::Quality);

    assert_eq!(
        fast.max_concurrency().await.unwrap(),
        Some(NonZeroUsize::new(4).unwrap())
    );
    assert_eq!(
        quality.max_concurrency().await.unwrap(),
        Some(NonZeroUsize::new(6).unwrap())
    );
}

#[tokio::test]
async fn max_concurrency_is_none_when_the_service_reports_zero_workers() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(ResponseTemplate::new(200).set_body_json(health_body(0, 0)))
        .mount(&server)
        .await;

    let engine = PocketTtsEngine::new(reqwest::Client::new(), server.uri(), Tier::Fast);

    assert_eq!(engine.max_concurrency().await.unwrap(), None);
}

#[tokio::test]
async fn max_concurrency_surfaces_a_non_success_response() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;

    let engine = PocketTtsEngine::new(reqwest::Client::new(), server.uri(), Tier::Fast);

    let error = engine.max_concurrency().await.unwrap_err();
    assert!(error.to_string().contains("503"));
}

#[tokio::test]
async fn renders_an_utterance_to_the_destination_path() {
    let server = MockServer::start().await;
    let wav_bytes = b"not-really-a-wav-but-good-enough".to_vec();
    Mock::given(method("POST"))
        .and(path("/synthesize"))
        .and(wiremock::matchers::body_partial_json(
            serde_json::json!({"model": "fast"}),
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("X-Duration-Ms", "1234")
                .set_body_bytes(wav_bytes.clone()),
        )
        .mount(&server)
        .await;

    let engine = PocketTtsEngine::new(reqwest::Client::new(), server.uri(), Tier::Fast);
    let utterance = Utterance::plain("hello world");
    let dest_dir = tempfile::tempdir().expect("temp dir");
    let dest = dest_dir.path().join("clip.wav");

    let duration = engine
        .render(&utterance, &voice("alba"), dest.to_str().unwrap())
        .await
        .unwrap();

    assert_eq!(duration.get(), 1234);
    assert_eq!(std::fs::read(&dest).unwrap(), wav_bytes);
}

#[tokio::test]
async fn renders_with_the_quality_tier_when_configured() {
    let server = MockServer::start().await;
    let wav_bytes = b"not-really-a-wav-but-good-enough".to_vec();
    Mock::given(method("POST"))
        .and(path("/synthesize"))
        .and(wiremock::matchers::body_partial_json(
            serde_json::json!({"model": "quality"}),
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("X-Duration-Ms", "1234")
                .set_body_bytes(wav_bytes.clone()),
        )
        .mount(&server)
        .await;

    let engine = PocketTtsEngine::new(reqwest::Client::new(), server.uri(), Tier::Quality);
    let utterance = Utterance::plain("hello world");
    let dest_dir = tempfile::tempdir().expect("temp dir");
    let dest = dest_dir.path().join("clip.wav");

    let duration = engine
        .render(&utterance, &voice("alba"), dest.to_str().unwrap())
        .await
        .unwrap();

    assert_eq!(duration.get(), 1234);
    assert_eq!(std::fs::read(&dest).unwrap(), wav_bytes);
}

#[tokio::test]
async fn render_rejects_an_utterance_with_ipa_overrides_without_calling_the_service() {
    // No mock is registered and the base URL is unroutable: if `render`
    // tried to make an HTTP call here, the test would fail with a
    // connection error instead of the expected `IpaUnsupported` message.
    let engine = PocketTtsEngine::new(reqwest::Client::new(), "http://127.0.0.1:0", Tier::Fast);
    let utterance = Utterance::new(
        "Rust is fun".to_owned(),
        vec![IpaSpan {
            range: 0..4,
            ipa: Ipa::parse("/ɹʌst/").unwrap(),
        }],
    )
    .unwrap();
    let dest_dir = tempfile::tempdir().expect("temp dir");
    let dest = dest_dir.path().join("clip.wav");

    let error = engine
        .render(&utterance, &voice("alba"), dest.to_str().unwrap())
        .await
        .unwrap_err();

    assert!(error.to_string().contains("IPA"));
    assert!(!dest.exists());
}

#[tokio::test]
async fn render_surfaces_the_services_error_detail() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/synthesize"))
        .respond_with(
            ResponseTemplate::new(404)
                .set_body_json(serde_json::json!({"detail": "unknown voice: ghost"})),
        )
        .mount(&server)
        .await;

    let engine = PocketTtsEngine::new(reqwest::Client::new(), server.uri(), Tier::Fast);
    let utterance = Utterance::plain("hello");
    let dest_dir = tempfile::tempdir().expect("temp dir");
    let dest = dest_dir.path().join("clip.wav");

    let error = engine
        .render(&utterance, &voice("ghost"), dest.to_str().unwrap())
        .await
        .unwrap_err();

    assert!(error.to_string().contains("unknown voice: ghost"));
}
