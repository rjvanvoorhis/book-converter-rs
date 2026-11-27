//! The audiobook library's ebooks that have no audiobook yet:
//! `GET /library/ebooks` lists them, and `POST /library/ebooks/{id}/imports`
//! brings one in.
//!
//! An import fetches the epub into a fresh directory under
//! `AppState::uploads_dir` (the same place, and the same `Uuid`-named
//! layout, as a browser upload; see [`crate::routes::uploads`]) and starts
//! an ordinary `ExtractBook` job over it, answering `202 Accepted` with that
//! job. When the job finishes, the new book is linked to the library work
//! it came from, so its audio is later published beside that ebook. The
//! fetch happens inside the request, before the job exists: an
//! epub is a few megabytes, and a work the library can't supply is then a
//! plain error response, not a failed job.
//!
//! Both routes answer 409 when `bin` was started without an audiobook
//! library, and 502 when the library itself refuses or can't be reached.
#![allow(clippy::missing_errors_doc)]

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::Serialize;

use app::{
    ports::{
        extraction::ExtractionSource,
        library::{LibraryCatalogError, LibraryEbook},
    },
    use_cases::library_import::{
        ListLibraryEbooks, RunImportLibraryEbook, StartImportLibraryEbook,
        StartImportLibraryEbookError,
    },
};

use crate::{
    dynports::LibraryCatalogHandle,
    error::ApiError,
    hal::{Collection, Link, Links},
    routes::jobs::{JobDto, fetch_job_dto},
    state::AppState,
};

/// An ebook in the audiobook library with no audiobook. `id` is the
/// library's id for the work, not one of this API's.
#[derive(Serialize)]
pub struct LibraryEbookDto {
    pub id: String,
    pub title: String,
    pub author: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    #[serde(rename = "_links")]
    pub links: Links,
}

impl From<LibraryEbook> for LibraryEbookDto {
    fn from(ebook: LibraryEbook) -> Self {
        let import = Link::new(
            "import",
            format!("/library/ebooks/{}/imports", ebook.id),
            "POST",
        );
        Self {
            id: ebook.id,
            title: ebook.title,
            author: ebook.author,
            series: ebook.series,
            links: Links(vec![import]),
        }
    }
}

impl From<LibraryCatalogError> for ApiError {
    fn from(e: LibraryCatalogError) -> Self {
        Self::bad_gateway(e.to_string())
    }
}

impl From<StartImportLibraryEbookError> for ApiError {
    fn from(e: StartImportLibraryEbookError) -> Self {
        match e {
            StartImportLibraryEbookError::Catalog(c) => c.into(),
            StartImportLibraryEbookError::Extract(x) => x.into(),
        }
    }
}

fn catalog(state: &AppState) -> Result<LibraryCatalogHandle, ApiError> {
    state.catalog.clone().ok_or_else(|| {
        ApiError::conflict(
            "no audiobook library is configured; start bin with --library-dir, \
             --abs-url, --abs-library-id and --abs-token",
        )
    })
}

/// `GET /library/ebooks`
pub async fn list_library_ebooks(
    State(state): State<AppState>,
) -> Result<Json<Collection<LibraryEbookDto>>, ApiError> {
    let ebooks = ListLibraryEbooks::new(catalog(&state)?).run().await?;
    let dtos = ebooks.into_iter().map(Into::into).collect();
    Ok(Json(Collection::new(dtos, "/library/ebooks")))
}

/// `POST /library/ebooks/{id}/imports` — no body.
pub async fn create_library_import(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<JobDto>), ApiError> {
    let catalog = catalog(&state)?;
    let destination = state
        .uploads_dir
        .join(uuid::Uuid::new_v4().to_string())
        .join("book.epub")
        .to_string_lossy()
        .into_owned();

    let job_id =
        StartImportLibraryEbook::new(catalog, state.store.clone(), &*state.queue, &state.ids)
            .run(&id, &destination)
            .await?;

    // Like `routes::jobs::spawn_extract_book`, plus the link from the new
    // book to the library work `id`.
    let worker = state.clone();
    tokio::spawn(async move {
        let result = RunImportLibraryEbook::new(
            worker.extractor.clone(),
            worker.store.clone(),
            worker.store.clone(),
            &worker.ids,
            worker.store.clone(),
        )
        .run(job_id, ExtractionSource::Epub(destination), &id)
        .await;
        match result {
            Ok(book_id) => worker
                .results
                .set(job_id, "book", format!("/books/{book_id}")),
            Err(e) => eprintln!("library import job {job_id} failed: {e}"),
        }
    });

    let dto = fetch_job_dto(&state, job_id).await?;
    Ok((StatusCode::ACCEPTED, Json(dto)))
}
