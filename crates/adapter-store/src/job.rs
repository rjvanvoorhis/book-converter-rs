//! `JobRepository` backed by `SQLite`.
//!
//! `Job`'s only public constructor (`Job::new`) always starts `Queued` —
//! there's no way to construct one directly in an arbitrary state. Unlike
//! `Analysis`/`FinalizedAudio`/`Transcript`, that's not a gap worth patching:
//! every other state is reachable by replaying `Job`'s own public
//! transition methods (`start`/`advance`/`succeed`/`fail`/`cancel`), so
//! [`rebuild`] does exactly that instead of needing a `from_stored`.

use std::time::{SystemTime, UNIX_EPOCH};

use app::ports::jobs::{JobBook, JobRecord, JobRepository, JobRepositoryError, JobSubject};
use app::ports::persistence::NarrationJob;
use domain::ids::{BookId, JobId};
use domain::job::{Job, JobKind, JobState, Progress};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::SqliteStore;

const TABLE: &str = "jobs";

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> JobRepositoryError {
    JobRepositoryError(Box::new(e))
}

#[derive(Serialize, Deserialize)]
enum JobKindRow {
    ExtractBook,
    ExtractSpeakers,
    GenerateAudiobook,
    AnalyzeSegments,
    RegenerateSegments,
    CleanSegments,
    FinalizeAudiobook,
    GenerateSample,
    PublishAudiobook,
    UpdateBook,
    ExtendTranscript,
}

impl From<JobKind> for JobKindRow {
    fn from(kind: JobKind) -> Self {
        match kind {
            JobKind::ExtractBook => Self::ExtractBook,
            JobKind::ExtractSpeakers => Self::ExtractSpeakers,
            JobKind::GenerateAudiobook => Self::GenerateAudiobook,
            JobKind::AnalyzeSegments => Self::AnalyzeSegments,
            JobKind::RegenerateSegments => Self::RegenerateSegments,
            JobKind::CleanSegments => Self::CleanSegments,
            JobKind::FinalizeAudiobook => Self::FinalizeAudiobook,
            JobKind::GenerateSample => Self::GenerateSample,
            JobKind::PublishAudiobook => Self::PublishAudiobook,
            JobKind::UpdateBook => Self::UpdateBook,
            JobKind::ExtendTranscript => Self::ExtendTranscript,
        }
    }
}

impl From<JobKindRow> for JobKind {
    fn from(row: JobKindRow) -> Self {
        match row {
            JobKindRow::ExtractBook => Self::ExtractBook,
            JobKindRow::ExtractSpeakers => Self::ExtractSpeakers,
            JobKindRow::GenerateAudiobook => Self::GenerateAudiobook,
            JobKindRow::AnalyzeSegments => Self::AnalyzeSegments,
            JobKindRow::RegenerateSegments => Self::RegenerateSegments,
            JobKindRow::CleanSegments => Self::CleanSegments,
            JobKindRow::FinalizeAudiobook => Self::FinalizeAudiobook,
            JobKindRow::GenerateSample => Self::GenerateSample,
            JobKindRow::PublishAudiobook => Self::PublishAudiobook,
            JobKindRow::UpdateBook => Self::UpdateBook,
            JobKindRow::ExtendTranscript => Self::ExtendTranscript,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct ProgressRow {
    completed: u32,
    total: u32,
}

#[derive(Serialize, Deserialize)]
enum JobStateRow {
    Queued,
    Running { progress: ProgressRow },
    Succeeded,
    Failed { reason: String },
    Cancelled,
}

impl From<&JobState> for JobStateRow {
    fn from(state: &JobState) -> Self {
        match state {
            JobState::Queued => Self::Queued,
            JobState::Running { progress } => Self::Running {
                progress: ProgressRow {
                    completed: progress.completed(),
                    total: progress.total(),
                },
            },
            JobState::Succeeded => Self::Succeeded,
            JobState::Failed { reason } => Self::Failed {
                reason: reason.clone(),
            },
            JobState::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct JobRow {
    id: String,
    kind: JobKindRow,
    state: JobStateRow,
}

impl From<&Job> for JobRow {
    fn from(job: &Job) -> Self {
        Self {
            id: job.id().to_string(),
            kind: job.kind().into(),
            state: job.state().into(),
        }
    }
}

/// Reaches `state` by replaying `Job`'s own public transitions on a freshly
/// `Queued` job — see this module's doc comment for why that's sufficient
/// instead of needing a reconstruction constructor.
fn rebuild(row: JobRow) -> Result<Job, JobRepositoryError> {
    let id = JobId::from_uuid(Uuid::parse_str(&row.id).map_err(err)?);
    let mut job = Job::new(id, row.kind.into());
    match row.state {
        JobStateRow::Queued => {}
        JobStateRow::Running { progress } => {
            job.start().map_err(err)?;
            let progress = Progress::new(progress.completed, progress.total).map_err(err)?;
            job.advance(progress).map_err(err)?;
        }
        JobStateRow::Succeeded => {
            job.start().map_err(err)?;
            job.succeed().map_err(err)?;
        }
        JobStateRow::Failed { reason } => {
            job.start().map_err(err)?;
            job.fail(reason).map_err(err)?;
        }
        JobStateRow::Cancelled => job.cancel().map_err(err)?,
    }
    Ok(job)
}

/// Milliseconds since the Unix epoch, as the job store's timestamp.
fn now_ms() -> Result<i64, JobRepositoryError> {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(err)?
        .as_millis();
    i64::try_from(ms).map_err(err)
}

/// What a stored job says about its book's narration: `None` unless it is an
/// unfinished generate or extend job.
pub(crate) fn narration_job(json: &str) -> Result<Option<NarrationJob>, serde_json::Error> {
    let row: JobRow = serde_json::from_str(json)?;
    Ok(match (row.kind, row.state) {
        (JobKindRow::GenerateAudiobook | JobKindRow::ExtendTranscript, state) => match state {
            JobStateRow::Queued => Some(NarrationJob::Queued),
            JobStateRow::Running { .. } => Some(NarrationJob::Running),
            JobStateRow::Succeeded | JobStateRow::Failed { .. } | JobStateRow::Cancelled => None,
        },
        _ => None,
    })
}

/// Selects [`RecordColumns`]. The title comes from the `books_titles` index,
/// which holds it by book id, never from the book's own (huge) row.
const SELECT_RECORDS: &str = "SELECT j.data, j.created_at, j.finished_at, b.id, b.title \
     FROM jobs j LEFT JOIN books b INDEXED BY books_titles ON b.id = j.book";

/// A job's JSON, its two times, and its book's id and title.
type RecordColumns = (
    String,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<String>,
);

fn record_columns(row: &Row<'_>) -> rusqlite::Result<RecordColumns> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
    ))
}

fn record_from_columns(
    (json, created, finished, book, title): RecordColumns,
) -> Result<JobRecord, JobRepositoryError> {
    let stored: JobRow = serde_json::from_str(&json).map_err(err)?;
    let book = book
        .zip(title)
        .map(|(id, title)| {
            let id = BookId::from_uuid(Uuid::parse_str(&id).map_err(err)?);
            Ok::<_, JobRepositoryError>(JobBook { id, title })
        })
        .transpose()?;
    Ok(JobRecord {
        job: rebuild(stored)?,
        created_ms: created.and_then(|ms| u64::try_from(ms).ok()),
        finished_ms: finished.and_then(|ms| u64::try_from(ms).ok()),
        book,
    })
}

impl SqliteStore {
    /// Upserts `job`, stamping its times, and records its book if `subject`
    /// names one.
    async fn upsert_job(
        &self,
        job: &Job,
        subject: Option<JobSubject>,
    ) -> Result<(), JobRepositoryError> {
        let json = serde_json::to_string(&JobRow::from(job)).map_err(err)?;
        let id = job.id().to_string();
        let now = now_ms()?;
        let finished = matches!(
            job.state(),
            JobState::Succeeded | JobState::Failed { .. } | JobState::Cancelled
        )
        .then_some(now);
        self.with_conn(move |conn| {
            let book: Option<String> = match subject {
                None => None,
                Some(JobSubject::Book(book)) => Some(book.to_string()),
                Some(JobSubject::Transcript(transcript)) => conn
                    .query_row(
                        "SELECT book FROM transcripts INDEXED BY transcripts_books WHERE id = ?1",
                        [transcript.to_string()],
                        |row| row.get(0),
                    )
                    .optional()?
                    .flatten(),
            };
            conn.execute(
                "INSERT INTO jobs (id, data, created_at, finished_at, book) \
                 VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(id) DO UPDATE SET \
                     data = excluded.data, \
                     finished_at = COALESCE(jobs.finished_at, excluded.finished_at), \
                     book = COALESCE(excluded.book, jobs.book)",
                params![id, json, now, finished, book],
            )?;
            Ok(())
        })
        .await
        .map_err(err)
    }
}

impl JobRepository for SqliteStore {
    async fn save(&self, job: &Job) -> Result<(), JobRepositoryError> {
        self.upsert_job(job, None).await
    }

    async fn save_about(&self, job: &Job, subject: JobSubject) -> Result<(), JobRepositoryError> {
        self.upsert_job(job, Some(subject)).await
    }

    async fn record(&self, id: JobId) -> Result<Option<JobRecord>, JobRepositoryError> {
        self.with_conn(move |conn| {
            Ok(conn
                .query_row(
                    &format!("{SELECT_RECORDS} WHERE j.id = ?1"),
                    [id.to_string()],
                    record_columns,
                )
                .optional()?)
        })
        .await
        .map_err(err)?
        .map(record_from_columns)
        .transpose()
    }

    async fn get(&self, id: JobId) -> Result<Option<Job>, JobRepositoryError> {
        let row: Option<JobRow> = self.get_row(TABLE, id.to_string()).await.map_err(err)?;
        row.map(rebuild).transpose()
    }

    async fn list(&self) -> Result<Vec<JobRecord>, JobRepositoryError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(SELECT_RECORDS)?;
            let rows = stmt
                .query_map([], record_columns)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
        .map_err(err)?
        .into_iter()
        .map(record_from_columns)
        .collect()
    }

    async fn delete(&self, id: JobId) -> Result<(), JobRepositoryError> {
        self.delete_row(TABLE, id.to_string()).await.map_err(err)
    }
}
