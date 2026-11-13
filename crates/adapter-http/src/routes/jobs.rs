//! The `jobs` resource: `POST /jobs` creates one (dispatching on a `kind`
//! tag in the body to whichever of the five job kinds that actually has a
//! `Start*`/`Run*` pair built in `app` — `RegenerateSegments`/
//! `CleanSegments` have no `kind` here, since `app::use_cases::jobs` has no
//! implementation for them yet, nothing to call). `GET /jobs`, `GET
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
    ids::{BookId, DictId, JobId, TranscriptId},
    job::{Job, JobKind, JobState},
};
use serde::{Deserialize, Serialize};

use app::{
    ports::extraction::ExtractionSource,
    use_cases::job_control::{CancelJob, CancelJobError},
    use_cases::jobs::{
        analyze_segments::{RunAnalyzeSegments, StartAnalyzeSegments, StartAnalyzeSegmentsError},
        extract_book::{RunExtractBook, StartExtractBook, StartExtractBookError},
        extract_speakers::{RunExtractSpeakers, StartExtractSpeakers, StartExtractSpeakersError},
        finalize_audiobook::{
            RunFinalizeAudiobook, StartFinalizeAudiobook, StartFinalizeAudiobookError,
        },
        generate_audiobook::{
            GatherContextError, RunGenerateAudiobook, StartGenerateAudiobook,
            StartGenerateAudiobookError,
        },
        generate_sample::{RunGenerateSample, StartGenerateSample, StartGenerateSampleError},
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

#[derive(Serialize)]
pub struct JobDto {
    pub id: String,
    pub kind: String,
    pub status: JobStatusDto,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn job_dto(job: &Job, result: Option<crate::state::Link>) -> JobDto {
    let href = format!("/jobs/{}", job.id());
    let mut links = vec![Link::get("self", href.clone())];
    if matches!(job.state(), JobState::Queued | JobState::Running { .. }) {
        links.push(Link::new("cancel", href, "PATCH"));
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
        .map(|job| job_dto(job, state.results.get(job.id())))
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
        Json(job_dto(&j, result))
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
    Ok(Json(job_dto(&job, result)))
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExtractionSourceRequest {
    Folder { path: String },
    Epub { path: String },
    Url { path: String },
}

impl From<ExtractionSourceRequest> for ExtractionSource {
    fn from(source: ExtractionSourceRequest) -> Self {
        match source {
            ExtractionSourceRequest::Folder { path } => Self::Folder(path),
            ExtractionSourceRequest::Epub { path } => Self::Epub(path),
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

async fn fetch_job_dto(state: &AppState, id: JobId) -> Result<JobDto, ApiError> {
    let job = app::use_cases::job_control::GetJob::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::internal(format!("job {id} vanished immediately after Start")))?;
    let result = state.results.get(job.id());
    Ok(job_dto(&job, result))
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
            tokio::spawn(async move {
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
                    &*state.processor,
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
            tokio::spawn(async move {
                let result = RunFinalizeAudiobook::new(
                    state.store.clone(),
                    state.store.clone(),
                    state.clips.clone(),
                    state.writer.clone(),
                    state.store.clone(),
                    state.store.clone(),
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
    };

    let dto = fetch_job_dto(&state, job_id).await?;
    Ok((StatusCode::ACCEPTED, Json(dto)))
}
