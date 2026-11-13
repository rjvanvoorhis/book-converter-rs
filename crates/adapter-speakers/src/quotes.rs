//! Quote-span extraction: pairing `"` marks within one paragraph at a time,
//! and splitting a chapter body into its paragraphs.
//!
//! Relies on `domain::text::canonicalize` having already normalized every
//! curly quote variant to the plain ASCII `"` before `RunExtractBook`
//! persists a chapter's body — see this crate's root module docs.

/// One quoted span inside a paragraph, byte offsets relative to the
/// paragraph (the caller adds the paragraph's offset within the chapter).
/// `range` includes both quote marks. `unclosed` means the paragraph ended
/// before a closing quote — the fiction convention for a quotation that
/// continues into the next paragraph (which re-opens with its own `"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QuoteSpan {
    pub range: core::ops::Range<usize>,
    pub unclosed: bool,
}

/// Finds every qualifying quoted span in `paragraph`.
///
/// Walks `paragraph.char_indices()`: the first `"` opens a span, the next
/// `"` closes it, and so on alternating; a dangling opener at paragraph end
/// yields a span from the opener to `paragraph.len()` with `unclosed: true`.
///
/// Each span is then qualified: it's kept only if the text strictly between
/// the quote marks contains at least one alphabetic char (`char::is_alphabetic`)
/// — this drops empty quotes and punctuation-only quotes. Single-word scare
/// quotes (`the so-called "fix"`) *do* pass this filter; they're excluded
/// from the final attribution not here but by never getting a label — see
/// `crate::attribute`'s rule that only labeled paragraphs emit spans.
///
/// Since `"` is one byte and ranges come from `char_indices`, every
/// returned range is automatically on a char boundary and non-empty — the
/// exact properties `domain::attribution::Attribution::new` checks.
pub(crate) fn quote_spans(paragraph: &str) -> Vec<QuoteSpan> {
    let positions: Vec<usize> = paragraph
        .char_indices()
        .filter_map(|(i, c)| (c == '"').then_some(i))
        .collect();

    let mut spans = Vec::new();
    let mut i = 0;
    while i < positions.len() {
        let open = positions[i];
        if let Some(&close) = positions.get(i + 1) {
            let interior = &paragraph[open + 1..close];
            if interior.chars().any(char::is_alphabetic) {
                // `close` is a `"` (one byte), so the span's end is the byte
                // right after it; `Range`, not `RangeInclusive`, matches
                // every other byte-range type in this codebase
                // (`domain::attribution::DialogueSpan::range`, ...).
                let end = close + 1;
                spans.push(QuoteSpan {
                    range: open..end,
                    unclosed: false,
                });
            }
            i += 2;
        } else {
            let interior = &paragraph[open + 1..];
            if interior.chars().any(char::is_alphabetic) {
                spans.push(QuoteSpan {
                    range: open..paragraph.len(),
                    unclosed: true,
                });
            }
            i += 1;
        }
    }
    spans
}

/// Splits a chapter body into paragraphs with their byte offsets:
/// `(offset_of_first_byte, paragraph_text)`, skipping blank paragraphs.
///
/// Bodies are paragraph-per-line with blank lines between paragraphs
/// (`adapter-extract` normalizes this), so paragraphs are split on `"\n\n"`.
/// Kept parts are **not** trimmed — a leading/trailing byte trimmed off
/// would shift every quote offset computed relative to the part — so the
/// returned offsets index the original `body` exactly.
pub(crate) fn paragraphs(body: &str) -> Vec<(usize, &str)> {
    let mut result = Vec::new();
    let mut offset = 0;
    for part in body.split("\n\n") {
        if !part.trim().is_empty() {
            result.push((offset, part));
        }
        offset += part.len() + 2;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{paragraphs, quote_spans};

    #[test]
    fn pairs_quotes_in_order() {
        let paragraph = "\"Hello,\" she said, \"it's late.\"";
        let spans = quote_spans(paragraph);
        assert_eq!(spans.len(), 2);
        assert!(!spans[0].unclosed);
        assert_eq!(&paragraph[spans[0].range.clone()], "\"Hello,\"");
        assert!(!spans[1].unclosed);
        assert_eq!(&paragraph[spans[1].range.clone()], "\"it's late.\"");
    }

    #[test]
    fn dangling_opener_is_unclosed_to_paragraph_end() {
        let paragraph = "\"Well,\" he began, \"I suppose...";
        let spans = quote_spans(paragraph);
        assert_eq!(spans.len(), 2);
        assert!(!spans[0].unclosed);
        assert_eq!(&paragraph[spans[0].range.clone()], "\"Well,\"");
        assert!(spans[1].unclosed);
        assert_eq!(spans[1].range.end, paragraph.len());
        assert_eq!(&paragraph[spans[1].range.clone()], "\"I suppose...");
    }

    #[test]
    fn empty_and_punctuation_only_quotes_are_not_qualified() {
        assert_eq!(quote_spans("\"\" she said nothing.").len(), 0);
        assert_eq!(quote_spans("\"...\" she trailed off.").len(), 0);
    }

    #[test]
    fn scare_quotes_still_qualify_but_are_not_excluded_here() {
        // Qualification only checks for an alphabetic char inside; whether
        // this ends up attributed is `attribute::explicit_label`'s problem
        // (no tag here means no label means no emitted span later).
        let paragraph = "He called it a \"fix\" and moved on.";
        let spans = quote_spans(paragraph);
        assert_eq!(spans.len(), 1);
        let open = paragraph.find('"').unwrap();
        let close = paragraph.rfind('"').unwrap();
        let end = close + 1;
        assert_eq!(spans[0].range, open..end);
        assert_eq!(&paragraph[spans[0].range.clone()], "\"fix\"");
    }

    #[test]
    fn paragraphs_track_offsets_across_blank_lines_and_multibyte_chars() {
        let body = "Caf\u{e9} was quiet.\n\n\"Hello,\" she said.\n\n\n\nNarration continues.";
        let paras = paragraphs(body);
        assert_eq!(paras.len(), 3);
        assert_eq!(paras[0], (0, "Caf\u{e9} was quiet."));
        assert_eq!(paras[1].0, "Caf\u{e9} was quiet.".len() + 2);
        assert_eq!(paras[1].1, "\"Hello,\" she said.");
        // The quote inside paragraph 1 is at a byte offset that must land
        // on the same char boundary whether measured from `body` directly
        // or from the paragraph's own offset.
        let quote_at = paras[1].0 + paras[1].1.find('"').unwrap();
        let quote_end = quote_at + 1;
        assert_eq!(&body[quote_at..quote_end], "\"");
        assert_eq!(paras[2].1, "Narration continues.");
    }

    #[test]
    fn blank_paragraphs_are_skipped_but_still_advance_offset() {
        let body = "First.\n\n\n\nThird.";
        let paras = paragraphs(body);
        assert_eq!(paras.len(), 2);
        assert_eq!(paras[0], (0, "First."));
        // "First." (offset 0) then a skipped blank part, each advancing the
        // offset by `part.len() + 2` even though the blank one is dropped.
        let after_first = "First.".len() + 2;
        let after_blank = after_first + 2;
        assert_eq!(paras[1].0, after_blank);
        assert_eq!(paras[1].1, "Third.");
    }
}
