//! `SeriesRepository` backed by `SQLite`.

use std::collections::BTreeSet;

use app::ports::persistence::{SeriesRepository, SeriesRepositoryError};
use domain::ids::{BookId, SeriesId};
use domain::series::{Membership, Series};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::SqliteStore;

const TABLE: &str = "series";

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> SeriesRepositoryError {
    SeriesRepositoryError(Box::new(e))
}

#[derive(Serialize, Deserialize)]
enum MembershipRow {
    Ordered(Vec<String>),
    Unordered(Vec<String>),
}

impl From<&Membership> for MembershipRow {
    fn from(members: &Membership) -> Self {
        match members {
            Membership::Ordered(books) => {
                Self::Ordered(books.iter().map(ToString::to_string).collect())
            }
            Membership::Unordered(books) => {
                Self::Unordered(books.iter().map(ToString::to_string).collect())
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SeriesRow {
    id: String,
    name: String,
    members: MembershipRow,
}

impl From<&Series> for SeriesRow {
    fn from(series: &Series) -> Self {
        Self {
            id: series.id().to_string(),
            name: series.name().to_owned(),
            members: MembershipRow::from(series.members()),
        }
    }
}

fn rebuild(row: SeriesRow) -> Result<Series, SeriesRepositoryError> {
    let id = SeriesId::from_uuid(Uuid::parse_str(&row.id).map_err(err)?);
    let members = match row.members {
        MembershipRow::Ordered(books) => Membership::Ordered(
            books
                .iter()
                .map(|b| Uuid::parse_str(b).map(BookId::from_uuid).map_err(err))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        MembershipRow::Unordered(books) => Membership::Unordered(
            books
                .iter()
                .map(|b| Uuid::parse_str(b).map(BookId::from_uuid).map_err(err))
                .collect::<Result<BTreeSet<_>, _>>()?,
        ),
    };
    Series::new(id, &row.name, members).map_err(err)
}

impl SeriesRepository for SqliteStore {
    async fn save(&self, series: &Series) -> Result<(), SeriesRepositoryError> {
        let row = SeriesRow::from(series);
        self.save_row(TABLE, series.id().to_string(), &row)
            .await
            .map_err(err)
    }

    async fn get(&self, id: SeriesId) -> Result<Option<Series>, SeriesRepositoryError> {
        let row: Option<SeriesRow> = self.get_row(TABLE, id.to_string()).await.map_err(err)?;
        row.map(rebuild).transpose()
    }

    async fn list(&self) -> Result<Vec<Series>, SeriesRepositoryError> {
        let rows: Vec<SeriesRow> = self.list_rows(TABLE).await.map_err(err)?;
        rows.into_iter().map(rebuild).collect()
    }

    async fn delete(&self, id: SeriesId) -> Result<(), SeriesRepositoryError> {
        self.delete_row(TABLE, id.to_string()).await.map_err(err)
    }
}
