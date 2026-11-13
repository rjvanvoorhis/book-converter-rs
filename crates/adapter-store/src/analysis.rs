//! `AnalysisRepository` backed by `SQLite`.

use app::ports::persistence::{AnalysisRepository, AnalysisRepositoryError};
use domain::analysis::{Analysis, Finding, IssueKind, SegmentAnalysis};
use domain::duration::Millis;
use domain::ids::{SegmentId, TranscriptId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::SqliteStore;

const TABLE: &str = "analyses";

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> AnalysisRepositoryError {
    AnalysisRepositoryError(Box::new(e))
}

#[derive(Serialize, Deserialize)]
enum IssueKindRow {
    DeadAir,
    NoiseArtifact,
}

impl From<IssueKind> for IssueKindRow {
    fn from(kind: IssueKind) -> Self {
        match kind {
            IssueKind::DeadAir => Self::DeadAir,
            IssueKind::NoiseArtifact => Self::NoiseArtifact,
        }
    }
}

impl From<IssueKindRow> for IssueKind {
    fn from(row: IssueKindRow) -> Self {
        match row {
            IssueKindRow::DeadAir => Self::DeadAir,
            IssueKindRow::NoiseArtifact => Self::NoiseArtifact,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct FindingRow {
    start_ms: u64,
    end_ms: u64,
    kind: IssueKindRow,
}

impl From<&Finding> for FindingRow {
    fn from(finding: &Finding) -> Self {
        Self {
            start_ms: finding.range.start.get(),
            end_ms: finding.range.end.get(),
            kind: finding.kind.into(),
        }
    }
}

impl From<FindingRow> for Finding {
    fn from(row: FindingRow) -> Self {
        Self {
            range: Millis::new(row.start_ms)..Millis::new(row.end_ms),
            kind: row.kind.into(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SegmentAnalysisRow {
    segment: u32,
    findings: Vec<FindingRow>,
}

impl From<&SegmentAnalysis> for SegmentAnalysisRow {
    fn from(sa: &SegmentAnalysis) -> Self {
        Self {
            segment: sa.segment.get(),
            findings: sa.findings.iter().map(FindingRow::from).collect(),
        }
    }
}

impl From<SegmentAnalysisRow> for SegmentAnalysis {
    fn from(row: SegmentAnalysisRow) -> Self {
        Self {
            segment: SegmentId::new(row.segment),
            findings: row.findings.into_iter().map(Finding::from).collect(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct AnalysisRow {
    transcript: String,
    revision: u64,
    flagged: Vec<SegmentAnalysisRow>,
}

impl From<&Analysis> for AnalysisRow {
    fn from(analysis: &Analysis) -> Self {
        Self {
            transcript: analysis.transcript().to_string(),
            revision: analysis.revision(),
            flagged: analysis
                .flagged()
                .iter()
                .map(SegmentAnalysisRow::from)
                .collect(),
        }
    }
}

fn rebuild(row: AnalysisRow) -> Result<Analysis, AnalysisRepositoryError> {
    let transcript = TranscriptId::from_uuid(Uuid::parse_str(&row.transcript).map_err(err)?);
    let flagged = row.flagged.into_iter().map(SegmentAnalysis::from).collect();
    Ok(Analysis::from_stored(transcript, row.revision, flagged))
}

impl AnalysisRepository for SqliteStore {
    async fn save(&self, analysis: &Analysis) -> Result<(), AnalysisRepositoryError> {
        let row = AnalysisRow::from(analysis);
        self.save_row(TABLE, analysis.transcript().to_string(), &row)
            .await
            .map_err(err)
    }

    async fn get(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<Analysis>, AnalysisRepositoryError> {
        let row: Option<AnalysisRow> = self
            .get_row(TABLE, transcript.to_string())
            .await
            .map_err(err)?;
        row.map(rebuild).transpose()
    }

    async fn delete(&self, transcript: TranscriptId) -> Result<(), AnalysisRepositoryError> {
        self.delete_row(TABLE, transcript.to_string())
            .await
            .map_err(err)
    }
}
