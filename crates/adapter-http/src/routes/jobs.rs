//! The `jobs` resource: `POST /jobs` creates one (dispatching on a `kind`
//! tag in the body to whichever of the ten job kinds that has a
//! `Start*`/`Run*` pair built in `app` — only `CleanSegments` has no `kind`
//! here, since `app::use_cases::jobs` has no implementation for it yet,
//! nothing to call). `GET /jobs`, `GET
//! /jobs/{id}`, and `PATCH /jobs/{id}` (to cancel) round out the resource.
//!
//! `POST /jobs` calls `Start*` (which persists a `Queued` job and enqueues
//! into `adapter_store::InMemoryJobQueue`) and returns `202 Accepted` with
//! the job resource immediately, then `tokio::spawn`s the matching `Run*`
//! in the background — the "in-process worker pool" `docs/architecture.md`
//! already named, made concrete now that an HTTP caller actually needs the
//! `202 Accepted` + poll semantics the Behaviors table documents, rather
//! than blocking the request for as long as the job takes to finish.
//!
//! Every handler here returns `Result<_, ApiError>` whose possible causes
//! are evident from its short body — `# Errors` sections would just
//! restate the match arms in prose.
#![allow(clippy::missing_errors_doc)]

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use domain::{
    generation::{GenerateParams, Narration},
    ids::{BookId, DictId, JobId, SegmentId, SeriesId, TranscriptId},
    job::{Job, JobKind, JobState},
    publication::PublishParams,
    regeneration::{RegenerateParams, SpokenEdit, TargetEdit},
};
use serde::{Deserialize, Serialize};

use app::{
    ports::extraction::ExtractionSource,
    use_cases::job_control::{CancelJob, CancelJobError, DeleteJob, DeleteJobError},
    use_cases::jobs::{
        analyze_segments::{RunAnalyzeSegments, StartAnalyzeSegments, StartAnalyzeSegmentsError},
        extract_book::{RunExtractBook, StartExtractBook, StartExtractBookError},
        extract_speakers::{RunExtractSpeakers, StartExtractSpeakers, StartExtractSpeakersError},
        finalize_audiobook::{
            RunFinalizeAudiobook, StartFinalizeAudiobook, StartFinalizeAudiobookError,
        },
        generate_audiobook::{
            GatherContextError, RunGenerateAudiobook, StartExtendTranscript,
            StartExtendTranscriptError, StartGenerateAudiobook, StartGenerateAudiobookError,
        },
        generate_sample::{RunGenerateSample, StartGenerateSample, StartGenerateSampleError},
        publish_audiobook::{
            PublishPreflightError, RunPublishAudiobook, StartPublishAudiobook,
            StartPublishAudiobookError,
        },
        regenerate_segments::{
            RunRegenerateSegments, StartRegenerateSegments, StartRegenerateSegmentsError,
        },
        update_book::{
            BookUpdateReport, ChapterSummary, RunUpdateBook, StartUpdateBook, StartUpdateBookError,
        },
    },
};

use crate::{
    error::ApiError,
    hal::{Link, Links},
    parse,
    state::AppState,
};

fn job_kind_str(kind: JobKind) -> &'static str {
    match kind {
        JobKind::ExtractBook => "extract_book",
        JobKind::ExtractSpeakers => "extract_speakers",
        JobKind::GenerateAudiobook => "generate_audiobook",
        JobKind::AnalyzeSegments => "analyze_segments",
        JobKind::RegenerateSegments => "regenerate_segments",
        JobKind::CleanSegments => "clean_segments",
        JobKind::FinalizeAudiobook => "finalize_audiobook",
        JobKind::GenerateSample => "generate_sample",
        JobKind::PublishAudiobook => "publish_audiobook",
        JobKind::UpdateBook => "update_book",
        JobKind::ExtendTranscript => "extend_transcript",
    }
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum JobStatusDto {
    Queued,
    Running { completed: u32, total: u32 },
    Succeeded,
    Failed { reason: String },
    Cancelled,
}

/// A job resource. `created_ms`/`finished_ms` (milliseconds since the Unix
/// epoch) are present only in `GET /jobs`' list, and only for jobs the store
/// recorded times for; `GET /jobs/{id}` and `PATCH` omit them.
#[derive(Serialize)]
pub struct JobDto {
    pub id: String,
    pub kind: String,
    pub status: JobStatusDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_ms: Option<u64>,
    /// What an `update_book` job found, once it has finished. Kept in memory
    /// only, so it is gone after a restart.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<serde_json::Value>,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn job_dto(
    job: &Job,
    result: Option<crate::state::Link>,
    report: Option<serde_json::Value>,
) -> JobDto {
    let href = format!("/jobs/{}", job.id());
    let mut links = vec![Link::get("self", href.clone())];
    if matches!(job.state(), JobState::Queued | JobState::Running { .. }) {
        links.push(Link::new("cancel", href, "PATCH"));
    } else {
        links.push(Link::new("delete", href, "DELETE"));
    }
    if let Some(result) = result {
        links.push(Link::get(result.rel, result.href));
    }

    JobDto {
        id: job.id().to_string(),
        kind: job_kind_str(job.kind()).to_owned(),
        status: match job.state() {
            JobState::Queued => JobStatusDto::Queued,
            JobState::Running { progress } => JobStatusDto::Running {
                completed: progress.completed(),
                total: progress.total(),
            },
            JobState::Succeeded => JobStatusDto::Succeeded,
            JobState::Failed { reason } => JobStatusDto::Failed {
                reason: reason.clone(),
            },
            JobState::Cancelled => JobStatusDto::Cancelled,
        },
        created_ms: None,
        finished_ms: None,
        report,
        links: Links(links),
    }
}

/// `GET /jobs`
pub async fn list_jobs(
    State(state): State<AppState>,
) -> Result<Json<crate::hal::Collection<JobDto>>, ApiError> {
    let jobs = app::use_cases::job_control::ListJobs::new(state.store.clone())
        .run()
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let dtos = jobs
        .iter()
        .map(|record| {
            let mut dto = job_dto(
                &record.job,
                state.results.get(record.job.id()),
                state.results.report(record.job.id()),
            );
            dto.created_ms = record.created_ms;
            dto.finished_ms = record.finished_ms;
            dto
        })
        .collect();
    Ok(Json(crate::hal::Collection::new(dtos, "/jobs")))
}

/// `GET /jobs/{id}`
pub async fn get_job(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<JobDto>, ApiError> {
    let id = parse::uuid_id(&id, JobId::from_uuid)?;
    let job = app::use_cases::job_control::GetJob::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    job.map(|j| {
        let result = state.results.get(j.id());
        Json(job_dto(&j, result, state.results.report(j.id())))
    })
    .ok_or_else(|| ApiError::not_found(format!("no such job: {id}")))
}

impl From<CancelJobError> for ApiError {
    fn from(e: CancelJobError) -> Self {
        match e {
            CancelJobError::NotFound(_) => Self::not_found(e.to_string()),
            CancelJobError::Transition(_) => Self::conflict(e.to_string()),
            CancelJobError::Repository(_) | CancelJobError::Queue(_) => {
                Self::internal(e.to_string())
            }
        }
    }
}

impl From<DeleteJobError> for ApiError {
    fn from(e: DeleteJobError) -> Self {
        match e {
            DeleteJobError::NotFound(_) => Self::not_found(e.to_string()),
            DeleteJobError::NotFinished(_) => Self::conflict(e.to_string()),
            DeleteJobError::Repository(_) => Self::internal(e.to_string()),
        }
    }
}

/// `DELETE /jobs/{id}` — removes a finished job's record only; what the job
/// produced is untouched. A queued or running job is refused with 409.
pub async fn delete_job(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = parse::uuid_id(&id, JobId::from_uuid)?;
    DeleteJob::new(state.store.clone()).run(id).await?;
    state.results.remove(id);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct UpdateJobRequest {
    pub status: UpdateJobStatus,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpdateJobStatus {
    Cancelled,
}

/// `PATCH /jobs/{id}` — the only transition a client can request is
/// `{"status": "cancelled"}`; every other transition is driven by the job
/// itself as it runs.
pub async fn update_job(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateJobRequest>,
) -> Result<Json<JobDto>, ApiError> {
    let id = parse::uuid_id(&id, JobId::from_uuid)?;
    match body.status {
        UpdateJobStatus::Cancelled => {
            CancelJob::new(state.store.clone(), &*state.queue)
                .run(id)
                .await?;
        }
    }
    let job = app::use_cases::job_control::GetJob::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::not_found(format!("no such job: {id}")))?;
    let result = state.results.get(job.id());
    Ok(Json(job_dto(&job, result, state.results.report(job.id()))))
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExtractionSourceRequest {
    Folder { path: String },
    Epub { path: String },
    Ao3 { path: String },
    Url { path: String },
}

impl From<ExtractionSourceRequest> for ExtractionSource {
    fn from(source: ExtractionSourceRequest) -> Self {
        match source {
            ExtractionSourceRequest::Folder { path } => Self::Folder(path),
            ExtractionSourceRequest::Epub { path } => Self::Epub(path),
            ExtractionSourceRequest::Ao3 { path } => Self::Ao3(path),
            ExtractionSourceRequest::Url { path } => Self::Url(path),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UncastPolicyRequest {
    Reject,
    UseNarrator,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NarrationRequest {
    NarratorOnly,
    Cast { uncast: UncastPolicyRequest },
}

#[derive(Deserialize)]
pub struct RegenerateSegmentRequest {
    pub id: u32,
    #[serde(default)]
    pub voice: Option<String>,
    #[serde(default)]
    pub spoken: SpokenEditRequest,
}

/// How a regenerated segment's spoken text changes: absent or `"keep"`,
/// `{"set": "..."}`, or `"clear"`.
#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SpokenEditRequest {
    #[default]
    Keep,
    Set(String),
    Clear,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CreateJobRequest {
    ExtractBook {
        source: ExtractionSourceRequest,
    },
    ExtractSpeakers {
        book: String,
    },
    GenerateAudiobook {
        book: String,
        engine: String,
        narrator_voice: String,
        #[serde(default)]
        dicts: Vec<String>,
        narration: NarrationRequest,
    },
    AnalyzeSegments {
        transcript: String,
    },
    FinalizeAudiobook {
        transcript: String,
    },
    GenerateSample {
        engine: String,
        voice: String,
    },
    RegenerateSegments {
        transcript: String,
        segments: Vec<RegenerateSegmentRequest>,
    },
    PublishAudiobook {
        transcript: String,
        #[serde(default)]
        series: Option<String>,
        #[serde(default)]
        replace: bool,
    },
    UpdateBook {
        book: String,
        source: ExtractionSourceRequest,
        #[serde(default)]
        dry_run: bool,
    },
    ExtendTranscript {
        transcript: String,
    },
}

fn to_regenerate_params(
    transcript: TranscriptId,
    segments: Vec<RegenerateSegmentRequest>,
) -> Result<RegenerateParams, ApiError> {
    let mut targets = std::collections::BTreeMap::new();
    for RegenerateSegmentRequest { id, voice, spoken } in segments {
        let voice = voice.as_deref().map(parse::voice_id).transpose()?;
        let spoken = match spoken {
            SpokenEditRequest::Keep => SpokenEdit::Keep,
            SpokenEditRequest::Set(text) => SpokenEdit::Set(text),
            SpokenEditRequest::Clear => SpokenEdit::Clear,
        };
        if targets
            .insert(SegmentId::new(id), TargetEdit { voice, spoken })
            .is_some()
        {
            return Err(ApiError::bad_request(format!(
                "segment {id} listed more than once"
            )));
        }
    }
    Ok(RegenerateParams {
        transcript,
        targets,
    })
}

fn to_generate_params(
    book: BookId,
    engine: &str,
    narrator_voice: &str,
    dicts: &[String],
    narration: NarrationRequest,
) -> Result<GenerateParams, ApiError> {
    use domain::casting::UncastPolicy;

    let engine = parse::engine_id(engine)?;
    let narrator = parse::voice_id(narrator_voice)?;
    let dicts = dicts
        .iter()
        .map(|raw| parse::uuid_id(raw, DictId::from_uuid))
        .collect::<Result<Vec<_>, _>>()?;
    let narration = match narration {
        NarrationRequest::NarratorOnly => Narration::NarratorOnly,
        NarrationRequest::Cast { uncast } => Narration::Cast {
            uncast: match uncast {
                UncastPolicyRequest::Reject => UncastPolicy::Reject,
                UncastPolicyRequest::UseNarrator => UncastPolicy::UseNarrator,
            },
        },
    };

    Ok(GenerateParams {
        book,
        engine,
        narrator,
        dicts,
        narration,
    })
}

impl From<StartExtractBookError> for ApiError {
    fn from(e: StartExtractBookError) -> Self {
        Self::internal(e.to_string())
    }
}

impl From<StartExtractSpeakersError> for ApiError {
    fn from(e: StartExtractSpeakersError) -> Self {
        Self::internal(e.to_string())
    }
}

impl From<GatherContextError> for ApiError {
    fn from(e: GatherContextError) -> Self {
        match e {
            GatherContextError::BookNotFound(_) => Self::not_found(e.to_string()),
            GatherContextError::Books(_)
            | GatherContextError::Attributions(_)
            | GatherContextError::Castings(_)
            | GatherContextError::Speakers(_)
            | GatherContextError::Dicts(_)
            | GatherContextError::Voices(_) => Self::internal(e.to_string()),
        }
    }
}

impl From<StartGenerateAudiobookError> for ApiError {
    fn from(e: StartGenerateAudiobookError) -> Self {
        match e {
            StartGenerateAudiobookError::Context(ctx) => ctx.into(),
            StartGenerateAudiobookError::Plan(_) => Self::bad_request(e.to_string()),
            StartGenerateAudiobookError::Jobs(_) | StartGenerateAudiobookError::Queue(_) => {
                Self::internal(e.to_string())
            }
        }
    }
}

impl From<StartAnalyzeSegmentsError> for ApiError {
    fn from(e: StartAnalyzeSegmentsError) -> Self {
        Self::internal(e.to_string())
    }
}

impl From<StartFinalizeAudiobookError> for ApiError {
    fn from(e: StartFinalizeAudiobookError) -> Self {
        Self::internal(e.to_string())
    }
}

impl From<StartGenerateSampleError> for ApiError {
    fn from(e: StartGenerateSampleError) -> Self {
        Self::internal(e.to_string())
    }
}

impl From<StartRegenerateSegmentsError> for ApiError {
    fn from(e: StartRegenerateSegmentsError) -> Self {
        match e {
            StartRegenerateSegmentsError::TranscriptNotFound(_) => Self::not_found(e.to_string()),
            StartRegenerateSegmentsError::Plan(_) => Self::bad_request(e.to_string()),
            StartRegenerateSegmentsError::Transcripts(_)
            | StartRegenerateSegmentsError::Jobs(_)
            | StartRegenerateSegmentsError::Queue(_) => Self::internal(e.to_string()),
        }
    }
}

impl From<StartUpdateBookError> for ApiError {
    fn from(e: StartUpdateBookError) -> Self {
        match e {
            StartUpdateBookError::BookNotFound(_) => Self::not_found(e.to_string()),
            StartUpdateBookError::Books(_)
            | StartUpdateBookError::Jobs(_)
            | StartUpdateBookError::Queue(_) => Self::internal(e.to_string()),
        }
    }
}

impl From<StartExtendTranscriptError> for ApiError {
    fn from(e: StartExtendTranscriptError) -> Self {
        match e {
            StartExtendTranscriptError::TranscriptNotFound(_)
            | StartExtendTranscriptError::BookNotFound(_) => Self::not_found(e.to_string()),
            StartExtendTranscriptError::NothingToAppend(_) => Self::conflict(e.to_string()),
            StartExtendTranscriptError::Transcripts(_)
            | StartExtendTranscriptError::Books(_)
            | StartExtendTranscriptError::Jobs(_)
            | StartExtendTranscriptError::Queue(_) => Self::internal(e.to_string()),
        }
    }
}

/// An update's report as the API shows it.
fn update_report_json(report: &BookUpdateReport) -> serde_json::Value {
    let chapters = |list: &[ChapterSummary]| -> Vec<serde_json::Value> {
        list.iter()
            .map(|chapter| {
                serde_json::json!({
                    "index": chapter.index.get(),
                    "title": chapter.title,
                })
            })
            .collect()
    };
    serde_json::json!({
        "applied": report.applied,
        "kept": report.kept,
        "edited": chapters(&report.edited),
        "dropped": chapters(&report.dropped),
        "added": chapters(&report.added),
        "transcripts_trimmed": report.transcripts_trimmed,
    })
}

impl From<PublishPreflightError> for ApiError {
    fn from(e: PublishPreflightError) -> Self {
        match e {
            PublishPreflightError::TranscriptNotFound(_)
            | PublishPreflightError::BookNotFound(_) => Self::not_found(e.to_string()),
            PublishPreflightError::Plan(_) => Self::bad_request(e.to_string()),
            PublishPreflightError::LibraryUnreachable(_) => Self::conflict(e.to_string()),
            PublishPreflightError::Transcripts(_)
            | PublishPreflightError::Books(_)
            | PublishPreflightError::Audio(_)
            | PublishPreflightError::Series(_)
            | PublishPreflightError::Entries(_) => Self::internal(e.to_string()),
        }
    }
}

impl From<StartPublishAudiobookError> for ApiError {
    fn from(e: StartPublishAudiobookError) -> Self {
        match e {
            StartPublishAudiobookError::Preflight(p) => p.into(),
            StartPublishAudiobookError::Jobs(_) | StartPublishAudiobookError::Queue(_) => {
                Self::internal(e.to_string())
            }
        }
    }
}

/// Runs a queued `ExtractBook` job in the background, recording the book it
/// produces as the job's result link.
fn spawn_extract_book(state: &AppState, job_id: JobId, source: ExtractionSource) {
    let state = state.clone();
    tokio::spawn(async move {
        let result = RunExtractBook::new(
            state.extractor.clone(),
            state.store.clone(),
            state.store.clone(),
            &state.ids,
        )
        .run(job_id, source)
        .await;
        match result {
            Ok(book_id) => state
                .results
                .set(job_id, "book", format!("/books/{book_id}")),
            Err(e) => eprintln!("ExtractBook job {job_id} failed: {e}"),
        }
    });
}

pub(crate) async fn fetch_job_dto(state: &AppState, id: JobId) -> Result<JobDto, ApiError> {
    let job = app::use_cases::job_control::GetJob::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::internal(format!("job {id} vanished immediately after Start")))?;
    let result = state.results.get(job.id());
    Ok(job_dto(&job, result, state.results.report(job.id())))
}

/// `POST /jobs`
#[allow(clippy::too_many_lines)]
pub async fn create_job(
    State(state): State<AppState>,
    Json(body): Json<CreateJobRequest>,
) -> Result<(StatusCode, Json<JobDto>), ApiError> {
    let job_id = match body {
        CreateJobRequest::ExtractBook { source } => {
            let source: ExtractionSource = source.into();
            let job_id = StartExtractBook::new(state.store.clone(), &*state.queue, &state.ids)
                .run(source.clone())
                .await?;
            spawn_extract_book(&state, job_id, source);
            job_id
        }
        CreateJobRequest::ExtractSpeakers { book } => {
            let book_id = parse::uuid_id(&book, BookId::from_uuid)?;
            let job_id = StartExtractSpeakers::new(state.store.clone(), &*state.queue, &state.ids)
                .run(book_id)
                .await?;

            let state = state.clone();
            tokio::spawn(async move {
                let result = RunExtractSpeakers::new(
                    &state.detector,
                    state.store.clone(),
                    state.store.clone(),
                    state.store.clone(),
                )
                .run(job_id, book_id)
                .await;
                match result {
                    Ok(()) => state.results.set(
                        job_id,
                        "attribution",
                        format!("/books/{book_id}/attribution"),
                    ),
                    Err(e) => eprintln!("ExtractSpeakers job {job_id} failed: {e}"),
                }
            });
            job_id
        }
        CreateJobRequest::GenerateAudiobook {
            book,
            engine,
            narrator_voice,
            dicts,
            narration,
        } => {
            let book_id = parse::uuid_id(&book, BookId::from_uuid)?;
            let params = to_generate_params(book_id, &engine, &narrator_voice, &dicts, narration)?;

            let job_id = StartGenerateAudiobook::new(
                state.store.clone(),
                state.store.clone(),
                state.store.clone(),
                state.store.clone(),
                state.store.clone(),
                &*state.engines,
                &*state.voices,
                state.store.clone(),
                &*state.queue,
                &state.ids,
            )
            .run(params.clone())
            .await?;

            let state = state.clone();
            let default_concurrency = state.default_concurrency;
            let segment_limits = state.segment_limits;
            state.worker.clone().submit(job_id, async move {
                let result = RunGenerateAudiobook::new(
                    state.store.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    &*state.engines,
                    &*state.voices,
                    state.clips.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    &state.ids,
                    segment_limits,
                    default_concurrency,
                )
                .run(job_id, params)
                .await;
                match result {
                    Ok(Some(transcript_id)) => {
                        state.results.set(
                            job_id,
                            "transcript",
                            format!("/transcripts/{transcript_id}"),
                        );
                    }
                    Ok(None) => {}
                    Err(e) => eprintln!("GenerateAudiobook job {job_id} failed: {e}"),
                }
            });
            job_id
        }
        CreateJobRequest::AnalyzeSegments { transcript } => {
            let transcript_id = parse::uuid_id(&transcript, TranscriptId::from_uuid)?;
            let job_id = StartAnalyzeSegments::new(state.store.clone(), &*state.queue, &state.ids)
                .run(transcript_id)
                .await?;

            let state = state.clone();
            tokio::spawn(async move {
                let result = RunAnalyzeSegments::new(
                    state.store.clone(),
                    state.clips.clone(),
                    state.processor.clone(),
                    state.store.clone(),
                    state.store.clone(),
                )
                .run(job_id, transcript_id)
                .await;
                match result {
                    Ok(Some(_)) => state.results.set(
                        job_id,
                        "analysis",
                        format!("/transcripts/{transcript_id}/analysis"),
                    ),
                    Ok(None) => {}
                    Err(e) => eprintln!("AnalyzeSegments job {job_id} failed: {e}"),
                }
            });
            job_id
        }
        CreateJobRequest::FinalizeAudiobook { transcript } => {
            let transcript_id = parse::uuid_id(&transcript, TranscriptId::from_uuid)?;
            let job_id =
                StartFinalizeAudiobook::new(state.store.clone(), &*state.queue, &state.ids)
                    .run(transcript_id)
                    .await?;

            let state = state.clone();
            state.worker.clone().submit(job_id, async move {
                let result = RunFinalizeAudiobook::new(
                    state.store.clone(),
                    state.store.clone(),
                    state.clips.clone(),
                    state.writer.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    state.publisher.clone(),
                )
                .run(job_id, transcript_id)
                .await;
                match result {
                    Ok(Some(_)) => state.results.set(
                        job_id,
                        "audio",
                        format!("/transcripts/{transcript_id}/audio"),
                    ),
                    Ok(None) => {}
                    Err(e) => eprintln!("FinalizeAudiobook job {job_id} failed: {e}"),
                }
            });
            job_id
        }
        CreateJobRequest::GenerateSample { engine, voice } => {
            let engine_id = parse::engine_id(&engine)?;
            let voice_id = parse::voice_id(&voice)?;
            let job_id = StartGenerateSample::new(state.store.clone(), &*state.queue, &state.ids)
                .run(engine_id.clone(), voice_id.clone())
                .await?;

            let state = state.clone();
            tokio::spawn(async move {
                let result = RunGenerateSample::new(
                    &*state.engines,
                    state.samples.clone(),
                    state.store.clone(),
                )
                .run(job_id, engine_id.clone(), voice_id.clone())
                .await;
                match result {
                    Ok(()) => state.results.set(
                        job_id,
                        "sample",
                        format!("/engines/{engine_id}/voices/{voice_id}/sample/audio"),
                    ),
                    Err(e) => eprintln!("GenerateSample job {job_id} failed: {e}"),
                }
            });
            job_id
        }
        CreateJobRequest::RegenerateSegments {
            transcript,
            segments,
        } => {
            let transcript_id = parse::uuid_id(&transcript, TranscriptId::from_uuid)?;
            let params = to_regenerate_params(transcript_id, segments)?;
            let job_id = StartRegenerateSegments::new(
                state.store.clone(),
                state.store.clone(),
                &*state.queue,
                &state.ids,
            )
            .run(params.clone())
            .await?;

            let state = state.clone();
            let default_concurrency = state.default_concurrency;
            state.worker.clone().submit(job_id, async move {
                let result = RunRegenerateSegments::new(
                    state.store.clone(),
                    state.store.clone(),
                    &*state.engines,
                    state.clips.clone(),
                    state.store.clone(),
                    &state.ids,
                    default_concurrency,
                )
                .run(job_id, params)
                .await;
                match result {
                    Ok(Some(_)) => state.results.set(
                        job_id,
                        "transcript",
                        format!("/transcripts/{transcript_id}"),
                    ),
                    Ok(None) => {}
                    Err(e) => eprintln!("RegenerateSegments job {job_id} failed: {e}"),
                }
            });
            job_id
        }
        CreateJobRequest::PublishAudiobook {
            transcript,
            series,
            replace,
        } => {
            let transcript_id = parse::uuid_id(&transcript, TranscriptId::from_uuid)?;
            let series_id = series
                .as_deref()
                .map(|raw| parse::uuid_id(raw, SeriesId::from_uuid))
                .transpose()?;
            let Some(publisher) = state.publisher.clone() else {
                return Err(ApiError::conflict(
                    "no audiobook library is configured; start bin with --library-dir, \
                     --abs-url, --abs-library-id and --abs-token",
                ));
            };
            let params = PublishParams {
                transcript: transcript_id,
                series: series_id,
                replace,
            };
            let job_id = StartPublishAudiobook::new(
                state.store.clone(),
                state.store.clone(),
                state.store.clone(),
                state.store.clone(),
                state.store.clone(),
                publisher.clone(),
                state.store.clone(),
                &*state.queue,
                &state.ids,
            )
            .run(params.clone())
            .await?;

            let state = state.clone();
            tokio::spawn(async move {
                let result = RunPublishAudiobook::new(
                    state.store.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    publisher,
                    state.store.clone(),
                )
                .run(job_id, params)
                .await;
                match result {
                    Ok(Some(_)) => state.results.set(
                        job_id,
                        "audio",
                        format!("/transcripts/{transcript_id}/audio"),
                    ),
                    Ok(None) => {}
                    Err(e) => eprintln!("PublishAudiobook job {job_id} failed: {e}"),
                }
            });
            job_id
        }
        CreateJobRequest::UpdateBook {
            book,
            source,
            dry_run,
        } => {
            let book_id = parse::uuid_id(&book, BookId::from_uuid)?;
            let source: ExtractionSource = source.into();
            let job_id = StartUpdateBook::new(
                state.store.clone(),
                state.store.clone(),
                &*state.queue,
                &state.ids,
            )
            .run(book_id, source.clone(), dry_run)
            .await?;

            let state = state.clone();
            tokio::spawn(async move {
                let result = RunUpdateBook::new(
                    state.extractor.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    &state.detector,
                    state.clips.clone(),
                    state.store.clone(),
                )
                .run(job_id, book_id, source, dry_run)
                .await;
                match result {
                    Ok(report) => {
                        state
                            .results
                            .set_report(job_id, update_report_json(&report));
                        if report.applied {
                            state
                                .results
                                .set(job_id, "book", format!("/books/{book_id}"));
                        }
                    }
                    Err(e) => eprintln!("UpdateBook job {job_id} failed: {e}"),
                }
            });
            job_id
        }
        CreateJobRequest::ExtendTranscript { transcript } => {
            let transcript_id = parse::uuid_id(&transcript, TranscriptId::from_uuid)?;
            let job_id = StartExtendTranscript::new(
                state.store.clone(),
                state.store.clone(),
                state.store.clone(),
                &*state.queue,
                &state.ids,
            )
            .run(transcript_id)
            .await?;

            let state = state.clone();
            let default_concurrency = state.default_concurrency;
            let segment_limits = state.segment_limits;
            state.worker.clone().submit(job_id, async move {
                let result = RunGenerateAudiobook::new(
                    state.store.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    &*state.engines,
                    &*state.voices,
                    state.clips.clone(),
                    state.store.clone(),
                    state.store.clone(),
                    &state.ids,
                    segment_limits,
                    default_concurrency,
                )
                .extend(job_id, transcript_id)
                .await;
                match result {
                    Ok(Some(_)) => state.results.set(
                        job_id,
                        "transcript",
                        format!("/transcripts/{transcript_id}"),
                    ),
                    Ok(None) => {}
                    Err(e) => eprintln!("ExtendTranscript job {job_id} failed: {e}"),
                }
            });
            job_id
        }
    };

    let dto = fetch_job_dto(&state, job_id).await?;
    Ok((StatusCode::ACCEPTED, Json(dto)))
}
