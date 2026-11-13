//! `JobRepository` backed by `SQLite`.
//!
//! `Job`'s only public constructor (`Job::new`) always starts `Queued` —
//! there's no way to construct one directly in an arbitrary state. Unlike
//! `Analysis`/`FinalizedAudio`/`Transcript`, that's not a gap worth patching:
//! every other state is reachable by replaying `Job`'s own public
//! transition methods (`start`/`advance`/`succeed`/`fail`/`cancel`), so
//! [`rebuild`] does exactly that instead of needing a `from_stored`.

use app::ports::jobs::{JobRepository, JobRepositoryError};
use domain::ids::JobId;
use domain::job::{Job, JobKind, JobState, Progress};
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

impl JobRepository for SqliteStore {
    async fn save(&self, job: &Job) -> Result<(), JobRepositoryError> {
        let row = JobRow::from(job);
        self.save_row(TABLE, job.id().to_string(), &row)
            .await
            .map_err(err)
    }

    async fn get(&self, id: JobId) -> Result<Option<Job>, JobRepositoryError> {
        let row: Option<JobRow> = self.get_row(TABLE, id.to_string()).await.map_err(err)?;
        row.map(rebuild).transpose()
    }

    async fn list(&self) -> Result<Vec<Job>, JobRepositoryError> {
        let rows: Vec<JobRow> = self.list_rows(TABLE).await.map_err(err)?;
        rows.into_iter().map(rebuild).collect()
    }
}
