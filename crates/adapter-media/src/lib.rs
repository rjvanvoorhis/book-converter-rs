//! `M4bWriter` via the `ffmpeg` CLI (`tokio::process::Command`) — this
//! workspace's first dependency on an external binary rather than a Rust
//! crate.
//!
//! A finished m4b's path is a pure function of its [`TranscriptId`] —
//! `<output_dir>/<transcript>.m4b` — the same "handle computed from an id"
//! treatment `adapter-store`'s `FileClipStore` gives a clip's path from its
//! `ClipRef`. Muxing itself always re-encodes every clip from scratch via
//! ffmpeg's concat demuxer (clips are WAV; the destination is AAC in an mp4
//! container, so stream-copying isn't an option) and embeds `M4bSpec`'s
//! chapter marks via ffmpeg's own metadata-file format — see
//! `docs/architecture.md`'s Decisions for why this is a full rebuild only,
//! never a partial splice.

use std::{
    ffi::OsString,
    fmt::Write as _,
    path::{Path, PathBuf},
};

use app::ports::media::{M4bWriter, M4bWriterError};
use domain::{ids::TranscriptId, m4b::M4bSpec};
use tokio::process::Command;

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
    /// Reading or writing a temporary file (the concat list or chapter
    /// metadata) failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

fn err(e: FfmpegM4bError) -> M4bWriterError {
    M4bWriterError(Box::new(e))
}

/// An [`M4bWriter`] backed by the `ffmpeg` binary.
#[derive(Clone)]
pub struct FfmpegM4bWriter {
    output_dir: PathBuf,
    ffmpeg: OsString,
}

impl FfmpegM4bWriter {
    /// Creates a writer that places finished m4b files under `output_dir`
    /// (created, along with any missing parents, on first use rather than
    /// here, so construction itself can't fail) and invokes `"ffmpeg"` found
    /// on `PATH`.
    pub fn new(output_dir: impl Into<PathBuf>) -> Self {
        Self {
            output_dir: output_dir.into(),
            ffmpeg: OsString::from("ffmpeg"),
        }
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

    fn path_for(&self, transcript: TranscriptId) -> PathBuf {
        self.output_dir.join(format!("{transcript}.m4b"))
    }

    async fn run_ffmpeg(
        &self,
        concat_list: &Path,
        metadata_file: &Path,
        destination: &Path,
    ) -> Result<(), M4bWriterError> {
        let output = Command::new(&self.ffmpeg)
            .args([
                "-y".as_ref(),
                "-f".as_ref(),
                "concat".as_ref(),
                "-safe".as_ref(),
                "0".as_ref(),
                "-i".as_ref(),
                concat_list.as_os_str(),
                "-i".as_ref(),
                metadata_file.as_os_str(),
                "-map_metadata".as_ref(),
                "1".as_ref(),
                "-map_chapters".as_ref(),
                "1".as_ref(),
                "-map".as_ref(),
                "0:a".as_ref(),
                "-c:a".as_ref(),
                "aac".as_ref(),
                destination.as_os_str(),
            ])
            .output()
            .await
            .map_err(|io_err| {
                if io_err.kind() == std::io::ErrorKind::NotFound {
                    err(FfmpegM4bError::FfmpegNotFound {
                        binary: self.ffmpeg.to_string_lossy().into_owned(),
                    })
                } else {
                    err(FfmpegM4bError::Io(io_err))
                }
            })?;

        if output.status.success() {
            Ok(())
        } else {
            Err(err(FfmpegM4bError::FfmpegFailed {
                status: output.status,
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            }))
        }
    }
}

impl M4bWriter for FfmpegM4bWriter {
    async fn write(
        &self,
        transcript: TranscriptId,
        spec: &M4bSpec,
        clips: &[String],
    ) -> Result<String, M4bWriterError> {
        tokio::fs::create_dir_all(&self.output_dir)
            .await
            .map_err(|io_err| err(FfmpegM4bError::Io(io_err)))?;

        let destination = self.path_for(transcript);
        let concat_list = std::env::temp_dir().join(format!("forge-{transcript}-concat.txt"));
        let metadata_file = std::env::temp_dir().join(format!("forge-{transcript}-chapters.txt"));

        // ffmpeg's concat demuxer resolves a relative entry in this list
        // against the *list file's own* directory, not this process's CWD
        // — and the list file always lives in the OS temp dir (above), not
        // wherever a relative `clip` handle (from `FileClipStore`, under a
        // possibly-relative `output_dir`) was meant to be relative to.
        // Absolutizing here (lexically — these clips already exist, but
        // there's no need to resolve symlinks, just to anchor the path)
        // sidesteps that mismatch regardless of where either side's
        // relative path was rooted.
        let absolute_clips = clips
            .iter()
            .map(|clip| {
                std::path::absolute(clip)
                    .map(|p| p.to_string_lossy().into_owned())
                    .map_err(|io_err| err(FfmpegM4bError::Io(io_err)))
            })
            .collect::<Result<Vec<_>, _>>()?;

        tokio::fs::write(&concat_list, concat_list_contents(&absolute_clips))
            .await
            .map_err(|io_err| err(FfmpegM4bError::Io(io_err)))?;
        tokio::fs::write(&metadata_file, metadata_contents(spec))
            .await
            .map_err(|io_err| err(FfmpegM4bError::Io(io_err)))?;

        let result = self
            .run_ffmpeg(&concat_list, &metadata_file, &destination)
            .await;

        // Best-effort cleanup regardless of outcome — these are scratch
        // files, not something worth failing the whole write over.
        let _ = tokio::fs::remove_file(&concat_list).await;
        let _ = tokio::fs::remove_file(&metadata_file).await;

        result?;
        Ok(destination.to_string_lossy().into_owned())
    }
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

/// Builds an ffmpeg metadata-format (`;FFMETADATA1`) file encoding `spec`'s
/// chapter marks, in millisecond timebase.
fn metadata_contents(spec: &M4bSpec) -> String {
    let mut out = String::from(";FFMETADATA1\n");
    for mark in spec.chapters() {
        out.push_str("[CHAPTER]\nTIMEBASE=1/1000\n");
        let _ = writeln!(out, "START={}", mark.start.get());
        let _ = writeln!(out, "END={}", mark.end.get());
        if let Some(title) = &mark.title {
            let _ = writeln!(out, "title={}", escape_metadata(title));
        }
    }
    out
}

/// Escapes `=`, `;`, `#`, `\`, and newlines in a metadata value, per
/// ffmpeg's metadata-format escaping rule.
fn escape_metadata(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if matches!(c, '=' | ';' | '#' | '\\' | '\n') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{concat_list_contents, escape_metadata};

    #[test]
    fn concat_list_escapes_single_quotes() {
        let clips = vec!["/clips/it's-fine.wav".to_owned()];
        assert_eq!(
            concat_list_contents(&clips),
            "file '/clips/it'\\''s-fine.wav'\n"
        );
    }

    #[test]
    fn escape_metadata_escapes_special_characters() {
        assert_eq!(
            escape_metadata("Ch. 1: A=B; #tag"),
            "Ch. 1: A\\=B\\; \\#tag"
        );
    }
}
