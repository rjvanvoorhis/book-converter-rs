use adapter_store::SqliteStore;
use app::ports::persistence::AttributionRepository;
use domain::attribution::{Attribution, ContentHash, DialogueSpan, SpeakerLabel};
use domain::book::Chapter;
use domain::ids::{BookId, ChapterIdx};
use uuid::Uuid;

#[tokio::test]
async fn attribution_round_trips_through_sqlite() {
    let store = SqliteStore::open_in_memory().unwrap();

    let chapters = vec![
        Chapter::new(Some("Chapter 1"), "\"Hello,\" she said.".to_owned()).unwrap(),
        Chapter::new(Some("Chapter 2"), "\"Goodbye,\" he replied.".to_owned()).unwrap(),
    ];

    let spans = vec![
        DialogueSpan {
            chapter: ChapterIdx::new(0),
            range: 0..8,
            label: SpeakerLabel::parse("SHE").unwrap(),
        },
        DialogueSpan {
            chapter: ChapterIdx::new(1),
            range: 0..10,
            label: SpeakerLabel::parse("HE").unwrap(),
        },
    ];

    let book = BookId::from_uuid(Uuid::from_u128(1));
    let attribution =
        Attribution::new(book, &chapters, ContentHash::new("abc123").unwrap(), spans).unwrap();

    store.save(&attribution).await.unwrap();

    let reloaded = store.get(book).await.unwrap().unwrap();
    assert_eq!(reloaded, attribution);
    assert_eq!(reloaded.content_hash(), attribution.content_hash());
    assert_eq!(reloaded.spans(), attribution.spans());

    assert!(
        store
            .get(BookId::from_uuid(Uuid::from_u128(2)))
            .await
            .unwrap()
            .is_none()
    );
}
