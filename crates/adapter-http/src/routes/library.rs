//! The `books` and `series` resources: `GetBook`, `ListBookOverviews`, series CRUD,
//! `AddToSeries`, `Reorder`.
//!
//! Every handler here returns `Result<_, ApiError>` whose possible causes
//! are evident from its short body — `# Errors` sections would just
//! restate the match arms in prose.
#![allow(clippy::missing_errors_doc)]

use axum::{
    Json,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header::LOCATION},
};
use domain::{
    book::{Book, BookSource, Chapter},
    ids::{BookId, ChapterIdx, SeriesId},
    publication::LibraryLink,
    series::{Membership, Series},
    transcript::Transcript,
};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

use app::ports::library::LibraryStanding;
use app::ports::persistence::{NarrationJob, PageRequest};
use app::use_cases::{
    audit::ListTranscriptsForBook,
    library::{
        AddToSeries, AddToSeriesError, CreateSeries, CreateSeriesError, DeleteSeries, GetBook,
        GetLibraryLink, GetSeries, LinkLibraryWork, LinkLibraryWorkError, ListBookOverviews,
        ListSeries, ListedBook, RenameChapter, RenameChapterError, RenameSeries, RenameSeriesError,
        Reorder, ReorderError, SetBookTags, SetBookTagsError,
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
        BookSource::Ao3 => "ao3",
        BookSource::Url => "url",
    }
}

#[derive(Serialize)]
pub struct BookDto {
    pub id: String,
    pub title: String,
    pub author: String,
    pub source: &'static str,
    pub tags: Vec<String>,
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
        tags: book.tags().to_vec(),
        chapters: book.chapters().iter().map(chapter_dto).collect(),
        links: Links(vec![
            Link::get("self", href.clone()),
            Link::get("attribution", format!("{href}/attribution")),
        ]),
    }
}

/// One transcript in a [`BookSummaryDto`].
#[derive(Serialize)]
pub struct BookTranscriptDto {
    pub id: String,
    pub revision: u64,
    /// Finalizing ended editing (the clips are gone).
    pub finalized: bool,
    /// The revision the m4b was written at, if there is one; current when
    /// it equals `revision`.
    pub m4b_revision: Option<u64>,
    /// When it was generated, in milliseconds since the Unix epoch; `null`
    /// for one generated before this was recorded.
    pub created_ms: Option<u64>,
}

/// A `GET /books` item: the book's identity and size, and what the pipeline
/// has done for it. Chapter bodies are left out — they run to megabytes per
/// book — and are on the `self` link. `chapters` and `words` are the counts
/// stored when the book was saved, not computed for the response.
#[derive(Serialize)]
pub struct BookSummaryDto {
    pub id: String,
    pub title: String,
    pub author: String,
    pub source: &'static str,
    /// The book's tags, alphabetical ignoring case.
    pub tags: Vec<String>,
    pub chapters: u64,
    pub words: u64,
    pub speakers_detected: bool,
    pub transcripts: Vec<BookTranscriptDto>,
    /// `queued` or `running` while a job to generate an audiobook of the
    /// book, or to narrate its new chapters, is unfinished; else absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub narration_job: Option<&'static str>,
    /// The transcript whose audio is in the audiobook library, only when
    /// the library itself confirms it.
    pub in_library: Option<String>,
    /// What the library says about the book's audio: `not_in_library`,
    /// `in_library`, `missing` (recorded here, but the library reports no
    /// audio) or `unknown` (recorded here, and the library couldn't be
    /// asked).
    pub library: &'static str,
    /// The transcript recorded as being in the library, for `missing` and
    /// `unknown`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library_transcript: Option<String>,
    /// The audiobook library's reference to the work this book was imported
    /// from; its audio is published beside that work. Matches a
    /// `GET /library/ebooks` item's `id`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library_work: Option<String>,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn book_summary_dto(listed: &ListedBook) -> BookSummaryDto {
    let overview = &listed.overview;
    let (library, in_library, library_transcript) = match listed.library {
        LibraryStanding::NotInLibrary => ("not_in_library", None, None),
        LibraryStanding::InLibrary(t) => ("in_library", Some(t.to_string()), None),
        LibraryStanding::Missing(t) => ("missing", None, Some(t.to_string())),
        LibraryStanding::Unknown(t) => ("unknown", None, Some(t.to_string())),
    };
    let href = format!("/books/{}", overview.id);
    BookSummaryDto {
        id: overview.id.to_string(),
        title: overview.title.clone(),
        author: overview.author.clone(),
        source: book_source_str(overview.source),
        tags: overview.tags.clone(),
        chapters: overview.chapters,
        words: overview.words,
        speakers_detected: overview.speakers_detected,
        narration_job: overview.narration_job.map(|job| match job {
            NarrationJob::Queued => "queued",
            NarrationJob::Running => "running",
        }),
        transcripts: overview
            .transcripts
            .iter()
            .map(|t| BookTranscriptDto {
                id: t.summary.id.to_string(),
                revision: t.summary.revision,
                finalized: t.summary.finalized,
                m4b_revision: t.m4b_revision,
                created_ms: t.created_ms,
            })
            .collect(),
        in_library,
        library,
        library_transcript,
        library_work: overview.library_work.clone(),
        links: Links(vec![
            Link::get("self", href.clone()),
            Link::get("transcripts", format!("{href}/transcripts")),
        ]),
    }
}

/// How many books `GET /books` returns when `per_page` isn't given.
pub const DEFAULT_BOOKS_PER_PAGE: u32 = 50;
/// The most books `GET /books` returns in one page.
pub const MAX_BOOKS_PER_PAGE: u32 = 200;

/// `GET /books`' query string.
#[derive(Deserialize)]
pub struct BooksQuery {
    /// The page, counting from 1. Default 1.
    #[serde(default)]
    pub page: Option<u32>,
    /// Books per page, 1 to [`MAX_BOOKS_PER_PAGE`]. Default
    /// [`DEFAULT_BOOKS_PER_PAGE`].
    #[serde(default)]
    pub per_page: Option<u32>,
}

impl BooksQuery {
    fn page_request(&self) -> Result<PageRequest, ApiError> {
        let number = self.page.unwrap_or(1);
        let size = self.per_page.unwrap_or(DEFAULT_BOOKS_PER_PAGE);
        if size > MAX_BOOKS_PER_PAGE {
            return Err(ApiError::bad_request(format!(
                "per_page must be at most {MAX_BOOKS_PER_PAGE}"
            )));
        }
        match (NonZeroU32::new(number), NonZeroU32::new(size)) {
            (Some(number), Some(size)) => Ok(PageRequest { number, size }),
            (None, _) => Err(ApiError::bad_request("page counts from 1")),
            (_, None) => Err(ApiError::bad_request("per_page must be at least 1")),
        }
    }
}

/// `GET /books?page=&per_page=` — one page of book summaries, ordered by
/// title. Past the last page `data` is empty and `total` still reports the
/// whole listing.
pub async fn list_books(
    State(state): State<AppState>,
    query: Result<Query<BooksQuery>, QueryRejection>,
) -> Result<Json<Collection<BookSummaryDto>>, ApiError> {
    // A query that doesn't parse (`page=x`) gets this API's JSON error
    // body, not axum's plain-text rejection.
    let Query(query) = query.map_err(|e| ApiError::bad_request(e.body_text()))?;
    let request = query.page_request()?;
    let page = ListBookOverviews::new(state.store.clone(), state.publisher.clone())
        .run(request)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(Collection::paged(
        page.items.iter().map(book_summary_dto).collect(),
        page.total,
        request.number.get(),
        request.size.get(),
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

/// One chapter's position and title, without its body.
#[derive(Serialize)]
pub struct ChapterTitleDto {
    pub index: u32,
    pub title: Option<String>,
}

fn chapter_title_dtos(book: &Book) -> Vec<ChapterTitleDto> {
    book.chapters()
        .iter()
        .zip(0u32..)
        .map(|(chapter, index)| ChapterTitleDto {
            index,
            title: chapter.title().map(str::to_owned),
        })
        .collect()
}

/// `GET /books/{id}/chapters` — every chapter's index and title, in order.
/// `GET /books/{id}` carries every chapter body, which is megabytes for a
/// long book; this is what a page that only needs the names fetches.
pub async fn list_chapters(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Collection<ChapterTitleDto>>, ApiError> {
    let id = parse::uuid_id(&id, BookId::from_uuid)?;
    let book = GetBook::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::not_found(format!("no such book: {id}")))?;
    Ok(Json(Collection::new(
        chapter_title_dtos(&book),
        format!("/books/{id}/chapters"),
    )))
}

#[derive(Deserialize)]
pub struct RenameChapterRequest {
    pub title: Option<String>,
}

impl From<RenameChapterError> for ApiError {
    fn from(e: RenameChapterError) -> Self {
        match e {
            RenameChapterError::NotFound(_) | RenameChapterError::Rename(_) => {
                Self::not_found(e.to_string())
            }
            RenameChapterError::Repository(_) => Self::internal(e.to_string()),
        }
    }
}

/// `PUT /books/{id}/chapters/{index}`
pub async fn rename_chapter(
    State(state): State<AppState>,
    Path((id, index)): Path<(String, u32)>,
    Json(body): Json<RenameChapterRequest>,
) -> Result<Json<ChapterTitleDto>, ApiError> {
    let id = parse::uuid_id(&id, BookId::from_uuid)?;
    RenameChapter::new(state.store.clone())
        .run(id, ChapterIdx::new(index), body.title.as_deref())
        .await?;
    let book = GetBook::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::not_found(format!("no such book: {id}")))?;
    chapter_title_dtos(&book)
        .into_iter()
        .nth(index as usize)
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("no such chapter: {index}")))
}

/// A book's tags, as `PUT /books/{id}/tags` takes and returns them.
#[derive(Serialize, Deserialize)]
pub struct TagsDto {
    pub tags: Vec<String>,
}

impl From<SetBookTagsError> for ApiError {
    fn from(e: SetBookTagsError) -> Self {
        match e {
            SetBookTagsError::NotFound(_) => Self::not_found(e.to_string()),
            SetBookTagsError::Repository(_) => Self::internal(e.to_string()),
        }
    }
}

/// `PUT /books/{id}/tags` — replaces the book's tags with the given list
/// and answers with the tags it now has (trimmed, de-duplicated ignoring
/// case, sorted).
pub async fn put_tags(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<TagsDto>,
) -> Result<Json<TagsDto>, ApiError> {
    let id = parse::uuid_id(&id, BookId::from_uuid)?;
    let tags = SetBookTags::new(state.store.clone())
        .run(id, &body.tags)
        .await?;
    Ok(Json(TagsDto { tags }))
}

/// The library work a book is linked to.
#[derive(Serialize)]
pub struct LibraryLinkDto {
    pub work: String,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn library_link_dto(link: &LibraryLink) -> LibraryLinkDto {
    let book = format!("/books/{}", link.book());
    LibraryLinkDto {
        work: link.work().to_owned(),
        links: Links(vec![
            Link::get("self", format!("{book}/library-link")),
            Link::get("up", book),
        ]),
    }
}

/// `GET /books/{id}/library-link` — 404 when the book has no link.
pub async fn get_library_link(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<LibraryLinkDto>, ApiError> {
    let id = parse::uuid_id(&id, BookId::from_uuid)?;
    GetBook::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::not_found(format!("no such book: {id}")))?;
    GetLibraryLink::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map(|link| Json(library_link_dto(&link)))
        .ok_or_else(|| ApiError::not_found(format!("book {id} is not linked to a library work")))
}

#[derive(Deserialize)]
pub struct LibraryLinkRequest {
    pub work: String,
}

impl From<LinkLibraryWorkError> for ApiError {
    fn from(e: LinkLibraryWorkError) -> Self {
        match e {
            LinkLibraryWorkError::BookNotFound(_) => Self::not_found(e.to_string()),
            LinkLibraryWorkError::Link(_) => Self::bad_request(e.to_string()),
            LinkLibraryWorkError::Books(_) | LinkLibraryWorkError::Entries(_) => {
                Self::internal(e.to_string())
            }
        }
    }
}

/// `PUT /books/{id}/library-link`
pub async fn put_library_link(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<LibraryLinkRequest>,
) -> Result<Json<LibraryLinkDto>, ApiError> {
    let id = parse::uuid_id(&id, BookId::from_uuid)?;
    let link = LinkLibraryWork::new(state.store.clone(), state.store.clone())
        .run(id, &body.work)
        .await?;
    Ok(Json(library_link_dto(&link)))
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
    pub finalized: bool,
    /// How many leading segments are in the m4b and can no longer change.
    pub sealed_segments: usize,
    /// How many chapters of its book the transcript covers.
    pub chapters: u32,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn transcript_summary_dto(transcript: &Transcript) -> TranscriptSummaryDto {
    TranscriptSummaryDto {
        id: transcript.id().to_string(),
        book: transcript.book().to_string(),
        engine: transcript.engine().as_str().to_owned(),
        revision: transcript.revision(),
        finalized: transcript.is_finalized(),
        sealed_segments: transcript.sealed_len(),
        chapters: transcript.next_chapter().get(),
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
