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

fn id(n: u128) -> JobId {
    JobId::from_uuid(Uuid::from_u128(n))
}

async fn record(store: &SqliteStore, job: JobId) -> app::ports::jobs::JobRecord {
    store
        .list()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.job.id() == job)
        .unwrap()
}

#[tokio::test]
async fn save_stamps_created_once_and_finished_once() {
    let store = SqliteStore::open_in_memory().unwrap();
    let mut job = Job::new(id(1), JobKind::ExtractBook);
    store.save(&job).await.unwrap();

    let first = record(&store, id(1)).await;
    let created = first.created_ms.expect("created is stamped on first save");
    assert!(first.finished_ms.is_none());

    job.start().unwrap();
    store.save(&job).await.unwrap();
    let running = record(&store, id(1)).await;
    assert_eq!(running.created_ms, Some(created));
    assert!(running.finished_ms.is_none());

    std::thread::sleep(std::time::Duration::from_millis(5));
    job.succeed().unwrap();
    store.save(&job).await.unwrap();
    let done = record(&store, id(1)).await;
    assert_eq!(done.created_ms, Some(created));
    let finished = done.finished_ms.expect("finished is stamped");
    assert!(finished >= created);

    // A later save does not move either time.
    std::thread::sleep(std::time::Duration::from_millis(5));
    store.save(&job).await.unwrap();
    let again = record(&store, id(1)).await;
    assert_eq!(again.created_ms, Some(created));
    assert_eq!(again.finished_ms, Some(finished));
}

#[tokio::test]
async fn delete_removes_the_job_and_is_idempotent() {
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .save(&Job::new(id(1), JobKind::ExtractBook))
        .await
        .unwrap();

    store.delete(id(1)).await.unwrap();
    assert!(store.get(id(1)).await.unwrap().is_none());
    store.delete(id(1)).await.unwrap();
}

#[tokio::test]
async fn legacy_rows_list_without_times_and_migration_is_repeatable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("forge.db");

    // A database as an older version left it: no time columns.
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE jobs (id TEXT PRIMARY KEY, data TEXT NOT NULL);")
            .unwrap();
        conn.execute(
            "INSERT INTO jobs (id, data) VALUES (?1, ?2)",
            rusqlite::params![
                id(7).to_string(),
                format!(
                    r#"{{"id":"{}","kind":"ExtractBook","state":"Succeeded"}}"#,
                    id(7)
                )
            ],
        )
        .unwrap();
    }

    let store = SqliteStore::open(&path).unwrap();
    let legacy = record(&store, id(7)).await;
    assert_eq!(legacy.created_ms, None);
    assert_eq!(legacy.finished_ms, None);

    // A second open runs the migration again without error.
    drop(store);
    let store = SqliteStore::open(&path).unwrap();
    assert_eq!(record(&store, id(7)).await.created_ms, None);
}
