//! `M4bWriter` via the `ffmpeg` CLI (`tokio::process::Command`), and
//! `AudioProcessor` over rendered PCM clips ([`PcmClipAnalyzer`]: noise
//! artifacts and dead air).
//!
//! A finished m4b's path is a pure function of its [`TranscriptId`] —
//! `<output_dir>/<transcript>.m4b` — the same "handle computed from an id"
//! treatment `adapter-store`'s `FileClipStore` gives a clip's path from its
//! `ClipRef`.
//!
//! Clips are WAV and the destination is AAC, so every clip has to be
//! encoded, and ffmpeg's AAC encoder uses one core. To use the rest, the
//! book is cut into **parts** — runs of consecutive clips, never spanning a
//! chapter boundary, about [`DEFAULT_PART_TARGET`] long — and each part is
//! encoded by its own ffmpeg process, several at a time, to a raw AAC
//! (ADTS) file. The parts are then copied, in order, into the m4b by this
//! crate's own small MP4 writer (see [`mp4`] for why not ffmpeg's).
//!
//! Encoded parts are kept under `<output_dir>/parts/<transcript>/` while a
//! write is in progress, named by a hash of the clips they contain, and the
//! whole directory is deleted once the m4b is written. A write that is
//! stopped or fails leaves its finished parts behind, so the next attempt
//! reuses them and encodes only what is missing.
//!
//! [`M4bWriter::append`] builds on an existing m4b (one this crate wrote):
//! its leading chapters are copied, frame for frame and not re-encoded, and
//! only the new clips are encoded after them. The m4b being read is closed
//! before the new file is renamed over it, which Windows would refuse
//! otherwise; a rename that fails because another program has the file open
//! is reported as [`FfmpegM4bError::DestinationInUse`].
//!
//! Separately encoded parts cannot be joined sample-exactly: each begins
//! with one encoder priming frame and ends padded to a whole frame, which
//! adds roughly 60 ms of near-silence at every join. Joins fall between
//! segments, where speech already pauses. The chapter marks account for it:
//! each is placed where its first part actually starts in the finished
//! file, not at the clips' nominal durations, so they do not drift over a
//! long book.

mod adts;
mod analysis;
mod mp4;
mod mp4_read;
mod plan;

use std::{
    ffi::OsString,
    num::{NonZeroU32, NonZeroUsize},
    path::{Path, PathBuf},
    process::Stdio,
};

use app::ports::media::{
    AudioProcessor, AudioProcessorError, M4bBase, M4bWriter, M4bWriterError, MuxClip, MuxControl,
    MuxProgress,
};
use domain::{analysis::Finding, duration::Millis, ids::TranscriptId, m4b::M4bSpec};
use futures_util::{StreamExt, stream};
use tokio::process::Command;

pub use crate::mp4::Mp4Error;
use crate::plan::{Part, plan_parts};

/// How much audio one part aims to hold: short enough that a long book
/// yields many parts to spread across cores (and that re-encoding the part
/// around one regenerated segment is quick), long enough that the ~60 ms
/// each join adds stays negligible.
pub const DEFAULT_PART_TARGET: Millis = Millis::new(10 * 60 * 1000);

/// The AAC bitrate, in kbit/s, parts are encoded at. TTS clips are mono
/// speech at a low sample rate (24 kHz for pocket-tts, so nothing above
/// 12 kHz exists to preserve); ffmpeg's own default of ~128 kbit/s spends
/// most of its bits on nothing. 48 is about where ffmpeg's native AAC-LC
/// encoder stops sounding clean on speech — HE-AAC would go lower but
/// needs the non-free `libfdk_aac`, absent from ordinary ffmpeg builds.
pub const DEFAULT_BITRATE_KBPS: NonZeroU32 = NonZeroU32::new(48).unwrap();

/// Errors specific to shelling out to `ffmpeg`, wrapped into an opaque
/// [`M4bWriterError`] at the port boundary.
#[derive(Debug, thiserror::Error)]
pub enum FfmpegM4bError {
    /// The configured `ffmpeg` binary wasn't found.
    #[error("ffmpeg binary {binary:?} not found — install ffmpeg and ensure it's on PATH")]
    FfmpegNotFound {
        /// The binary name or path that couldn't be found.
        binary: String,
    },
    /// `ffmpeg` ran but exited with a failure status.
    #[error("ffmpeg exited with {status}: {stderr}")]
    FfmpegFailed {
        /// The process's exit status.
        status: std::process::ExitStatus,
        /// `ffmpeg`'s captured standard error.
        stderr: String,
    },
    /// `ffmpeg` exited successfully but the part it wrote isn't a readable
    /// AAC stream.
    #[error("ffmpeg wrote an unreadable audio part: {path}")]
    UnreadablePart {
        /// The part file that couldn't be read back.
        path: String,
    },
    /// Assembling the encoded parts into the m4b failed.
    #[error(transparent)]
    Container(#[from] Mp4Error),
    /// The finished file couldn't be put in place because the old one is
    /// open in another program.
    #[error(
        "{path} is open in another program (an audiobook server or player?); close it and finalize again"
    )]
    DestinationInUse {
        /// The m4b that couldn't be replaced.
        path: String,
    },
    /// Reading or writing a file (a part, a concat list) failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

fn err(error: FfmpegM4bError) -> M4bWriterError {
    M4bWriterError(Box::new(error))
}

fn io(error: std::io::Error) -> M4bWriterError {
    err(FfmpegM4bError::Io(error))
}

/// An [`M4bWriter`] backed by the `ffmpeg` binary.
#[derive(Clone)]
pub struct FfmpegM4bWriter {
    output_dir: PathBuf,
    ffmpeg: OsString,
    concurrency: NonZeroUsize,
    part_target: Millis,
    bitrate_kbps: NonZeroU32,
}

impl FfmpegM4bWriter {
    /// Creates a writer that places finished m4b files under `output_dir`
    /// (created, along with any missing parents, on first use rather than
    /// here, so construction itself can't fail), invokes `"ffmpeg"` found
    /// on `PATH`, encodes as many parts at once as the machine has cores,
    /// and encodes mono AAC at [`DEFAULT_BITRATE_KBPS`].
    pub fn new(output_dir: impl Into<PathBuf>) -> Self {
        Self {
            output_dir: output_dir.into(),
            ffmpeg: OsString::from("ffmpeg"),
            concurrency: std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN),
            part_target: DEFAULT_PART_TARGET,
            bitrate_kbps: DEFAULT_BITRATE_KBPS,
        }
    }

    /// Encodes at `kbps` kbit/s instead of [`DEFAULT_BITRATE_KBPS`].
    #[must_use]
    pub const fn with_bitrate(mut self, kbps: NonZeroU32) -> Self {
        self.bitrate_kbps = kbps;
        self
    }

    /// The encoder arguments every part gets, and — since they change what
    /// a part file contains — part of every part's name, so parts encoded
    /// with different settings are never mixed into one m4b.
    fn encode_args(&self) -> [String; 6] {
        [
            "-c:a".to_owned(),
            "aac".to_owned(),
            "-b:a".to_owned(),
            format!("{}k", self.bitrate_kbps),
            // Speech: downmix anything stereo rather than spend bits on a
            // second, near-identical channel.
            "-ac".to_owned(),
            "1".to_owned(),
        ]
    }

    /// Invokes a specific `ffmpeg` binary (a full path, or a different name)
    /// instead of the default `"ffmpeg"` on `PATH` — for tests that want to
    /// exercise the "ffmpeg is missing" error path without actually
    /// uninstalling it.
    #[must_use]
    pub fn with_ffmpeg_binary(mut self, ffmpeg: impl Into<OsString>) -> Self {
        self.ffmpeg = ffmpeg.into();
        self
    }

    /// Encodes at most `concurrency` parts at once, instead of one per core.
    #[must_use]
    pub const fn with_concurrency(mut self, concurrency: NonZeroUsize) -> Self {
        self.concurrency = concurrency;
        self
    }

    /// Aims for parts holding `target` of audio instead of
    /// [`DEFAULT_PART_TARGET`].
    #[must_use]
    pub const fn with_part_target(mut self, target: Millis) -> Self {
        self.part_target = target;
        self
    }

    fn path_for(&self, transcript: TranscriptId) -> PathBuf {
        self.output_dir.join(format!("{transcript}.m4b"))
    }

    fn parts_dir(&self, transcript: TranscriptId) -> PathBuf {
        self.output_dir.join("parts").join(transcript.to_string())
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.ffmpeg);
        // A cancelled or failed write drops its in-flight futures; ffmpeg
        // must not carry on encoding behind them.
        command
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .args(["-y", "-loglevel", "error"]);
        command
    }

    fn spawn_error(&self, error: std::io::Error) -> M4bWriterError {
        if error.kind() == std::io::ErrorKind::NotFound {
            err(FfmpegM4bError::FfmpegNotFound {
                binary: self.ffmpeg.to_string_lossy().into_owned(),
            })
        } else {
            io(error)
        }
    }

    /// Makes sure `part`'s encoded audio exists in `dir`, encoding it only
    /// if an earlier write didn't already leave it there.
    async fn ensure_part(
        &self,
        dir: &Path,
        part: &Part,
        clips: &[String],
    ) -> Result<PathBuf, M4bWriterError> {
        let clips = &clips[part.clips.clone()];
        let encode_args = self.encode_args();
        let stem = part_stem(&encode_args.join(" "), clips);
        let path = dir.join(format!("{stem}.aac"));

        if is_encoded_part(&path).await {
            return Ok(path);
        }

        let list = dir.join(format!("{stem}.txt"));
        let scratch = dir.join(format!("{stem}.aac.tmp"));
        tokio::fs::write(&list, concat_list_contents(clips))
            .await
            .map_err(io)?;
        let output = self
            .command()
            .args(["-f", "concat", "-safe", "0", "-i"])
            .arg(&list)
            .args(["-map", "0:a"])
            .args(&encode_args)
            .args(["-f", "adts"])
            .arg(&scratch)
            .output()
            .await;
        // Best-effort: a scratch file, not worth failing the write over.
        let _ = tokio::fs::remove_file(&list).await;

        let output = output.map_err(|error| self.spawn_error(error))?;
        if !output.status.success() {
            let _ = tokio::fs::remove_file(&scratch).await;
            return Err(err(FfmpegM4bError::FfmpegFailed {
                status: output.status,
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            }));
        }
        // Renamed into place only once complete, so an interrupted encode
        // can never be mistaken for a finished part by a later write.
        tokio::fs::rename(&scratch, &path).await.map_err(io)?;

        if !is_encoded_part(&path).await {
            return Err(err(FfmpegM4bError::UnreadablePart {
                path: path.to_string_lossy().into_owned(),
            }));
        }
        Ok(path)
    }

    /// [`Self::ensure_part`], tagged with the part's position in the plan
    /// so results arriving out of order can be put back in order.
    async fn ensure_indexed_part(
        &self,
        dir: &Path,
        index: usize,
        part: &Part,
        clips: &[String],
    ) -> Result<(usize, PathBuf), M4bWriterError> {
        let encoded = self.ensure_part(dir, part, clips).await?;
        Ok((index, encoded))
    }
}

impl M4bWriter for FfmpegM4bWriter {
    async fn write(
        &self,
        transcript: TranscriptId,
        spec: &M4bSpec,
        clips: &[MuxClip],
        progress: &dyn MuxProgress,
    ) -> Result<Option<String>, M4bWriterError> {
        self.build(transcript, None, spec, clips, progress).await
    }

    async fn append(
        &self,
        transcript: TranscriptId,
        base: &M4bBase,
        spec: &M4bSpec,
        clips: &[MuxClip],
        progress: &dyn MuxProgress,
    ) -> Result<Option<String>, M4bWriterError> {
        self.build(transcript, Some(base), spec, clips, progress)
            .await
    }
}

impl FfmpegM4bWriter {
    /// [`M4bWriter::write`] (no `base`) and [`M4bWriter::append`] (with one).
    #[allow(clippy::too_many_lines)]
    async fn build(
        &self,
        transcript: TranscriptId,
        base: Option<&M4bBase>,
        spec: &M4bSpec,
        clips: &[MuxClip],
        progress: &dyn MuxProgress,
    ) -> Result<Option<String>, M4bWriterError> {
        // The base is read first, before anything is encoded: a file that
        // can't be built on should fail in a moment, not after the encode.
        let source = match base {
            Some(base) => {
                let source = mp4_read::read(Path::new(&base.handle))
                    .await
                    .map_err(|error| err(error.into()))?;
                let found = source.chapter_starts.len().min(spec.chapters().len());
                if base.chapters > found {
                    return Err(err(Mp4Error::TooFewChapters {
                        path: base.handle.clone(),
                        wanted: base.chapters,
                        found,
                    }
                    .into()));
                }
                Some(source)
            }
            None => None,
        };
        let kept = base.map_or(0, |base| base.chapters);
        // Only what follows the kept chapters is encoded, so only that part
        // of the spec is planned.
        let tail = base.map(|_| spec.tail(kept));
        let planned = tail.as_ref().unwrap_or(spec);

        let parts_dir = self.parts_dir(transcript);
        tokio::fs::create_dir_all(&parts_dir).await.map_err(io)?;

        // ffmpeg's concat demuxer resolves a relative entry against the
        // *list file's own* directory, not this process's CWD, so anchor
        // every clip (lexically — no need to resolve symlinks) before it
        // goes into a list. The absolute path is also what a part's name
        // is hashed from.
        let handles = clips
            .iter()
            .map(|clip| {
                std::path::absolute(&clip.handle)
                    .map(|path| path.to_string_lossy().into_owned())
                    .map_err(io)
            })
            .collect::<Result<Vec<_>, _>>()?;

        let plan = plan_parts(planned, clips, self.part_target);

        let mut encoded: Vec<Option<PathBuf>> = plan.iter().map(|_| None).collect();
        {
            // Built up front (futures do nothing until polled) rather than
            // with `StreamExt::map`: a borrowing closure there defeats the
            // compiler's proof that this method's future is `Send`.
            let jobs: Vec<_> = plan
                .iter()
                .enumerate()
                .map(|(index, part)| self.ensure_indexed_part(&parts_dir, index, part, &handles))
                .collect();
            let mut encoding = stream::iter(jobs).buffer_unordered(self.concurrency.get());

            let mut clips_done = 0;
            while let Some(finished) = encoding.next().await {
                let (index, part) = finished?;
                clips_done += plan[index].clips.len();
                encoded[index] = Some(part);
                if progress.clips_encoded(clips_done).await == MuxControl::Stop {
                    // Dropping `encoding` on return kills every ffmpeg
                    // still running. Parts already finished stay for next
                    // time.
                    return Ok(None);
                }
            }
        }
        let encoded: Vec<PathBuf> = encoded
            .into_iter()
            .map(|part| part.expect("the loop above ran to the end, so every part is encoded"))
            .collect();

        let parts: Vec<mp4::PartFile<'_>> = plan
            .iter()
            .zip(&encoded)
            .map(|(part, path)| mp4::PartFile {
                path,
                clips: part.clips.len(),
            })
            .collect();
        let mut chapters = Vec::with_capacity(spec.chapters().len());
        // A chapter kept from the base starts where the file says it does.
        if let Some(source) = &source {
            for (mark, &start) in spec.chapters()[..kept].iter().zip(&source.chapter_starts) {
                chapters.push(mp4::Chapter {
                    title: mark.title.as_deref().unwrap_or_default(),
                    start: mp4::ChapterStart::Frame(start),
                });
            }
        }
        // A new chapter starts where the part that carries its mark does.
        for (first_part, part) in plan.iter().enumerate() {
            for mark in &planned.chapters()[part.marks.clone()] {
                chapters.push(mp4::Chapter {
                    title: mark.title.as_deref().unwrap_or_default(),
                    start: mp4::ChapterStart::Part(first_part),
                });
            }
        }
        // The base's audio up to where chapter `kept` begins, or all of it
        // if it has no more chapters.
        let base_audio = match (base, &source) {
            (Some(base), Some(source)) => Some(mp4::BaseAudio {
                path: Path::new(&base.handle),
                source,
                frames: source
                    .chapter_starts
                    .get(kept)
                    .copied()
                    .unwrap_or(source.sizes.len() as u64),
            }),
            _ => None,
        };

        // Written beside the destination and renamed over it at the end, so
        // a failed or abandoned write leaves an earlier finished m4b intact.
        let destination = self.path_for(transcript);
        let scratch = destination.with_extension("m4b.tmp");
        let tags = mp4::Tags {
            title: spec.title(),
            author: spec.author(),
        };
        match mp4::write(&scratch, base_audio, &parts, &chapters, &tags, progress).await {
            Ok(MuxControl::Continue) => {}
            Ok(MuxControl::Stop) => {
                let _ = tokio::fs::remove_file(&scratch).await;
                return Ok(None);
            }
            Err(error) => {
                let _ = tokio::fs::remove_file(&scratch).await;
                return Err(err(error.into()));
            }
        }
        // `mp4::write` has closed the base, which may be `destination`
        // itself: Windows would refuse to replace it otherwise.
        match tokio::fs::rename(&scratch, &destination).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                let _ = tokio::fs::remove_file(&scratch).await;
                return Err(err(FfmpegM4bError::DestinationInUse {
                    path: destination.to_string_lossy().into_owned(),
                }));
            }
            Err(error) => return Err(io(error)),
        }

        // The m4b is finished, so its parts will not be read again. Best-effort.
        let _ = tokio::fs::remove_dir_all(&parts_dir).await;
        Ok(Some(destination.to_string_lossy().into_owned()))
    }
}

/// Whether `path` holds a complete encoded part — if not (missing, or cut
/// short), it gets encoded afresh.
async fn is_encoded_part(path: &Path) -> bool {
    tokio::fs::read(path)
        .await
        .is_ok_and(|bytes| adts::is_valid(&bytes))
}

/// A part's file stem: a hash of the encoder settings and the clips it
/// holds, in order, so the same clips encoded the same way always map to
/// the same file and any change to either maps to a new one. FNV-1a 64,
/// written out because `std`'s `DefaultHasher` isn't stable across Rust
/// versions and these names persist on disk.
fn part_stem(encoding: &str, clips: &[String]) -> String {
    // 0xFF never occurs in UTF-8, so it cleanly separates paths.
    let bytes = encoding.bytes().chain(
        clips
            .iter()
            .flat_map(|clip| std::iter::once(0xFF).chain(clip.bytes())),
    );
    let hash = bytes.fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// Builds ffmpeg concat-demuxer file content listing `clips` in order,
/// escaping each path per the demuxer's own quoting rule (a literal `'` is
/// written `'\''`).
fn concat_list_contents(clips: &[String]) -> String {
    let mut out = String::new();
    for clip in clips {
        out.push_str("file '");
        out.push_str(&clip.replace('\'', "'\\''"));
        out.push_str("'\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{concat_list_contents, part_stem};

    #[test]
    fn concat_list_escapes_single_quotes() {
        let clips = vec!["/clips/it's-fine.wav".to_owned()];
        assert_eq!(
            concat_list_contents(&clips),
            "file '/clips/it'\\''s-fine.wav'\n"
        );
    }

    #[test]
    fn part_stem_depends_on_which_clips_and_their_order() {
        let stem = |clips: &[&str]| {
            let clips: Vec<String> = clips.iter().map(|&clip| clip.to_owned()).collect();
            part_stem("enc", &clips)
        };
        let ab = stem(&["a.wav", "b.wav"]);
        assert_eq!(ab, stem(&["a.wav", "b.wav"]));
        assert_ne!(ab, stem(&["b.wav", "a.wav"]));
        assert_ne!(ab, stem(&["a.wav", "c.wav"]));
        // The separator keeps "a" + "bc" distinct from "ab" + "c".
        assert_ne!(stem(&["a", "bc"]), stem(&["ab", "c"]));
    }

    #[test]
    fn part_stem_depends_on_the_encoder_settings() {
        let clips = vec!["a.wav".to_owned()];
        assert_ne!(
            part_stem("-c:a aac -b:a 48k -ac 1", &clips),
            part_stem("-c:a aac -b:a 64k -ac 1", &clips),
        );
    }
}

/// Why [`PcmClipAnalyzer`] couldn't analyze a clip, wrapped into an opaque
/// [`AudioProcessorError`] at the port boundary.
#[derive(Debug, thiserror::Error)]
pub enum ClipAnalysisError {
    /// The clip file couldn't be read.
    #[error("couldn't read clip {path:?}: {source}")]
    Read {
        /// The clip's handle.
        path: String,
        /// The underlying I/O failure.
        source: std::io::Error,
    },
    /// The clip isn't a mono 16-bit PCM WAV. Every clip this app renders
    /// is, so another format means something upstream changed; it is an
    /// error rather than "no findings" so the analysis can't look clean by
    /// accident.
    #[error("clip {path:?} can't be analyzed: {reason}")]
    Format {
        /// The clip's handle.
        path: String,
        /// What was wrong with the file.
        reason: String,
    },
    /// The analysis task panicked or was cancelled.
    #[error("clip analysis task failed: {0}")]
    Task(#[from] tokio::task::JoinError),
}

/// [`AudioProcessor`] over this app's rendered clips (mono 16-bit PCM WAV
/// files): finds noise artifacts and dead air.
#[derive(Debug, Default, Clone, Copy)]
pub struct PcmClipAnalyzer;

impl AudioProcessor for PcmClipAnalyzer {
    async fn probe(&self, clip: &str) -> Result<Vec<Finding>, AudioProcessorError> {
        let bytes = tokio::fs::read(clip).await.map_err(|source| {
            AudioProcessorError(Box::new(ClipAnalysisError::Read {
                path: clip.to_owned(),
                source,
            }))
        })?;
        let path = clip.to_owned();
        // Decoding and the FFTs are CPU-bound; keep them off the reactor.
        tokio::task::spawn_blocking(move || {
            let pcm = analysis::wav::read(&bytes).map_err(|error| ClipAnalysisError::Format {
                path,
                reason: error.to_string(),
            })?;
            Ok(analysis::analyze(&pcm))
        })
        .await
        .map_err(|error| AudioProcessorError(Box::new(ClipAnalysisError::Task(error))))?
        .map_err(|error: ClipAnalysisError| AudioProcessorError(Box::new(error)))
    }
}
