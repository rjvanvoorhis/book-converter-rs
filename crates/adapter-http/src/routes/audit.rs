//! `transcripts`, `clips`, a transcript's `analysis`/`audio`/`review`
//! sub-resources, and one segment's review entry.
//!
//! Every handler here returns `Result<_, ApiError>` whose possible causes
//! are evident from its short body — `# Errors` sections would just
//! restate the match arms in prose.
#![allow(clippy::missing_errors_doc)]

use axum::{
    Json,
    body::Body,
    extract::{Path, Request, State},
    http::{
        HeaderValue, StatusCode,
        header::{CONTENT_DISPOSITION, CONTENT_TYPE},
    },
    response::Response,
};
use domain::{
    analysis::{Analysis, IssueKind, SegmentAnalysis},
    finalized_audio::FinalizedAudio,
    ids::{ClipRef, SegmentId, TranscriptId},
    review::{Review, ReviewStatus, SegmentReview},
    transcript::{SpeakerRef, Transcript},
};
use serde::{Deserialize, Serialize};
use tower::ServiceExt as _;
use tower_http::services::ServeFile;

use app::ports::library::LibraryStanding;
use app::use_cases::audit::{
    DeleteTranscript, GetAnalysis, GetClip, GetFinalizedAudio, GetReviewStatus, GetTranscript,
    LocateFinalizedAudio, LocateFinalizedAudioError, SetReviewStatus, SetReviewStatusError,
};
use app::use_cases::library::GetBook;
use app::use_cases::library_state::GetLibraryStanding;

use crate::{
    error::ApiError,
    hal::{Link, Links},
    parse,
    state::AppState,
};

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
    /// What the engine is asked to say instead of `text`, when edited.
    pub spoken: Option<String>,
    pub render: RenderedDto,
}

#[derive(Serialize)]
pub struct TranscriptDto {
    pub id: String,
    pub book: String,
    pub engine: String,
    pub dicts: Vec<String>,
    pub revision: u64,
    /// The m4b is the finished product: clips are gone, nothing can be
    /// regenerated, analyzed, or finalized again. The text stays readable.
    pub finalized: bool,
    /// How many leading segments are in the m4b and can no longer change.
    /// `finalized` is true when this equals the segment count.
    pub sealed_segments: usize,
    /// How many chapters of its book the transcript covers.
    pub chapters: u32,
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
            spoken: entry.segment.spoken.clone(),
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
        finalized: transcript.is_finalized(),
        sealed_segments: transcript.sealed_len(),
        chapters: transcript.next_chapter().get(),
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
/// analysis, review, and finalized audio, if any exist, and clears its
/// book's library entry if that is this transcript's. The library's copy of
/// the audio stays where it is.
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

/// Serves the file at `handle` (a local filesystem path, per the
/// `ClipStore`/`FinalizedAudio::path` "opaque handle" decision) as
/// `content_type`, answering `request` the way a static file server would:
/// the body is streamed from disk rather than read into memory, and a
/// `Range` header gets a `206 Partial Content` slice — which is what lets a
/// browser's player seek, and resume a download, in a multi-gigabyte m4b.
pub(crate) async fn serve_audio_file(
    handle: &str,
    content_type: &'static str,
    request: Request,
) -> Result<Response, ApiError> {
    let served = match ServeFile::new(handle).oneshot(request).await {
        Ok(response) => response,
        Err(never) => match never {},
    };
    // `ServeFile` answers a missing or unreadable file with a bodiless
    // error status of its own; say what went wrong in this API's shape.
    if served.status().is_client_error() && served.status() != StatusCode::RANGE_NOT_SATISFIABLE {
        return Err(ApiError::internal(format!(
            "reading {handle}: {}",
            served.status()
        )));
    }
    let mut response = served.map(Body::new);
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    Ok(response)
}

/// `GET /clips/{id}/audio` — the clip's raw WAV bytes, so a browser
/// `<audio>` element can play it directly by `src`.
pub async fn get_clip_audio(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, ApiError> {
    let clip = parse::uuid_id(&id, ClipRef::from_uuid)?;
    let handle = GetClip::new(state.clips.clone())
        .run(clip)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::not_found(format!("no such clip: {clip}")))?;
    serve_audio_file(&handle, "audio/wav", request).await
}

/// Builds a `Content-Disposition: attachment` value naming the download
/// `<title>.m4b`. Carries both forms RFC 6266 describes: a plain
/// `filename=` restricted to safe ASCII (anything else becomes `_`), for
/// clients that only read that, and a percent-encoded UTF-8 `filename*=`
/// that preserves the real title for every current browser.
fn attachment_disposition(title: &str) -> String {
    use std::fmt::Write as _;

    let title = title.trim();
    let title = if title.is_empty() { "audiobook" } else { title };

    let ascii: String = title
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '(' | ')') {
                c
            } else {
                '_'
            }
        })
        .collect();

    let mut encoded = String::new();
    for byte in title.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            // Writing to a `String` cannot fail.
            let _ = write!(encoded, "%{byte:02X}");
        }
    }

    format!("attachment; filename=\"{ascii}.m4b\"; filename*=UTF-8''{encoded}.m4b")
}

/// `GET /transcripts/{id}/audio/file` — the finalized audiobook's raw m4b
/// bytes (the local file, or the library's copy when this transcript is the
/// one in the library), sent as an attachment named after the book
/// (`Content-Disposition: attachment; filename="<title>.m4b"`) so a browser
/// saves it instead of opening its media player. The header has to come
/// from here: the web UI is served from a different origin, and browsers
/// ignore an `<a download>` attribute on a cross-origin link.
pub async fn get_finalized_audio_file(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, ApiError> {
    let id = parse::uuid_id(&id, TranscriptId::from_uuid)?;
    let handle = LocateFinalizedAudio::new(
        state.store.clone(),
        state.store.clone(),
        state.store.clone(),
        state.publisher.clone(),
    )
    .run(id)
    .await?
    .ok_or_else(|| ApiError::not_found(format!("transcript {id} has no finalized audio yet")))?;

    // The title is only for the download's file name, so a transcript or
    // book that has gone missing falls back to a generic name rather than
    // failing a download whose bytes are right there.
    let title = match GetTranscript::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
    {
        Some(transcript) => GetBook::new(state.store.clone())
            .run(transcript.book())
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?
            .map(|book| book.title().to_owned()),
        None => None,
    };

    let mut response = serve_audio_file(&handle, "audio/mp4", request).await?;
    // `attachment_disposition` only ever produces visible ASCII, which is
    // always a valid header value.
    if let Ok(disposition) = HeaderValue::from_str(&attachment_disposition(
        title.as_deref().unwrap_or_default(),
    )) {
        response
            .headers_mut()
            .insert(CONTENT_DISPOSITION, disposition);
    }
    Ok(response)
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

/// Where the book's audio stands in the audiobook library, from this
/// transcript's point of view.
#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LibraryStateDto {
    NotInLibrary,
    InLibrary,
    /// Another transcript of the same book is the one in the library.
    OtherTranscript {
        transcript: String,
    },
    /// This transcript is recorded as being in the library, and the library
    /// reports no audio there.
    Missing,
    /// An entry is recorded, and the library couldn't be asked.
    Unknown,
}

#[derive(Serialize)]
pub struct FinalizedAudioDto {
    pub transcript: String,
    pub revision: u64,
    pub path: String,
    pub library: LibraryStateDto,
    #[serde(rename = "_links")]
    pub links: Links,
}

impl From<LocateFinalizedAudioError> for ApiError {
    fn from(e: LocateFinalizedAudioError) -> Self {
        match e {
            LocateFinalizedAudioError::NoLibraryConfigured(_) => Self::conflict(e.to_string()),
            LocateFinalizedAudioError::Transcripts(_)
            | LocateFinalizedAudioError::Audio(_)
            | LocateFinalizedAudioError::Entries(_)
            | LocateFinalizedAudioError::Publisher(_) => Self::internal(e.to_string()),
        }
    }
}

/// `can_publish`: a library is configured, so `POST /jobs` with kind
/// `publish_audiobook` can run. Advertised as a `publish` link unless this
/// transcript is the one in the library, or the library couldn't be asked.
fn finalized_audio_dto(
    audio: &FinalizedAudio,
    can_publish: bool,
    library: LibraryStateDto,
) -> FinalizedAudioDto {
    let href = format!("/transcripts/{}/audio", audio.transcript());
    let mut links = vec![Link::get("self", href)];
    if can_publish
        && matches!(
            library,
            LibraryStateDto::NotInLibrary
                | LibraryStateDto::OtherTranscript { .. }
                | LibraryStateDto::Missing
        )
    {
        links.push(Link::new("publish", "/jobs", "POST"));
    }
    FinalizedAudioDto {
        transcript: audio.transcript().to_string(),
        revision: audio.revision(),
        path: audio.path().to_owned(),
        library,
        links: Links(links),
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
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| {
            ApiError::not_found(format!("transcript {id} has no finalized audio yet"))
        })?;

    // A missing transcript means no entry.
    let standing = match GetTranscript::new(state.store.clone())
        .run(id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
    {
        Some(t) => GetLibraryStanding::new(state.store.clone(), state.publisher.clone())
            .run(t.book())
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?,
        None => LibraryStanding::NotInLibrary,
    };
    let library = match standing {
        LibraryStanding::InLibrary(t) if t == id => LibraryStateDto::InLibrary,
        LibraryStanding::InLibrary(t) => LibraryStateDto::OtherTranscript {
            transcript: t.to_string(),
        },
        LibraryStanding::Missing(t) if t == id => LibraryStateDto::Missing,
        LibraryStanding::NotInLibrary | LibraryStanding::Missing(_) => {
            LibraryStateDto::NotInLibrary
        }
        LibraryStanding::Unknown(_) => LibraryStateDto::Unknown,
    };

    let can_publish = state.publisher.is_some();
    Ok(Json(finalized_audio_dto(&audio, can_publish, library)))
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

#[cfg(test)]
mod tests {
    use super::attachment_disposition;

    #[test]
    fn names_the_download_after_the_title() {
        assert_eq!(
            attachment_disposition("The Hobbit"),
            "attachment; filename=\"The Hobbit.m4b\"; filename*=UTF-8''The%20Hobbit.m4b"
        );
    }

    #[test]
    fn keeps_header_unsafe_and_non_ascii_characters_out_of_the_plain_name() {
        assert_eq!(
            attachment_disposition("Café: \"A/B\""),
            "attachment; filename=\"Caf__ _A_B_.m4b\"; \
             filename*=UTF-8''Caf%C3%A9%3A%20%22A%2FB%22.m4b"
        );
    }

    #[test]
    fn falls_back_to_a_generic_name_for_a_blank_title() {
        assert_eq!(
            attachment_disposition("  "),
            "attachment; filename=\"audiobook.m4b\"; filename*=UTF-8''audiobook.m4b"
        );
    }
}
