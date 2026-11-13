//! `transcripts`, `clips`, a transcript's `analysis`/`audio`/`review`
//! sub-resources, and one segment's review entry.
//!
//! Every handler here returns `Result<_, ApiError>` whose possible causes
//! are evident from its short body — `# Errors` sections would just
//! restate the match arms in prose.
#![allow(clippy::missing_errors_doc)]

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderName, StatusCode, header::CONTENT_TYPE},
};
use domain::{
    analysis::{Analysis, IssueKind, SegmentAnalysis},
    finalized_audio::FinalizedAudio,
    ids::{ClipRef, SegmentId, TranscriptId},
    review::{Review, ReviewStatus, SegmentReview},
    transcript::{SpeakerRef, Transcript},
};
use serde::{Deserialize, Serialize};

use app::use_cases::audit::{
    DeleteTranscript, GetAnalysis, GetClip, GetFinalizedAudio, GetReviewStatus, GetTranscript,
    SetReviewStatus, SetReviewStatusError,
};

use crate::{error::ApiError, hal::Links, parse, state::AppState};

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SpeakerRefDto {
    Narrator,
    Character { id: String },
}

fn speaker_ref_dto(speaker: &SpeakerRef) -> SpeakerRefDto {
    match speaker {
        SpeakerRef::Narrator => SpeakerRefDto::Narrator,
        SpeakerRef::Character(id) => SpeakerRefDto::Character { id: id.to_string() },
    }
}

#[derive(Serialize)]
pub struct IpaSpanDto {
    pub start: usize,
    pub end: usize,
    pub ipa: String,
}

#[derive(Serialize)]
pub struct RenderedDto {
    pub voice: String,
    pub text: String,
    pub ipa_spans: Vec<IpaSpanDto>,
    pub clip: String,
    pub duration_ms: u64,
}

#[derive(Serialize)]
pub struct SegmentDto {
    pub id: u32,
    pub chapter: u32,
    pub speaker: SpeakerRefDto,
    pub text: String,
    pub start_ms: u64,
    pub render: RenderedDto,
}

#[derive(Serialize)]
pub struct TranscriptDto {
    pub id: String,
    pub book: String,
    pub engine: String,
    pub dicts: Vec<String>,
    pub revision: u64,
    pub segments: Vec<SegmentDto>,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn transcript_dto(transcript: &Transcript) -> TranscriptDto {
    let href = format!("/transcripts/{}", transcript.id());
    let segments = transcript
        .timeline()
        .map(|entry| SegmentDto {
            id: entry.segment.id.get(),
            chapter: entry.segment.chapter.get(),
            speaker: speaker_ref_dto(&entry.segment.speaker),
            text: entry.segment.text.clone(),
            start_ms: entry.start.get(),
            render: RenderedDto {
                voice: entry.segment.render.voice.to_string(),
                text: entry.segment.render.utterance.text().to_owned(),
                ipa_spans: entry
                    .segment
                    .render
                    .utterance
                    .ipa_spans()
                    .iter()
                    .map(|span| IpaSpanDto {
                        start: span.range.start,
                        end: span.range.end,
                        ipa: span.ipa.as_str().to_owned(),
                    })
                    .collect(),
                clip: entry.segment.render.clip.to_string(),
                duration_ms: entry.segment.render.duration.get(),
            },
        })
        .collect();

    TranscriptDto {
        id: transcript.id().to_string(),
        book: transcript.book().to_string(),
        engine: transcript.engine().to_string(),
        dicts: transcript.dicts().iter().map(ToString::to_string).collect(),
        revision: transcript.revision(),
        segments,
        links: Links::just_self(href),
    }
}

/// `GET /transcripts/{id}`
pub async fn get_transcript(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<TranscriptDto>, ApiError> {
    let id = parse::uuid_id(&id, TranscriptId::from_uuid)?;
    let transcript = GetTranscript::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    transcript
        .map(|t| Json(transcript_dto(&t)))
        .ok_or_else(|| ApiError::not_found(format!("no such transcript: {id}")))
}

/// `DELETE /transcripts/{id}` — deletes the transcript and cascades to its
/// analysis, review, and finalized audio, if any exist.
pub async fn delete_transcript(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = parse::uuid_id(&id, TranscriptId::from_uuid)?;
    DeleteTranscript::new(
        &state.store,
        state.store.clone(),
        &state.store,
        state.store.clone(),
    )
    .run(id)
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
pub struct ClipDto {
    pub id: String,
    pub handle: String,
    #[serde(rename = "_links")]
    pub links: Links,
}

/// `GET /clips/{id}`
pub async fn get_clip(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ClipDto>, ApiError> {
    let clip = parse::uuid_id(&id, ClipRef::from_uuid)?;
    let handle = GetClip::new(state.clips.clone())
        .run(clip)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::not_found(format!("no such clip: {clip}")))?;
    Ok(Json(ClipDto {
        id: clip.to_string(),
        handle,
        links: Links::just_self(format!("/clips/{clip}")),
    }))
}

/// Reads `handle` (a local filesystem path, per the `ClipStore`/
/// `FinalizedAudio::path` "opaque handle" decision) in full and returns it
/// with `content_type`. Not range-request/streaming capable — fine for
/// short rendered clips; a known limitation for the (likely much larger)
/// finalized m4b, revisit if that turns out to matter in practice.
pub(crate) async fn serve_audio_file(
    handle: &str,
    content_type: &'static str,
) -> Result<(StatusCode, [(HeaderName, &'static str); 1], Vec<u8>), ApiError> {
    let bytes = tokio::fs::read(handle)
        .await
        .map_err(|e| ApiError::internal(format!("reading {handle}: {e}")))?;
    Ok((StatusCode::OK, [(CONTENT_TYPE, content_type)], bytes))
}

/// `GET /clips/{id}/audio` — the clip's raw WAV bytes, so a browser
/// `<audio>` element can play it directly by `src`.
pub async fn get_clip_audio(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<(StatusCode, [(HeaderName, &'static str); 1], Vec<u8>), ApiError> {
    let clip = parse::uuid_id(&id, ClipRef::from_uuid)?;
    let handle = GetClip::new(state.clips.clone())
        .run(clip)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::not_found(format!("no such clip: {clip}")))?;
    serve_audio_file(&handle, "audio/wav").await
}

/// `GET /transcripts/{id}/audio/file` — the finalized audiobook's raw m4b
/// bytes, mirroring [`get_clip_audio`] for the same "browser needs actual
/// bytes, not a handle" reason.
pub async fn get_finalized_audio_file(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<(StatusCode, [(HeaderName, &'static str); 1], Vec<u8>), ApiError> {
    let id = parse::uuid_id(&id, TranscriptId::from_uuid)?;
    let audio = GetFinalizedAudio::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| {
            ApiError::not_found(format!("transcript {id} has no finalized audio yet"))
        })?;
    serve_audio_file(audio.path(), "audio/mp4").await
}

fn issue_kind_str(kind: IssueKind) -> &'static str {
    match kind {
        IssueKind::DeadAir => "dead_air",
        IssueKind::NoiseArtifact => "noise_artifact",
    }
}

#[derive(Serialize)]
pub struct FindingDto {
    pub start_ms: u64,
    pub end_ms: u64,
    pub kind: &'static str,
}

#[derive(Serialize)]
pub struct SegmentAnalysisDto {
    pub segment: u32,
    pub findings: Vec<FindingDto>,
}

fn segment_analysis_dto(sa: &SegmentAnalysis) -> SegmentAnalysisDto {
    SegmentAnalysisDto {
        segment: sa.segment.get(),
        findings: sa
            .findings
            .iter()
            .map(|f| FindingDto {
                start_ms: f.range.start.get(),
                end_ms: f.range.end.get(),
                kind: issue_kind_str(f.kind),
            })
            .collect(),
    }
}

#[derive(Serialize)]
pub struct AnalysisDto {
    pub transcript: String,
    pub revision: u64,
    pub flagged: Vec<SegmentAnalysisDto>,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn analysis_dto(analysis: &Analysis) -> AnalysisDto {
    AnalysisDto {
        transcript: analysis.transcript().to_string(),
        revision: analysis.revision(),
        flagged: analysis
            .flagged()
            .iter()
            .map(segment_analysis_dto)
            .collect(),
        links: Links::just_self(format!("/transcripts/{}/analysis", analysis.transcript())),
    }
}

/// `GET /transcripts/{id}/analysis`
pub async fn get_analysis(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<AnalysisDto>, ApiError> {
    let id = parse::uuid_id(&id, TranscriptId::from_uuid)?;
    let analysis = GetAnalysis::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    analysis
        .map(|a| Json(analysis_dto(&a)))
        .ok_or_else(|| ApiError::not_found(format!("transcript {id} has no analysis yet")))
}

#[derive(Serialize)]
pub struct FinalizedAudioDto {
    pub transcript: String,
    pub revision: u64,
    pub path: String,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn finalized_audio_dto(audio: &FinalizedAudio) -> FinalizedAudioDto {
    FinalizedAudioDto {
        transcript: audio.transcript().to_string(),
        revision: audio.revision(),
        path: audio.path().to_owned(),
        links: Links::just_self(format!("/transcripts/{}/audio", audio.transcript())),
    }
}

/// `GET /transcripts/{id}/audio`
pub async fn get_finalized_audio(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<FinalizedAudioDto>, ApiError> {
    let id = parse::uuid_id(&id, TranscriptId::from_uuid)?;
    let audio = GetFinalizedAudio::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    audio
        .map(|a| Json(finalized_audio_dto(&a)))
        .ok_or_else(|| ApiError::not_found(format!("transcript {id} has no finalized audio yet")))
}

fn review_status_str(status: ReviewStatus) -> &'static str {
    match status {
        ReviewStatus::Ok => "ok",
        ReviewStatus::Flagged => "flagged",
        ReviewStatus::Fixed => "fixed",
    }
}

#[derive(Serialize)]
pub struct SegmentReviewDto {
    pub segment: u32,
    pub status: &'static str,
    pub note: Option<String>,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn segment_review_dto(
    transcript: TranscriptId,
    segment: SegmentId,
    entry: &SegmentReview,
) -> SegmentReviewDto {
    SegmentReviewDto {
        segment: segment.get(),
        status: review_status_str(entry.status),
        note: entry.note.clone(),
        links: Links::just_self(format!(
            "/transcripts/{transcript}/review/{}",
            segment.get()
        )),
    }
}

#[derive(Serialize)]
pub struct ReviewDto {
    pub transcript: String,
    pub entries: Vec<SegmentReviewDto>,
    #[serde(rename = "_links")]
    pub links: Links,
}

fn review_dto(review: &Review) -> ReviewDto {
    let transcript = review.transcript();
    ReviewDto {
        transcript: transcript.to_string(),
        entries: review
            .entries()
            .iter()
            .map(|(segment, entry)| segment_review_dto(transcript, *segment, entry))
            .collect(),
        links: Links::just_self(format!("/transcripts/{transcript}/review")),
    }
}

/// `GET /transcripts/{id}/review`
pub async fn get_review(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ReviewDto>, ApiError> {
    let id = parse::uuid_id(&id, TranscriptId::from_uuid)?;
    let review = GetReviewStatus::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    review
        .map(|r| Json(review_dto(&r)))
        .ok_or_else(|| ApiError::not_found(format!("transcript {id} has no review entries yet")))
}

#[derive(Deserialize)]
pub struct UpdateSegmentReviewRequest {
    pub status: UpdateSegmentReviewStatus,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateSegmentReviewStatus {
    Ok,
    Flagged,
    Fixed,
}

impl From<SetReviewStatusError> for ApiError {
    fn from(e: SetReviewStatusError) -> Self {
        match e {
            SetReviewStatusError::TranscriptNotFound(_) => Self::not_found(e.to_string()),
            SetReviewStatusError::Review(_) => Self::bad_request(e.to_string()),
            SetReviewStatusError::Transcripts(_) | SetReviewStatusError::Reviews(_) => {
                Self::internal(e.to_string())
            }
        }
    }
}

/// `PUT /transcripts/{id}/review/{segment_id}`
pub async fn update_segment_review(
    State(state): State<AppState>,
    Path((transcript_id, segment_id)): Path<(String, u32)>,
    Json(body): Json<UpdateSegmentReviewRequest>,
) -> Result<Json<SegmentReviewDto>, ApiError> {
    let transcript_id = parse::uuid_id(&transcript_id, TranscriptId::from_uuid)?;
    let segment_id = SegmentId::new(segment_id);
    let status = match body.status {
        UpdateSegmentReviewStatus::Ok => ReviewStatus::Ok,
        UpdateSegmentReviewStatus::Flagged => ReviewStatus::Flagged,
        UpdateSegmentReviewStatus::Fixed => ReviewStatus::Fixed,
    };

    SetReviewStatus::new(state.store.clone(), state.store.clone())
        .run(transcript_id, segment_id, status, body.note)
        .await?;

    let review = GetReviewStatus::new(state.store.clone())
        .run(transcript_id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::internal("review vanished immediately after being set"))?;
    let entry = review
        .get(segment_id)
        .ok_or_else(|| ApiError::internal("review entry vanished immediately after being set"))?;
    Ok(Json(segment_review_dto(transcript_id, segment_id, entry)))
}
