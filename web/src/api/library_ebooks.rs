//! Mirrors `adapter_http::routes::library_ebooks`: the audiobook library's
//! ebooks that have no audiobook yet, and importing one.

use serde::Deserialize;

use super::jobs::Job;
use super::{get, post_empty, ApiError, Collection};

/// An ebook in the audiobook library with no audiobook. `id` is the
/// library's id for the work, not a book id of this app's.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LibraryEbook {
    pub id: String,
    pub title: String,
    pub author: String,
    /// The series as the library displays it, e.g. "The Saga #2".
    #[serde(default)]
    pub series: Option<String>,
}

/// The library's ebooks with no audio, or `None` when the server has no
/// audiobook library configured (it answers 409).
pub async fn list_library_ebooks() -> Result<Option<Vec<LibraryEbook>>, ApiError> {
    match get::<Collection<LibraryEbook>>("/library/ebooks").await {
        Ok(c) => Ok(Some(c.data)),
        Err(ApiError(msg)) if msg.starts_with("409") => Ok(None),
        Err(e) => Err(e),
    }
}

/// Fetches the ebook into the app and starts extracting it; returns the
/// `extract_book` job to poll.
pub async fn import_library_ebook(id: &str) -> Result<Job, ApiError> {
    post_empty(&format!("/library/ebooks/{id}/imports")).await
}
