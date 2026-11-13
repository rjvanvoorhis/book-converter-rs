//! `VoiceSampleStore` via deterministic filesystem paths.
//!
//! A sample's path is a pure function of its `(EngineId, VoiceId)` —
//! `<samples_dir>/<sanitized engine>/<sanitized voice>.wav` — the same
//! "reserve and get both just compute it" treatment [`crate::clip::FileClipStore`]
//! gives a `ClipRef`. The one real difference: a `ClipRef` is always an
//! internally-minted UUID, but an `EngineId`/`VoiceId` is an arbitrary
//! string (engine-chosen, or a user-chosen flavor name) — building a path
//! directly from one risks directory traversal (e.g. a voice id containing
//! `../`), so [`sanitize`] maps every character outside `[A-Za-z0-9_-]` to
//! `_` before either id is used as a path segment.

use std::path::{Path, PathBuf};

use app::ports::media::{VoiceSampleStore, VoiceSampleStoreError};
use domain::ids::{EngineId, VoiceId};

fn err(e: std::io::Error) -> VoiceSampleStoreError {
    VoiceSampleStoreError(Box::new(e))
}

fn sanitize(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// A [`VoiceSampleStore`] rooted at a directory on the local filesystem.
#[derive(Clone)]
pub struct FileVoiceSampleStore {
    samples_dir: PathBuf,
}

impl FileVoiceSampleStore {
    /// Creates a store rooted at `samples_dir`, which is created (along
    /// with any missing parent directories) on first use rather than here,
    /// so construction itself can't fail.
    pub fn new(samples_dir: impl Into<PathBuf>) -> Self {
        Self {
            samples_dir: samples_dir.into(),
        }
    }

    fn path_for(&self, engine: &EngineId, voice: &VoiceId) -> PathBuf {
        self.samples_dir
            .join(sanitize(engine.as_str()))
            .join(format!("{}.wav", sanitize(voice.as_str())))
    }
}

impl VoiceSampleStore for FileVoiceSampleStore {
    async fn get(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> Result<Option<String>, VoiceSampleStoreError> {
        let path = self.path_for(&engine, &voice);
        if tokio::fs::try_exists(&path).await.map_err(err)? {
            Ok(Some(path_to_string(&path)))
        } else {
            Ok(None)
        }
    }

    async fn reserve(
        &self,
        engine: EngineId,
        voice: VoiceId,
    ) -> Result<String, VoiceSampleStoreError> {
        let path = self.path_for(&engine, &voice);
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(err)?;
        }
        Ok(path_to_string(&path))
    }
}

fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::sanitize;

    #[test]
    fn sanitize_strips_path_traversal_characters() {
        assert_eq!(sanitize("en-US-Jenny"), "en-US-Jenny");
        assert_eq!(sanitize("../../etc/passwd"), "______etc_passwd");
    }
}
