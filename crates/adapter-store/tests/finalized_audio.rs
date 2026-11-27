use adapter_store::SqliteStore;
use app::ports::persistence::FinalizedAudioRepository;
use domain::duration::Millis;
use domain::finalized_audio::FinalizedAudio;
use domain::ids::{ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId};
use domain::markup::Marks;
use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
use domain::utterances::Utterance;
use uuid::Uuid;

fn one_segment_transcript(id: TranscriptId) -> Transcript {
    let segment = Segment {
        id: SegmentId::new(0),
        chapter: ChapterIdx::new(0),
        speaker: SpeakerRef::Narrator,
        text: "Hello, world!".to_owned(),
        marks: Marks::none(),
        spoken: None,
        render: Rendered {
            voice: VoiceId::parse("en-US-Jenny").unwrap(),
            utterance: Utterance::plain("Hello, world!"),
            clip: ClipRef::from_uuid(Uuid::from_u128(1)),
            duration: Millis::new(1000),
        },
    };
    Transcript::new(
        id,
        domain::ids::BookId::from_uuid(Uuid::from_u128(2)),
        EngineId::parse("azure-tts").unwrap(),
        vec![],
        vec![segment],
    )
    .unwrap()
}

#[tokio::test]
async fn finalized_audio_round_trips_and_tracks_staleness() {
    let store = SqliteStore::open_in_memory().unwrap();

    let transcript_id = TranscriptId::from_uuid(Uuid::from_u128(3));
    let transcript = one_segment_transcript(transcript_id);

    let finalized = FinalizedAudio::new(&transcript, "/library/book-1.m4b").unwrap();
    store.save(&finalized).await.unwrap();

    let reloaded = store.get(transcript.id()).await.unwrap().unwrap();
    assert_eq!(reloaded, finalized);
    assert_eq!(reloaded.revision(), transcript.revision());
    assert!(!reloaded.is_stale_for(&transcript));

    let mut edited = transcript.clone();
    edited
        .replace_render(
            SegmentId::new(0),
            one_segment_transcript(transcript_id).segments()[0]
                .render
                .clone(),
            None,
        )
        .unwrap();
    assert!(reloaded.is_stale_for(&edited));
}
