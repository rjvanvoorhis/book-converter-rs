//! Mirrors `adapter_http::routes::audit`'s DTOs and endpoints (transcripts,
//! analysis, finalized audio, review).

use serde::{Deserialize, Serialize};

use super::{delete, get, get_optional, put, ApiError, Collection, Link, API_BASE};

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(dead_code)]
pub enum SpeakerRef {
    Narrator,
    Character { id: String },
}

/// Mirrors `adapter_http`'s `RenderedDto` in full, even though the audit
/// page currently only plays `clip`.
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Rendered {
    pub voice: String,
    pub clip: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Segment {
    pub id: u32,
    pub chapter: u32,
    pub speaker: SpeakerRef,
    pub text: String,
    pub start_ms: u64,
    /// What the engine is asked to say instead of `text`, when someone
    /// edited it. Absent from servers that predate spoken overrides.
    #[serde(default)]
    pub spoken: Option<String>,
    pub render: Rendered,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Transcript {
    pub id: String,
    pub book: String,
    pub engine: String,
    pub revision: u64,
    /// The m4b is the finished product and every segment's clip has been
    /// deleted: the text is still readable, but nothing can be played,
    /// analyzed, reviewed, or finalized again.
    #[serde(default)]
    pub finalized: bool,
    /// How many leading segments are in the m4b and have no clip. Only
    /// these are read-only; later ones (new chapters) can still be edited.
    #[serde(default)]
    pub sealed_segments: u32,
    pub segments: Vec<Segment>,
}

pub async fn get_transcript(id: &str) -> Result<Transcript, ApiError> {
    get(&format!("/transcripts/{id}")).await
}

/// Deletes a generated transcript ("revision"), cascading to its
/// analysis/review/finalized audio on the server.
pub async fn delete_transcript(id: &str) -> Result<(), ApiError> {
    delete(&format!("/transcripts/{id}")).await
}

/// A transcript summary (no segments) — just enough to answer "has this
/// book been generated yet, and what's its transcript id", for the book
/// pipeline hub.
#[derive(Debug, Clone, Deserialize)]
pub struct TranscriptSummary {
    pub id: String,
    #[allow(dead_code)]
    pub book: String,
    pub engine: String,
    pub revision: u64,
    #[serde(default)]
    pub finalized: bool,
    #[serde(default)]
    #[allow(dead_code)]
    pub sealed_segments: u32,
    /// How many chapters the transcript covers; 0 from an older server.
    #[serde(default)]
    pub chapters: u32,
}

/// Every transcript generated for `book_id` so far — empty if it never has
/// been. A book can have more than one (e.g. regenerated with a different
/// engine), so this is a plain list, not an `Option`.
pub async fn list_transcripts_for_book(book_id: &str) -> Result<Vec<TranscriptSummary>, ApiError> {
    get::<Collection<TranscriptSummary>>(&format!("/books/{book_id}/transcripts"))
        .await
        .map(|c| c.data)
}

#[derive(Debug, Clone, Deserialize)]
pub struct Finding {
    pub start_ms: u64,
    pub end_ms: u64,
    pub kind: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SegmentAnalysis {
    pub segment: u32,
    pub findings: Vec<Finding>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Analysis {
    pub revision: u64,
    pub flagged: Vec<SegmentAnalysis>,
}

/// `None` if `AnalyzeSegments` hasn't been run against this transcript yet.
pub async fn get_analysis(transcript_id: &str) -> Result<Option<Analysis>, ApiError> {
    get_optional(&format!("/transcripts/{transcript_id}/analysis")).await
}

/// Mirrors `adapter_http`'s `LibraryStateDto`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LibraryState {
    /// Also what a backend older than this field reports.
    #[default]
    NotInLibrary,
    InLibrary,
    OtherTranscript {
        transcript: String,
    },
    /// Recorded as in the library, but the library reports no audio there.
    Missing,
    /// Recorded as in the library, and the library couldn't be asked.
    Unknown,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FinalizedAudio {
    pub revision: u64,
    #[serde(default)]
    pub library: LibraryState,
    #[serde(default, rename = "_links")]
    pub links: Vec<Link>,
}

impl FinalizedAudio {
    /// Whether the server advertises publishing (a library is configured).
    #[must_use]
    pub fn can_publish(&self) -> bool {
        self.links.iter().any(|l| l.rel == "publish")
    }
}

/// `None` if `FinalizeAudiobook` hasn't been run against this transcript yet.
pub async fn get_finalized_audio(transcript_id: &str) -> Result<Option<FinalizedAudio>, ApiError> {
    get_optional(&format!("/transcripts/{transcript_id}/audio")).await
}

/// The URL a browser can play/download the finalized m4b from directly.
#[must_use]
pub fn finalized_audio_url(transcript_id: &str) -> String {
    format!("{API_BASE}/transcripts/{transcript_id}/audio/file")
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    Ok,
    Flagged,
    Fixed,
}

impl ReviewStatus {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Ok => "Ok",
            Self::Flagged => "Flagged",
            Self::Fixed => "Fixed",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct SegmentReview {
    pub segment: u32,
    pub status: ReviewStatus,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Review {
    pub entries: Vec<SegmentReview>,
}

/// `None` if no segment of this transcript has been reviewed yet.
pub async fn get_review(transcript_id: &str) -> Result<Option<Review>, ApiError> {
    get_optional(&format!("/transcripts/{transcript_id}/review")).await
}

#[derive(Serialize)]
struct UpdateReviewRequest<'a> {
    status: ReviewStatus,
    note: Option<&'a str>,
}

pub async fn set_review_status(
    transcript_id: &str,
    segment_id: u32,
    status: ReviewStatus,
    note: Option<&str>,
) -> Result<SegmentReview, ApiError> {
    put(
        &format!("/transcripts/{transcript_id}/review/{segment_id}"),
        &UpdateReviewRequest { status, note },
    )
    .await
}
