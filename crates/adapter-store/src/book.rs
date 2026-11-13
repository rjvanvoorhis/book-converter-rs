//! `BookRepository` backed by `SQLite`.

use app::ports::persistence::{BookRepository, BookRepositoryError};
use domain::book::{Book, BookSource, Chapter};
use domain::ids::BookId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::SqliteStore;

const TABLE: &str = "books";

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> BookRepositoryError {
    BookRepositoryError(Box::new(e))
}

#[derive(Serialize, Deserialize)]
struct ChapterRow {
    title: Option<String>,
    body: String,
}

impl From<&Chapter> for ChapterRow {
    fn from(chapter: &Chapter) -> Self {
        Self {
            title: chapter.title().map(ToOwned::to_owned),
            body: chapter.body().to_owned(),
        }
    }
}

#[derive(Serialize, Deserialize)]
enum BookSourceRow {
    Folder,
    Epub,
    Url,
}

impl From<BookSource> for BookSourceRow {
    fn from(source: BookSource) -> Self {
        match source {
            BookSource::Folder => Self::Folder,
            BookSource::Epub => Self::Epub,
            BookSource::Url => Self::Url,
        }
    }
}

impl From<BookSourceRow> for BookSource {
    fn from(row: BookSourceRow) -> Self {
        match row {
            BookSourceRow::Folder => Self::Folder,
            BookSourceRow::Epub => Self::Epub,
            BookSourceRow::Url => Self::Url,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct BookRow {
    id: String,
    title: String,
    author: String,
    source: BookSourceRow,
    chapters: Vec<ChapterRow>,
}

impl From<&Book> for BookRow {
    fn from(book: &Book) -> Self {
        Self {
            id: book.id().to_string(),
            title: book.title().to_owned(),
            author: book.author().to_owned(),
            source: book.source().into(),
            chapters: book.chapters().iter().map(ChapterRow::from).collect(),
        }
    }
}

fn rebuild(row: BookRow) -> Result<Book, BookRepositoryError> {
    let id = BookId::from_uuid(Uuid::parse_str(&row.id).map_err(err)?);
    let chapters = row
        .chapters
        .into_iter()
        .map(|c| Chapter::new(c.title.as_deref(), c.body).map_err(err))
        .collect::<Result<Vec<_>, _>>()?;
    Book::new(id, &row.title, &row.author, row.source.into(), chapters).map_err(err)
}

impl BookRepository for SqliteStore {
    async fn save(&self, book: &Book) -> Result<(), BookRepositoryError> {
        let row = BookRow::from(book);
        self.save_row(TABLE, book.id().to_string(), &row)
            .await
            .map_err(err)
    }

    async fn get(&self, id: BookId) -> Result<Option<Book>, BookRepositoryError> {
        let row: Option<BookRow> = self.get_row(TABLE, id.to_string()).await.map_err(err)?;
        row.map(rebuild).transpose()
    }

    async fn list(&self) -> Result<Vec<Book>, BookRepositoryError> {
        let rows: Vec<BookRow> = self.list_rows(TABLE).await.map_err(err)?;
        rows.into_iter().map(rebuild).collect()
    }
}
