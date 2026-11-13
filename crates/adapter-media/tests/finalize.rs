//! Integration tests for [`FfmpegM4bWriter`] against the real `ffmpeg`
//! binary — not a mock, the same "prove the adapter actually works"
//! discipline `adapter-store`/`adapter-extract` used for their own real
//! round-trip tests. Generates real short WAV clips via ffmpeg itself
//! (`-f lavfi`), mixes them with [`M4bWriter::write`], then reads the
//! result back via `ffprobe` to confirm both the audio and the chapter
//! marks actually landed in the finished file.

use std::process::Stdio;

use adapter_media::FfmpegM4bWriter;
use app::ports::media::{M4bWriter, M4bWriterError};
use domain::{
    book::Chapter,
    duration::Millis,
    ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId},
    m4b::M4bSpec,
    transcript::{Rendered, Segment, SpeakerRef, Transcript},
    utterances::Utterance,
};
use tokio::process::Command;
use uuid::Uuid;

/// Generates a `duration_secs`-long silent WAV file at `path` via ffmpeg's
/// own `lavfi` silence source — a real, playable audio file, not a fixture
/// vendored into the repo.
async fn generate_silent_wav(path: &std::path::Path, duration_secs: u32) {
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            &format!("anullsrc=r=16000:cl=mono:d={duration_secs}"),
            path.to_str().unwrap(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .expect("ffmpeg must be installed to run this test");
    assert!(status.success(), "failed to generate a fixture clip");
}

fn segment(id: u32, chapter: u32, clip: ClipRef, duration_ms: u64) -> Segment {
    Segment {
        id: SegmentId::new(id),
        chapter: ChapterIdx::new(chapter),
        speaker: SpeakerRef::Narrator,
        text: "Hello, world!".to_owned(),
        render: Rendered {
            voice: VoiceId::parse("en-US-Jenny").unwrap(),
            utterance: Utterance::plain("Hello, world!"),
            clip,
            duration: Millis::new(duration_ms),
        },
    }
}

/// Runs `ffprobe` and returns its parsed chapter count and total duration
/// (seconds, truncated), so the test can assert on the finished file's
/// actual structure instead of just "a file exists".
async fn probe(path: &std::path::Path) -> (usize, f64) {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_chapters",
            "-show_entries",
            "format=duration",
            "-of",
            "json",
            path.to_str().unwrap(),
        ])
        .output()
        .await
        .expect("ffprobe must be installed to run this test");
    assert!(output.status.success(), "ffprobe failed to read the m4b");

    let stdout = String::from_utf8(output.stdout).unwrap();
    let chapter_count = stdout.matches("\"id\":").count();
    let duration = stdout
        .split("\"duration\": \"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("ffprobe output should include format.duration")
        .parse::<f64>()
        .expect("duration should parse as a float");

    (chapter_count, duration)
}

#[tokio::test]
async fn write_produces_a_playable_m4b_with_chapter_marks() {
    let temp = tempfile::tempdir().unwrap();

    let clip0 = temp.path().join("clip-0.wav");
    let clip1 = temp.path().join("clip-1.wav");
    generate_silent_wav(&clip0, 1).await;
    generate_silent_wav(&clip1, 2).await;

    let book_id = BookId::from_uuid(Uuid::nil());
    // A distinct id from the other test's, so the two tests' scratch files
    // (named from the transcript id, in the shared OS temp dir) can't
    // collide when `cargo test` runs them concurrently.
    let transcript_id = TranscriptId::from_uuid(Uuid::from_u128(1000));
    let clip_ref_0 = ClipRef::from_uuid(Uuid::from_u128(0));
    let clip_ref_1 = ClipRef::from_uuid(Uuid::from_u128(1));

    let transcript = Transcript::new(
        transcript_id,
        book_id,
        EngineId::parse("azure-tts").unwrap(),
        vec![],
        vec![
            segment(0, 0, clip_ref_0, 1000),
            segment(1, 1, clip_ref_1, 2000),
        ],
    )
    .unwrap();

    let chapters = vec![
        Chapter::new(Some("Prologue"), "...".to_owned()).unwrap(),
        Chapter::new(Some("Chapter 1"), "...".to_owned()).unwrap(),
    ];
    let spec = M4bSpec::build(&transcript, &chapters);

    let writer = FfmpegM4bWriter::new(temp.path().join("out"));
    let clip_handles = vec![
        clip0.to_str().unwrap().to_owned(),
        clip1.to_str().unwrap().to_owned(),
    ];

    let destination = writer
        .write(transcript_id, &spec, &clip_handles)
        .await
        .unwrap();
    assert!(
        std::path::Path::new(&destination)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("m4b")),
        "unexpected destination: {destination}"
    );

    let (chapter_count, duration_secs) = probe(std::path::Path::new(&destination)).await;
    assert_eq!(chapter_count, 2, "expected one chapter per source chapter");
    assert!(
        (2.5..3.5).contains(&duration_secs),
        "expected ~3s of muxed audio, got {duration_secs}"
    );
}

#[tokio::test]
async fn write_fails_cleanly_when_ffmpeg_is_missing() {
    let temp = tempfile::tempdir().unwrap();
    let clip = temp.path().join("clip-0.wav");
    generate_silent_wav(&clip, 1).await;

    let transcript_id = TranscriptId::from_uuid(Uuid::nil());
    let transcript = Transcript::new(
        transcript_id,
        BookId::from_uuid(Uuid::nil()),
        EngineId::parse("azure-tts").unwrap(),
        vec![],
        vec![segment(0, 0, ClipRef::from_uuid(Uuid::nil()), 1000)],
    )
    .unwrap();
    let spec = M4bSpec::build(&transcript, &[]);

    let writer =
        FfmpegM4bWriter::new(temp.path().join("out")).with_ffmpeg_binary("no-such-ffmpeg-binary");

    let err = writer
        .write(transcript_id, &spec, &[clip.to_str().unwrap().to_owned()])
        .await
        .unwrap_err();
    assert!(matches!(err, M4bWriterError(_)));
}
