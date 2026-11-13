use adapter_store::SqliteStore;
use app::ports::persistence::CastingRepository;
use domain::casting::Casting;
use domain::ids::{EngineId, SpeakerId, VoiceId};
use uuid::Uuid;

#[tokio::test]
async fn casting_round_trips_through_sqlite() {
    let store = SqliteStore::open_in_memory().unwrap();

    let engine_a = EngineId::parse("azure-tts").unwrap();
    let engine_b = EngineId::parse("pocket-tts").unwrap();

    let old = SpeakerId::from_uuid(Uuid::from_u128(1));
    let new = SpeakerId::from_uuid(Uuid::from_u128(2));

    let voice_old_a = VoiceId::parse("en-US-Guy").unwrap();
    let voice_old_b = VoiceId::parse("en-US-Davis").unwrap();
    let voice_new_b = VoiceId::parse("en-US-Jenny").unwrap();

    let mut casting_a = Casting::new(engine_a.clone());
    casting_a.assign(old, voice_old_a.clone());

    let mut casting_b = Casting::new(engine_b.clone());
    casting_b.assign(old, voice_old_b.clone());
    casting_b.assign(new, voice_new_b.clone());

    store.save(&casting_a).await.unwrap();
    store.save(&casting_b).await.unwrap();

    let reloaded = store.get(engine_a.clone()).await.unwrap().unwrap();
    assert_eq!(reloaded, casting_a);

    store.reassign(old, new).await.unwrap();

    // Engine A had no existing assignment for `new`, so `old`'s voice moves
    // over.
    let reloaded_a = store.get(engine_a).await.unwrap().unwrap();
    assert_eq!(reloaded_a.assignments().get(&new), Some(&voice_old_a));
    assert!(!reloaded_a.assignments().contains_key(&old));

    // Engine B's `new` already had a voice, so it must not be clobbered by
    // `old`'s — this is `Casting::reassign`'s own rule, and the adapter must
    // not re-implement it.
    let reloaded_b = store.get(engine_b).await.unwrap().unwrap();
    assert_eq!(reloaded_b.assignments().get(&new), Some(&voice_new_b));
    assert!(!reloaded_b.assignments().contains_key(&old));
}
