//! The `books` and `series` resources: `GetBook`, `ListBooks`, series CRUD,
//! `AddToSeries`, `Reorder`.
//!
//! Every handler here returns `Result<_, ApiError>` whose possible causes
//! are evident from its short body — `# Errors` sections would just
//! restate the match arms in prose.
#![allow(clippy::missing_errors_doc)]

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header::LOCATION},
};
use domain::{
    book::{Book, BookSource, Chapter},
    ids::{BookId, SeriesId},
    series::{Membership, Series},
    transcript::Transcript,
};
use serde::{Deserialize, Serialize};

use app::use_cases::{
    audit::ListTranscriptsForBook,
    library::{
        AddToSeries, AddToSeriesError, CreateSeries, CreateSeriesError, DeleteSeries, GetBook,
        GetSeries, ListBooks, ListSeries, RenameSeries, RenameSeriesError, Reorder, ReorderError,
    },
};

use crate::{
    error::ApiError,
    hal::{Collection, Link, Links},
    parse,
    state::AppState,
};

#[derive(Serialize)]
pub struct ChapterDto {
    pub title: Option<String>,
    pub body: String,
}

fn chapter_dto(chapter: &Chapter) -> ChapterDto {
    ChapterDto {
        title: chapter.title().map(str::to_owned),
        body: chapter.body().to_owned(),
    }
}

fn book_source_str(source: BookSource) -> &'static str {
    match source {
        BookSource::Folder => "folder",
        BookSource::Epub => "epub",
        BookSource::Url => "url",
    }
}

#[derive(Serialize)]
pub struct BookDto {
    pub id: String,
    pub title: String,
    pub author: String,
    pub source: &'static str,
    pub chapters: Vec<ChapterDto>,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn book_dto(book: &Book) -> BookDto {
    let href = format!("/books/{}", book.id());
    BookDto {
        id: book.id().to_string(),
        title: book.title().to_owned(),
        author: book.author().to_owned(),
        source: book_source_str(book.source()),
        chapters: book.chapters().iter().map(chapter_dto).collect(),
        links: Links(vec![
            Link::get("self", href.clone()),
            Link::get("attribution", format!("{href}/attribution")),
        ]),
    }
}

/// `GET /books`
pub async fn list_books(
    State(state): State<AppState>,
) -> Result<Json<Collection<BookDto>>, ApiError> {
    let books = ListBooks::new(state.store.clone())
        .run()
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(Collection::new(
        books.iter().map(book_dto).collect(),
        "/books",
    )))
}

/// `GET /books/{id}`
pub async fn get_book(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<BookDto>, ApiError> {
    let id = parse::uuid_id(&id, BookId::from_uuid)?;
    let book = GetBook::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    book.map(|b| Json(book_dto(&b)))
        .ok_or_else(|| ApiError::not_found(format!("no such book: {id}")))
}

/// A transcript summary, for a book's "which transcripts exist for me"
/// lookup — deliberately smaller than `routes::audit::TranscriptDto` (no
/// segments), since this is only ever used to answer "has this book been
/// generated yet, and what's its id", not to render one.
#[derive(Serialize)]
pub struct TranscriptSummaryDto {
    pub id: String,
    pub book: String,
    pub engine: String,
    pub revision: u64,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn transcript_summary_dto(transcript: &Transcript) -> TranscriptSummaryDto {
    TranscriptSummaryDto {
        id: transcript.id().to_string(),
        book: transcript.book().to_string(),
        engine: transcript.engine().as_str().to_owned(),
        revision: transcript.revision(),
        links: Links(vec![Link::get(
            "transcript",
            format!("/transcripts/{}", transcript.id()),
        )]),
    }
}

/// `GET /books/{id}/transcripts` — every transcript generated for this
/// book, so a client can learn "has this book been generated yet, and
/// what's its transcript id" without having captured a job's result link
/// at the moment it succeeded (see `ListTranscriptsForBook`'s doc for why
/// that link alone isn't durable).
pub async fn list_transcripts_for_book(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Collection<TranscriptSummaryDto>>, ApiError> {
    let book_id = parse::uuid_id(&id, BookId::from_uuid)?;
    let transcripts = ListTranscriptsForBook::new(state.store.clone())
        .run(book_id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(Collection::new(
        transcripts.iter().map(transcript_summary_dto).collect(),
        format!("/books/{book_id}/transcripts"),
    )))
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MembershipDto {
    Ordered { books: Vec<String> },
    Unordered { books: Vec<String> },
}

fn membership_dto(members: &Membership) -> MembershipDto {
    match members {
        Membership::Ordered(books) => MembershipDto::Ordered {
            books: books.iter().map(ToString::to_string).collect(),
        },
        Membership::Unordered(books) => MembershipDto::Unordered {
            books: books.iter().map(ToString::to_string).collect(),
        },
    }
}

#[derive(Serialize)]
pub struct SeriesDto {
    pub id: String,
    pub name: String,
    pub members: MembershipDto,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn series_dto(series: &Series) -> SeriesDto {
    let href = format!("/series/{}", series.id());
    SeriesDto {
        id: series.id().to_string(),
        name: series.name().to_owned(),
        members: membership_dto(series.members()),
        links: Links(vec![
            Link::get("self", href.clone()),
            Link::new("books", format!("{href}/books"), "POST"),
        ]),
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MembershipRequest {
    Ordered { books: Vec<String> },
    Unordered { books: Vec<String> },
}

fn to_membership(request: MembershipRequest) -> Result<Membership, ApiError> {
    Ok(match request {
        MembershipRequest::Ordered { books } => Membership::Ordered(
            books
                .iter()
                .map(|raw| parse::uuid_id(raw, BookId::from_uuid))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        MembershipRequest::Unordered { books } => Membership::Unordered(
            books
                .iter()
                .map(|raw| parse::uuid_id(raw, BookId::from_uuid))
                .collect::<Result<_, _>>()?,
        ),
    })
}

#[derive(Deserialize)]
pub struct CreateSeriesRequest {
    pub name: String,
    pub members: MembershipRequest,
}

impl From<CreateSeriesError> for ApiError {
    fn from(e: CreateSeriesError) -> Self {
        match e {
            CreateSeriesError::Series(_) => Self::bad_request(e.to_string()),
            CreateSeriesError::Repository(_) => Self::internal(e.to_string()),
        }
    }
}

fn location(href: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(href) {
        headers.insert(LOCATION, value);
    }
    headers
}

/// `POST /series`
pub async fn create_series(
    State(state): State<AppState>,
    Json(body): Json<CreateSeriesRequest>,
) -> Result<(StatusCode, HeaderMap, Json<SeriesDto>), ApiError> {
    let members = to_membership(body.members)?;
    let id = CreateSeries::new(state.store.clone(), &state.ids)
        .run(&body.name, members)
        .await?;
    let series = GetSeries::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| {
            ApiError::internal(format!("series {id} vanished immediately after create"))
        })?;
    let href = format!("/series/{id}");
    Ok((
        StatusCode::CREATED,
        location(&href),
        Json(series_dto(&series)),
    ))
}

/// `GET /series`
pub async fn list_series(
    State(state): State<AppState>,
) -> Result<Json<Collection<SeriesDto>>, ApiError> {
    let series = ListSeries::new(state.store.clone())
        .run()
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(Collection::new(
        series.iter().map(series_dto).collect(),
        "/series",
    )))
}

/// `GET /series/{id}`
pub async fn get_series(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<SeriesDto>, ApiError> {
    let id = parse::uuid_id(&id, SeriesId::from_uuid)?;
    let series = GetSeries::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    series
        .map(|s| Json(series_dto(&s)))
        .ok_or_else(|| ApiError::not_found(format!("no such series: {id}")))
}

#[derive(Deserialize)]
pub struct UpdateSeriesRequest {
    pub name: Option<String>,
}

impl From<RenameSeriesError> for ApiError {
    fn from(e: RenameSeriesError) -> Self {
        match e {
            RenameSeriesError::NotFound(_) => Self::not_found(e.to_string()),
            RenameSeriesError::Rename(_) => Self::bad_request(e.to_string()),
            RenameSeriesError::Repository(_) => Self::internal(e.to_string()),
        }
    }
}

/// `PATCH /series/{id}`
pub async fn update_series(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateSeriesRequest>,
) -> Result<Json<SeriesDto>, ApiError> {
    let id = parse::uuid_id(&id, SeriesId::from_uuid)?;
    if let Some(name) = &body.name {
        RenameSeries::new(state.store.clone()).run(id, name).await?;
    }
    let series = GetSeries::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::not_found(format!("no such series: {id}")))?;
    Ok(Json(series_dto(&series)))
}

/// `DELETE /series/{id}`
pub async fn delete_series(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = parse::uuid_id(&id, SeriesId::from_uuid)?;
    DeleteSeries::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct AddBookToSeriesRequest {
    pub id: String,
}

impl From<AddToSeriesError> for ApiError {
    fn from(e: AddToSeriesError) -> Self {
        match e {
            AddToSeriesError::NotFound(_) => Self::not_found(e.to_string()),
            AddToSeriesError::Add(_) => Self::bad_request(e.to_string()),
            AddToSeriesError::Repository(_) => Self::internal(e.to_string()),
        }
    }
}

/// `POST /series/{id}/books`
pub async fn add_book_to_series(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<AddBookToSeriesRequest>,
) -> Result<Json<SeriesDto>, ApiError> {
    let series_id = parse::uuid_id(&id, SeriesId::from_uuid)?;
    let book_id = parse::uuid_id(&body.id, BookId::from_uuid)?;
    AddToSeries::new(state.store.clone())
        .run(series_id, book_id)
        .await?;
    let series = GetSeries::new(state.store.clone())
        .run(series_id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::not_found(format!("no such series: {series_id}")))?;
    Ok(Json(series_dto(&series)))
}

#[derive(Deserialize)]
pub struct ReorderSeriesRequest {
    pub order: Vec<String>,
}

impl From<ReorderError> for ApiError {
    fn from(e: ReorderError) -> Self {
        match e {
            ReorderError::NotFound(_) => Self::not_found(e.to_string()),
            ReorderError::Reorder(_) => Self::bad_request(e.to_string()),
            ReorderError::Repository(_) => Self::internal(e.to_string()),
        }
    }
}

/// `PUT /series/{id}/order` — replaces the series' reading order wholesale
/// (a permutation of its current books), the same full-replacement
/// semantics `PUT` has everywhere else in this API.
pub async fn reorder_series(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ReorderSeriesRequest>,
) -> Result<Json<SeriesDto>, ApiError> {
    let series_id = parse::uuid_id(&id, SeriesId::from_uuid)?;
    let order = body
        .order
        .iter()
        .map(|raw| parse::uuid_id(raw, BookId::from_uuid))
        .collect::<Result<Vec<_>, _>>()?;
    Reorder::new(state.store.clone())
        .run(series_id, order)
        .await?;
    let series = GetSeries::new(state.store.clone())
        .run(series_id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::not_found(format!("no such series: {series_id}")))?;
    Ok(Json(series_dto(&series)))
}
