//! `CastingRepository` backed by `SQLite`.

use std::collections::BTreeMap;

use app::ports::persistence::{CastingRepository, CastingRepositoryError};
use domain::casting::Casting;
use domain::ids::{EngineId, SpeakerId, VoiceId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::SqliteStore;

const TABLE: &str = "castings";

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> CastingRepositoryError {
    CastingRepositoryError(Box::new(e))
}

#[derive(Serialize, Deserialize)]
struct CastingRow {
    engine: String,
    assignments: BTreeMap<String, String>,
}

impl From<&Casting> for CastingRow {
    fn from(casting: &Casting) -> Self {
        Self {
            engine: casting.engine().as_str().to_owned(),
            assignments: casting
                .assignments()
                .iter()
                .map(|(speaker, voice)| (speaker.to_string(), voice.as_str().to_owned()))
                .collect(),
        }
    }
}

fn rebuild(row: CastingRow) -> Result<Casting, CastingRepositoryError> {
    let mut casting = Casting::new(EngineId::parse(row.engine).map_err(err)?);
    for (speaker, voice) in row.assignments {
        let speaker = SpeakerId::from_uuid(Uuid::parse_str(&speaker).map_err(err)?);
        let voice = VoiceId::parse(voice).map_err(err)?;
        casting.assign(speaker, voice);
    }
    Ok(casting)
}

impl CastingRepository for SqliteStore {
    async fn save(&self, casting: &Casting) -> Result<(), CastingRepositoryError> {
        let row = CastingRow::from(casting);
        self.save_row(TABLE, casting.engine().as_str().to_owned(), &row)
            .await
            .map_err(err)
    }

    async fn get(&self, engine: EngineId) -> Result<Option<Casting>, CastingRepositoryError> {
        let row: Option<CastingRow> = self
            .get_row(TABLE, engine.as_str().to_owned())
            .await
            .map_err(err)?;
        row.map(rebuild).transpose()
    }

    // Not transactional across rows (one `save_row` per engine) — matching
    // the in-memory fake's own behaviour; fine for a single-process app
    // with, in practice, two engines.
    async fn reassign(&self, old: SpeakerId, new: SpeakerId) -> Result<(), CastingRepositoryError> {
        let rows: Vec<CastingRow> = self.list_rows(TABLE).await.map_err(err)?;
        for row in rows {
            let mut casting = rebuild(row)?;
            casting.reassign(old, new);
            let row = CastingRow::from(&casting);
            self.save_row(TABLE, casting.engine().as_str().to_owned(), &row)
                .await
                .map_err(err)?;
        }
        Ok(())
    }
}
