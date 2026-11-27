//! `LibraryEntryRepository` backed by `SQLite`: entries and links, each in
//! its own table, keyed by book.

use app::ports::persistence::{LibraryEntryRepository, LibraryEntryRepositoryError};
use domain::ids::{BookId, TranscriptId};
use domain::publication::{LibraryEntry, LibraryLink};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::SqliteStore;

const TABLE: &str = "library_entries";
const LINKS: &str = "library_links";

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> LibraryEntryRepositoryError {
    LibraryEntryRepositoryError(Box::new(e))
}

#[derive(Serialize, Deserialize)]
struct LibraryEntryRow {
    book: String,
    transcript: String,
    handle: String,
}

impl From<&LibraryEntry> for LibraryEntryRow {
    fn from(entry: &LibraryEntry) -> Self {
        Self {
            book: entry.book().to_string(),
            transcript: entry.transcript().to_string(),
            handle: entry.handle().to_owned(),
        }
    }
}

fn rebuild(row: &LibraryEntryRow) -> Result<LibraryEntry, LibraryEntryRepositoryError> {
    let book = BookId::from_uuid(Uuid::parse_str(&row.book).map_err(err)?);
    let transcript = TranscriptId::from_uuid(Uuid::parse_str(&row.transcript).map_err(err)?);
    LibraryEntry::new(book, transcript, &row.handle).map_err(err)
}

#[derive(Serialize, Deserialize)]
struct LibraryLinkRow {
    book: String,
    work: String,
}

fn rebuild_link(row: &LibraryLinkRow) -> Result<LibraryLink, LibraryEntryRepositoryError> {
    let book = BookId::from_uuid(Uuid::parse_str(&row.book).map_err(err)?);
    LibraryLink::new(book, &row.work).map_err(err)
}

impl LibraryEntryRepository for SqliteStore {
    async fn save_link(&self, link: &LibraryLink) -> Result<(), LibraryEntryRepositoryError> {
        let row = LibraryLinkRow {
            book: link.book().to_string(),
            work: link.work().to_owned(),
        };
        self.save_row(LINKS, link.book().to_string(), &row)
            .await
            .map_err(err)
    }

    async fn get_link(
        &self,
        book: BookId,
    ) -> Result<Option<LibraryLink>, LibraryEntryRepositoryError> {
        let row: Option<LibraryLinkRow> =
            self.get_row(LINKS, book.to_string()).await.map_err(err)?;
        row.as_ref().map(rebuild_link).transpose()
    }

    async fn list_links(&self) -> Result<Vec<LibraryLink>, LibraryEntryRepositoryError> {
        let rows: Vec<LibraryLinkRow> = self.list_rows(LINKS).await.map_err(err)?;
        rows.iter().map(rebuild_link).collect()
    }

    async fn save(&self, entry: &LibraryEntry) -> Result<(), LibraryEntryRepositoryError> {
        let row = LibraryEntryRow::from(entry);
        self.save_row(TABLE, entry.book().to_string(), &row)
            .await
            .map_err(err)
    }

    async fn get(&self, book: BookId) -> Result<Option<LibraryEntry>, LibraryEntryRepositoryError> {
        let row: Option<LibraryEntryRow> =
            self.get_row(TABLE, book.to_string()).await.map_err(err)?;
        row.as_ref().map(rebuild).transpose()
    }

    async fn delete(&self, book: BookId) -> Result<(), LibraryEntryRepositoryError> {
        self.delete_row(TABLE, book.to_string()).await.map_err(err)
    }
}
