//! Integration tests for `QuoteSpeakerDetector`, driven entirely through
//! the public `SpeakerDetector::detect` API — see
//! `docs/plans/002-adapter-speakers.md`'s Acceptance checks.
//!
//! The heuristic-variant tests (`QuoteSpeakerDetector::new()`) need no
//! model files. One additional test is gated on `ADAPTER_SPEAKERS_GLINER_DIR`
//! and only runs the NER variant when that's set — see its own doc comment.

use adapter_speakers::QuoteSpeakerDetector;
use app::ports::extraction::SpeakerDetector;
use domain::attribution::{Attribution, ContentHash, DialogueSpan, SpeakerLabel};
use domain::book::{Book, BookSource, Chapter};
use domain::ids::BookId;
use uuid::Uuid;

fn book_from_chapters(bodies: &[&str]) -> Book {
    let chapters = bodies
        .iter()
        .map(|b| Chapter::new(None, (*b).to_owned()).unwrap())
        .collect();
    Book::new(
        BookId::from_uuid(Uuid::nil()),
        "Test Book",
        "Test Author",
        BookSource::Epub,
        chapters,
    )
    .unwrap()
}

fn single_chapter_book(body: &str) -> Book {
    book_from_chapters(&[body])
}

#[tokio::test]
async fn explicit_post_tag_labels_the_quote() {
    let body = "\"Hello,\" said Marius.";
    let book = single_chapter_book(body);

    let detected = QuoteSpeakerDetector::new().detect(&book).await.unwrap();

    assert_eq!(detected.spans.len(), 1);
    assert_eq!(detected.spans[0].label, "Marius");
    assert_eq!(&body[detected.spans[0].range.clone()], "\"Hello,\"");
}

#[tokio::test]
async fn explicit_pre_tag_with_honorific_labels_the_quote() {
    let body = "Mr. Darcy replied, \"Indeed.\"";
    let book = single_chapter_book(body);

    let detected = QuoteSpeakerDetector::new().detect(&book).await.unwrap();

    assert_eq!(detected.spans.len(), 1);
    assert_eq!(detected.spans[0].label, "Mr. Darcy");
    assert_eq!(&body[detected.spans[0].range.clone()], "\"Indeed.\"");
}

#[tokio::test]
async fn two_party_alternation_fills_the_untagged_pair() {
    let p1 = "\"One,\" said Marius.";
    let p2 = "\"Two,\" said Cosette.";
    let p3 = "\"Three?\"";
    let p4 = "\"Four.\"";
    let body = format!("{p1}\n\n{p2}\n\n{p3}\n\n{p4}");
    let book = single_chapter_book(&body);

    let detected = QuoteSpeakerDetector::new().detect(&book).await.unwrap();

    assert_eq!(detected.spans.len(), 4);
    assert_eq!(detected.spans[0].label, "Marius");
    assert_eq!(detected.spans[1].label, "Cosette");
    assert_eq!(detected.spans[2].label, "Marius");
    assert_eq!(detected.spans[3].label, "Cosette");
}

#[tokio::test]
async fn lone_untagged_quote_produces_no_span() {
    let book = single_chapter_book("\"Just this, nothing more.\"");

    let detected = QuoteSpeakerDetector::new().detect(&book).await.unwrap();

    assert!(detected.spans.is_empty());
}

#[tokio::test]
async fn scare_quote_in_narration_produces_no_span() {
    let book = single_chapter_book("He called it a \"fix\" and moved on.");

    let detected = QuoteSpeakerDetector::new().detect(&book).await.unwrap();

    assert!(detected.spans.is_empty());
}

#[tokio::test]
async fn capitalized_pronoun_tag_is_not_resolved() {
    // "He said," reads as a would-be NAME-VERB tag by shape alone (a
    // sentence-initial pronoun is capitalized), but "He" is stoplisted —
    // see `mentions::NON_NAME_WORDS` — so the quote stays unattributed.
    let book = single_chapter_book("He said, \"Fine.\"");

    let detected = QuoteSpeakerDetector::new().detect(&book).await.unwrap();

    assert!(detected.spans.is_empty());
}

#[tokio::test]
async fn multi_paragraph_quote_continuation_labels_both_parts_and_keeps_alternating() {
    // P1 ends with an unclosed quote tagged Marius; P2 re-opens with `"`
    // and closes it (a continuation, not a new speaker); P3 is a bare
    // untagged reply; P4 gives the run its second distinct explicit
    // speaker, Cosette. The continuation (P2) must inherit Marius without
    // itself counting as an alternation turn, so P3 alternates directly
    // off of P1/P2's Marius, landing on Cosette.
    let p1 = "\"Part one,\" said Marius, \"and continuing...";
    let p2 = "\"and so it went.\" Cosette waited quietly.";
    let p3 = "\"Is that so?\"";
    let p4 = "\"Agreed,\" said Cosette.";
    let body = format!("{p1}\n\n{p2}\n\n{p3}\n\n{p4}");
    let book = single_chapter_book(&body);

    let detected = QuoteSpeakerDetector::new().detect(&book).await.unwrap();

    // p1 has two qualified quotes ("Part one," and the unclosed "and
    // continuing..."), p2/p3/p4 have one each: five spans total.
    assert_eq!(detected.spans.len(), 5);
    assert!(
        detected.spans[..3].iter().all(|s| s.label == "Marius"),
        "p1's two spans and p2's continuation span must all be Marius: {:?}",
        detected.spans
    );
    assert_eq!(
        detected.spans[3].label, "Cosette",
        "the untagged reply must alternate off Marius, not get skipped by the continuation"
    );
    assert_eq!(detected.spans[4].label, "Cosette");
}

#[tokio::test]
async fn pronoun_tag_alone_is_not_resolved() {
    let book = single_chapter_book("\"Fine,\" he said.");

    let detected = QuoteSpeakerDetector::new().detect(&book).await.unwrap();

    assert!(detected.spans.is_empty());
}

#[tokio::test]
async fn content_hash_is_stable_and_change_sensitive() {
    let book = single_chapter_book("\"Hello,\" said Marius.");

    let first = QuoteSpeakerDetector::new().detect(&book).await.unwrap();
    let second = QuoteSpeakerDetector::new().detect(&book).await.unwrap();
    assert_eq!(first.content_hash, second.content_hash);
    assert_eq!(first.content_hash.len(), 16);
    assert!(
        first
            .content_hash
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );

    let changed_book = single_chapter_book("\"Hello,\" said Marius!");
    let changed = QuoteSpeakerDetector::new()
        .detect(&changed_book)
        .await
        .unwrap();
    assert_ne!(first.content_hash, changed.content_hash);
}

#[tokio::test]
async fn detected_spans_pass_domain_validation_for_a_multi_byte_utf8_fixture() {
    let chapter_one = "Caf\u{e9} was quiet that morning.\n\n\"Hello,\" said Marius.";
    let chapter_two = "Another day \u{2014} wait, no em dash here, just caf\u{e9} again.\n\n\"Goodbye,\" said Cosette.";
    let book = book_from_chapters(&[chapter_one, chapter_two]);

    let detected = QuoteSpeakerDetector::new().detect(&book).await.unwrap();
    assert_eq!(detected.spans.len(), 2);

    let spans = detected
        .spans
        .into_iter()
        .map(|span| DialogueSpan {
            chapter: span.chapter,
            range: span.range,
            label: SpeakerLabel::parse(&span.label).unwrap(),
        })
        .collect::<Vec<_>>();

    let attribution = Attribution::new(
        book.id(),
        book.chapters(),
        ContentHash::new(detected.content_hash).unwrap(),
        spans,
    );

    assert!(
        attribution.is_ok(),
        "expected detected spans to validate: {attribution:?}"
    );
    assert_eq!(attribution.unwrap().spans().len(), 2);
}

/// NER variant, model-gated: reads `ADAPTER_SPEAKERS_GLINER_DIR` from the
/// environment and skips (printing a note) when it's unset. To actually run
/// it, download `onnx-community/gliner_small-v2.1`'s `tokenizer.json` and
/// `onnx/model.onnx` into `models/gliner_small-v2.1` (see the plan's
/// Acceptance checks for the exact `hf download` invocation), then:
///
/// ```text
/// ADAPTER_SPEAKERS_GLINER_DIR=models/gliner_small-v2.1 cargo test -p adapter-speakers -- --nocapture
/// ```
#[tokio::test]
async fn ner_variant_attributes_the_same_book_as_the_heuristic() {
    let Ok(dir) = std::env::var("ADAPTER_SPEAKERS_GLINER_DIR") else {
        println!(
            "skipping ner_variant_attributes_the_same_book_as_the_heuristic: \
             ADAPTER_SPEAKERS_GLINER_DIR is not set"
        );
        return;
    };

    let detector = QuoteSpeakerDetector::with_ner(&dir)
        .unwrap_or_else(|e| panic!("failed to load GLiNER model from {dir}: {e}"));

    let body = "\"Hello,\" said Marius.";
    let book = single_chapter_book(body);

    let detected = detector.detect(&book).await.unwrap();

    assert_eq!(detected.spans.len(), 1);
    assert_eq!(detected.spans[0].label, "Marius");
    assert_eq!(&body[detected.spans[0].range.clone()], "\"Hello,\"");
}
