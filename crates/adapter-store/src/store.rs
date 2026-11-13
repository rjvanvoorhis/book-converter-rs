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
    CREATE TABLE IF NOT EXISTS jobs (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS finalized_audio (id TEXT PRIMARY KEY, data TEXT NOT NULL);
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
    conn: Arc<std::sync::Mutex<Connection>>,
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
        conn.execute_batch(SCHEMA)?;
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
        conn.execute_batch(SCHEMA)?;
        Ok(Self {
            conn: Arc::new(std::sync::Mutex::new(conn)),
        })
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
