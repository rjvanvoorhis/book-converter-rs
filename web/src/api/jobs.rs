//! Mirrors `adapter_http::routes::jobs`'s DTOs and endpoints.

use serde::{Deserialize, Serialize};

use super::{delete, get, patch, post, ApiError, Collection, Link};

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running { completed: u32, total: u32 },
    Succeeded,
    Failed { reason: String },
    Cancelled,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Job {
    pub id: String,
    pub kind: String,
    pub status: JobStatus,
    /// Milliseconds since the Unix epoch, for jobs saved after the server
    /// started recording times.
    #[serde(default)]
    pub created_ms: Option<u64>,
    #[serde(default)]
    pub finished_ms: Option<u64>,
    /// The book the job is about, when the server knows of one.
    #[serde(default)]
    pub book: Option<JobBook>,
    /// What an `update_book` job found or did; absent for other kinds.
    #[serde(default)]
    pub report: Option<UpdateReport>,
    #[serde(rename = "_links")]
    pub links: Vec<Link>,
}

/// The book a [`Job`] is about.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct JobBook {
    pub id: String,
    pub title: String,
}

/// One chapter named in an [`UpdateReport`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChapterRef {
    pub index: u32,
    #[serde(default)]
    pub title: Option<String>,
}

impl ChapterRef {
    /// The chapter's title, or "Chapter N" (1-based) if it has none.
    #[must_use]
    pub fn label(&self) -> String {
        self.title
            .clone()
            .unwrap_or_else(|| format!("Chapter {}", self.index + 1))
    }
}

/// What an `update_book` job found, or did.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct UpdateReport {
    pub applied: bool,
    pub kept: u32,
    pub edited: Vec<ChapterRef>,
    pub dropped: Vec<ChapterRef>,
    pub added: Vec<ChapterRef>,
    pub transcripts_trimmed: u32,
}

/// "chapter" or "chapters" for `n`.
fn chapters_word(n: usize) -> &'static str {
    if n == 1 {
        "chapter"
    } else {
        "chapters"
    }
}

/// The labels joined with ", ", at most five, then "and N more".
fn names(list: &[ChapterRef]) -> String {
    const SHOWN: usize = 5;
    let mut out = list
        .iter()
        .take(SHOWN)
        .map(ChapterRef::label)
        .collect::<Vec<_>>()
        .join(", ");
    if list.len() > SHOWN {
        out.push_str(&format!(" and {} more", list.len() - SHOWN));
    }
    out
}

impl UpdateReport {
    /// Whether the update changes anything.
    #[must_use]
    pub fn changes_anything(&self) -> bool {
        !self.added.is_empty() || !self.dropped.is_empty()
    }

    /// One sentence per thing the update does, for an alert.
    #[must_use]
    pub fn summary(&self) -> String {
        if !self.changes_anything() {
            return "This copy has no new chapters.".to_owned();
        }
        let mut parts = Vec::new();
        if !self.added.is_empty() {
            parts.push(format!(
                "Adds {} {}: {}.",
                self.added.len(),
                chapters_word(self.added.len()),
                names(&self.added)
            ));
        }
        if !self.dropped.is_empty() {
            parts.push(format!(
                "Replaces {} {} that were already narrated: {}.",
                self.dropped.len(),
                chapters_word(self.dropped.len()),
                names(&self.dropped)
            ));
        }
        if !self.edited.is_empty() {
            parts.push(format!(
                "{} earlier {} differ in this copy; their text and audio stay as they are.",
                self.edited.len(),
                chapters_word(self.edited.len())
            ));
        }
        parts.push(format!(
            "Keeps the first {} {} unchanged.",
            self.kept,
            chapters_word(self.kept as usize)
        ));
        parts.join(" ")
    }
}

impl Job {
    #[must_use]
    pub fn is_finished(&self) -> bool {
        matches!(
            self.status,
            JobStatus::Succeeded | JobStatus::Failed { .. } | JobStatus::Cancelled
        )
    }

    #[must_use]
    pub fn is_cancellable(&self) -> bool {
        matches!(self.status, JobStatus::Queued | JobStatus::Running { .. })
    }

    /// The link to whatever this job produced (a book, transcript,
    /// attribution, analysis, or finalized audio), if it succeeded.
    #[must_use]
    pub fn result_link(&self) -> Option<&Link> {
        self.links
            .iter()
            .find(|l| !matches!(l.rel.as_str(), "self" | "cancel" | "delete"))
    }
}

pub async fn list_jobs() -> Result<Vec<Job>, ApiError> {
    get::<Collection<Job>>("/jobs").await.map(|c| c.data)
}

/// Deletes a finished job's record (`DELETE /jobs/{id}`); the server refuses
/// a queued or running one.
pub async fn delete_job(id: &str) -> Result<(), ApiError> {
    delete(&format!("/jobs/{id}")).await
}

pub async fn get_job(id: &str) -> Result<Job, ApiError> {
    get(&format!("/jobs/{id}")).await
}

/// How often [`await_job`] polls while a job is still `queued`/`running`.
const AWAIT_POLL_MS: u64 = 1000;

/// Polls `GET /jobs/{id}` every second until it leaves
/// `Queued`/`Running`, then returns the final job — for a UI that starts
/// one job and wants to show "pending -> done" around it, as opposed to
/// `list_jobs`'s page-wide polling table.
pub async fn await_job(id: &str) -> Result<Job, ApiError> {
    await_job_with(id, |_| {}).await
}

/// Like [`await_job`], but calls `on_progress` with each still-pending
/// snapshot it polls, so a UI can show fine-grained progress (e.g.
/// "rendering segment 12/118" from a `Running { completed, total }`)
/// instead of a static spinner. The terminal job is only ever returned,
/// never passed to `on_progress`.
pub async fn await_job_with(
    id: &str,
    mut on_progress: impl FnMut(&JobStatus),
) -> Result<Job, ApiError> {
    loop {
        let job = get_job(id).await?;
        if !matches!(job.status, JobStatus::Queued | JobStatus::Running { .. }) {
            return Ok(job);
        }
        on_progress(&job.status);
        gloo_timers::future::sleep(std::time::Duration::from_millis(AWAIT_POLL_MS)).await;
    }
}

pub async fn cancel_job(id: &str) -> Result<Job, ApiError> {
    #[derive(Serialize)]
    #[serde(rename_all = "snake_case")]
    enum Status {
        Cancelled,
    }
    #[derive(Serialize)]
    struct Body {
        status: Status,
    }
    patch(
        &format!("/jobs/{id}"),
        &Body {
            status: Status::Cancelled,
        },
    )
    .await
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExtractionSource {
    Folder { path: String },
    Epub { path: String },
    Ao3 { path: String },
    Url { path: String },
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UncastPolicy {
    Reject,
    UseNarrator,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Narration {
    NarratorOnly,
    Cast { uncast: UncastPolicy },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CreateJob {
    ExtractBook {
        source: ExtractionSource,
    },
    ExtractSpeakers {
        book: String,
    },
    GenerateAudiobook {
        book: String,
        engine: String,
        narrator_voice: String,
        dicts: Vec<String>,
        narration: Narration,
    },
    AnalyzeSegments {
        transcript: String,
    },
    FinalizeAudiobook {
        transcript: String,
    },
    PublishAudiobook {
        transcript: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        series: Option<String>,
        replace: bool,
    },
    GenerateSample {
        engine: String,
        voice: String,
    },
    RegenerateSegments {
        transcript: String,
        segments: Vec<RegenerateSegment>,
    },
    UpdateBook {
        book: String,
        source: ExtractionSource,
        dry_run: bool,
    },
    ExtendTranscript {
        transcript: String,
    },
}

/// What a regeneration does to one segment's spoken text. Serialized as
/// `"keep"`, `{"set": "..."}`, or `"clear"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpokenEdit {
    #[default]
    Keep,
    Set(String),
    Clear,
}

/// One segment of a `regenerate_segments` job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RegenerateSegment {
    pub id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    pub spoken: SpokenEdit,
}

pub async fn create_job(req: &CreateJob) -> Result<Job, ApiError> {
    post("/jobs", req).await
}
