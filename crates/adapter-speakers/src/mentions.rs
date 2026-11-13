//! Person-mention finding within a narration gap: either a capitalization
//! heuristic (model-free, used when no NER model is configured) or
//! `GLiNER` zero-shot NER (ONNX, CPU), asking for `"person"` entities.
//!
//! This module only finds *candidate* mentions and where they sit in a gap
//! of text; whether a mention becomes an attribution tag (i.e. whether it
//! sits next to a speech verb) is `crate::attribute`'s job, not this one.

use std::ops::Range;
use std::path::Path;

use gliner::model::GLiNER;
use gliner::model::input::text::TextInput;
use gliner::model::params::Parameters;
use gliner::model::pipeline::span::SpanMode;

/// Honorifics that may prefix a name in a mention, verbatim (including a
/// trailing dot where the title has one — checked before and after
/// punctuation-stripping, so `Mr.` only matches its unstripped form).
const HONORIFICS: &[&str] = &[
    "Mr.",
    "Mrs.",
    "Ms.",
    "Miss",
    "Dr.",
    "Sir",
    "Lady",
    "Lord",
    "Professor",
    "Captain",
    "Aunt",
    "Uncle",
];

/// Maximum number of consecutive Name tokens a heuristic mention's name
/// phrase may consist of (after an optional honorific).
const MAX_NAME_TOKENS: usize = 3;

/// Words that pass a Name token's shape check (capitalized, alphabetic)
/// but are never names: capitalized pronouns and common sentence-opener
/// function words. Case-sensitive, matched on the stripped token.
///
/// Without this, the heuristic tagged `He said, "…"` with the label `He`
/// and `But Marius said` with `But Marius` (both found during
/// verification). Deliberately NOT stoplisted: auxiliary-shaped real names
/// (`Will`, `May`, `Grace`, `Rose`) — favoring recall of real names over
/// the rare false positive, since mid-sentence auxiliaries are lowercase
/// anyway.
const NON_NAME_WORDS: &[&str] = &[
    "He", "She", "It", "I", "We", "They", "You", "Him", "Her", "His", "Hers", "Its", "Their",
    "Theirs", "Them", "Us", "Me", "My", "Your", "Our", "Who", "Whom", "Whose", "The", "A", "An",
    "And", "But", "Or", "Nor", "So", "Yet", "If", "As", "At", "By", "In", "On", "Of", "To", "Then",
    "There", "This", "That", "These", "Those", "When", "While", "Where", "Why", "How", "What",
    "Which", "Not", "Now", "Well", "Yes", "No", "Oh", "Ah", "All", "Some", "Any", "Each", "Every",
    "Both", "Once", "Again", "Here", "Never", "Always", "Soon", "Perhaps", "Maybe", "Suddenly",
    "Finally", "Instead", "However", "Although", "Though", "Because", "Since", "Until", "Before",
    "After", "Still", "Just", "Even", "Only",
];

/// A person mention found in a narration gap: byte range within the gap
/// text, plus the mention text as the label to emit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mention {
    pub range: Range<usize>,
    pub text: String,
}

/// Failures from mention finding: loading or running the `GLiNER` model.
#[derive(Debug, thiserror::Error)]
pub(crate) enum DetectError {
    #[error("failed to load GLiNER model: {0}")]
    ModelLoad(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("GLiNER inference failed: {0}")]
    Inference(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// Finds person mentions in narration gaps — a capitalization heuristic
/// used when no NER model is configured, or `GLiNER` zero-shot NER.
pub(crate) enum MentionFinder {
    /// Capitalization heuristic — used when no NER model is configured.
    Heuristic,
    /// `GLiNER` zero-shot NER, label `"person"`. Boxed: `NerMentions` holds
    /// a loaded ONNX model and dwarfs the empty `Heuristic` variant.
    Ner(Box<NerMentions>),
}

impl MentionFinder {
    /// Finds every gap's person mentions, one `Vec<Mention>` per input gap
    /// (index-aligned with `gaps`). One call per chapter, with all of that
    /// chapter's gaps batched together — NER inference is per-batch.
    pub(crate) fn find(&self, gaps: &[&str]) -> Result<Vec<Vec<Mention>>, DetectError> {
        match self {
            Self::Heuristic => Ok(gaps.iter().map(|gap| heuristic_mentions(gap)).collect()),
            Self::Ner(ner) => ner.find(gaps),
        }
    }
}

/// GLiNER-backed mention finder (span mode, zero-shot, label `"person"`).
pub(crate) struct NerMentions {
    model: GLiNER<SpanMode>,
}

impl NerMentions {
    /// Loads `<dir>/tokenizer.json` + `<dir>/onnx/model.onnx` (the HF
    /// `onnx-community/gliner_small-v2.1` layout).
    pub(crate) fn load(dir: &Path) -> Result<Self, DetectError> {
        let tokenizer_path = dir.join("tokenizer.json");
        let model_path = dir.join("onnx").join("model.onnx");
        // `RuntimeParameters` (ort session options: thread count, execution
        // providers) is defined by `orp`, a transitive dependency of
        // `gline-rs` that this crate deliberately does not add as a direct
        // one (not in the plan's authorized dependency edges) — so its
        // default is reached via the `Default` trait instead of naming the
        // type, which `clippy::default_trait_access` would otherwise flag.
        #[allow(clippy::default_trait_access)]
        let runtime_params = Default::default();
        let model = GLiNER::<SpanMode>::new(
            Parameters::default(),
            runtime_params,
            tokenizer_path,
            model_path,
        )
        .map_err(DetectError::ModelLoad)?;
        Ok(Self { model })
    }

    /// Runs one batched `GLiNER` inference call over every gap, mapping each
    /// returned entity back to its gap by the entity's sequence index.
    fn find(&self, gaps: &[&str]) -> Result<Vec<Vec<Mention>>, DetectError> {
        let mut results: Vec<Vec<Mention>> = vec![Vec::new(); gaps.len()];
        if gaps.is_empty() {
            return Ok(results);
        }

        let input = TextInput::from_str(gaps, &["person"]).map_err(DetectError::Inference)?;
        let output = self
            .model
            .inference(input)
            .map_err(DetectError::Inference)?;

        for spans in output.spans {
            for span in spans {
                let Some(bucket) = results.get_mut(span.sequence()) else {
                    continue;
                };
                let gap = gaps[span.sequence()];
                let (start, end) = span.offsets();
                let range = entity_range(gap, start, end, span.text());
                if let Some(range) = range {
                    bucket.push(Mention {
                        range,
                        text: span.text().to_owned(),
                    });
                }
            }
        }
        Ok(results)
    }
}

/// Resolves one `GLiNER` entity's byte range within `gap`: the offsets the
/// output exposes if they land on valid char boundaries within `gap`,
/// otherwise a fallback search for the entity's own text (gaps are short,
/// so a first match is fine); `None` if neither works.
fn entity_range(gap: &str, start: usize, end: usize, text: &str) -> Option<Range<usize>> {
    if start < end && end <= gap.len() && gap.is_char_boundary(start) && gap.is_char_boundary(end) {
        Some(start..end)
    } else {
        gap.find(text).map(|pos| pos..pos + text.len())
    }
}

/// One whitespace-delimited token: its byte range within the text it was
/// tokenized from, its raw form, and its punctuation-stripped form (used
/// for classification only — `range`/`raw` always index the untouched
/// original text).
pub(crate) struct Token<'a> {
    pub range: Range<usize>,
    pub raw: &'a str,
    pub stripped: &'a str,
}

/// Splits `text` on whitespace, tracking each token's byte range within
/// `text` — unlike `str::split_whitespace`, which discards that
/// information.
pub(crate) fn tokenize(text: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    let mut cursor = 0;

    for (i, c) in text.char_indices() {
        cursor = i + c.len_utf8();
        if c.is_whitespace() {
            if let Some(s) = start.take() {
                tokens.push(make_token(text, s..i));
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        tokens.push(make_token(text, s..cursor));
    }
    tokens
}

fn make_token(text: &str, range: Range<usize>) -> Token<'_> {
    let raw = &text[range.clone()];
    Token {
        range,
        raw,
        stripped: strip_token(raw),
    }
}

/// Strips leading/trailing non-alphanumeric characters from `token`.
fn strip_token(token: &str) -> &str {
    token.trim_matches(|c: char| !c.is_alphanumeric())
}

/// A *Name token*: its first char is uppercase-alphabetic, every remaining
/// char is alphabetic, `'`, or `-`, and it isn't in [`NON_NAME_WORDS`]
/// (which excludes capitalized pronouns and sentence-opener function words
/// the shape check alone would otherwise pass).
fn is_name_token(stripped: &str) -> bool {
    let shape_matches = {
        let mut chars = stripped.chars();
        match chars.next() {
            Some(first) if first.is_alphabetic() && first.is_uppercase() => {
                chars.all(|c| c.is_alphabetic() || c == '\'' || c == '-')
            }
            _ => false,
        }
    };
    shape_matches && !NON_NAME_WORDS.contains(&stripped)
}

/// Returns the canonical [`HONORIFICS`] entry `raw`/`stripped` matches, if
/// any.
fn match_honorific(raw: &str, stripped: &str) -> Option<&'static str> {
    HONORIFICS
        .iter()
        .copied()
        .find(|&h| h == raw || h == stripped)
}

/// Tries to match a name phrase — an optional honorific, then 1 to
/// [`MAX_NAME_TOKENS`] consecutive Name tokens — starting at `tokens[start]`.
/// Returns the number of tokens consumed and the label text (honorific kept
/// verbatim, name tokens punctuation-stripped, joined with single spaces).
fn match_name_phrase(tokens: &[Token<'_>], start: usize) -> Option<(usize, String)> {
    let mut idx = start;
    let mut parts: Vec<String> = Vec::new();

    if let Some(tok) = tokens.get(idx)
        && let Some(honorific) = match_honorific(tok.raw, tok.stripped)
    {
        parts.push(honorific.to_owned());
        idx += 1;
    }

    let mut consumed_names = 0;
    while consumed_names < MAX_NAME_TOKENS
        && let Some(tok) = tokens.get(idx)
        && is_name_token(tok.stripped)
    {
        parts.push(tok.stripped.to_owned());
        idx += 1;
        consumed_names += 1;
    }

    if consumed_names == 0 {
        return None;
    }

    Some((idx - start, parts.join(" ")))
}

/// Capitalization-heuristic mention finder: scans `gap` left to right,
/// non-overlapping, for an optional honorific followed by 1–3 Name tokens,
/// or 1–3 Name tokens alone.
fn heuristic_mentions(gap: &str) -> Vec<Mention> {
    let tokens = tokenize(gap);
    let mut mentions = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if let Some((consumed, text)) = match_name_phrase(&tokens, i) {
            let range = tokens[i].range.start..tokens[i + consumed - 1].range.end;
            mentions.push(Mention { range, text });
            i += consumed;
        } else {
            i += 1;
        }
    }
    mentions
}

#[cfg(test)]
mod tests {
    use super::{Mention, heuristic_mentions, tokenize};

    #[test]
    fn tokenize_tracks_byte_ranges() {
        let text = "said Marius.";
        let tokens = tokenize(text);
        assert_eq!(tokens.len(), 2);
        assert_eq!(&text[tokens[0].range.clone()], "said");
        assert_eq!(&text[tokens[1].range.clone()], "Marius.");
        assert_eq!(tokens[1].stripped, "Marius");
    }

    #[test]
    fn heuristic_finds_plain_name() {
        let mentions = heuristic_mentions(" said Marius.");
        assert_eq!(
            mentions,
            vec![Mention {
                range: 6..13,
                text: "Marius".to_owned()
            }]
        );
    }

    #[test]
    fn heuristic_finds_honorific_plus_name() {
        let gap = "Mr. Darcy replied, ";
        let mentions = heuristic_mentions(gap);
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].text, "Mr. Darcy");
        assert_eq!(&gap[mentions[0].range.clone()], "Mr. Darcy");
    }

    #[test]
    fn heuristic_does_not_match_lowercase_pronouns() {
        assert!(heuristic_mentions("he said").is_empty());
        assert!(heuristic_mentions("she asked").is_empty());
    }

    #[test]
    fn heuristic_does_not_match_capitalized_pronouns() {
        // "He" passes the shape check (capitalized, alphabetic) but is
        // stoplisted via NON_NAME_WORDS — this is the sentence-initial
        // pronoun false positive the stoplist exists to fix.
        assert!(heuristic_mentions("He said").is_empty());
    }

    #[test]
    fn heuristic_skips_a_stoplisted_sentence_opener_and_matches_the_name() {
        let mentions = heuristic_mentions("But Marius said");
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].text, "Marius");
    }

    #[test]
    fn heuristic_caps_name_phrase_at_three_tokens() {
        // A name phrase is capped at 3 Name tokens (MAX_NAME_TOKENS), so a
        // 4-word capitalized run splits into two mentions rather than one —
        // there's no lookahead to realize the run continues.
        let gap = "Anne Marie Louise Dubois said";
        let mentions = heuristic_mentions(gap);
        assert_eq!(mentions.len(), 2);
        assert_eq!(mentions[0].text, "Anne Marie Louise");
        assert_eq!(mentions[1].text, "Dubois");
    }
}
