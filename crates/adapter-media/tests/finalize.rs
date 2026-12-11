//! Integration tests for [`FfmpegM4bWriter`] against the real `ffmpeg`
//! binary — not a mock, the same "prove the adapter actually works"
//! discipline `adapter-store`/`adapter-extract` used for their own real
//! round-trip tests. Generates real short WAV clips via ffmpeg itself
//! (`-f lavfi`), mixes them with [`M4bWriter::write`], then reads the
//! result back via `ffprobe` to confirm both the audio and the chapter
//! marks actually landed in the finished file.

use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
    time::SystemTime,
};

use adapter_media::FfmpegM4bWriter;
use app::{
    ports::media::{M4bBase, M4bWriter, M4bWriterError, MuxClip, MuxControl, MuxProgress},
    testing::RecordingMuxProgress,
};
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
async fn generate_silent_wav(path: &Path, duration_secs: u32) {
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

fn segment(id: u32, chapter: u32, duration_ms: u64) -> Segment {
    Segment {
        id: SegmentId::new(id),
        chapter: ChapterIdx::new(chapter),
        speaker: SpeakerRef::Narrator,
        text: "Hello, world!".to_owned(),
        marks: domain::markup::Marks::none(),
        spoken: None,
        render: Rendered {
            voice: VoiceId::parse("en-US-Jenny").unwrap(),
            utterance: Utterance::plain("Hello, world!"),
            clip: ClipRef::from_uuid(Uuid::from_u128(u128::from(id))),
            duration: Millis::new(duration_ms),
        },
    }
}

/// A book of one-second clips, real WAV files under `dir`, with
/// `chapters[i]` giving the chapter of clip `i`. Returns what
/// [`M4bWriter::write`] takes.
async fn one_second_clips(
    dir: &Path,
    transcript_id: TranscriptId,
    chapters: &[u32],
) -> (M4bSpec, Vec<MuxClip>) {
    let mut segments = Vec::new();
    let mut clips = Vec::new();
    for (&chapter, id) in chapters.iter().zip(0..) {
        let path = dir.join(format!("clip-{id}.wav"));
        generate_silent_wav(&path, 1).await;
        segments.push(segment(id, chapter, 1000));
        clips.push(MuxClip {
            handle: path.to_str().unwrap().to_owned(),
            duration: Millis::new(1000),
        });
    }
    let transcript = Transcript::new(
        transcript_id,
        BookId::from_uuid(Uuid::nil()),
        EngineId::parse("azure-tts").unwrap(),
        vec![],
        segments,
    )
    .unwrap();
    let titles: Vec<Chapter> = (0..=chapters.iter().copied().max().unwrap_or(0))
        .map(|n| Chapter::new(Some(format!("Chapter {n}").as_str()), "...".to_owned()).unwrap())
        .collect();
    (M4bSpec::build(&transcript, &titles), clips)
}

/// What `ffprobe` reports about a finished file.
struct Probed {
    /// Each chapter's start, in seconds.
    chapter_starts: Vec<f64>,
    duration_secs: f64,
}

/// Runs `ffprobe` so a test can assert on the finished file's actual
/// structure instead of just "a file exists".
async fn probe(path: &Path) -> Probed {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration:chapter=start_time",
            "-of",
            "default=noprint_wrappers=1",
            path.to_str().unwrap(),
        ])
        .output()
        .await
        .expect("ffprobe must be installed to run this test");
    assert!(output.status.success(), "ffprobe failed to read the m4b");

    let stdout = String::from_utf8(output.stdout).unwrap();
    let values = |key: &str| -> Vec<f64> {
        stdout
            .lines()
            .filter_map(|line| line.trim().strip_prefix(key))
            .map(|value| value.parse().expect("ffprobe prints numbers"))
            .collect()
    };
    Probed {
        chapter_starts: values("start_time="),
        duration_secs: values("duration=")[0],
    }
}

/// The encoded parts kept for `transcript` under `out`, with when each was
/// last written.
fn parts(out: &Path, transcript: TranscriptId) -> Vec<(PathBuf, SystemTime)> {
    let mut parts: Vec<_> = std::fs::read_dir(out.join("parts").join(transcript.to_string()))
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (entry.path(), entry.metadata().unwrap().modified().unwrap())
        })
        .collect();
    parts.sort();
    parts
}

#[tokio::test]
async fn write_produces_a_playable_m4b_with_chapter_marks() {
    let temp = tempfile::tempdir().unwrap();
    // A distinct id per test, so their files can't collide when `cargo
    // test` runs them concurrently.
    let transcript_id = TranscriptId::from_uuid(Uuid::from_u128(1000));
    // Three chapters; the middle one is long enough to be cut in two at a
    // one-second part target, so this covers a join inside a chapter too.
    let (spec, clips) = one_second_clips(temp.path(), transcript_id, &[0, 1, 1, 1, 2]).await;

    let out = temp.path().join("out");
    let writer = FfmpegM4bWriter::new(&out)
        .with_part_target(Millis::new(2000))
        .with_concurrency(NonZeroUsize::new(3).unwrap());
    let progress = RecordingMuxProgress::default();

    let destination = writer
        .write(transcript_id, &spec, &clips, &progress)
        .await
        .unwrap()
        .expect("nothing asked the writer to stop");
    assert!(
        Path::new(&destination)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("m4b")),
        "unexpected destination: {destination}"
    );

    // Parts: [0], [1, 2], [3], [4] — one report as each finishes, in
    // whatever order, ending with every clip counted.
    let encoded = progress.encoded();
    assert_eq!(encoded.len(), 4, "one report per part: {encoded:?}");
    assert!(encoded.is_sorted(), "counts only grow: {encoded:?}");
    assert_eq!(encoded.last(), Some(&5));
    // Then the pass that writes the file, ending with every clip in it.
    let written = progress.written();
    assert!(written.is_sorted(), "counts only grow: {written:?}");
    assert_eq!(written.last(), Some(&5));
    assert!(
        !out.join("parts").join(transcript_id.to_string()).exists(),
        "a finished write removes its parts"
    );

    // The whole file decodes without a single complaint.
    let decoded = Command::new("ffmpeg")
        .args(["-v", "error", "-i", &destination, "-f", "null", "-"])
        .output()
        .await
        .unwrap();
    assert!(decoded.status.success());
    assert_eq!(String::from_utf8_lossy(&decoded.stderr), "");

    let probed = probe(Path::new(&destination)).await;
    assert!(
        (5.0..5.5).contains(&probed.duration_secs),
        "expected ~5s of audio plus a little at each join, got {}",
        probed.duration_secs
    );
    // Each chapter starts where its first part does: after one, then four,
    // seconds of audio, plus what the joins before it added.
    assert_eq!(probed.chapter_starts.len(), 3);
    assert!(probed.chapter_starts[0].abs() < f64::EPSILON);
    assert!((1.0..1.2).contains(&probed.chapter_starts[1]));
    assert!((4.0..4.4).contains(&probed.chapter_starts[2]));
}

#[tokio::test]
async fn write_tags_the_file_with_the_books_title_and_author() {
    let temp = tempfile::tempdir().unwrap();
    let transcript_id = TranscriptId::from_uuid(Uuid::from_u128(1500));
    let (spec, clips) = one_second_clips(temp.path(), transcript_id, &[0, 1]).await;
    let spec = spec.with_tags("A Tale: Twice Told", "Some One");

    let writer = FfmpegM4bWriter::new(temp.path().join("out"));
    let destination = writer
        .write(
            transcript_id,
            &spec,
            &clips,
            &RecordingMuxProgress::default(),
        )
        .await
        .unwrap()
        .expect("nothing asked the writer to stop");

    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format_tags",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(&destination)
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "ffprobe failed to read the m4b");
    let tags = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "TAG:title=A Tale: Twice Told",
        "TAG:album=A Tale: Twice Told",
        "TAG:artist=Some One",
        "TAG:album_artist=Some One",
        "TAG:genre=Audiobook",
        "TAG:media_type=2",
    ] {
        assert!(
            tags.lines().any(|line| line.trim() == expected),
            "missing {expected:?} in:
{tags}"
        );
    }
    // Chapters are still there alongside the tags.
    assert_eq!(probe(Path::new(&destination)).await.chapter_starts.len(), 2);
}

#[tokio::test]
async fn write_encodes_mono_at_the_speech_bitrate() {
    let temp = tempfile::tempdir().unwrap();
    let transcript_id = TranscriptId::from_uuid(Uuid::from_u128(1750));

    // Stereo noise, not silence: silence encodes to almost nothing at any
    // bitrate, so only a signal that fills the budget shows the cap — and
    // stereo shows the downmix.
    let clip = temp.path().join("noise.wav");
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "anoisesrc=r=24000:d=4",
            "-ac",
            "2",
        ])
        .arg(&clip)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .expect("ffmpeg must be installed to run this test");
    assert!(status.success(), "failed to generate a fixture clip");

    let transcript = Transcript::new(
        transcript_id,
        BookId::from_uuid(Uuid::nil()),
        EngineId::parse("azure-tts").unwrap(),
        vec![],
        vec![segment(0, 0, 4000)],
    )
    .unwrap();
    let spec = M4bSpec::build(&transcript, &[]);
    let clips = [MuxClip {
        handle: clip.to_str().unwrap().to_owned(),
        duration: Millis::new(4000),
    }];

    let destination = FfmpegM4bWriter::new(temp.path().join("out"))
        .write(
            transcript_id,
            &spec,
            &clips,
            &RecordingMuxProgress::default(),
        )
        .await
        .unwrap()
        .expect("nothing asked the writer to stop");

    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=channels,sample_rate,bit_rate",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(&destination)
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "ffprobe failed to read the m4b");
    let stream = String::from_utf8(output.stdout).unwrap();
    let value = |key: &str| -> u64 {
        stream
            .lines()
            .find_map(|line| line.trim().strip_prefix(key))
            .unwrap_or_else(|| panic!("no {key} in:\n{stream}"))
            .parse()
            .unwrap()
    };
    assert_eq!(value("channels="), 1, "stereo input is downmixed");
    assert_eq!(value("sample_rate="), 24_000, "the clips' rate is kept");
    let bit_rate = value("bit_rate=");
    assert!(
        (32_000..=60_000).contains(&bit_rate),
        "expected ~48 kbit/s, got {bit_rate}"
    );
}

#[tokio::test]
async fn a_stopped_write_keeps_its_parts_for_the_next_attempt() {
    let temp = tempfile::tempdir().unwrap();
    let transcript_id = TranscriptId::from_uuid(Uuid::from_u128(2000));
    let (spec, clips) = one_second_clips(temp.path(), transcript_id, &[0, 1, 2]).await;

    let out = temp.path().join("out");
    // One part at a time, so stopping at the first report leaves exactly
    // one finished.
    let writer = FfmpegM4bWriter::new(&out).with_concurrency(NonZeroUsize::MIN);
    let stopped = writer
        .write(
            transcript_id,
            &spec,
            &clips,
            &StopImmediately {
                reports: Mutex::new(0),
            },
        )
        .await
        .unwrap();
    assert_eq!(stopped, None);
    assert_eq!(
        parts(&out, transcript_id).len(),
        1,
        "the finished part is kept"
    );

    let destination = writer
        .write(
            transcript_id,
            &spec,
            &clips,
            &RecordingMuxProgress::default(),
        )
        .await
        .unwrap()
        .expect("nothing asked the writer to stop");
    assert!(
        !out.join("parts").join(transcript_id.to_string()).exists(),
        "a finished write removes its parts"
    );

    let probed = probe(Path::new(&destination)).await;
    assert_eq!(probed.chapter_starts.len(), 3);
    assert!((3.0..3.4).contains(&probed.duration_secs));
}

/// Tells the writer to stop at the first report.
struct StopImmediately {
    reports: Mutex<usize>,
}

#[async_trait::async_trait]
impl MuxProgress for StopImmediately {
    async fn clips_encoded(&self, _count: usize) -> MuxControl {
        *self.reports.lock().unwrap() += 1;
        MuxControl::Stop
    }

    async fn clips_written(&self, _count: usize) -> MuxControl {
        *self.reports.lock().unwrap() += 1;
        MuxControl::Stop
    }
}

#[tokio::test]
async fn write_abandons_the_mux_when_told_to_stop() {
    let temp = tempfile::tempdir().unwrap();
    let transcript_id = TranscriptId::from_uuid(Uuid::from_u128(3000));
    let (spec, clips) = one_second_clips(temp.path(), transcript_id, &[0, 1, 2]).await;

    let out = temp.path().join("out");
    let writer = FfmpegM4bWriter::new(&out).with_concurrency(NonZeroUsize::MIN);
    let progress = StopImmediately {
        reports: Mutex::new(0),
    };

    let written = writer
        .write(transcript_id, &spec, &clips, &progress)
        .await
        .unwrap();

    assert_eq!(written, None);
    assert_eq!(*progress.reports.lock().unwrap(), 1, "no report after Stop");
    assert!(!out.join(format!("{transcript_id}.m4b")).exists());
}

#[tokio::test]
async fn write_fails_cleanly_when_ffmpeg_is_missing() {
    let temp = tempfile::tempdir().unwrap();
    let transcript_id = TranscriptId::from_uuid(Uuid::from_u128(4000));
    let (spec, clips) = one_second_clips(temp.path(), transcript_id, &[0]).await;

    let writer =
        FfmpegM4bWriter::new(temp.path().join("out")).with_ffmpeg_binary("no-such-ffmpeg-binary");

    let err = writer
        .write(
            transcript_id,
            &spec,
            &clips,
            &RecordingMuxProgress::default(),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, M4bWriterError(_)));
    assert!(err.to_string().contains("not found"), "{err}");
}

/// Each chapter's title, as `ffprobe` reads it back from the file.
async fn chapter_titles(path: &Path) -> Vec<String> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "chapter_tags=title",
            "-of",
            "default=noprint_wrappers=1",
            path.to_str().unwrap(),
        ])
        .output()
        .await
        .expect("ffprobe must be installed to run this test");
    assert!(output.status.success(), "ffprobe failed to read the m4b");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| line.trim().strip_prefix("TAG:title="))
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn append_keeps_leading_chapters_and_replaces_the_rest() {
    let temp = tempfile::tempdir().unwrap();
    let transcript_id = TranscriptId::from_uuid(Uuid::from_u128(5000));
    let out = temp.path().join("out");
    let writer = FfmpegM4bWriter::new(&out);

    // A three-chapter book, one second each.
    let first_dir = temp.path().join("first");
    std::fs::create_dir_all(&first_dir).unwrap();
    let (spec, clips) = one_second_clips(&first_dir, transcript_id, &[0, 1, 2]).await;
    let destination = writer
        .write(
            transcript_id,
            &spec,
            &clips,
            &RecordingMuxProgress::default(),
        )
        .await
        .unwrap()
        .expect("nothing asked the writer to stop");
    let original = probe(Path::new(&destination)).await;
    assert_eq!(original.chapter_starts.len(), 3);

    // The same transcript, now four chapters: keep the first two of the
    // file, and give the writer new audio for chapters 2 and 3.
    let second_dir = temp.path().join("second");
    std::fs::create_dir_all(&second_dir).unwrap();
    let (spec, new_clips) = one_second_clips(&second_dir, transcript_id, &[0, 1, 2, 3]).await;
    let base = M4bBase {
        handle: destination.clone(),
        chapters: 2,
    };
    let appended = writer
        .append(
            transcript_id,
            &base,
            &spec,
            &new_clips[2..],
            &RecordingMuxProgress::default(),
        )
        .await
        .unwrap()
        .expect("nothing asked the writer to stop");
    assert_eq!(appended, destination, "the m4b is replaced in place");

    // The whole file decodes without a single complaint.
    let decoded = Command::new("ffmpeg")
        .args(["-v", "error", "-i", &appended, "-f", "null", "-"])
        .output()
        .await
        .unwrap();
    assert!(decoded.status.success());
    assert_eq!(String::from_utf8_lossy(&decoded.stderr), "");

    assert_eq!(
        chapter_titles(Path::new(&appended)).await,
        ["Chapter 0", "Chapter 1", "Chapter 2", "Chapter 3"]
    );
    let probed = probe(Path::new(&appended)).await;
    assert_eq!(probed.chapter_starts.len(), 4);
    for kept in 0..2 {
        assert!(
            (probed.chapter_starts[kept] - original.chapter_starts[kept]).abs() < 0.001,
            "chapter {kept} moved: {} then {}",
            original.chapter_starts[kept],
            probed.chapter_starts[kept]
        );
    }
    assert!(
        (4.0..4.6).contains(&probed.duration_secs),
        "expected ~4s of audio plus a little at each join, got {}",
        probed.duration_secs
    );
}
