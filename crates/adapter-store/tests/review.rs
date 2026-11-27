use adapter_store::SqliteStore;
use app::ports::persistence::ReviewRepository;
use domain::duration::Millis;
use domain::ids::{
    BookId, ChapterIdx, ClipRef, DictId, EngineId, SegmentId, TranscriptId, VoiceId,
};
use domain::markup::Marks;
use domain::review::{Review, ReviewStatus};
use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
use domain::utterances::Utterance;
use uuid::Uuid;

fn segment(id: u32) -> Segment {
    Segment {
        id: SegmentId::new(id),
        chapter: ChapterIdx::new(0),
        speaker: SpeakerRef::Narrator,
        text: "Hello, world!".to_owned(),
        marks: Marks::none(),
        spoken: None,
        render: Rendered {
            voice: VoiceId::parse("en-US-Jenny").unwrap(),
            utterance: Utterance::plain("Hello, world!"),
            clip: ClipRef::from_uuid(Uuid::nil()),
            duration: Millis::new(1000),
        },
    }
}

#[tokio::test]
async fn review_round_trips_through_sqlite() {
    let store = SqliteStore::open_in_memory().unwrap();

    let transcript = Transcript::new(
        TranscriptId::from_uuid(Uuid::from_u128(1)),
        BookId::from_uuid(Uuid::from_u128(2)),
        EngineId::parse("azure-tts").unwrap(),
        vec![DictId::from_uuid(Uuid::nil())],
        vec![segment(0), segment(1)],
    )
    .unwrap();

    let mut review = Review::new(transcript.id());
    review
        .set(
            &transcript,
            SegmentId::new(0),
            ReviewStatus::Flagged,
            Some("garbled audio".to_owned()),
        )
        .unwrap();
    review
        .set(&transcript, SegmentId::new(1), ReviewStatus::Fixed, None)
        .unwrap();

    store.save(&review).await.unwrap();

    let reloaded = store.get(transcript.id()).await.unwrap().unwrap();
    assert_eq!(reloaded, review);
    assert_eq!(
        reloaded.get(SegmentId::new(0)).unwrap().status,
        ReviewStatus::Flagged
    );
    assert_eq!(
        reloaded.get(SegmentId::new(0)).unwrap().note.as_deref(),
        Some("garbled audio")
    );
    assert_eq!(
        reloaded.get(SegmentId::new(1)).unwrap().status,
        ReviewStatus::Fixed
    );
    assert_eq!(reloaded.get(SegmentId::new(1)).unwrap().note, None);

    store.delete(transcript.id()).await.unwrap();
    assert!(store.get(transcript.id()).await.unwrap().is_none());
}
