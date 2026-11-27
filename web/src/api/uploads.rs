//! Mirrors `adapter_http::routes::uploads`'s `POST /uploads` endpoint: the
//! only way this UI feeds `ExtractBook` a source file. Browsers never
//! expose a real filesystem path from a file/directory picker (security
//! sandboxing), so instead of asking a user to type a server-side path,
//! these functions upload the picked file's (or folder's) bytes directly
//! and return the path the server saved them under — which the caller then
//! passes straight into `jobs::ExtractionSource::Epub`/`Ao3`/`Folder`.

use serde::Deserialize;
use wasm_bindgen::JsValue;
use web_sys::{File, FileList, FormData};

use super::{post_multipart, ApiError};

#[derive(Deserialize)]
struct UploadResponse {
    path: String,
}

fn new_form() -> Result<FormData, ApiError> {
    FormData::new().map_err(|e| ApiError(format!("{e:?}")))
}

/// `File::webkit_relative_path` — a legacy, non-standard property a
/// directory picker (`<input webkitdirectory>`) sets on every `File` it
/// returns, carrying the path relative to the picked directory. It isn't
/// part of the standard File API `web-sys`'s bindings cover, so this reads
/// it via `Reflect` instead of a typed method.
fn webkit_relative_path(file: &File) -> Option<String> {
    js_sys::Reflect::get(file, &JsValue::from_str("webkitRelativePath"))
        .ok()
        .and_then(|v| v.as_string())
        .filter(|s| !s.is_empty())
}

/// Uploads one file (an `.epub`, or an AO3 `.html` download) as upload `kind`,
/// returning the server-side path to pass into
/// `ExtractionSource::Epub`/`Ao3`.
pub async fn upload_file(file: &File, kind: &str) -> Result<String, ApiError> {
    let form = new_form()?;
    form.append_with_str("kind", kind)
        .map_err(|e| ApiError(format!("{e:?}")))?;
    form.append_with_blob_and_filename("file", file, &file.name())
        .map_err(|e| ApiError(format!("{e:?}")))?;
    let resp: UploadResponse = post_multipart("/uploads", form).await?;
    Ok(resp.path)
}

/// Uploads every file a directory picker selected, preserving each file's
/// relative path (`File::webkit_relative_path`) so the server can
/// reconstruct the folder structure `ExtractionSource::Folder` expects.
pub async fn upload_folder(files: &FileList) -> Result<String, ApiError> {
    let form = new_form()?;
    form.append_with_str("kind", "folder")
        .map_err(|e| ApiError(format!("{e:?}")))?;
    for i in 0..files.length() {
        let Some(file) = files.item(i) else {
            continue;
        };
        let filename = webkit_relative_path(&file).unwrap_or_else(|| file.name());
        form.append_with_blob_and_filename("files", &file, &filename)
            .map_err(|e| ApiError(format!("{e:?}")))?;
    }
    let resp: UploadResponse = post_multipart("/uploads", form).await?;
    Ok(resp.path)
}
