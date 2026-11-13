//! Mirrors `adapter_http::routes::narration`'s DTOs and endpoints
//! (pronunciation dicts, engines/voices, casting).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{delete, get, post, put, ApiError, Collection, Link};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DictContent {
    Respelling { entries: BTreeMap<String, String> },
    Ipa { entries: BTreeMap<String, String> },
}

#[derive(Debug, Clone, Deserialize)]
pub struct Dict {
    pub id: String,
    pub name: String,
    pub content: DictContent,
}

pub async fn list_dicts() -> Result<Vec<Dict>, ApiError> {
    get::<Collection<Dict>>("/dicts").await.map(|c| c.data)
}

#[derive(Serialize)]
struct DictRequest<'a> {
    name: &'a str,
    content: DictContent,
}

pub async fn create_dict(name: &str, content: DictContent) -> Result<Dict, ApiError> {
    post("/dicts", &DictRequest { name, content }).await
}

pub async fn replace_dict(id: &str, name: &str, content: DictContent) -> Result<Dict, ApiError> {
    put(&format!("/dicts/{id}"), &DictRequest { name, content }).await
}

pub async fn delete_dict(id: &str) -> Result<(), ApiError> {
    delete(&format!("/dicts/{id}")).await
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Engine {
    pub id: String,
    pub capabilities: Vec<String>,
}

pub async fn list_engines() -> Result<Vec<Engine>, ApiError> {
    get::<Collection<Engine>>("/engines").await.map(|c| c.data)
}

#[derive(Debug, Clone, Deserialize)]
pub struct Voice {
    pub id: String,
    #[serde(rename = "_links")]
    pub links: Vec<Link>,
}

impl Voice {
    /// Whether a sample clip has already been rendered for this voice — if
    /// not, the UI should queue a `generate_sample` job before it can play
    /// one (see `crate::api::jobs::CreateJob::GenerateSample`).
    #[must_use]
    pub fn has_sample(&self) -> bool {
        self.links.iter().any(|l| l.rel == "sample")
    }
}

pub async fn list_voices(engine: &str) -> Result<Vec<Voice>, ApiError> {
    get::<Collection<Voice>>(&format!("/engines/{engine}/voices"))
        .await
        .map(|c| c.data)
}

pub async fn refresh_voices(engine: &str) -> Result<Vec<Voice>, ApiError> {
    #[derive(Serialize)]
    struct Empty;
    post::<_, Collection<Voice>>(&format!("/engines/{engine}/voice-refreshes"), &Empty)
        .await
        .map(|c| c.data)
}

#[derive(Debug, Clone, Deserialize)]
pub struct Assignment {
    pub speaker: String,
    pub voice: String,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Casting {
    pub engine: String,
    pub assignments: Vec<Assignment>,
}

pub async fn get_casting(engine: &str) -> Result<Casting, ApiError> {
    get(&format!("/engines/{engine}/casting")).await
}

#[derive(Serialize)]
struct AssignVoiceRequest<'a> {
    voice: &'a str,
}

pub async fn assign_voice(engine: &str, speaker: &str, voice: &str) -> Result<Casting, ApiError> {
    put(
        &format!("/engines/{engine}/casting/{speaker}"),
        &AssignVoiceRequest { voice },
    )
    .await
}

pub async fn unassign_voice(engine: &str, speaker: &str) -> Result<(), ApiError> {
    delete(&format!("/engines/{engine}/casting/{speaker}")).await
}
