use adapter_store::InMemoryJobQueue;
use app::ports::extraction::ExtractionSource;
use app::ports::jobs::JobQueue;
use domain::generation::{GenerateParams, Narration};
use domain::ids::{BookId, EngineId, JobId, SegmentId, TranscriptId, VoiceId};
use domain::regeneration::{RegenerateParams, TargetEdit};
use std::collections::BTreeMap;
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

    let regenerate = RegenerateParams {
        transcript: TranscriptId::from_uuid(Uuid::from_u128(3)),
        targets: BTreeMap::from([(SegmentId::new(0), TargetEdit::default())]),
    };
    queue
        .enqueue_regenerate_segments(job_id, regenerate)
        .await
        .unwrap();

    queue
        .enqueue_update_book(
            job_id,
            BookId::from_uuid(Uuid::from_u128(2)),
            ExtractionSource::Epub("/books/new.epub".to_owned()),
            true,
        )
        .await
        .unwrap();
    queue
        .enqueue_extend_transcript(job_id, TranscriptId::from_uuid(Uuid::from_u128(3)))
        .await
        .unwrap();

    queue.cancel(job_id).await.unwrap();
    assert!(queue.was_cancelled(job_id));
}
