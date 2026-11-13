//! `PronunciationDictRepository` backed by `SQLite`.

use std::collections::BTreeMap;

use app::ports::persistence::{PronunciationDictRepository, PronunciationDictRepositoryError};
use domain::ids::DictId;
use domain::pronunciation::{DictContent, Ipa, PronunciationDict, Respelling, Term};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::SqliteStore;

const TABLE: &str = "pronunciation_dicts";

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> PronunciationDictRepositoryError {
    PronunciationDictRepositoryError(Box::new(e))
}

#[derive(Serialize, Deserialize)]
enum DictContentRow {
    Respelling(BTreeMap<String, String>),
    Ipa(BTreeMap<String, String>),
}

impl From<&DictContent> for DictContentRow {
    fn from(content: &DictContent) -> Self {
        match content {
            DictContent::Respelling(entries) => Self::Respelling(
                entries
                    .iter()
                    .map(|(term, respelling)| {
                        (term.as_str().to_owned(), respelling.as_str().to_owned())
                    })
                    .collect(),
            ),
            DictContent::Ipa(entries) => Self::Ipa(
                entries
                    .iter()
                    .map(|(term, ipa)| (term.as_str().to_owned(), ipa.as_str().to_owned()))
                    .collect(),
            ),
        }
    }
}

fn rebuild_content(row: DictContentRow) -> Result<DictContent, PronunciationDictRepositoryError> {
    match row {
        DictContentRow::Respelling(entries) => {
            let entries = entries
                .into_iter()
                .map(|(term, respelling)| {
                    Ok((
                        Term::parse(&term).map_err(err)?,
                        Respelling::parse(&respelling).map_err(err)?,
                    ))
                })
                .collect::<Result<BTreeMap<_, _>, PronunciationDictRepositoryError>>()?;
            Ok(DictContent::Respelling(entries))
        }
        DictContentRow::Ipa(entries) => {
            let entries = entries
                .into_iter()
                .map(|(term, ipa)| {
                    Ok((
                        Term::parse(&term).map_err(err)?,
                        Ipa::parse(&ipa).map_err(err)?,
                    ))
                })
                .collect::<Result<BTreeMap<_, _>, PronunciationDictRepositoryError>>()?;
            Ok(DictContent::Ipa(entries))
        }
    }
}

#[derive(Serialize, Deserialize)]
struct DictRow {
    id: String,
    name: String,
    content: DictContentRow,
}

impl From<&PronunciationDict> for DictRow {
    fn from(dict: &PronunciationDict) -> Self {
        Self {
            id: dict.id().to_string(),
            name: dict.name().to_owned(),
            content: DictContentRow::from(dict.content()),
        }
    }
}

fn rebuild(row: DictRow) -> Result<PronunciationDict, PronunciationDictRepositoryError> {
    let id = DictId::from_uuid(Uuid::parse_str(&row.id).map_err(err)?);
    let content = rebuild_content(row.content)?;
    PronunciationDict::new(id, &row.name, content).map_err(err)
}

impl PronunciationDictRepository for SqliteStore {
    async fn save(&self, dict: &PronunciationDict) -> Result<(), PronunciationDictRepositoryError> {
        let row = DictRow::from(dict);
        self.save_row(TABLE, dict.id().to_string(), &row)
            .await
            .map_err(err)
    }

    async fn get(
        &self,
        id: DictId,
    ) -> Result<Option<PronunciationDict>, PronunciationDictRepositoryError> {
        let row: Option<DictRow> = self.get_row(TABLE, id.to_string()).await.map_err(err)?;
        row.map(rebuild).transpose()
    }

    async fn list(&self) -> Result<Vec<PronunciationDict>, PronunciationDictRepositoryError> {
        let rows: Vec<DictRow> = self.list_rows(TABLE).await.map_err(err)?;
        rows.into_iter().map(rebuild).collect()
    }

    async fn delete(&self, id: DictId) -> Result<(), PronunciationDictRepositoryError> {
        self.delete_row(TABLE, id.to_string()).await.map_err(err)
    }
}
