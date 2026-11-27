//! `PcmClipAnalyzer` through the `AudioProcessor` port, on WAV files written
//! at test time.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

use std::{f64::consts::TAU, path::Path};

use adapter_media::PcmClipAnalyzer;
use app::ports::media::AudioProcessor;
use domain::analysis::IssueKind;

const RATE: u32 = 24_000;

/// A mono/stereo 16-bit PCM WAV file.
fn write_wav(path: &Path, channels: u16, samples: &[i16]) {
    let body: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(36 + u32::try_from(body.len()).unwrap()).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * u32::from(channels) * 2).to_le_bytes());
    out.extend_from_slice(&(channels * 2).to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&u32::try_from(body.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&body);
    std::fs::write(path, out).unwrap();
}

fn count(seconds: f64) -> usize {
    (f64::from(RATE) * seconds).round() as usize
}

fn silence(seconds: f64) -> Vec<i16> {
    vec![0; count(seconds)]
}

/// A tone, with a little deterministic noise on top.
fn tone(freq: f64, seconds: f64, noise: f64) -> Vec<i16> {
    let mut state = 0x5EED_u64;
    (0..count(seconds))
        .map(|n| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let jitter = ((state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * noise;
            let t = n as f64 / f64::from(RATE);
            (8000.0 * (TAU * freq * t).sin() + jitter) as i16
        })
        .collect()
}

/// 200 ms bursts at varying pitch, each followed by 100 ms of silence.
fn syllables(seconds: f64) -> Vec<i16> {
    let mut out = Vec::new();
    let mut k = 0;
    while out.len() < count(seconds) {
        out.extend(tone(150.0 + 25.0 * f64::from(k % 9), 0.2, 0.0));
        out.extend(silence(0.1));
        k += 1;
    }
    out.truncate(count(seconds));
    out
}

async fn probe(
    dir: &Path,
    name: &str,
    channels: u16,
    samples: &[i16],
) -> Vec<domain::analysis::Finding> {
    let path = dir.join(name);
    write_wav(&path, channels, samples);
    PcmClipAnalyzer.probe(path.to_str().unwrap()).await.unwrap()
}

#[tokio::test]
async fn a_clean_clip_has_no_findings() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        probe(dir.path(), "clean.wav", 1, &syllables(15.0))
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_four_second_silence_is_dead_air() {
    let dir = tempfile::tempdir().unwrap();
    let mut samples = syllables(6.0);
    samples.extend(silence(4.0));
    samples.extend(syllables(6.0));

    let findings = probe(dir.path(), "gap.wav", 1, &samples).await;
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].kind, IssueKind::DeadAir);
    let length = findings[0].range.end.get() - findings[0].range.start.get();
    assert!((3900..=4300).contains(&length), "{length} ms");
}

#[tokio::test]
async fn a_tonal_tail_is_a_noise_artifact() {
    let dir = tempfile::tempdir().unwrap();
    let mut samples = syllables(15.0);
    samples.extend(tone(220.0, 6.0, 60.0));

    let findings = probe(dir.path(), "tail.wav", 1, &samples).await;
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].kind, IssueKind::NoiseArtifact);
    assert!(findings[0].range.start.get() >= 14_900);
}

#[tokio::test]
async fn a_stereo_file_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stereo.wav");
    write_wav(&path, 2, &[0; 4800]);
    assert!(PcmClipAnalyzer.probe(path.to_str().unwrap()).await.is_err());
}

#[tokio::test]
async fn a_missing_file_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nope.wav");
    assert!(PcmClipAnalyzer.probe(path.to_str().unwrap()).await.is_err());
}
