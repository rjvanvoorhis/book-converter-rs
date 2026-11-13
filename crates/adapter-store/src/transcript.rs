//! `TranscriptRepository` backed by `SQLite`.

use app::ports::persistence::{TranscriptRepository, TranscriptRepositoryError};
use domain::duration::Millis;
use domain::ids::{
    BookId, ChapterIdx, ClipRef, DictId, EngineId, SegmentId, SpeakerId, TranscriptId, VoiceId,
};
use domain::pronunciation::Ipa;
use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
use domain::utterances::{IpaSpan, Utterance};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::SqliteStore;

const TABLE: &str = "transcripts";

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
    render: RenderedRow,
}

impl From<&Segment> for SegmentRow {
    fn from(segment: &Segment) -> Self {
        Self {
            id: segment.id.get(),
            chapter: segment.chapter.get(),
            speaker: SpeakerRefRow::from(&segment.speaker),
            text: segment.text.clone(),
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
        render: rebuild_rendered(row.render)?,
    })
}

#[derive(Serialize, Deserialize)]
struct TranscriptRow {
    id: String,
    book: String,
    engine: String,
    dicts: Vec<String>,
    segments: Vec<SegmentRow>,
    revision: u64,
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
    Transcript::from_stored(id, book, engine, dicts, segments, row.revision).map_err(err)
}

impl TranscriptRepository for SqliteStore {
    async fn save(&self, transcript: &Transcript) -> Result<(), TranscriptRepositoryError> {
        let row = TranscriptRow::from(transcript);
        self.save_row(TABLE, transcript.id().to_string(), &row)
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
        let book_str = book.to_string();
        let rows: Vec<TranscriptRow> = self.list_rows(TABLE).await.map_err(err)?;
        rows.into_iter()
            .filter(|row| row.book == book_str)
            .map(rebuild)
            .collect()
    }

    async fn delete(&self, id: TranscriptId) -> Result<(), TranscriptRepositoryError> {
        self.delete_row(TABLE, id.to_string()).await.map_err(err)
    }
}
