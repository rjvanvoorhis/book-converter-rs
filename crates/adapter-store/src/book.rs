//! `BookRepository` backed by `SQLite`.
//!
//! Beside each book's JSON the table keeps the facts a listing shows
//! ([`SUMMARY_COLUMNS`]): title, author, source, chapter count, word count
//! and tags. They are written on every save and never computed at read time,
//! so listing books costs the same whatever the books hold.

use app::ports::persistence::{BookRepository, BookRepositoryError};
use domain::book::{Book, BookSource, Chapter};
use domain::ids::BookId;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::markup::{self, MarkRow};
use crate::store::{SqliteStore, StoreError};

const TABLE: &str = "books";

/// The summary columns, as (`name`, SQL type). Null in a row saved before
/// they existed, until [`backfill`] fills it.
pub(crate) const SUMMARY_COLUMNS: &[(&str, &str)] = &[
    ("title", "TEXT"),
    ("author", "TEXT"),
    ("source", "TEXT"),
    ("chapters", "INTEGER"),
    ("words", "INTEGER"),
    // A JSON array of strings. Null in a row saved before tags existed,
    // which reads as no tags; [`backfill`] has nothing to fill it with.
    ("tags", "TEXT"),
];

/// How a source is spelled in the `source` column.
const fn source_name(source: BookSource) -> &'static str {
    match source {
        BookSource::Folder => "folder",
        BookSource::Epub => "epub",
        BookSource::Ao3 => "ao3",
        BookSource::Url => "url",
    }
}

/// Reads the `source` column back.
pub(crate) fn parse_source(name: &str) -> Option<BookSource> {
    [
        BookSource::Folder,
        BookSource::Epub,
        BookSource::Ao3,
        BookSource::Url,
    ]
    .into_iter()
    .find(|source| source_name(*source) == name)
}

/// `SQLite` integers are signed 64-bit; a count never gets near that.
fn count(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// Upserts `book`'s JSON together with its summary columns.
fn write(conn: &Connection, book: &Book, json: &str) -> Result<(), rusqlite::Error> {
    conn.execute(
        "INSERT INTO books (id, data, title, author, source, chapters, words, tags) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
         ON CONFLICT(id) DO UPDATE SET \
             data = excluded.data, title = excluded.title, author = excluded.author, \
             source = excluded.source, chapters = excluded.chapters, words = excluded.words, \
             tags = excluded.tags",
        params![
            book.id().to_string(),
            json,
            book.title(),
            book.author(),
            source_name(book.source()),
            count(book.chapters().len()),
            count(book.word_count()),
            tags_column(book.tags()),
        ],
    )?;
    Ok(())
}

/// How tags are spelled in the `tags` column: a JSON array.
fn tags_column(tags: &[String]) -> String {
    serde_json::Value::from(tags).to_string()
}

/// Reads the `tags` column back; null (a row from before tags) is no tags.
pub(crate) fn parse_tags(column: Option<&str>) -> Result<Vec<String>, serde_json::Error> {
    column.map_or_else(|| Ok(Vec::new()), serde_json::from_str)
}

/// Fills the summary columns of every book saved before they existed. Reads
/// each such book in full, once; afterwards it finds nothing to do.
pub(crate) fn backfill(conn: &Connection) -> Result<(), StoreError> {
    let ids: Vec<String> = conn
        .prepare("SELECT id FROM books WHERE words IS NULL")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for id in ids {
        let json: String =
            conn.query_row("SELECT data FROM books WHERE id = ?1", [&id], |row| {
                row.get(0)
            })?;
        let book = rebuild(serde_json::from_str(&json)?).map_err(|e| StoreError::Row(e.0))?;
        write(conn, &book, &json)?;
    }
    Ok(())
}

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> BookRepositoryError {
    BookRepositoryError(Box::new(e))
}

#[derive(Serialize, Deserialize)]
struct ChapterRow {
    title: Option<String>,
    body: String,
    /// Absent from rows saved before formatting was recorded.
    #[serde(default)]
    marks: Vec<MarkRow>,
}

impl From<&Chapter> for ChapterRow {
    fn from(chapter: &Chapter) -> Self {
        Self {
            title: chapter.title().map(ToOwned::to_owned),
            body: chapter.body().to_owned(),
            marks: markup::rows(chapter.marks()),
        }
    }
}

#[derive(Serialize, Deserialize)]
enum BookSourceRow {
    Folder,
    Epub,
    Ao3,
    Url,
}

impl From<BookSource> for BookSourceRow {
    fn from(source: BookSource) -> Self {
        match source {
            BookSource::Folder => Self::Folder,
            BookSource::Epub => Self::Epub,
            BookSource::Ao3 => Self::Ao3,
            BookSource::Url => Self::Url,
        }
    }
}

impl From<BookSourceRow> for BookSource {
    fn from(row: BookSourceRow) -> Self {
        match row {
            BookSourceRow::Folder => Self::Folder,
            BookSourceRow::Epub => Self::Epub,
            BookSourceRow::Ao3 => Self::Ao3,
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
    /// Absent from rows saved before books had tags.
    #[serde(default)]
    tags: Vec<String>,
}

impl From<&Book> for BookRow {
    fn from(book: &Book) -> Self {
        Self {
            id: book.id().to_string(),
            title: book.title().to_owned(),
            author: book.author().to_owned(),
            source: book.source().into(),
            chapters: book.chapters().iter().map(ChapterRow::from).collect(),
            tags: book.tags().to_vec(),
        }
    }
}

fn rebuild(row: BookRow) -> Result<Book, BookRepositoryError> {
    let id = BookId::from_uuid(Uuid::parse_str(&row.id).map_err(err)?);
    let chapters = row
        .chapters
        .into_iter()
        .map(|c| {
            let marks = markup::rebuild(c.marks).map_err(err)?;
            Chapter::with_marks(c.title.as_deref(), c.body, marks).map_err(err)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut book =
        Book::new(id, &row.title, &row.author, row.source.into(), chapters).map_err(err)?;
    book.set_tags(row.tags);
    Ok(book)
}

impl BookRepository for SqliteStore {
    async fn save(&self, book: &Book) -> Result<(), BookRepositoryError> {
        let json = serde_json::to_string(&BookRow::from(book)).map_err(err)?;
        let book = book.clone();
        self.with_conn(move |conn| Ok(write(conn, &book, &json)?))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_row_without_marks_key_is_unmarked() {
        let row: ChapterRow =
            serde_json::from_str(r#"{"title":null,"body":"Plain *text*."}"#).unwrap();
        assert!(row.marks.is_empty());
        let chapter = Chapter::with_marks(
            row.title.as_deref(),
            row.body,
            markup::rebuild(row.marks).unwrap(),
        )
        .unwrap();
        assert!(chapter.marks().is_empty());
        assert_eq!(chapter.body(), "Plain *text*.");
    }
}
