use adapter_store::SqliteStore;
use app::ports::persistence::LibraryEntryRepository;
use domain::ids::{BookId, TranscriptId};
use domain::publication::{LibraryEntry, LibraryLink};
use uuid::Uuid;

fn book(n: u128) -> BookId {
    BookId::from_uuid(Uuid::from_u128(n))
}

fn transcript(n: u128) -> TranscriptId {
    TranscriptId::from_uuid(Uuid::from_u128(n))
}

#[tokio::test]
async fn save_then_get_round_trips() {
    let store = SqliteStore::open_in_memory().unwrap();
    let entry = LibraryEntry::new(book(1), transcript(2), "/lib/a.m4b").unwrap();

    store.save(&entry).await.unwrap();

    assert_eq!(store.get(book(1)).await.unwrap(), Some(entry));
    assert_eq!(store.get(book(9)).await.unwrap(), None);
}

#[tokio::test]
async fn a_second_save_for_the_same_book_replaces_the_first() {
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .save(&LibraryEntry::new(book(1), transcript(2), "/lib/a.m4b").unwrap())
        .await
        .unwrap();
    let newer = LibraryEntry::new(book(1), transcript(3), "/lib/b.m4b").unwrap();
    store.save(&newer).await.unwrap();

    let found = store.get(book(1)).await.unwrap().unwrap();
    assert_eq!(found, newer);
    assert!(found.holds(transcript(3)));
}

#[tokio::test]
async fn delete_removes_the_entry_and_is_a_no_op_when_absent() {
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .save(&LibraryEntry::new(book(1), transcript(2), "/lib/a.m4b").unwrap())
        .await
        .unwrap();

    store.delete(book(1)).await.unwrap();
    assert_eq!(store.get(book(1)).await.unwrap(), None);

    store.delete(book(1)).await.unwrap();
    store.delete(book(42)).await.unwrap();
}

#[tokio::test]
async fn links_round_trip_replace_per_book_and_list() {
    let store = SqliteStore::open_in_memory().unwrap();
    assert_eq!(store.get_link(book(1)).await.unwrap(), None);
    assert!(store.list_links().await.unwrap().is_empty());

    store
        .save_link(&LibraryLink::new(book(1), "work-a").unwrap())
        .await
        .unwrap();
    let newer = LibraryLink::new(book(1), "work-b").unwrap();
    store.save_link(&newer).await.unwrap();
    let other = LibraryLink::new(book(2), "work-c").unwrap();
    store.save_link(&other).await.unwrap();

    assert_eq!(store.get_link(book(1)).await.unwrap(), Some(newer.clone()));
    let mut all = store.list_links().await.unwrap();
    all.sort_by_key(|l| l.work().to_owned());
    assert_eq!(all, vec![newer, other]);
}

#[tokio::test]
async fn a_link_and_an_entry_for_the_same_book_are_independent() {
    let store = SqliteStore::open_in_memory().unwrap();
    let link = LibraryLink::new(book(1), "work-a").unwrap();
    store.save_link(&link).await.unwrap();
    store
        .save(&LibraryEntry::new(book(1), transcript(2), "/lib/a.m4b").unwrap())
        .await
        .unwrap();

    // Taking the audio out of the library leaves the book linked.
    store.delete(book(1)).await.unwrap();
    assert_eq!(store.get(book(1)).await.unwrap(), None);
    assert_eq!(store.get_link(book(1)).await.unwrap(), Some(link));
}
