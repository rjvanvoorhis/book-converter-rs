//! Mirrors `adapter_http::routes::speakers`'s DTOs and endpoints (speakers
//! and a book's attribution).

use serde::{Deserialize, Serialize};

use super::{get, get_optional, patch, post, ApiError, Collection};

#[derive(Debug, Clone, Deserialize)]
pub struct Speaker {
    pub id: String,
    pub name: String,
    pub aliases: Vec<String>,
}

pub async fn list_speakers() -> Result<Vec<Speaker>, ApiError> {
    get::<Collection<Speaker>>("/speakers")
        .await
        .map(|c| c.data)
}

#[derive(Serialize)]
struct NameRequest<'a> {
    name: &'a str,
}

pub async fn create_speaker(name: &str) -> Result<Speaker, ApiError> {
    post("/speakers", &NameRequest { name }).await
}

pub async fn rename_speaker(id: &str, name: &str) -> Result<Speaker, ApiError> {
    patch(&format!("/speakers/{id}"), &NameRequest { name }).await
}

#[derive(Serialize)]
struct AliasRequest<'a> {
    alias: &'a str,
}

pub async fn add_alias(id: &str, alias: &str) -> Result<Speaker, ApiError> {
    post(&format!("/speakers/{id}/aliases"), &AliasRequest { alias }).await
}

#[derive(Serialize)]
struct MergeRequest<'a> {
    id: &'a str,
}

/// Absorbs `duplicate` into `primary`, which survives.
pub async fn merge_speakers(primary: &str, duplicate: &str) -> Result<Speaker, ApiError> {
    post(
        &format!("/speakers/{primary}/merges"),
        &MergeRequest { id: duplicate },
    )
    .await
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct DialogueSpan {
    pub chapter: u32,
    pub start: usize,
    pub end: usize,
    pub label: String,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Attribution {
    pub book: String,
    pub content_hash: String,
    pub spans: Vec<DialogueSpan>,
}

/// `None` if the book has no attribution yet (`ExtractSpeakers` hasn't run).
pub async fn get_attribution(book_id: &str) -> Result<Option<Attribution>, ApiError> {
    get_optional(&format!("/books/{book_id}/attribution")).await
}
