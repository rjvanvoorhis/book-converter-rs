use adapter_store::SqliteStore;
use app::ports::persistence::AnalysisRepository;
use domain::analysis::{Analysis, Finding, IssueKind, SegmentAnalysis};
use domain::duration::Millis;
use domain::ids::{
    BookId, ChapterIdx, ClipRef, DictId, EngineId, SegmentId, TranscriptId, VoiceId,
};
use domain::markup::Marks;
use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
use domain::utterances::Utterance;
use uuid::Uuid;

fn segment(id: u32, duration_ms: u64) -> Segment {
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
            duration: Millis::new(duration_ms),
        },
    }
}

#[tokio::test]
async fn analysis_round_trips_through_sqlite() {
    let store = SqliteStore::open_in_memory().unwrap();

    let transcript = Transcript::new(
        TranscriptId::from_uuid(Uuid::from_u128(1)),
        BookId::from_uuid(Uuid::from_u128(2)),
        EngineId::parse("azure-tts").unwrap(),
        vec![DictId::from_uuid(Uuid::nil())],
        vec![segment(0, 2000)],
    )
    .unwrap();

    let flagged = vec![SegmentAnalysis {
        segment: SegmentId::new(0),
        findings: vec![
            Finding {
                range: Millis::new(100)..Millis::new(300),
                kind: IssueKind::DeadAir,
            },
            Finding {
                range: Millis::new(300)..Millis::new(500),
                kind: IssueKind::NoiseArtifact,
            },
        ],
    }];

    let analysis = Analysis::new(&transcript, flagged).unwrap();

    store.save(&analysis).await.unwrap();

    let reloaded = store.get(transcript.id()).await.unwrap().unwrap();
    assert_eq!(reloaded, analysis);
    assert_eq!(reloaded.revision(), analysis.revision());

    store.delete(transcript.id()).await.unwrap();
    assert!(store.get(transcript.id()).await.unwrap().is_none());
}
