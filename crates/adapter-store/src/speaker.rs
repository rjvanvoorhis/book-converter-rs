//! `SpeakerRepository` backed by `SQLite`.

use app::ports::persistence::{SpeakerRepository, SpeakerRepositoryError};
use domain::ids::SpeakerId;
use domain::speaker::Speaker;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::SqliteStore;

const TABLE: &str = "speakers";

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> SpeakerRepositoryError {
    SpeakerRepositoryError(Box::new(e))
}

#[derive(Serialize, Deserialize)]
struct SpeakerRow {
    id: String,
    name: String,
    aliases: Vec<String>,
}

impl From<&Speaker> for SpeakerRow {
    fn from(speaker: &Speaker) -> Self {
        Self {
            id: speaker.id().to_string(),
            name: speaker.name().to_owned(),
            aliases: speaker.aliases().iter().cloned().collect(),
        }
    }
}

fn rebuild(row: &SpeakerRow) -> Result<Speaker, SpeakerRepositoryError> {
    let id = SpeakerId::from_uuid(Uuid::parse_str(&row.id).map_err(err)?);
    let mut speaker = Speaker::new(id, &row.name).map_err(err)?;
    for alias in &row.aliases {
        speaker.add_alias(alias).map_err(err)?;
    }
    Ok(speaker)
}

impl SpeakerRepository for SqliteStore {
    async fn save(&self, speaker: &Speaker) -> Result<(), SpeakerRepositoryError> {
        let row = SpeakerRow::from(speaker);
        self.save_row(TABLE, speaker.id().to_string(), &row)
            .await
            .map_err(err)
    }

    async fn get(&self, id: SpeakerId) -> Result<Option<Speaker>, SpeakerRepositoryError> {
        let row: Option<SpeakerRow> = self.get_row(TABLE, id.to_string()).await.map_err(err)?;
        row.as_ref().map(rebuild).transpose()
    }

    async fn list(&self) -> Result<Vec<Speaker>, SpeakerRepositoryError> {
        let rows: Vec<SpeakerRow> = self.list_rows(TABLE).await.map_err(err)?;
        rows.iter().map(rebuild).collect()
    }

    async fn delete(&self, id: SpeakerId) -> Result<(), SpeakerRepositoryError> {
        self.delete_row(TABLE, id.to_string()).await.map_err(err)
    }
}
