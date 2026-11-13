//! `ReviewRepository` backed by `SQLite`.

use std::collections::BTreeMap;

use app::ports::persistence::{ReviewRepository, ReviewRepositoryError};
use domain::ids::{SegmentId, TranscriptId};
use domain::review::{Review, ReviewStatus, SegmentReview};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::SqliteStore;

const TABLE: &str = "reviews";

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> ReviewRepositoryError {
    ReviewRepositoryError(Box::new(e))
}

#[derive(Serialize, Deserialize)]
enum ReviewStatusRow {
    Ok,
    Flagged,
    Fixed,
}

impl From<ReviewStatus> for ReviewStatusRow {
    fn from(status: ReviewStatus) -> Self {
        match status {
            ReviewStatus::Ok => Self::Ok,
            ReviewStatus::Flagged => Self::Flagged,
            ReviewStatus::Fixed => Self::Fixed,
        }
    }
}

impl From<ReviewStatusRow> for ReviewStatus {
    fn from(row: ReviewStatusRow) -> Self {
        match row {
            ReviewStatusRow::Ok => Self::Ok,
            ReviewStatusRow::Flagged => Self::Flagged,
            ReviewStatusRow::Fixed => Self::Fixed,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SegmentReviewRow {
    segment: u32,
    status: ReviewStatusRow,
    note: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct ReviewRow {
    transcript: String,
    entries: Vec<SegmentReviewRow>,
}

impl From<&Review> for ReviewRow {
    fn from(review: &Review) -> Self {
        Self {
            transcript: review.transcript().to_string(),
            entries: review
                .entries()
                .iter()
                .map(|(segment, entry)| SegmentReviewRow {
                    segment: segment.get(),
                    status: entry.status.into(),
                    note: entry.note.clone(),
                })
                .collect(),
        }
    }
}

fn rebuild(row: ReviewRow) -> Result<Review, ReviewRepositoryError> {
    let transcript = TranscriptId::from_uuid(Uuid::parse_str(&row.transcript).map_err(err)?);
    let entries = row
        .entries
        .into_iter()
        .map(|e| {
            (
                SegmentId::new(e.segment),
                SegmentReview {
                    status: e.status.into(),
                    note: e.note,
                },
            )
        })
        .collect::<BTreeMap<_, _>>();
    Ok(Review::from_stored(transcript, entries))
}

impl ReviewRepository for SqliteStore {
    async fn save(&self, review: &Review) -> Result<(), ReviewRepositoryError> {
        let row = ReviewRow::from(review);
        self.save_row(TABLE, review.transcript().to_string(), &row)
            .await
            .map_err(err)
    }

    async fn get(&self, transcript: TranscriptId) -> Result<Option<Review>, ReviewRepositoryError> {
        let row: Option<ReviewRow> = self
            .get_row(TABLE, transcript.to_string())
            .await
            .map_err(err)?;
        row.map(rebuild).transpose()
    }

    async fn delete(&self, transcript: TranscriptId) -> Result<(), ReviewRepositoryError> {
        self.delete_row(TABLE, transcript.to_string())
            .await
            .map_err(err)
    }
}
