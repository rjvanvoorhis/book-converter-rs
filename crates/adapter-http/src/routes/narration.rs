//! Pronunciation dict CRUD, engines/voices, and per-engine `casting`.
//!
//! Every handler here returns `Result<_, ApiError>` whose possible causes
//! are evident from its short body — `# Errors` sections would just
//! restate the match arms in prose.
#![allow(clippy::missing_errors_doc)]

use std::collections::BTreeMap;

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use domain::{
    casting::Casting,
    ids::{DictId, EngineId, SpeakerId, VoiceId},
    pronunciation::{DictContent, PronunciationDict},
};
use serde::{Deserialize, Serialize};

use app::ports::media::VoiceSampleStore;
use app::use_cases::{
    catalog::{EngineInfo, ListEngines, ListVoices, RefreshVoices, RefreshVoicesError},
    narration::{
        AssignVoice, CreateDict, CreateDictError, DeleteDict, GetCasting, GetDict, ListDicts,
        UnassignVoice, UpdateDict, UpdateDictError,
    },
};

use crate::{
    error::ApiError,
    hal::{Collection, Link, Links},
    parse,
    state::AppState,
};

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DictContentDto {
    Respelling { entries: BTreeMap<String, String> },
    Ipa { entries: BTreeMap<String, String> },
}

fn dict_content_dto(content: &DictContent) -> DictContentDto {
    match content {
        DictContent::Respelling(entries) => DictContentDto::Respelling {
            entries: entries
                .iter()
                .map(|(term, r)| (term.as_str().to_owned(), r.as_str().to_owned()))
                .collect(),
        },
        DictContent::Ipa(entries) => DictContentDto::Ipa {
            entries: entries
                .iter()
                .map(|(term, ipa)| (term.as_str().to_owned(), ipa.as_str().to_owned()))
                .collect(),
        },
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DictContentRequest {
    Respelling { entries: BTreeMap<String, String> },
    Ipa { entries: BTreeMap<String, String> },
}

fn to_dict_content(request: DictContentRequest) -> Result<DictContent, ApiError> {
    use domain::pronunciation::{Ipa, Respelling, Term};

    Ok(match request {
        DictContentRequest::Respelling { entries } => DictContent::Respelling(
            entries
                .iter()
                .map(|(term, r)| {
                    Ok((
                        Term::parse(term).map_err(|e| ApiError::bad_request(e.to_string()))?,
                        Respelling::parse(r).map_err(|e| ApiError::bad_request(e.to_string()))?,
                    ))
                })
                .collect::<Result<_, ApiError>>()?,
        ),
        DictContentRequest::Ipa { entries } => DictContent::Ipa(
            entries
                .iter()
                .map(|(term, ipa)| {
                    Ok((
                        Term::parse(term).map_err(|e| ApiError::bad_request(e.to_string()))?,
                        Ipa::parse(ipa).map_err(|e| ApiError::bad_request(e.to_string()))?,
                    ))
                })
                .collect::<Result<_, ApiError>>()?,
        ),
    })
}

#[derive(Serialize)]
pub struct DictDto {
    pub id: String,
    pub name: String,
    pub content: DictContentDto,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn dict_dto(dict: &PronunciationDict) -> DictDto {
    DictDto {
        id: dict.id().to_string(),
        name: dict.name().to_owned(),
        content: dict_content_dto(dict.content()),
        links: Links::just_self(format!("/dicts/{}", dict.id())),
    }
}

fn location(href: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Ok(value) = axum::http::HeaderValue::from_str(href) {
        headers.insert(axum::http::header::LOCATION, value);
    }
    headers
}

#[derive(Deserialize)]
pub struct CreateDictRequest {
    pub name: String,
    pub content: DictContentRequest,
}

impl From<CreateDictError> for ApiError {
    fn from(e: CreateDictError) -> Self {
        match e {
            CreateDictError::Dict(_) => Self::bad_request(e.to_string()),
            CreateDictError::Repository(_) => Self::internal(e.to_string()),
        }
    }
}

/// `POST /dicts`
pub async fn create_dict(
    State(state): State<AppState>,
    Json(body): Json<CreateDictRequest>,
) -> Result<(StatusCode, HeaderMap, Json<DictDto>), ApiError> {
    let content = to_dict_content(body.content)?;
    let id = CreateDict::new(state.store.clone(), &state.ids)
        .run(&body.name, content)
        .await?;
    let dict = GetDict::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| {
            ApiError::internal(format!("dict {id} vanished immediately after create"))
        })?;
    Ok((
        StatusCode::CREATED,
        location(&format!("/dicts/{id}")),
        Json(dict_dto(&dict)),
    ))
}

/// `GET /dicts`
pub async fn list_dicts(
    State(state): State<AppState>,
) -> Result<Json<Collection<DictDto>>, ApiError> {
    let dicts = ListDicts::new(state.store.clone())
        .run()
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(Collection::new(
        dicts.iter().map(dict_dto).collect(),
        "/dicts",
    )))
}

/// `GET /dicts/{id}`
pub async fn get_dict(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<DictDto>, ApiError> {
    let id = parse::uuid_id(&id, DictId::from_uuid)?;
    let dict = GetDict::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    dict.map(|d| Json(dict_dto(&d)))
        .ok_or_else(|| ApiError::not_found(format!("no such dict: {id}")))
}

#[derive(Deserialize)]
pub struct ReplaceDictRequest {
    pub name: String,
    pub content: DictContentRequest,
}

impl From<UpdateDictError> for ApiError {
    fn from(e: UpdateDictError) -> Self {
        match e {
            UpdateDictError::NotFound(_) => Self::not_found(e.to_string()),
            UpdateDictError::Dict(_) => Self::bad_request(e.to_string()),
            UpdateDictError::Repository(_) => Self::internal(e.to_string()),
        }
    }
}

/// `PUT /dicts/{id}` — full replace: [`PronunciationDict`] has no
/// incremental setters, so this is the only way to change one.
pub async fn replace_dict(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ReplaceDictRequest>,
) -> Result<Json<DictDto>, ApiError> {
    let id = parse::uuid_id(&id, DictId::from_uuid)?;
    let content = to_dict_content(body.content)?;
    UpdateDict::new(state.store.clone())
        .run(id, &body.name, content)
        .await?;
    let dict = GetDict::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::not_found(format!("no such dict: {id}")))?;
    Ok(Json(dict_dto(&dict)))
}

/// `DELETE /dicts/{id}`
pub async fn delete_dict(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = parse::uuid_id(&id, DictId::from_uuid)?;
    DeleteDict::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
pub struct EngineDto {
    pub id: String,
    pub capabilities: Vec<&'static str>,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn engine_dto(info: &EngineInfo) -> EngineDto {
    let href = format!("/engines/{}", info.id);
    EngineDto {
        id: info.id.to_string(),
        capabilities: info
            .capabilities
            .iter()
            .map(|c| match c {
                domain::engine::Capability::Ipa => "ipa",
            })
            .collect(),
        links: Links(vec![
            Link::get("self", href.clone()),
            Link::get("voices", format!("{href}/voices")),
            Link::get("casting", format!("{href}/casting")),
        ]),
    }
}

/// `GET /engines`
pub async fn list_engines(State(state): State<AppState>) -> Json<Collection<EngineDto>> {
    let engines = ListEngines::new(&*state.engines).run();
    Json(Collection::new(
        engines.iter().map(engine_dto).collect(),
        "/engines",
    ))
}

#[derive(Serialize)]
pub struct VoiceDto {
    pub id: String,
    #[serde(rename = "_links")]
    pub links: Links,
}

async fn voice_dto(state: &AppState, engine: &EngineId, voice: VoiceId) -> VoiceDto {
    let href = format!("/engines/{engine}/voices/{voice}");
    let mut links = vec![Link::get("self", href)];
    if let Ok(Some(_)) = state.samples.get(engine.clone(), voice.clone()).await {
        links.push(Link::get(
            "sample",
            format!("/engines/{engine}/voices/{voice}/sample/audio"),
        ));
    }
    VoiceDto {
        id: voice.to_string(),
        links: Links(links),
    }
}

/// `GET /engines/{id}/voices`
pub async fn list_voices(
    State(state): State<AppState>,
    Path(engine): Path<String>,
) -> Result<Json<Collection<VoiceDto>>, ApiError> {
    let engine = parse::engine_id(&engine)?;
    let href = format!("/engines/{engine}/voices");
    let voices = ListVoices::new(&*state.voices)
        .run(engine.clone())
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .unwrap_or_default();
    let mut dtos = Vec::with_capacity(voices.len());
    for voice in voices {
        dtos.push(voice_dto(&state, &engine, voice).await);
    }
    Ok(Json(Collection::new(dtos, href)))
}

/// `GET /engines/{id}/voices/{voice}/sample/audio` — the voice's rendered
/// sample clip, so a browser `<audio>` element can play it directly by
/// `src`. `404` if no sample has been rendered yet (per
/// [`app::use_cases::jobs::generate_sample`], the client is expected to
/// queue a `generate_sample` job and retry once it succeeds).
pub async fn get_voice_sample_audio(
    State(state): State<AppState>,
    Path((engine, voice)): Path<(String, String)>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ApiError> {
    let engine_id = parse::engine_id(&engine)?;
    let voice_id = parse::voice_id(&voice)?;
    let handle = state
        .samples
        .get(engine_id.clone(), voice_id.clone())
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "no sample rendered yet for engine {engine_id} voice {voice_id}"
            ))
        })?;
    super::audit::serve_audio_file(&handle, "audio/wav", request).await
}

impl From<RefreshVoicesError> for ApiError {
    fn from(e: RefreshVoicesError) -> Self {
        match e {
            RefreshVoicesError::UnknownEngine(_) => Self::not_found(e.to_string()),
            RefreshVoicesError::Engine(_) | RefreshVoicesError::Catalog(_) => {
                Self::internal(e.to_string())
            }
        }
    }
}

/// `POST /engines/{id}/voice-refreshes` — re-queries the live engine and
/// replaces its cached voice list; treats the refresh itself as the
/// created resource, returning the newly refreshed collection.
pub async fn create_voice_refresh(
    State(state): State<AppState>,
    Path(engine): Path<String>,
) -> Result<(StatusCode, Json<Collection<VoiceDto>>), ApiError> {
    let engine_id = parse::engine_id(&engine)?;
    let href = format!("/engines/{engine_id}/voices");
    let voices = RefreshVoices::new(&*state.engines, &*state.voices)
        .run(engine_id.clone())
        .await?;
    let mut dtos = Vec::with_capacity(voices.len());
    for voice in voices {
        dtos.push(voice_dto(&state, &engine_id, voice).await);
    }
    Ok((StatusCode::CREATED, Json(Collection::new(dtos, href))))
}

#[derive(Serialize)]
pub struct AssignmentDto {
    pub speaker: String,
    pub voice: String,
}

#[derive(Serialize)]
pub struct CastingDto {
    pub engine: String,
    pub assignments: Vec<AssignmentDto>,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn casting_dto(engine: &EngineId, casting: Option<&Casting>) -> CastingDto {
    CastingDto {
        engine: engine.to_string(),
        assignments: casting
            .map(Casting::assignments)
            .into_iter()
            .flatten()
            .map(|(speaker, voice)| AssignmentDto {
                speaker: speaker.to_string(),
                voice: voice.to_string(),
            })
            .collect(),
        links: Links::just_self(format!("/engines/{engine}/casting")),
    }
}

/// `GET /engines/{id}/casting`
pub async fn get_casting(
    State(state): State<AppState>,
    Path(engine): Path<String>,
) -> Result<Json<CastingDto>, ApiError> {
    let engine_id = parse::engine_id(&engine)?;
    let casting = GetCasting::new(state.store.clone())
        .run(engine_id.clone())
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(casting_dto(&engine_id, casting.as_ref())))
}

#[derive(Deserialize)]
pub struct AssignVoiceRequest {
    pub voice: String,
}

/// `PUT /engines/{engine}/casting/{speaker}`
pub async fn assign_voice(
    State(state): State<AppState>,
    Path((engine, speaker)): Path<(String, String)>,
    Json(body): Json<AssignVoiceRequest>,
) -> Result<Json<CastingDto>, ApiError> {
    let engine_id = parse::engine_id(&engine)?;
    let speaker_id = parse::uuid_id(&speaker, SpeakerId::from_uuid)?;
    let voice_id = parse::voice_id(&body.voice)?;
    AssignVoice::new(state.store.clone())
        .run(engine_id.clone(), speaker_id, voice_id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let casting = GetCasting::new(state.store.clone())
        .run(engine_id.clone())
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(casting_dto(&engine_id, casting.as_ref())))
}

/// `DELETE /engines/{engine}/casting/{speaker}`
pub async fn unassign_voice(
    State(state): State<AppState>,
    Path((engine, speaker)): Path<(String, String)>,
) -> Result<Json<CastingDto>, ApiError> {
    let engine_id = parse::engine_id(&engine)?;
    let speaker_id = parse::uuid_id(&speaker, SpeakerId::from_uuid)?;
    UnassignVoice::new(state.store.clone())
        .run(engine_id.clone(), speaker_id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let casting = GetCasting::new(state.store.clone())
        .run(engine_id.clone())
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(casting_dto(&engine_id, casting.as_ref())))
}
