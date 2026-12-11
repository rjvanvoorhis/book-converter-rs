use adapter_store::SqliteStore;
use app::ports::persistence::TranscriptRepository;
use domain::casting::UncastPolicy;
use domain::duration::Millis;
use domain::generation::Narration;
use domain::ids::{
    BookId, ChapterIdx, ClipRef, EngineId, SegmentId, SpeakerId, TranscriptId, VoiceId,
};
use domain::markup::{Marks, StyleSpan, TextStyle};
use domain::pronunciation::Ipa;
use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript, Voicing};
use domain::utterances::{IpaSpan, Utterance};
use uuid::Uuid;

fn narrator_segment(id: u32, text: &str, clip_seed: u128) -> Segment {
    Segment {
        id: SegmentId::new(id),
        chapter: ChapterIdx::new(0),
        speaker: SpeakerRef::Narrator,
        text: text.to_owned(),
        marks: Marks::none(),
        spoken: None,
        render: Rendered {
            voice: VoiceId::parse("en-US-Jenny").unwrap(),
            utterance: Utterance::plain(text),
            clip: ClipRef::from_uuid(Uuid::from_u128(clip_seed)),
            duration: Millis::new(1000),
        },
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn transcript_round_trips_with_ipa_and_cast_speakers() {
    let store = SqliteStore::open_in_memory().unwrap();

    let dialogue = "Hello there.";
    let ipa = Ipa::parse("/h\u{259}\u{02C8}lo\u{028A}/").unwrap();
    let cast_utterance = Utterance::new(
        dialogue.to_owned(),
        vec![IpaSpan {
            range: 0..5,
            ipa: ipa.clone(),
        }],
    )
    .unwrap();

    let transcript_id = TranscriptId::from_uuid(Uuid::from_u128(1));
    let gandalf = SpeakerId::from_uuid(Uuid::from_u128(2));
    let mut transcript = Transcript::new(
        transcript_id,
        BookId::from_uuid(Uuid::from_u128(3)),
        EngineId::parse("azure-tts").unwrap(),
        vec![],
        vec![
            narrator_segment(0, "Intro.", 4),
            Segment {
                id: SegmentId::new(1),
                chapter: ChapterIdx::new(0),
                speaker: SpeakerRef::Character(gandalf),
                text: dialogue.to_owned(),
                marks: Marks::new(vec![
                    StyleSpan {
                        range: 0..5,
                        style: TextStyle::Italic,
                    },
                    StyleSpan {
                        range: 0..11,
                        style: TextStyle::Bold,
                    },
                ])
                .unwrap(),
                spoken: Some("Gandalf! TAR-lock.".to_owned()),
                render: Rendered {
                    voice: VoiceId::parse("en-US-Davis").unwrap(),
                    utterance: cast_utterance,
                    clip: ClipRef::from_uuid(Uuid::from_u128(5)),
                    duration: Millis::new(1500),
                },
            },
        ],
    )
    .unwrap()
    .with_voicing(Voicing {
        narrator: VoiceId::parse("en-US-Jenny").unwrap(),
        narration: Narration::Cast {
            uncast: UncastPolicy::Reject,
        },
    });

    // Bump the revision before saving, so we can confirm it survives the
    // round trip instead of silently resetting to 0.
    transcript
        .replace_render(
            SegmentId::new(0),
            narrator_segment(0, "Intro.", 4).render,
            None,
        )
        .unwrap();
    assert_eq!(transcript.revision(), 1);

    store.save(&transcript).await.unwrap();
    let reloaded = store.get(transcript_id).await.unwrap().unwrap();

    assert_eq!(reloaded, transcript);
    assert_eq!(reloaded.revision(), 1);
    assert_eq!(
        reloaded.segments()[1].render.utterance.ipa_spans(),
        &[IpaSpan { range: 0..5, ipa }],
    );
    assert_eq!(
        reloaded.segments()[1].speaker,
        SpeakerRef::Character(gandalf)
    );

    // Finalizing survives the round trip too.
    assert!(!reloaded.is_finalized());
    let mut finalized = reloaded;
    finalized.mark_finalized();
    store.save(&finalized).await.unwrap();
    let reloaded = store.get(transcript_id).await.unwrap().unwrap();
    assert!(reloaded.is_finalized());
    assert_eq!(reloaded, finalized);

    // A recorded voicing survives, as does a partly sealed transcript.
    assert_eq!(
        reloaded.recorded_voicing(),
        Some(&Voicing {
            narrator: VoiceId::parse("en-US-Jenny").unwrap(),
            narration: Narration::Cast {
                uncast: UncastPolicy::Reject,
            },
        })
    );
    let chapter_one = |id: u32, chapter: u32| Segment {
        chapter: ChapterIdx::new(chapter),
        ..narrator_segment(id, "More.", 20 + u128::from(id))
    };
    let mut partly = Transcript::new(
        TranscriptId::from_uuid(Uuid::from_u128(30)),
        BookId::from_uuid(Uuid::from_u128(3)),
        EngineId::parse("azure-tts").unwrap(),
        vec![],
        vec![chapter_one(0, 0), chapter_one(1, 1), chapter_one(2, 2)],
    )
    .unwrap()
    .with_voicing(Voicing::narrator_only(
        VoiceId::parse("en-US-Jenny").unwrap(),
    ));
    partly.seal_through(2).unwrap();
    store.save(&partly).await.unwrap();
    let reloaded = store.get(partly.id()).await.unwrap().unwrap();
    assert_eq!(reloaded.sealed_len(), 2);
    assert!(!reloaded.is_finalized());
    assert_eq!(reloaded, partly);
}

#[tokio::test]
async fn rows_saved_before_sealing_load_as_fully_sealed() {
    let store = SqliteStore::open_in_memory().unwrap();
    let id = TranscriptId::from_uuid(Uuid::from_u128(40));
    let book = BookId::from_uuid(Uuid::from_u128(41));
    let segment = |index: u32, clip: u128| {
        serde_json::json!({
            "id": index,
            "chapter": index,
            "speaker": "Narrator",
            "text": "Hello.",
            "render": {
                "voice": "simon",
                "utterance": { "text": "Hello.", "ipa_spans": [] },
                "clip": Uuid::from_u128(clip).to_string(),
                "duration_ms": 1000,
            },
        })
    };
    // The shape before voicing and sealing were recorded: only `finalized`.
    let value = serde_json::json!({
        "id": id.to_string(),
        "book": book.to_string(),
        "engine": "azure-tts",
        "dicts": [],
        "segments": [segment(0, 50), segment(1, 51)],
        "revision": 3,
        "finalized": true,
    });
    store
        .save_row("transcripts", id.to_string(), &value)
        .await
        .unwrap();

    let loaded = store.get(id).await.unwrap().unwrap();

    assert!(loaded.recorded_voicing().is_none());
    assert_eq!(
        loaded.voicing(),
        Voicing::narrator_only(VoiceId::parse("simon").unwrap())
    );
    assert_eq!(loaded.sealed_len(), 2);
    assert!(loaded.is_finalized());
    assert_eq!(loaded.revision(), 3);
}

#[tokio::test]
async fn find_by_book_returns_only_that_books_transcripts() {
    let store = SqliteStore::open_in_memory().unwrap();

    let book_a = BookId::from_uuid(Uuid::from_u128(100));
    let book_b = BookId::from_uuid(Uuid::from_u128(200));

    let transcript_a = Transcript::new(
        TranscriptId::from_uuid(Uuid::from_u128(1)),
        book_a,
        EngineId::parse("azure-tts").unwrap(),
        vec![],
        vec![narrator_segment(0, "Book A.", 1)],
    )
    .unwrap();
    let transcript_b = Transcript::new(
        TranscriptId::from_uuid(Uuid::from_u128(2)),
        book_b,
        EngineId::parse("azure-tts").unwrap(),
        vec![],
        vec![narrator_segment(0, "Book B.", 2)],
    )
    .unwrap();

    store.save(&transcript_a).await.unwrap();
    store.save(&transcript_b).await.unwrap();

    let found = store.find_by_book(book_a).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id(), transcript_a.id());
}

#[tokio::test]
async fn list_summaries_reports_every_transcript_without_its_segments() {
    let store = SqliteStore::open_in_memory().unwrap();
    let book = BookId::from_uuid(Uuid::from_u128(3));
    let editable_id = TranscriptId::from_uuid(Uuid::from_u128(1));
    let finalized_id = TranscriptId::from_uuid(Uuid::from_u128(2));

    let mut editable = Transcript::new(
        editable_id,
        book,
        EngineId::parse("azure-tts").unwrap(),
        vec![],
        vec![narrator_segment(0, "Intro.", 4)],
    )
    .unwrap();
    editable
        .replace_render(
            SegmentId::new(0),
            narrator_segment(0, "Intro.", 5).render,
            None,
        )
        .unwrap();
    let mut finalized = Transcript::new(
        finalized_id,
        book,
        EngineId::parse("azure-tts").unwrap(),
        vec![],
        vec![narrator_segment(0, "Intro.", 6)],
    )
    .unwrap();
    finalized.mark_finalized();
    store.save(&editable).await.unwrap();
    store.save(&finalized).await.unwrap();

    let mut summaries = store.list_summaries().await.unwrap();
    summaries.sort_by_key(|s| s.id);

    assert_eq!(summaries.len(), 2);
    assert_eq!(summaries[0].id, editable_id);
    assert_eq!(summaries[0].book, book);
    assert_eq!(summaries[0].revision, 1);
    assert!(!summaries[0].finalized);
    assert_eq!(summaries[1].id, finalized_id);
    assert!(summaries[1].finalized);
}
