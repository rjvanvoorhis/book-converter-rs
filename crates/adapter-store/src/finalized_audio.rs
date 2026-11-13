//! `FinalizedAudioRepository` backed by `SQLite`.

use app::ports::persistence::{FinalizedAudioRepository, FinalizedAudioRepositoryError};
use domain::finalized_audio::FinalizedAudio;
use domain::ids::TranscriptId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::SqliteStore;

const TABLE: &str = "finalized_audio";

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> FinalizedAudioRepositoryError {
    FinalizedAudioRepositoryError(Box::new(e))
}

#[derive(Serialize, Deserialize)]
struct FinalizedAudioRow {
    transcript: String,
    revision: u64,
    path: String,
}

impl From<&FinalizedAudio> for FinalizedAudioRow {
    fn from(audio: &FinalizedAudio) -> Self {
        Self {
            transcript: audio.transcript().to_string(),
            revision: audio.revision(),
            path: audio.path().to_owned(),
        }
    }
}

fn rebuild(row: &FinalizedAudioRow) -> Result<FinalizedAudio, FinalizedAudioRepositoryError> {
    let transcript = TranscriptId::from_uuid(Uuid::parse_str(&row.transcript).map_err(err)?);
    FinalizedAudio::from_stored(transcript, row.revision, &row.path).map_err(err)
}

impl FinalizedAudioRepository for SqliteStore {
    async fn save(&self, audio: &FinalizedAudio) -> Result<(), FinalizedAudioRepositoryError> {
        let row = FinalizedAudioRow::from(audio);
        self.save_row(TABLE, audio.transcript().to_string(), &row)
            .await
            .map_err(err)
    }

    async fn get(
        &self,
        transcript: TranscriptId,
    ) -> Result<Option<FinalizedAudio>, FinalizedAudioRepositoryError> {
        let row: Option<FinalizedAudioRow> = self
            .get_row(TABLE, transcript.to_string())
            .await
            .map_err(err)?;
        row.as_ref().map(rebuild).transpose()
    }

    async fn delete(&self, transcript: TranscriptId) -> Result<(), FinalizedAudioRepositoryError> {
        self.delete_row(TABLE, transcript.to_string())
            .await
            .map_err(err)
    }
}
