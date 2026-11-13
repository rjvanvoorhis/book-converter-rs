use adapter_store::InMemoryJobQueue;
use app::ports::jobs::JobQueue;
use domain::generation::{GenerateParams, Narration};
use domain::ids::{BookId, EngineId, JobId, VoiceId};
use uuid::Uuid;

#[tokio::test]
async fn job_queue_tracks_enqueued_params_and_cancellation() {
    let queue = InMemoryJobQueue::default();
    let job_id = JobId::from_uuid(Uuid::from_u128(1));
    let params = GenerateParams {
        book: BookId::from_uuid(Uuid::from_u128(2)),
        engine: EngineId::parse("azure-tts").unwrap(),
        narrator: VoiceId::parse("en-US-Jenny").unwrap(),
        dicts: vec![],
        narration: Narration::NarratorOnly,
    };

    queue
        .enqueue_generate_audiobook(job_id, params)
        .await
        .unwrap();
    assert!(!queue.was_cancelled(job_id));

    queue.cancel(job_id).await.unwrap();
    assert!(queue.was_cancelled(job_id));
}
