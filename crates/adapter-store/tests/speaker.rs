use adapter_store::SqliteStore;
use app::ports::persistence::SpeakerRepository;
use domain::ids::SpeakerId;
use domain::speaker::Speaker;
use uuid::Uuid;

#[tokio::test]
async fn speaker_round_trips_through_sqlite() {
    let store = SqliteStore::open_in_memory().unwrap();

    let mut speaker = Speaker::new(SpeakerId::from_uuid(Uuid::from_u128(1)), "Gandalf").unwrap();
    speaker.add_alias("Mithrandir").unwrap();
    speaker.add_alias("Stormcrow").unwrap();

    store.save(&speaker).await.unwrap();

    let reloaded = store.get(speaker.id()).await.unwrap().unwrap();
    assert_eq!(reloaded, speaker);
    assert_eq!(reloaded.aliases().len(), 2);

    let all = store.list().await.unwrap();
    assert_eq!(all, vec![speaker.clone()]);

    store.delete(speaker.id()).await.unwrap();
    assert!(store.get(speaker.id()).await.unwrap().is_none());
    assert!(store.list().await.unwrap().is_empty());
}
