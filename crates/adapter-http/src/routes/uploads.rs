//! `POST /uploads`: the only way the web UI feeds `ExtractBook` a source
//! file, so a user never has to type a server-side filesystem path
//! themselves. Browsers can't hand over a real absolute path from a file
//! picker (security sandboxing), so the UI instead uploads the file's
//! bytes here; this handler writes them under `AppState::uploads_dir` and
//! hands back the resulting path, which the UI then passes straight into
//! `POST /jobs`'s existing `ExtractionSource::Epub`/`Ao3`/`Folder { path }` —
//! `app`/`adapter-extract` are unchanged, since they already only ever
//! needed *a* path, never where it came from.
//!
//! Each upload gets a fresh directory (named by a `Uuid` minted directly
//! here, not through `IdGenerator`: this id never becomes a domain
//! identity, it's purely a storage-collision-avoidance detail, the same
//! kind of adapter-local concern `FileClipStore`'s clip paths already are).
#![allow(clippy::missing_errors_doc)]

use std::path::{Component, Path, PathBuf};

use axum::Json;
use axum::extract::{Multipart, State};
use serde::Serialize;

use crate::{error::ApiError, state::AppState};

#[derive(Serialize)]
pub struct UploadDto {
    /// The server-side path to hand back into `ExtractionSource::Epub`/`Ao3`
    /// (a file) or `ExtractionSource::Folder` (a directory), depending on
    /// which `kind` (`"epub"`, `"ao3"`, or `"folder"`) was uploaded.
    pub path: String,
}

/// Rejects a path component a client could use to escape the upload's own
/// directory (`..`, `.`, an empty segment, or anything that isn't a plain
/// filename — no absolute paths, no drive letters, no root).
fn sanitize_component(raw: &str) -> Result<&str, ApiError> {
    let trimmed = raw.trim();
    match Path::new(trimmed)
        .components()
        .collect::<Vec<_>>()
        .as_slice()
    {
        [Component::Normal(_)] if !trimmed.is_empty() => Ok(trimmed),
        _ => Err(ApiError::bad_request(format!(
            "invalid file name in upload: {raw:?}"
        ))),
    }
}

/// Validates every component of a client-supplied relative path (a
/// directory-upload's `webkitRelativePath`) and rebuilds it under `root`,
/// dropping the *first* segment. `webkitRelativePath` always prefixes every
/// file with the name of the directory the user picked (e.g.
/// `mybook/chapter1.txt`), but `adapter_extract::folder::extract` reads
/// `.txt` files directly inside the directory it's given — one level, no
/// recursion — so `root` itself has to play the role of "the picked
/// directory"; keeping that leading name would nest every file one level
/// too deep for the extractor to see. A bare filename with no separator at
/// all (the web UI's fallback for a browser with no `webkitRelativePath`
/// support) has no such prefix to drop.
fn resolve_relative(root: &Path, relative: &str) -> Result<PathBuf, ApiError> {
    let normalized = relative.replace('\\', "/");
    let mut parts: Vec<&str> = normalized.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return Err(ApiError::bad_request("empty file name in upload"));
    }
    if parts.len() > 1 {
        parts.remove(0);
    }
    let mut dest = root.to_path_buf();
    for part in parts {
        dest.push(sanitize_component(part)?);
    }
    Ok(dest)
}

/// The largest request body `POST /uploads` accepts. axum's default (2 MB)
/// is smaller than a long AO3 HTML download (War Games' is 4 MB) or an epub
/// with images; the handler buffers each file in memory, so the cap stays.
pub const MAX_UPLOAD_BYTES: usize = 256 * 1024 * 1024;

/// `POST /uploads` — a `multipart/form-data` body with a `kind` field
/// (`"epub"`, `"ao3"`, or `"folder"`) and either one `file` field (epub, ao3) or one or
/// more `files` fields, each named by its relative path (folder).
pub async fn create_upload(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Result<Json<UploadDto>, ApiError> {
    let mut kind: Option<String> = None;
    let mut single_file: Option<(String, axum::body::Bytes)> = None;
    let mut folder_files: Vec<(String, axum::body::Bytes)> = Vec::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?
    {
        match field.name() {
            Some("kind") => {
                kind = Some(
                    field
                        .text()
                        .await
                        .map_err(|e| ApiError::bad_request(e.to_string()))?,
                );
            }
            Some("file") => {
                let filename = field
                    .file_name()
                    .ok_or_else(|| ApiError::bad_request("upload is missing a file name"))?
                    .to_owned();
                let bytes = field
                    .bytes()
                    .await
                    .map_err(|e| ApiError::bad_request(e.to_string()))?;
                single_file = Some((filename, bytes));
            }
            Some("files") => {
                let filename = field
                    .file_name()
                    .ok_or_else(|| ApiError::bad_request("upload is missing a file name"))?
                    .to_owned();
                let bytes = field
                    .bytes()
                    .await
                    .map_err(|e| ApiError::bad_request(e.to_string()))?;
                folder_files.push((filename, bytes));
            }
            _ => {}
        }
    }

    let kind = kind.ok_or_else(|| ApiError::bad_request("upload is missing a 'kind' field"))?;
    let upload_root = state.uploads_dir.join(uuid::Uuid::new_v4().to_string());

    let path = match kind.as_str() {
        "epub" | "ao3" => {
            let (filename, bytes) =
                single_file.ok_or_else(|| ApiError::bad_request("no file uploaded"))?;
            let name = sanitize_component(&filename)?;
            tokio::fs::create_dir_all(&upload_root)
                .await
                .map_err(|e| ApiError::internal(e.to_string()))?;
            let dest = upload_root.join(name);
            tokio::fs::write(&dest, bytes)
                .await
                .map_err(|e| ApiError::internal(e.to_string()))?;
            dest
        }
        "folder" => {
            if folder_files.is_empty() {
                return Err(ApiError::bad_request("no files uploaded"));
            }
            for (relative, bytes) in folder_files {
                let dest = resolve_relative(&upload_root, &relative)?;
                if let Some(parent) = dest.parent() {
                    tokio::fs::create_dir_all(parent)
                        .await
                        .map_err(|e| ApiError::internal(e.to_string()))?;
                }
                tokio::fs::write(&dest, bytes)
                    .await
                    .map_err(|e| ApiError::internal(e.to_string()))?;
            }
            upload_root
        }
        other => {
            return Err(ApiError::bad_request(format!(
                "unknown upload kind: {other}"
            )));
        }
    };

    Ok(Json(UploadDto {
        path: path.to_string_lossy().into_owned(),
    }))
}
