//! `BookOverviews` backed by `SQLite`: one page of the books listing.
//!
//! A page is answered from small data only: the `books` and `transcripts`
//! summary columns (see [`crate::book`], [`crate::transcript`]), whether an
//! `attributions` row exists, the books' unfinished jobs, and the few-field JSON of `finalized_audio`,
//! `library_entries` and `library_links`. Every lookup past the first is
//! limited to the page's own books, so the work is proportional to the page
//! size, not to the library or to how long any book is.

use std::collections::{HashMap, HashSet};

use app::ports::persistence::{
    BookOverview, BookOverviews, BookOverviewsError, LibraryClaim, NarrationJob, Page, PageRequest,
    TranscriptOverview,
};
use domain::ids::{BookId, TranscriptId};
use rusqlite::{Connection, params, params_from_iter};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    book::{parse_source, parse_tags},
    job::narration_job,
    store::{SqliteStore, StoreError},
    transcript::{SummaryColumns, summary_from_columns},
};

/// A `books` row's summary columns, in the listing's order.
type BookColumns = (String, String, String, String, i64, i64, Option<String>);

/// The one field of a `finalized_audio` row the listing needs.
#[derive(Deserialize)]
struct AudioRevision {
    revision: u64,
}

/// The fields of a `library_entries` row the listing needs.
#[derive(Deserialize)]
struct EntryTranscript {
    transcript: String,
    handle: String,
}

/// The one field of a `library_links` row the listing needs.
#[derive(Deserialize)]
struct LinkWork {
    work: String,
}

fn invalid(message: String) -> StoreError {
    StoreError::Row(message.into())
}

fn uuid(text: &str) -> Result<Uuid, StoreError> {
    Uuid::parse_str(text).map_err(|e| StoreError::Row(Box::new(e)))
}

/// `?,?,?` for an `IN (...)` over `n` values.
fn placeholders(n: usize) -> String {
    vec!["?"; n].join(",")
}

/// Every `(id, data)` of `table` whose id is in `ids`.
fn rows_for(
    conn: &Connection,
    table: &str,
    ids: &[String],
) -> Result<Vec<(String, String)>, StoreError> {
    let sql = format!(
        "SELECT id, data FROM {table} WHERE id IN ({})",
        placeholders(ids.len())
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(params_from_iter(ids), |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// The transcripts of the page's books, each with its m4b's revision.
fn transcripts_for(
    conn: &Connection,
    books: &[String],
) -> Result<HashMap<BookId, Vec<TranscriptOverview>>, StoreError> {
    let sql = format!(
        "SELECT t.id, t.book, t.revision, t.finalized, f.data, t.created_at \
         FROM transcripts t LEFT JOIN finalized_audio f ON f.id = t.id \
         WHERE t.book IN ({})",
        placeholders(books.len())
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows: Vec<(SummaryColumns, Option<String>, Option<i64>)> = stmt
        .query_map(params_from_iter(books), |row| {
            Ok((
                (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?),
                row.get(4)?,
                row.get(5)?,
            ))
        })?
        .collect::<Result<_, _>>()?;

    let mut by_book: HashMap<BookId, Vec<TranscriptOverview>> = HashMap::new();
    for (columns, audio, created) in rows {
        let summary = summary_from_columns(columns)?;
        let m4b_revision = audio
            .map(|json| serde_json::from_str::<AudioRevision>(&json))
            .transpose()?
            .map(|a| a.revision);
        by_book
            .entry(summary.book)
            .or_default()
            .push(TranscriptOverview {
                summary,
                m4b_revision,
                created_ms: created.and_then(|ms| u64::try_from(ms).ok()),
            });
    }
    Ok(by_book)
}

/// Which of the page's books have narration queued or running.
fn narration_jobs_for(
    conn: &Connection,
    books: &[String],
) -> Result<HashMap<String, NarrationJob>, StoreError> {
    let sql = format!(
        "SELECT book, data FROM jobs WHERE finished_at IS NULL AND book IN ({})",
        placeholders(books.len())
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows: Vec<(String, String)> = stmt
        .query_map(params_from_iter(books), |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<Result<_, _>>()?;
    let mut by_book = HashMap::new();
    for (book, json) in rows {
        match narration_job(&json)? {
            Some(NarrationJob::Running) => {
                by_book.insert(book, NarrationJob::Running);
            }
            Some(NarrationJob::Queued) => {
                by_book.entry(book).or_insert(NarrationJob::Queued);
            }
            None => {}
        }
    }
    Ok(by_book)
}

fn page_of_overviews(
    conn: &Connection,
    page: PageRequest,
) -> Result<Page<BookOverview>, StoreError> {
    let total: i64 = conn.query_row("SELECT count(*) FROM books", [], |row| row.get(0))?;
    let total = u64::try_from(total).unwrap_or_default();

    let mut stmt = conn.prepare(
        "SELECT id, title, author, source, chapters, words, tags FROM books \
         ORDER BY title COLLATE NOCASE, id LIMIT ?1 OFFSET ?2",
    )?;
    let books: Vec<BookColumns> = stmt
        .query_map(
            params![
                i64::from(page.size.get()),
                i64::try_from(page.offset()).unwrap_or(i64::MAX)
            ],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )?
        .collect::<Result<_, _>>()?;
    if books.is_empty() {
        return Ok(Page {
            items: Vec::new(),
            total,
        });
    }
    let ids: Vec<String> = books.iter().map(|b| b.0.clone()).collect();

    let mut transcripts = transcripts_for(conn, &ids)?;
    let narration_jobs = narration_jobs_for(conn, &ids)?;
    let with_speakers: HashSet<String> = {
        let sql = format!(
            "SELECT id FROM attributions WHERE id IN ({})",
            placeholders(ids.len())
        );
        let mut stmt = conn.prepare(&sql)?;
        stmt.query_map(params_from_iter(&ids), |row| row.get(0))?
            .collect::<Result<_, _>>()?
    };
    let mut claims: HashMap<String, LibraryClaim> = HashMap::new();
    for (book, json) in rows_for(conn, "library_entries", &ids)? {
        let entry: EntryTranscript = serde_json::from_str(&json)?;
        claims.insert(
            book,
            LibraryClaim {
                transcript: TranscriptId::from_uuid(uuid(&entry.transcript)?),
                handle: entry.handle,
            },
        );
    }
    let mut works: HashMap<String, String> = HashMap::new();
    for (book, json) in rows_for(conn, "library_links", &ids)? {
        works.insert(book, serde_json::from_str::<LinkWork>(&json)?.work);
    }

    let items = books
        .into_iter()
        .map(|(id, title, author, source, chapters, words, tags)| {
            let book = BookId::from_uuid(uuid(&id)?);
            Ok(BookOverview {
                id: book,
                title,
                author,
                source: parse_source(&source)
                    .ok_or_else(|| invalid(format!("unknown book source {source:?}")))?,
                tags: parse_tags(tags.as_deref())?,
                chapters: u64::try_from(chapters).unwrap_or_default(),
                words: u64::try_from(words).unwrap_or_default(),
                speakers_detected: with_speakers.contains(&id),
                transcripts: transcripts.remove(&book).unwrap_or_default(),
                narration_job: narration_jobs.get(&id).copied(),
                library_claim: claims.remove(&id),
                library_work: works.remove(&id),
            })
        })
        .collect::<Result<_, StoreError>>()?;
    Ok(Page { items, total })
}

impl BookOverviews for SqliteStore {
    async fn list(&self, page: PageRequest) -> Result<Page<BookOverview>, BookOverviewsError> {
        self.with_conn(move |conn| page_of_overviews(conn, page))
            .await
            .map_err(|e| BookOverviewsError(Box::new(e)))
    }
}
