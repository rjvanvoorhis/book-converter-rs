//! `AttributionRepository` backed by `SQLite`.

use app::ports::persistence::{AttributionRepository, AttributionRepositoryError};
use domain::attribution::{Attribution, ContentHash, DialogueSpan, SpeakerLabel};
use domain::ids::{BookId, ChapterIdx};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::SqliteStore;

const TABLE: &str = "attributions";

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> AttributionRepositoryError {
    AttributionRepositoryError(Box::new(e))
}

#[derive(Serialize, Deserialize)]
struct DialogueSpanRow {
    chapter: u32,
    start: usize,
    end: usize,
    label: String,
}

impl From<&DialogueSpan> for DialogueSpanRow {
    fn from(span: &DialogueSpan) -> Self {
        Self {
            chapter: span.chapter.get(),
            start: span.range.start,
            end: span.range.end,
            label: span.label.as_str().to_owned(),
        }
    }
}

fn rebuild_span(row: &DialogueSpanRow) -> Result<DialogueSpan, AttributionRepositoryError> {
    Ok(DialogueSpan {
        chapter: ChapterIdx::new(row.chapter),
        range: row.start..row.end,
        label: SpeakerLabel::parse(&row.label).map_err(err)?,
    })
}

#[derive(Serialize, Deserialize)]
struct AttributionRow {
    book: String,
    content_hash: String,
    spans: Vec<DialogueSpanRow>,
}

impl From<&Attribution> for AttributionRow {
    fn from(attribution: &Attribution) -> Self {
        Self {
            book: attribution.book().to_string(),
            content_hash: attribution.content_hash().as_str().to_owned(),
            spans: attribution
                .spans()
                .iter()
                .map(DialogueSpanRow::from)
                .collect(),
        }
    }
}

fn rebuild(row: AttributionRow) -> Result<Attribution, AttributionRepositoryError> {
    let book = BookId::from_uuid(Uuid::parse_str(&row.book).map_err(err)?);
    let spans = row
        .spans
        .iter()
        .map(rebuild_span)
        .collect::<Result<Vec<_>, _>>()?;
    let content_hash = ContentHash::new(row.content_hash).map_err(err)?;
    Ok(Attribution::from_stored(book, content_hash, spans))
}

impl AttributionRepository for SqliteStore {
    async fn save(&self, attribution: &Attribution) -> Result<(), AttributionRepositoryError> {
        let row = AttributionRow::from(attribution);
        self.save_row(TABLE, attribution.book().to_string(), &row)
            .await
            .map_err(err)
    }

    async fn get(&self, book: BookId) -> Result<Option<Attribution>, AttributionRepositoryError> {
        let row: Option<AttributionRow> =
            self.get_row(TABLE, book.to_string()).await.map_err(err)?;
        row.map(rebuild).transpose()
    }
}
