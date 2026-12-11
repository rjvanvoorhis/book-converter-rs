//! `JobRepository` backed by `SQLite`.
//!
//! `Job`'s only public constructor (`Job::new`) always starts `Queued` —
//! there's no way to construct one directly in an arbitrary state. Unlike
//! `Analysis`/`FinalizedAudio`/`Transcript`, that's not a gap worth patching:
//! every other state is reachable by replaying `Job`'s own public
//! transition methods (`start`/`advance`/`succeed`/`fail`/`cancel`), so
//! [`rebuild`] does exactly that instead of needing a `from_stored`.

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use app::ports::jobs::{JobRecord, JobRepository, JobRepositoryError};
use domain::ids::JobId;
use domain::job::{Job, JobKind, JobState, Progress};
use rusqlite::params;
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

impl JobRepository for SqliteStore {
    async fn save(&self, job: &Job) -> Result<(), JobRepositoryError> {
        let json = serde_json::to_string(&JobRow::from(job)).map_err(err)?;
        let id = job.id().to_string();
        let now = now_ms()?;
        let finished = matches!(
            job.state(),
            JobState::Succeeded | JobState::Failed { .. } | JobState::Cancelled
        )
        .then_some(now);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().expect("sqlite connection mutex poisoned");
            conn.execute(
                "INSERT INTO jobs (id, data, created_at, finished_at) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(id) DO UPDATE SET \
                     data = excluded.data, \
                     finished_at = COALESCE(jobs.finished_at, excluded.finished_at)",
                params![id, json, now, finished],
            )?;
            Ok::<(), rusqlite::Error>(())
        })
        .await
        .map_err(err)?
        .map_err(err)
    }

    async fn get(&self, id: JobId) -> Result<Option<Job>, JobRepositoryError> {
        let row: Option<JobRow> = self.get_row(TABLE, id.to_string()).await.map_err(err)?;
        row.map(rebuild).transpose()
    }

    async fn list(&self) -> Result<Vec<JobRecord>, JobRepositoryError> {
        type Raw = (String, Option<i64>, Option<i64>);
        let conn = Arc::clone(&self.conn);
        let raw: Vec<Raw> = tokio::task::spawn_blocking(move || -> rusqlite::Result<Vec<Raw>> {
            let conn = conn.lock().expect("sqlite connection mutex poisoned");
            let mut stmt = conn.prepare("SELECT data, created_at, finished_at FROM jobs")?;
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect()
        })
        .await
        .map_err(err)?
        .map_err(err)?;
        raw.into_iter()
            .map(|(json, created, finished)| {
                let stored: JobRow = serde_json::from_str(&json).map_err(err)?;
                Ok(JobRecord {
                    job: rebuild(stored)?,
                    created_ms: created.and_then(|ms| u64::try_from(ms).ok()),
                    finished_ms: finished.and_then(|ms| u64::try_from(ms).ok()),
                })
            })
            .collect()
    }

    async fn delete(&self, id: JobId) -> Result<(), JobRepositoryError> {
        self.delete_row(TABLE, id.to_string()).await.map_err(err)
    }
}
