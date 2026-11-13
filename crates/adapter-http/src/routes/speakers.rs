//! The `speakers` resource (`RegisterSpeaker`, `GetSpeaker`,
//! `ListSpeakers`, `RenameSpeaker`, aliases, merges) plus a book's
//! `attribution` sub-resource (`GetAttribution` — grouped under
//! "Speakers" in `docs/architecture.md`'s Behaviors table, even though
//! it's reached via `/books/{id}/attribution`).
//!
//! Every handler here returns `Result<_, ApiError>` whose possible causes
//! are evident from its short body — `# Errors` sections would just
//! restate the match arms in prose.
#![allow(clippy::missing_errors_doc)]

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use domain::{attribution::Attribution, ids::BookId, ids::SpeakerId, speaker::Speaker};
use serde::{Deserialize, Serialize};

use app::use_cases::speakers::{
    GetAttribution, GetSpeaker, LinkAlias, LinkAliasError, ListSpeakers, MergeSpeakers,
    MergeSpeakersError, RegisterSpeaker, RegisterSpeakerError, RenameSpeaker, RenameSpeakerError,
};

use crate::{
    error::ApiError,
    hal::{Collection, Link, Links},
    parse,
    state::AppState,
};

#[derive(Serialize)]
pub struct SpeakerDto {
    pub id: String,
    pub name: String,
    pub aliases: Vec<String>,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn speaker_dto(speaker: &Speaker) -> SpeakerDto {
    let href = format!("/speakers/{}", speaker.id());
    SpeakerDto {
        id: speaker.id().to_string(),
        name: speaker.name().to_owned(),
        aliases: speaker.aliases().iter().cloned().collect(),
        links: Links(vec![
            Link::get("self", href.clone()),
            Link::new("aliases", format!("{href}/aliases"), "POST"),
            Link::new("merges", format!("{href}/merges"), "POST"),
        ]),
    }
}

async fn fetch_speaker_dto(state: &AppState, id: SpeakerId) -> Result<SpeakerDto, ApiError> {
    GetSpeaker::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map(|s| speaker_dto(&s))
        .ok_or_else(|| ApiError::not_found(format!("no such speaker: {id}")))
}

#[derive(Deserialize)]
pub struct CreateSpeakerRequest {
    pub name: String,
}

impl From<RegisterSpeakerError> for ApiError {
    fn from(e: RegisterSpeakerError) -> Self {
        match e {
            RegisterSpeakerError::Speaker(_) => Self::bad_request(e.to_string()),
            RegisterSpeakerError::Repository(_) => Self::internal(e.to_string()),
        }
    }
}

fn location(href: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Ok(value) = axum::http::HeaderValue::from_str(href) {
        headers.insert(axum::http::header::LOCATION, value);
    }
    headers
}

/// `POST /speakers`
pub async fn create_speaker(
    State(state): State<AppState>,
    Json(body): Json<CreateSpeakerRequest>,
) -> Result<(StatusCode, HeaderMap, Json<SpeakerDto>), ApiError> {
    let id = RegisterSpeaker::new(state.store.clone(), &state.ids)
        .run(&body.name)
        .await?;
    let dto = fetch_speaker_dto(&state, id).await?;
    Ok((
        StatusCode::CREATED,
        location(&format!("/speakers/{id}")),
        Json(dto),
    ))
}

/// `GET /speakers`
pub async fn list_speakers(
    State(state): State<AppState>,
) -> Result<Json<Collection<SpeakerDto>>, ApiError> {
    let speakers = ListSpeakers::new(state.store.clone())
        .run()
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(Collection::new(
        speakers.iter().map(speaker_dto).collect(),
        "/speakers",
    )))
}

/// `GET /speakers/{id}`
pub async fn get_speaker(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<SpeakerDto>, ApiError> {
    let id = parse::uuid_id(&id, SpeakerId::from_uuid)?;
    Ok(Json(fetch_speaker_dto(&state, id).await?))
}

#[derive(Deserialize)]
pub struct UpdateSpeakerRequest {
    pub name: Option<String>,
}

impl From<RenameSpeakerError> for ApiError {
    fn from(e: RenameSpeakerError) -> Self {
        match e {
            RenameSpeakerError::NotFound(_) => Self::not_found(e.to_string()),
            RenameSpeakerError::Rename(_) => Self::bad_request(e.to_string()),
            RenameSpeakerError::Repository(_) => Self::internal(e.to_string()),
        }
    }
}

/// `PATCH /speakers/{id}`
pub async fn update_speaker(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateSpeakerRequest>,
) -> Result<Json<SpeakerDto>, ApiError> {
    let id = parse::uuid_id(&id, SpeakerId::from_uuid)?;
    if let Some(name) = &body.name {
        RenameSpeaker::new(state.store.clone())
            .run(id, name)
            .await?;
    }
    Ok(Json(fetch_speaker_dto(&state, id).await?))
}

#[derive(Deserialize)]
pub struct CreateAliasRequest {
    pub alias: String,
}

impl From<LinkAliasError> for ApiError {
    fn from(e: LinkAliasError) -> Self {
        match e {
            LinkAliasError::NotFound(_) => Self::not_found(e.to_string()),
            LinkAliasError::Alias(_) => Self::bad_request(e.to_string()),
            LinkAliasError::Repository(_) => Self::internal(e.to_string()),
        }
    }
}

/// `POST /speakers/{id}/aliases`
pub async fn create_alias(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<CreateAliasRequest>,
) -> Result<(StatusCode, Json<SpeakerDto>), ApiError> {
    let id = parse::uuid_id(&id, SpeakerId::from_uuid)?;
    LinkAlias::new(state.store.clone())
        .run(id, &body.alias)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(fetch_speaker_dto(&state, id).await?),
    ))
}

#[derive(Deserialize)]
pub struct CreateMergeRequest {
    /// The duplicate speaker's id — absorbed into the path's speaker (the
    /// surviving, "primary" one) and removed.
    pub id: String,
}

impl From<MergeSpeakersError> for ApiError {
    fn from(e: MergeSpeakersError) -> Self {
        match e {
            MergeSpeakersError::NotFound(_) => Self::not_found(e.to_string()),
            MergeSpeakersError::SameSpeaker => Self::bad_request(e.to_string()),
            MergeSpeakersError::Speakers(_) | MergeSpeakersError::Castings(_) => {
                Self::internal(e.to_string())
            }
        }
    }
}

/// `POST /speakers/{id}/merges` — treats the merge itself as the created
/// resource (there's no durable "merge" record afterward, only its
/// effect: the duplicate is gone and its name/aliases/voice assignments
/// moved onto the surviving speaker returned here).
pub async fn create_merge(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<CreateMergeRequest>,
) -> Result<(StatusCode, Json<SpeakerDto>), ApiError> {
    let primary = parse::uuid_id(&id, SpeakerId::from_uuid)?;
    let duplicate = parse::uuid_id(&body.id, SpeakerId::from_uuid)?;
    MergeSpeakers::new(state.store.clone(), state.store.clone())
        .run(primary, duplicate)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(fetch_speaker_dto(&state, primary).await?),
    ))
}

#[derive(Serialize)]
pub struct DialogueSpanDto {
    pub chapter: u32,
    pub start: usize,
    pub end: usize,
    pub label: String,
}

#[derive(Serialize)]
pub struct AttributionDto {
    pub book: String,
    pub content_hash: String,
    pub spans: Vec<DialogueSpanDto>,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn attribution_dto(attribution: &Attribution) -> AttributionDto {
    AttributionDto {
        book: attribution.book().to_string(),
        content_hash: attribution.content_hash().as_str().to_owned(),
        spans: attribution
            .spans()
            .iter()
            .map(|span| DialogueSpanDto {
                chapter: span.chapter.get(),
                start: span.range.start,
                end: span.range.end,
                label: span.label.as_str().to_owned(),
            })
            .collect(),
        links: Links::just_self(format!("/books/{}/attribution", attribution.book())),
    }
}

/// `GET /books/{id}/attribution`
pub async fn get_attribution(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<AttributionDto>, ApiError> {
    let book_id = parse::uuid_id(&id, BookId::from_uuid)?;
    let attribution = GetAttribution::new(state.store.clone())
        .run(book_id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    attribution
        .map(|a| Json(attribution_dto(&a)))
        .ok_or_else(|| ApiError::not_found(format!("book {book_id} has no attribution yet")))
}
