//! The shared `SQLite` connection and generic row helpers every repository in
//! this crate builds on: each entity gets its own `(id TEXT PRIMARY KEY,
//! data TEXT NOT NULL)` table, with the entity's JSON serialization in
//! `data` — a document store, not a normalized relational schema, since
//! nothing here needs real relational queries (everything is "get by id",
//! "list all", or "save").

use std::{path::Path, sync::Arc};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS books (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS transcripts (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS jobs (
        id TEXT PRIMARY KEY, data TEXT NOT NULL, created_at INTEGER, finished_at INTEGER, book TEXT
    );
    CREATE TABLE IF NOT EXISTS finalized_audio (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS library_entries (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS library_links (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS series (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS speakers (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS pronunciation_dicts (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS castings (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS attributions (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS analyses (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS reviews (id TEXT PRIMARY KEY, data TEXT NOT NULL);
";

/// A SQLite-backed store, shared by every repository/queue this crate
/// implements. Cheap to clone (an `Arc` around one connection, guarded by a
/// blocking mutex) — `SQLite` itself doesn't benefit from more concurrent
/// writers than that, and this is a single-process application.
#[derive(Clone)]
pub struct SqliteStore {
    pub(crate) conn: Arc<std::sync::Mutex<Connection>>,
}

/// An opaque failure from the underlying `SQLite` connection, JSON
/// (de)serialization, or the blocking task this crate runs queries on.
/// Each port's own `*RepositoryError`/`*Error` type wraps this via
/// `Box::new`, per the existing convention of boxing
/// `dyn std::error::Error + Send + Sync`.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The `SQLite` connection or a query failed.
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// A row's JSON didn't deserialize into the expected row type, or a
    /// value failed to serialize into JSON.
    #[error("(de)serialization error: {0}")]
    Json(#[from] serde_json::Error),
    /// The blocking task this query ran on panicked.
    #[error("background task panicked: {0}")]
    Task(#[from] tokio::task::JoinError),
    /// A stored row parsed as JSON but isn't a valid value of its type.
    #[error("invalid stored row: {0}")]
    Row(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// Indexes over the summary columns, created after those columns exist.
///
/// Each one *covers* its listing: it holds every column the listing reads,
/// so `SQLite` answers from the index and never opens the row. That matters
/// because a row's summary columns are stored after its multi-megabyte
/// JSON, and reaching them through the row means walking past all of it.
/// A query that should stay cheap must select only the indexed columns.
///
/// `books_titles` and `transcripts_books` do the same for looking one row up
/// by id (a job's book title, a transcript's book).
///
/// The two `DROP`s remove the first, non-covering versions of these
/// indexes from databases that got them.
const INDEXES: &str = "
    DROP INDEX IF EXISTS books_by_title;
    DROP INDEX IF EXISTS transcripts_by_book;
    CREATE INDEX IF NOT EXISTS books_listing
        ON books (title COLLATE NOCASE, id, title, author, source, chapters, words);
    CREATE INDEX IF NOT EXISTS transcripts_listing
        ON transcripts (book, id, revision, finalized);
    CREATE INDEX IF NOT EXISTS books_titles ON books (id, title);
    CREATE INDEX IF NOT EXISTS transcripts_books ON transcripts (id, book);
    CREATE INDEX IF NOT EXISTS jobs_unfinished ON jobs (book) WHERE finished_at IS NULL;
";

/// Adds each of `columns` (`name`, SQL type) that `table` lacks.
fn ensure_columns(
    conn: &Connection,
    table: &str,
    columns: &[(&str, &str)],
) -> Result<(), rusqlite::Error> {
    let present: Vec<String> = conn
        .prepare(&format!("PRAGMA table_info({table})"))?
        .query_map([], |row| row.get(1))?
        .collect::<Result<_, _>>()?;
    for (name, kind) in columns {
        if !present.iter().any(|p| p == name) {
            conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {name} {kind}"), [])?;
        }
    }
    Ok(())
}

/// Creates every table, then adds any column a table created by an older
/// version of this crate lacks, and fills the summary columns of rows saved
/// before those columns existed. Additive and idempotent: it never drops
/// anything, and a row is filled once.
///
/// `books` and `transcripts` keep, beside each row's JSON, the few facts a
/// listing needs (see [`crate::book`] and [`crate::transcript`]), so a
/// listing never reads a chapter body or a segment. The fill is the one
/// time those big rows are read in bulk: a second or so per 50 MB, on the
/// first open after upgrading.
fn init(conn: &Connection) -> Result<(), StoreError> {
    conn.execute_batch(SCHEMA)?;
    // `jobs` gained its time and book columns after the table first shipped.
    ensure_columns(
        conn,
        "jobs",
        &[
            ("created_at", "INTEGER"),
            ("finished_at", "INTEGER"),
            ("book", "TEXT"),
        ],
    )?;
    ensure_columns(conn, "books", crate::book::SUMMARY_COLUMNS)?;
    ensure_columns(conn, "transcripts", crate::transcript::SUMMARY_COLUMNS)?;
    conn.execute_batch(INDEXES)?;
    crate::book::backfill(conn)?;
    crate::transcript::backfill(conn)?;
    Ok(())
}

impl SqliteStore {
    /// Opens (creating if necessary) a `SQLite` database file at `path` and
    /// ensures every table this crate uses exists.
    ///
    /// # Errors
    /// [`StoreError::Sqlite`] if the connection can't be opened or the
    /// schema can't be created.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        init(&conn)?;
        Ok(Self {
            conn: Arc::new(std::sync::Mutex::new(conn)),
        })
    }

    /// Opens a private, in-memory database — handy for tests, and for
    /// exercising the exact same code path the real file-backed store uses.
    ///
    /// # Errors
    /// [`StoreError::Sqlite`] if the schema can't be created.
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        init(&conn)?;
        Ok(Self {
            conn: Arc::new(std::sync::Mutex::new(conn)),
        })
    }

    /// Runs `work` against the connection on a blocking task, since
    /// `rusqlite` is synchronous. For queries the generic row helpers below
    /// don't cover.
    ///
    /// # Errors
    /// Whatever `work` returns, or [`StoreError::Task`] if the task fails.
    ///
    /// # Panics
    /// If the connection mutex is poisoned (another thread holding it
    /// panicked) — not expected in normal operation.
    pub(crate) async fn with_conn<R, F>(&self, work: F) -> Result<R, StoreError>
    where
        R: Send + 'static,
        F: FnOnce(&Connection) -> Result<R, StoreError> + Send + 'static,
    {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().expect("sqlite connection mutex poisoned");
            work(&conn)
        })
        .await?
    }

    /// Serializes `value` to JSON and upserts it into `table`, keyed by
    /// `id`. Runs on a blocking task, since `rusqlite` is synchronous.
    ///
    /// # Errors
    /// [`StoreError`] if serialization, the query, or the blocking task
    /// fails.
    ///
    /// # Panics
    /// If the connection mutex is poisoned (another thread holding it
    /// panicked) — not expected in normal operation.
    pub async fn save_row<T>(
        &self,
        table: &'static str,
        id: String,
        value: &T,
    ) -> Result<(), StoreError>
    where
        T: Serialize,
    {
        // Serializing before handing off to the blocking task keeps that
        // task's body free of any non-`'static` borrows from `value`.
        let json = serde_json::to_string(value)?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().expect("sqlite connection mutex poisoned");
            conn.execute(
                &format!(
                    "INSERT INTO {table} (id, data) VALUES (?1, ?2) \
                     ON CONFLICT(id) DO UPDATE SET data = excluded.data"
                ),
                params![id, json],
            )?;
            Ok::<(), rusqlite::Error>(())
        })
        .await??;
        Ok(())
    }

    /// Returns `table`'s row for `id`, deserialized as `T`, or `None` if
    /// there isn't one.
    ///
    /// # Errors
    /// [`StoreError`] if the query, the stored JSON, or the blocking task
    /// fails.
    ///
    /// # Panics
    /// If the connection mutex is poisoned (another thread holding it
    /// panicked) — not expected in normal operation.
    pub async fn get_row<T>(&self, table: &'static str, id: String) -> Result<Option<T>, StoreError>
    where
        T: DeserializeOwned + Send + 'static,
    {
        let conn = Arc::clone(&self.conn);
        let json: Option<String> = tokio::task::spawn_blocking(move || {
            let conn = conn.lock().expect("sqlite connection mutex poisoned");
            conn.query_row(
                &format!("SELECT data FROM {table} WHERE id = ?1"),
                [id],
                |row| row.get(0),
            )
            .optional()
        })
        .await??;
        Ok(json.map(|j| serde_json::from_str(&j)).transpose()?)
    }

    /// Returns every row in `table`, deserialized as `T`.
    ///
    /// # Errors
    /// [`StoreError`] if the query, any stored JSON, or the blocking task
    /// fails.
    ///
    /// # Panics
    /// If the connection mutex is poisoned (another thread holding it
    /// panicked) — not expected in normal operation.
    pub async fn list_rows<T>(&self, table: &'static str) -> Result<Vec<T>, StoreError>
    where
        T: DeserializeOwned + Send + 'static,
    {
        let conn = Arc::clone(&self.conn);
        let rows: Vec<String> =
            tokio::task::spawn_blocking(move || -> rusqlite::Result<Vec<String>> {
                let conn = conn.lock().expect("sqlite connection mutex poisoned");
                let mut stmt = conn.prepare(&format!("SELECT data FROM {table}"))?;
                stmt.query_map([], |row| row.get(0))?.collect()
            })
            .await??;
        rows.iter()
            .map(|j| serde_json::from_str(j))
            .collect::<Result<Vec<T>, _>>()
            .map_err(StoreError::from)
    }

    /// Removes `table`'s row for `id`, if one exists. A no-op otherwise.
    ///
    /// # Errors
    /// [`StoreError`] if the query or the blocking task fails.
    ///
    /// # Panics
    /// If the connection mutex is poisoned (another thread holding it
    /// panicked) — not expected in normal operation.
    pub async fn delete_row(&self, table: &'static str, id: String) -> Result<(), StoreError> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().expect("sqlite connection mutex poisoned");
            conn.execute(&format!("DELETE FROM {table} WHERE id = ?1"), [id])?;
            Ok::<(), rusqlite::Error>(())
        })
        .await??;
        Ok(())
    }
}
