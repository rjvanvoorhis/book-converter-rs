//! `QuoteSpeakerDetector`: a classical quote-attribution sieve — quote
//! pairing, speech-verb tags, and two-party alternation — with person
//! mentions found by `GLiNER` zero-shot NER (ONNX, CPU) when a model is
//! configured, or a capitalization heuristic otherwise.
//!
//! The pipeline, per paragraph: pair `"` marks into quote spans
//! ([`quotes::quote_spans`]); find narration gaps adjacent to each quote and
//! batch every chapter's gaps through one [`mentions::MentionFinder::find`]
//! call (NER inference is per-batch, not per-gap); look for an explicit
//! attribution tag — a speech verb adjacent to a person mention, in either
//! order (`said NAME` / `NAME said`) — against a fixed speech-verb lexicon
//! ([`attribute::build_para_records`]); assign one speaker per paragraph
//! (standard typography); and, within an unbroken run of dialogue
//! paragraphs where a tag never reached exactly two distinct speakers, fill
//! the rest in by two-party conversational alternation
//! ([`attribute::resolve_labels`]).
//!
//! What it deliberately does **not** do: no pronoun resolution (`"Fine," he
//! said.` stays unattributed — the heuristic mention finder never yields
//! pronouns (a `NON_NAME_WORDS` stoplist excludes capitalized pronouns and
//! sentence-opener function words the shape check would otherwise pass),
//! and `GLiNER` tags persons, not pronouns), no coreference, no
//! single-quote dialogue dialect, and no cloud LLM or GPU-dependent model —
//! the user explicitly ruled those out; CPU-only ML (`GLiNER` over ONNX
//! Runtime) is the one concession beyond hand-rolled heuristics, because no
//! Rust crate performs quote attribution itself (it's research-grade NLP).
//! Spans cover the quote only (marks included) — attribution tags and
//! action beats stay narrator, so per-character casting never makes a
//! character speak their own "he said" tag.
//!
//! Relies on `RunExtractBook` having already run
//! [`domain::text::canonicalize`] over every chapter body: this detector
//! treats `"` as the **only** dialogue delimiter, which is only safe
//! because canonicalization already folded every curly-quote variant down
//! to it.

mod attribute;
mod mentions;
mod quotes;

use std::path::Path;
use std::sync::Arc;

use app::ports::extraction::{
    DetectedAttribution, DetectedSpan, SpeakerDetector, SpeakerDetectorError,
};
use attribute::{GapEntry, ParaRecord};
use domain::{book::Book, ids::ChapterIdx};
use mentions::{DetectError, MentionFinder, NerMentions};
use quotes::QuoteSpan;

/// Quote-attribution [`SpeakerDetector`]: a classical sieve over quote
/// pairing, speech-verb tags, and two-party alternation, with person
/// mentions found by `GLiNER` zero-shot NER (ONNX, CPU) when a model is
/// configured, or a capitalization heuristic otherwise. See the module docs
/// for the exact pipeline.
///
/// # Examples
///
/// ```
/// use adapter_speakers::QuoteSpeakerDetector;
/// use app::ports::extraction::SpeakerDetector;
/// use domain::book::{Book, BookSource, Chapter};
/// use domain::ids::BookId;
/// use uuid::Uuid;
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let chapters = vec![Chapter::new(None, "\"Hello,\" said Marius.".to_owned())?];
/// let book = Book::new(
///     BookId::from_uuid(Uuid::nil()),
///     "Title",
///     "Author",
///     BookSource::Epub,
///     chapters,
/// )?;
///
/// let detected = QuoteSpeakerDetector::new().detect(&book).await?;
/// assert_eq!(detected.spans.len(), 1);
/// assert_eq!(detected.spans[0].label, "Marius");
/// assert_eq!(
///     &book.chapters()[0].body()[detected.spans[0].range.clone()],
///     "\"Hello,\""
/// );
/// # Ok(())
/// # }
/// ```
pub struct QuoteSpeakerDetector {
    finder: Arc<MentionFinder>,
}

impl QuoteSpeakerDetector {
    /// Heuristic mentions only — no model files needed.
    #[must_use]
    pub fn new() -> Self {
        Self {
            finder: Arc::new(MentionFinder::Heuristic),
        }
    }

    /// GLiNER-backed mentions; loads `<dir>/tokenizer.json` and
    /// `<dir>/onnx/model.onnx` (the HF `onnx-community/gliner_small-v2.1`
    /// layout).
    ///
    /// # Errors
    /// [`SpeakerDetectorError`] if the model files are missing or fail to
    /// load.
    pub fn with_ner(model_dir: impl AsRef<Path>) -> Result<Self, SpeakerDetectorError> {
        let ner = NerMentions::load(model_dir.as_ref()).map_err(to_port_error)?;
        Ok(Self {
            finder: Arc::new(MentionFinder::Ner(Box::new(ner))),
        })
    }
}

impl Default for QuoteSpeakerDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl SpeakerDetector for QuoteSpeakerDetector {
    async fn detect(&self, book: &Book) -> Result<DetectedAttribution, SpeakerDetectorError> {
        // CPU-heavy (NER inference can be minutes for a novel): run the
        // whole scan on the blocking pool. The detector's innards are
        // `Arc`-held (not `&self` itself) so the closure can be `'static`;
        // `Book` is cheap enough to clone (see `domain::book::Book`'s own
        // derive) that cloning it in is simpler than restructuring `detect`
        // to pre-extract owned inputs.
        let finder = Arc::clone(&self.finder);
        let book = book.clone();
        match tokio::task::spawn_blocking(move || detect_sync(&book, &finder)).await {
            Ok(result) => result,
            Err(join_err) => Err(SpeakerDetectorError(Box::new(join_err))),
        }
    }
}

/// Maps this crate's internal [`DetectError`] to the port's opaque error.
fn to_port_error(err: DetectError) -> SpeakerDetectorError {
    SpeakerDetectorError(Box::new(err))
}

/// Builds one chapter body's [`ParaRecord`]s: splits it into paragraphs,
/// pairs quotes, batches every gap in the chapter through one
/// [`MentionFinder::find`] call, then resolves each paragraph's explicit
/// tag from the results.
fn chapter_records(body: &str, finder: &MentionFinder) -> Result<Vec<ParaRecord>, DetectError> {
    let paragraphs = quotes::paragraphs(body);
    let spans_per_para: Vec<Vec<QuoteSpan>> = paragraphs
        .iter()
        .map(|(_, text)| quotes::quote_spans(text))
        .collect();

    let gap_entries: Vec<GapEntry<'_>> =
        attribute::collect_gap_entries(&paragraphs, &spans_per_para);
    let gap_texts: Vec<&str> = gap_entries.iter().map(|entry| entry.text).collect();
    let mention_results = finder.find(&gap_texts)?;

    Ok(attribute::build_para_records(
        paragraphs,
        spans_per_para,
        &gap_entries,
        &mention_results,
    ))
}

/// The pure-given-mentions detection pipeline: per chapter, build paragraph
/// records, resolve each paragraph's speaker, and emit one [`DetectedSpan`]
/// per qualified quote in a labeled paragraph.
fn detect_sync(
    book: &Book,
    finder: &MentionFinder,
) -> Result<DetectedAttribution, SpeakerDetectorError> {
    let mut spans = Vec::new();

    for (idx, chapter) in book.chapters().iter().enumerate() {
        // A book cannot realistically have 2^32 chapters; documented
        // invariant, so a chapter index that doesn't fit in `u32` is
        // skipped rather than panicking.
        let Ok(raw_idx) = u32::try_from(idx) else {
            continue;
        };
        let chapter_idx = ChapterIdx::new(raw_idx);

        let records = chapter_records(chapter.body(), finder).map_err(to_port_error)?;
        let labels = attribute::resolve_labels(&records);

        for (record, label) in records.iter().zip(labels) {
            let Some(label) = label else { continue };
            for span in &record.spans {
                spans.push(DetectedSpan {
                    chapter: chapter_idx,
                    range: record.offset + span.range.start..record.offset + span.range.end,
                    label: label.clone(),
                });
            }
        }
    }

    Ok(DetectedAttribution {
        content_hash: content_hash(book),
        spans,
    })
}

/// FNV-1a (64-bit) over every chapter body in order, with a `0xFF`
/// separator byte between chapters (`0xFF` never occurs in valid UTF-8, so
/// a chapter-boundary shift always changes the hash even if the
/// concatenated bytes would otherwise coincide).
fn content_hash(book: &Book) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;

    for (i, chapter) in book.chapters().iter().enumerate() {
        if i > 0 {
            hash = fnv1a_byte(hash, 0xFF);
        }
        for &byte in chapter.body().as_bytes() {
            hash = fnv1a_byte(hash, byte);
        }
    }

    format!("{hash:016x}")
}

fn fnv1a_byte(hash: u64, byte: u8) -> u64 {
    let hash = hash ^ u64::from(byte);
    hash.wrapping_mul(0x0000_0100_0000_01b3)
}

#[cfg(test)]
mod tests {
    use domain::book::{Book, BookSource, Chapter};
    use domain::ids::BookId;
    use uuid::Uuid;

    use super::content_hash;

    fn book_with(bodies: &[&str]) -> Book {
        let chapters = bodies
            .iter()
            .map(|b| Chapter::new(None, (*b).to_owned()).unwrap())
            .collect();
        Book::new(
            BookId::from_uuid(Uuid::nil()),
            "Title",
            "Author",
            BookSource::Epub,
            chapters,
        )
        .unwrap()
    }

    #[test]
    fn hash_is_sixteen_lowercase_hex_chars() {
        let hash = content_hash(&book_with(&["Some text."]));
        assert_eq!(hash.len(), 16);
        assert!(
            hash.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
    }

    #[test]
    fn hash_is_stable_and_sensitive_to_content() {
        let a = content_hash(&book_with(&["Chapter one.", "Chapter two."]));
        let b = content_hash(&book_with(&["Chapter one.", "Chapter two."]));
        assert_eq!(a, b);

        let c = content_hash(&book_with(&["Chapter one.", "Chapter TWO."]));
        assert_ne!(a, c);
    }

    #[test]
    fn hash_is_sensitive_to_chapter_boundaries() {
        // Shifting where one chapter ends and the next begins must change
        // the hash even though the concatenated bytes are related.
        let a = content_hash(&book_with(&["AB", "CD"]));
        let b = content_hash(&book_with(&["ABC", "D"]));
        assert_ne!(a, b);
    }
}
