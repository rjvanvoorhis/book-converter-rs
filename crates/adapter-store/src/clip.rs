//! `ClipStore` via deterministic filesystem paths.
//!
//! A clip's path is a pure function of its [`ClipRef`] — `<clips_dir>/<clip>.wav`
//! — so there's no mapping to persist at all, `SQLite` or otherwise:
//! `reserve` and `get` both just compute it. `get` additionally checks the
//! file actually exists, since "no such clip" means nothing was ever
//! rendered to that path yet.

use std::path::{Path, PathBuf};

use app::ports::media::{ClipStore, ClipStoreError};
use domain::ids::ClipRef;

fn err(e: std::io::Error) -> ClipStoreError {
    ClipStoreError(Box::new(e))
}

/// A [`ClipStore`] rooted at a directory on the local filesystem.
#[derive(Clone)]
pub struct FileClipStore {
    clips_dir: PathBuf,
}

impl FileClipStore {
    /// Creates a store rooted at `clips_dir`, which is created (along with
    /// any missing parent directories) on first use rather than here, so
    /// construction itself can't fail.
    pub fn new(clips_dir: impl Into<PathBuf>) -> Self {
        Self {
            clips_dir: clips_dir.into(),
        }
    }

    fn path_for(&self, clip: ClipRef) -> PathBuf {
        self.clips_dir.join(format!("{clip}.wav"))
    }
}

impl ClipStore for FileClipStore {
    async fn get(&self, clip: ClipRef) -> Result<Option<String>, ClipStoreError> {
        let path = self.path_for(clip);
        if tokio::fs::try_exists(&path).await.map_err(err)? {
            Ok(Some(path_to_string(&path)))
        } else {
            Ok(None)
        }
    }

    async fn reserve(&self, clip: ClipRef) -> Result<String, ClipStoreError> {
        let path = self.path_for(clip);
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(err)?;
        }
        Ok(path_to_string(&path))
    }

    async fn delete(&self, clip: ClipRef) -> Result<(), ClipStoreError> {
        match tokio::fs::remove_file(self.path_for(clip)).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(err(e)),
            _ => Ok(()),
        }
    }
}

fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
