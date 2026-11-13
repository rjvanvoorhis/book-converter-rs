use adapter_store::SqliteStore;
use app::ports::persistence::BookRepository;
use domain::book::{Book, BookSource, Chapter};
use domain::ids::BookId;
use uuid::Uuid;

#[tokio::test]
async fn book_round_trips_through_sqlite() {
    let store = SqliteStore::open_in_memory().unwrap();

    let book = Book::new(
        BookId::from_uuid(Uuid::from_u128(1)),
        "A Great Novel",
        "Jane Doe",
        BookSource::Epub,
        vec![
            Chapter::new(Some("Chapter 1"), "It was a dark night.".to_owned()).unwrap(),
            Chapter::new(None, "The end.".to_owned()).unwrap(),
        ],
    )
    .unwrap();

    store.save(&book).await.unwrap();

    let reloaded = store.get(book.id()).await.unwrap().unwrap();
    assert_eq!(reloaded, book);

    let all = store.list().await.unwrap();
    assert_eq!(all, vec![book]);

    assert!(
        store
            .get(BookId::from_uuid(Uuid::from_u128(2)))
            .await
            .unwrap()
            .is_none()
    );
}
