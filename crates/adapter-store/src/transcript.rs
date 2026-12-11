//! `TranscriptRepository` backed by `SQLite`.
//!
//! Beside each transcript's JSON the table keeps its book, revision and
//! finalized flag ([`SUMMARY_COLUMNS`]), written on every save, and the time
//! it was first saved, written once. Finding a
//! book's transcripts and listing summaries read those columns; neither
//! parses a segment of a transcript it isn't returning.

use std::time::{SystemTime, UNIX_EPOCH};

use app::ports::persistence::{TranscriptRepository, TranscriptRepositoryError, TranscriptSummary};
use domain::casting::UncastPolicy;
use domain::duration::Millis;
use domain::generation::Narration;
use domain::ids::{
    BookId, ChapterIdx, ClipRef, DictId, EngineId, SegmentId, SpeakerId, TranscriptId, VoiceId,
};
use domain::pronunciation::Ipa;
use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript, Voicing};
use domain::utterances::{IpaSpan, Utterance};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::markup::{self, MarkRow};
use crate::store::{SqliteStore, StoreError};

const TABLE: &str = "transcripts";

/// The summary columns, as (`name`, SQL type). Null in a row saved before
/// they existed, until [`backfill`] fills it.
pub(crate) const SUMMARY_COLUMNS: &[(&str, &str)] = &[
    ("book", "TEXT"),
    ("revision", "INTEGER"),
    ("finalized", "INTEGER"),
    // When the row was first saved. Unlike the others it is written once,
    // never updated, and stays null in a row saved before it existed.
    ("created_at", "INTEGER"),
];

/// Milliseconds since the Unix epoch, or `None` if the system clock can't
/// say (a transcript then has no recorded time, which is not worth failing
/// its save over).
fn now_ms() -> Option<i64> {
    let since_epoch = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(since_epoch.as_millis()).ok()
}

/// `SQLite` integers are signed 64-bit; a revision never gets near that.
fn revision_column(revision: u64) -> i64 {
    i64::try_from(revision).unwrap_or(i64::MAX)
}

/// Fills the summary columns of every transcript saved before they existed.
/// Scans each such row's JSON once (without building its segments);
/// afterwards it finds nothing to do.
pub(crate) fn backfill(conn: &Connection) -> Result<(), StoreError> {
    let ids: Vec<String> = conn
        .prepare("SELECT id FROM transcripts WHERE book IS NULL")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for id in ids {
        let json: String =
            conn.query_row("SELECT data FROM transcripts WHERE id = ?1", [&id], |row| {
                row.get(0)
            })?;
        let head: TranscriptHeadRow = serde_json::from_str(&json)?;
        conn.execute(
            "UPDATE transcripts SET book = ?2, revision = ?3, finalized = ?4 WHERE id = ?1",
            params![
                id,
                head.book,
                revision_column(head.revision),
                head.finalized
            ],
        )?;
    }
    Ok(())
}

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> TranscriptRepositoryError {
    TranscriptRepositoryError(Box::new(e))
}

#[derive(Serialize, Deserialize)]
struct IpaSpanRow {
    start: usize,
    end: usize,
    ipa: String,
}

impl From<&IpaSpan> for IpaSpanRow {
    fn from(span: &IpaSpan) -> Self {
        Self {
            start: span.range.start,
            end: span.range.end,
            ipa: span.ipa.as_str().to_owned(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct UtteranceRow {
    text: String,
    ipa_spans: Vec<IpaSpanRow>,
}

impl From<&Utterance> for UtteranceRow {
    fn from(utterance: &Utterance) -> Self {
        Self {
            text: utterance.text().to_owned(),
            ipa_spans: utterance.ipa_spans().iter().map(IpaSpanRow::from).collect(),
        }
    }
}

fn rebuild_utterance(row: UtteranceRow) -> Result<Utterance, TranscriptRepositoryError> {
    let ipa_spans = row
        .ipa_spans
        .into_iter()
        .map(|s| {
            Ok(IpaSpan {
                range: s.start..s.end,
                ipa: Ipa::parse(&s.ipa).map_err(err)?,
            })
        })
        .collect::<Result<Vec<_>, TranscriptRepositoryError>>()?;
    Utterance::new(row.text, ipa_spans).map_err(err)
}

#[derive(Serialize, Deserialize)]
struct RenderedRow {
    voice: String,
    utterance: UtteranceRow,
    clip: String,
    duration_ms: u64,
}

impl From<&Rendered> for RenderedRow {
    fn from(rendered: &Rendered) -> Self {
        Self {
            voice: rendered.voice.as_str().to_owned(),
            utterance: UtteranceRow::from(&rendered.utterance),
            clip: rendered.clip.to_string(),
            duration_ms: rendered.duration.get(),
        }
    }
}

fn rebuild_rendered(row: RenderedRow) -> Result<Rendered, TranscriptRepositoryError> {
    Ok(Rendered {
        voice: VoiceId::parse(row.voice).map_err(err)?,
        utterance: rebuild_utterance(row.utterance)?,
        clip: ClipRef::from_uuid(Uuid::parse_str(&row.clip).map_err(err)?),
        duration: Millis::new(row.duration_ms),
    })
}

#[derive(Serialize, Deserialize)]
enum SpeakerRefRow {
    Narrator,
    Character(String),
}

impl From<&SpeakerRef> for SpeakerRefRow {
    fn from(speaker: &SpeakerRef) -> Self {
        match speaker {
            SpeakerRef::Narrator => Self::Narrator,
            SpeakerRef::Character(id) => Self::Character(id.to_string()),
        }
    }
}

fn rebuild_speaker_ref(row: SpeakerRefRow) -> Result<SpeakerRef, TranscriptRepositoryError> {
    Ok(match row {
        SpeakerRefRow::Narrator => SpeakerRef::Narrator,
        SpeakerRefRow::Character(id) => {
            SpeakerRef::Character(SpeakerId::from_uuid(Uuid::parse_str(&id).map_err(err)?))
        }
    })
}

#[derive(Serialize, Deserialize)]
struct SegmentRow {
    id: u32,
    chapter: u32,
    speaker: SpeakerRefRow,
    text: String,
    /// Absent from rows saved before formatting was recorded.
    #[serde(default)]
    marks: Vec<MarkRow>,
    /// Absent from rows saved before spoken overrides existed.
    #[serde(default)]
    spoken: Option<String>,
    render: RenderedRow,
}

impl From<&Segment> for SegmentRow {
    fn from(segment: &Segment) -> Self {
        Self {
            id: segment.id.get(),
            chapter: segment.chapter.get(),
            speaker: SpeakerRefRow::from(&segment.speaker),
            text: segment.text.clone(),
            marks: markup::rows(&segment.marks),
            spoken: segment.spoken.clone(),
            render: RenderedRow::from(&segment.render),
        }
    }
}

fn rebuild_segment(row: SegmentRow) -> Result<Segment, TranscriptRepositoryError> {
    Ok(Segment {
        id: SegmentId::new(row.id),
        chapter: ChapterIdx::new(row.chapter),
        speaker: rebuild_speaker_ref(row.speaker)?,
        text: row.text,
        marks: markup::rebuild(row.marks).map_err(err)?,
        spoken: row.spoken,
        render: rebuild_rendered(row.render)?,
    })
}

#[derive(Serialize, Deserialize)]
enum NarrationRow {
    NarratorOnly,
    Cast { uncast: UncastPolicyRow },
}

#[derive(Serialize, Deserialize)]
enum UncastPolicyRow {
    Reject,
    UseNarrator,
}

impl From<Narration> for NarrationRow {
    fn from(narration: Narration) -> Self {
        match narration {
            Narration::NarratorOnly => Self::NarratorOnly,
            Narration::Cast { uncast } => Self::Cast {
                uncast: match uncast {
                    UncastPolicy::Reject => UncastPolicyRow::Reject,
                    UncastPolicy::UseNarrator => UncastPolicyRow::UseNarrator,
                },
            },
        }
    }
}

impl From<NarrationRow> for Narration {
    fn from(row: NarrationRow) -> Self {
        match row {
            NarrationRow::NarratorOnly => Self::NarratorOnly,
            NarrationRow::Cast { uncast } => Self::Cast {
                uncast: match uncast {
                    UncastPolicyRow::Reject => UncastPolicy::Reject,
                    UncastPolicyRow::UseNarrator => UncastPolicy::UseNarrator,
                },
            },
        }
    }
}

#[derive(Serialize, Deserialize)]
struct VoicingRow {
    narrator: String,
    narration: NarrationRow,
}

#[derive(Serialize, Deserialize)]
struct TranscriptRow {
    id: String,
    book: String,
    engine: String,
    dicts: Vec<String>,
    segments: Vec<SegmentRow>,
    revision: u64,
    /// Absent from rows saved before finalizing released clips, which were
    /// all still editable.
    #[serde(default)]
    finalized: bool,
    /// What the transcript was generated with. Absent from rows saved
    /// before it was recorded; the domain infers it then.
    #[serde(default)]
    voicing: Option<VoicingRow>,
    /// How many leading segments are sealed into the m4b. Absent from rows
    /// saved before sealing was partial: those were fully sealed if
    /// `finalized`, and not at all otherwise.
    #[serde(default)]
    sealed: Option<usize>,
}

impl From<&Transcript> for TranscriptRow {
    fn from(transcript: &Transcript) -> Self {
        Self {
            id: transcript.id().to_string(),
            book: transcript.book().to_string(),
            engine: transcript.engine().as_str().to_owned(),
            dicts: transcript.dicts().iter().map(ToString::to_string).collect(),
            segments: transcript.segments().iter().map(SegmentRow::from).collect(),
            revision: transcript.revision(),
            finalized: transcript.is_finalized(),
            voicing: transcript.recorded_voicing().map(|voicing| VoicingRow {
                narrator: voicing.narrator.as_str().to_owned(),
                narration: voicing.narration.into(),
            }),
            sealed: Some(transcript.sealed_len()),
        }
    }
}

fn rebuild(row: TranscriptRow) -> Result<Transcript, TranscriptRepositoryError> {
    let id = TranscriptId::from_uuid(Uuid::parse_str(&row.id).map_err(err)?);
    let book = BookId::from_uuid(Uuid::parse_str(&row.book).map_err(err)?);
    let engine = EngineId::parse(row.engine).map_err(err)?;
    let dicts = row
        .dicts
        .iter()
        .map(|d| Uuid::parse_str(d).map(DictId::from_uuid).map_err(err))
        .collect::<Result<Vec<_>, _>>()?;
    let segments = row
        .segments
        .into_iter()
        .map(rebuild_segment)
        .collect::<Result<Vec<_>, _>>()?;
    let len = segments.len();
    let mut transcript =
        Transcript::from_stored(id, book, engine, dicts, segments, row.revision).map_err(err)?;
    if let Some(voicing) = row.voicing {
        transcript = transcript.with_voicing(Voicing {
            narrator: VoiceId::parse(voicing.narrator).map_err(err)?,
            narration: voicing.narration.into(),
        });
    }
    let sealed = row.sealed.unwrap_or(if row.finalized { len } else { 0 });
    transcript.seal_through(sealed).map_err(err)?;
    Ok(transcript)
}

/// The header of a transcript's JSON, read without its segments (serde
/// skips the fields this doesn't name). Only [`backfill`] reads a row this
/// way; everything else uses the summary columns.
#[derive(Deserialize)]
struct TranscriptHeadRow {
    book: String,
    revision: u64,
    #[serde(default)]
    finalized: bool,
}

/// The summary columns of one row: `id`, `book`, `revision`, `finalized`.
pub(crate) type SummaryColumns = (String, String, i64, bool);

/// Builds a [`TranscriptSummary`] from a row's summary columns.
pub(crate) fn summary_from_columns(
    (id, book, revision, finalized): SummaryColumns,
) -> Result<TranscriptSummary, StoreError> {
    let row = |e: uuid::Error| StoreError::Row(Box::new(e));
    Ok(TranscriptSummary {
        id: TranscriptId::from_uuid(Uuid::parse_str(&id).map_err(row)?),
        book: BookId::from_uuid(Uuid::parse_str(&book).map_err(row)?),
        revision: u64::try_from(revision).unwrap_or_default(),
        finalized,
    })
}

impl TranscriptRepository for SqliteStore {
    async fn save(&self, transcript: &Transcript) -> Result<(), TranscriptRepositoryError> {
        let json = serde_json::to_string(&TranscriptRow::from(transcript)).map_err(err)?;
        let id = transcript.id().to_string();
        let book = transcript.book().to_string();
        let revision = revision_column(transcript.revision());
        let finalized = transcript.is_finalized();
        let now = now_ms();
        self.with_conn(move |conn| {
            // `created_at` is set by the first save only: a later save
            // (an edit, a finalize) leaves it alone.
            conn.execute(
                "INSERT INTO transcripts (id, data, book, revision, finalized, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT(id) DO UPDATE SET \
                     data = excluded.data, book = excluded.book, \
                     revision = excluded.revision, finalized = excluded.finalized",
                params![id, json, book, revision, finalized, now],
            )?;
            Ok(())
        })
        .await
        .map_err(err)
    }

    async fn get(&self, id: TranscriptId) -> Result<Option<Transcript>, TranscriptRepositoryError> {
        let row: Option<TranscriptRow> = self.get_row(TABLE, id.to_string()).await.map_err(err)?;
        row.map(rebuild).transpose()
    }

    async fn find_by_book(
        &self,
        book: BookId,
    ) -> Result<Vec<Transcript>, TranscriptRepositoryError> {
        let book = book.to_string();
        let rows: Vec<String> = self
            .with_conn(move |conn| {
                let mut stmt = conn.prepare("SELECT data FROM transcripts WHERE book = ?1")?;
                let rows = stmt
                    .query_map([book], |row| row.get(0))?
                    .collect::<Result<_, _>>()?;
                Ok(rows)
            })
            .await
            .map_err(err)?;
        rows.iter()
            .map(|json| rebuild(serde_json::from_str(json).map_err(err)?))
            .collect()
    }

    async fn list_summaries(&self) -> Result<Vec<TranscriptSummary>, TranscriptRepositoryError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT id, book, revision, finalized FROM transcripts")?;
            let rows: Vec<SummaryColumns> = stmt
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })?
                .collect::<Result<_, _>>()?;
            rows.into_iter().map(summary_from_columns).collect()
        })
        .await
        .map_err(err)
    }

    async fn delete(&self, id: TranscriptId) -> Result<(), TranscriptRepositoryError> {
        self.delete_row(TABLE, id.to_string()).await.map_err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_row_without_spoken_key_has_no_override() {
        let row: SegmentRow = serde_json::from_str(
            r#"{"id":0,"chapter":0,"speaker":"Narrator","text":"Hi.",
                "render":{"voice":"en-US-Jenny","utterance":{"text":"Hi.","ipa_spans":[]},
                          "clip":"00000000-0000-0000-0000-000000000000","duration_ms":1000}}"#,
        )
        .unwrap();
        assert_eq!(row.spoken, None);
        let segment = rebuild_segment(row).unwrap();
        assert_eq!(segment.spoken, None);
        assert_eq!(segment.text, "Hi.");
    }
}
