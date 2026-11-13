use adapter_store::SqliteStore;
use app::ports::jobs::JobRepository;
use domain::ids::JobId;
use domain::job::{Job, JobKind, JobState, Progress};
use uuid::Uuid;

#[tokio::test]
async fn job_round_trips_every_lifecycle_state() {
    let store = SqliteStore::open_in_memory().unwrap();

    // Queued
    let queued = Job::new(JobId::from_uuid(Uuid::from_u128(1)), JobKind::ExtractBook);
    store.save(&queued).await.unwrap();
    assert_eq!(store.get(queued.id()).await.unwrap().unwrap(), queued);

    // Running
    let mut running = Job::new(
        JobId::from_uuid(Uuid::from_u128(2)),
        JobKind::GenerateAudiobook,
    );
    running.start().unwrap();
    running.advance(Progress::new(3, 10).unwrap()).unwrap();
    store.save(&running).await.unwrap();
    assert_eq!(store.get(running.id()).await.unwrap().unwrap(), running);

    // Succeeded
    let mut succeeded = Job::new(
        JobId::from_uuid(Uuid::from_u128(3)),
        JobKind::AnalyzeSegments,
    );
    succeeded.start().unwrap();
    succeeded.succeed().unwrap();
    store.save(&succeeded).await.unwrap();
    assert_eq!(store.get(succeeded.id()).await.unwrap().unwrap(), succeeded);

    // Failed
    let mut failed = Job::new(JobId::from_uuid(Uuid::from_u128(4)), JobKind::CleanSegments);
    failed.start().unwrap();
    failed.fail("the engine exploded".to_owned()).unwrap();
    store.save(&failed).await.unwrap();
    assert_eq!(store.get(failed.id()).await.unwrap().unwrap(), failed);
    assert!(matches!(
        store.get(failed.id()).await.unwrap().unwrap().state(),
        JobState::Failed { reason } if reason == "the engine exploded"
    ));

    // Cancelled
    let mut cancelled = Job::new(
        JobId::from_uuid(Uuid::from_u128(5)),
        JobKind::RegenerateSegments,
    );
    cancelled.cancel().unwrap();
    store.save(&cancelled).await.unwrap();
    assert_eq!(store.get(cancelled.id()).await.unwrap().unwrap(), cancelled);

    let all = store.list().await.unwrap();
    assert_eq!(all.len(), 5);
}
