use std::collections::BTreeSet;

use adapter_store::SqliteStore;
use app::ports::persistence::SeriesRepository;
use domain::ids::{BookId, SeriesId};
use domain::series::{Membership, Series};
use uuid::Uuid;

#[tokio::test]
async fn series_round_trips_through_sqlite() {
    let store = SqliteStore::open_in_memory().unwrap();

    let book_a = BookId::from_uuid(Uuid::from_u128(1));
    let book_b = BookId::from_uuid(Uuid::from_u128(2));

    let ordered = Series::new(
        SeriesId::from_uuid(Uuid::from_u128(10)),
        "The Great Trilogy",
        Membership::Ordered(vec![book_a, book_b]),
    )
    .unwrap();

    let unordered = Series::new(
        SeriesId::from_uuid(Uuid::from_u128(11)),
        "A Loose Collection",
        Membership::Unordered(BTreeSet::from([book_a, book_b])),
    )
    .unwrap();

    store.save(&ordered).await.unwrap();
    store.save(&unordered).await.unwrap();

    let reloaded = store.get(ordered.id()).await.unwrap().unwrap();
    assert_eq!(reloaded, ordered);
    assert_eq!(
        reloaded.members(),
        &Membership::Ordered(vec![book_a, book_b])
    );

    let reloaded = store.get(unordered.id()).await.unwrap().unwrap();
    assert_eq!(reloaded, unordered);

    let mut all = store.list().await.unwrap();
    all.sort_by_key(Series::id);
    assert_eq!(all, vec![ordered.clone(), unordered]);

    store.delete(ordered.id()).await.unwrap();
    assert!(store.get(ordered.id()).await.unwrap().is_none());
    assert_eq!(store.list().await.unwrap().len(), 1);
}
