//! Mirrors `adapter_http::routes::library`'s DTOs and endpoints (books and
//! series).

use serde::{Deserialize, Serialize};

use super::{delete, get, patch, post, put, ApiError, Collection, Link};

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Chapter {
    pub title: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Book {
    pub id: String,
    pub title: String,
    pub author: String,
    pub source: String,
    pub chapters: Vec<Chapter>,
    #[serde(rename = "_links")]
    pub links: Vec<Link>,
}

pub async fn list_books() -> Result<Vec<Book>, ApiError> {
    get::<Collection<Book>>("/books").await.map(|c| c.data)
}

pub async fn get_book(id: &str) -> Result<Book, ApiError> {
    get(&format!("/books/{id}")).await
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Membership {
    Ordered { books: Vec<String> },
    Unordered { books: Vec<String> },
}

impl Membership {
    #[must_use]
    pub fn books(&self) -> &[String] {
        match self {
            Self::Ordered { books } | Self::Unordered { books } => books,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Series {
    pub id: String,
    pub name: String,
    pub members: Membership,
}

pub async fn list_series() -> Result<Vec<Series>, ApiError> {
    get::<Collection<Series>>("/series").await.map(|c| c.data)
}

pub async fn get_series(id: &str) -> Result<Series, ApiError> {
    get(&format!("/series/{id}")).await
}

#[derive(Serialize)]
struct CreateSeriesRequest<'a> {
    name: &'a str,
    members: Membership,
}

pub async fn create_series(name: &str, ordered: bool) -> Result<Series, ApiError> {
    let members = if ordered {
        Membership::Ordered { books: vec![] }
    } else {
        Membership::Unordered { books: vec![] }
    };
    post("/series", &CreateSeriesRequest { name, members }).await
}

#[derive(Serialize)]
struct RenameRequest<'a> {
    name: &'a str,
}

pub async fn rename_series(id: &str, name: &str) -> Result<Series, ApiError> {
    patch(&format!("/series/{id}"), &RenameRequest { name }).await
}

pub async fn delete_series(id: &str) -> Result<(), ApiError> {
    delete(&format!("/series/{id}")).await
}

#[derive(Serialize)]
struct AddBookRequest<'a> {
    id: &'a str,
}

pub async fn add_book_to_series(series_id: &str, book_id: &str) -> Result<Series, ApiError> {
    post(
        &format!("/series/{series_id}/books"),
        &AddBookRequest { id: book_id },
    )
    .await
}

#[derive(Serialize)]
struct ReorderRequest<'a> {
    order: &'a [String],
}

pub async fn reorder_series(id: &str, order: &[String]) -> Result<Series, ApiError> {
    put(&format!("/series/{id}/order"), &ReorderRequest { order }).await
}
