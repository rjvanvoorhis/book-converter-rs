use adapter_store::FileClipStore;
use app::ports::media::ClipStore;
use domain::ids::ClipRef;
use uuid::Uuid;

#[tokio::test]
async fn file_clip_store_tracks_existence_by_deterministic_path() {
    let dir = tempfile::tempdir().unwrap();
    let store = FileClipStore::new(dir.path());
    let clip = ClipRef::from_uuid(Uuid::from_u128(1));

    // Nothing has been rendered yet.
    assert!(store.get(clip).await.unwrap().is_none());

    let destination = store.reserve(clip).await.unwrap();
    // Reserving doesn't write anything itself -- still "doesn't exist".
    assert!(store.get(clip).await.unwrap().is_none());

    tokio::fs::write(&destination, b"not-really-audio")
        .await
        .unwrap();

    let found = store.get(clip).await.unwrap().unwrap();
    assert_eq!(found, destination);
}
