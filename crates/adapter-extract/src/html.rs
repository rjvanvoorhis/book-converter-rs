//! Turning an HTML fragment into plain paragraph text plus formatting spans,
//! shared by the epub and AO3 extractors.
//!
//! Uses `html2text` to strip the markup: a custom decorator writes no markup
//! characters and carries italic, bold, and strikethrough as tags, which
//! become formatting spans.

use app::ports::extraction::BookExtractorError;
use domain::markup::{StyleSpan, TextStyle};
use html2text::render::text_renderer::{TaggedLine, TextDecorator};

/// Large enough that no real chapter paragraph gets wrapped — `html2text`
/// wraps at a column width, but we want each paragraph kept on one logical
/// line (see [`to_marked_text`]), not reflowed for terminal display.
const WRAP_WIDTH: usize = 100_000;

fn err<E: std::error::Error + Send + Sync + 'static>(e: E) -> BookExtractorError {
    BookExtractorError(Box::new(e))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Tag {
    #[default]
    Plain,
    Italic,
    Bold,
    Strike,
}

/// Writes no markup characters at all; formatting is carried as tags.
struct MarkDecorator;

impl TextDecorator for MarkDecorator {
    type Annotation = Tag;

    fn decorate_link_start(&mut self, _: &str) -> (String, Tag) {
        (String::new(), Tag::Plain)
    }
    fn decorate_link_end(&mut self) -> String {
        String::new()
    }
    fn decorate_em_start(&self) -> (String, Tag) {
        (String::new(), Tag::Italic)
    }
    fn decorate_em_end(&self) -> String {
        String::new()
    }
    fn decorate_strong_start(&self) -> (String, Tag) {
        (String::new(), Tag::Bold)
    }
    fn decorate_strong_end(&self) -> String {
        String::new()
    }
    fn decorate_strikeout_start(&self) -> (String, Tag) {
        (String::new(), Tag::Strike)
    }
    fn decorate_strikeout_end(&self) -> String {
        String::new()
    }
    fn decorate_code_start(&self) -> (String, Tag) {
        (String::new(), Tag::Plain)
    }
    fn decorate_code_end(&self) -> String {
        String::new()
    }
    fn decorate_preformat_first(&self) -> Tag {
        Tag::Plain
    }
    fn decorate_preformat_cont(&self) -> Tag {
        Tag::Plain
    }
    /// Images contribute no text. Their alt text is not part of the prose
    /// a narrator reads, and retail epubs often fill it with a placeholder
    /// (one publisher writes `alt="Images"` on every decorative image).
    fn decorate_image(&mut self, _src: &str, _title: &str) -> (String, Tag) {
        (String::new(), Tag::Plain)
    }
    fn header_prefix(&self, _: usize) -> String {
        String::new()
    }
    fn quote_prefix(&self) -> String {
        String::new()
    }
    fn unordered_item_prefix(&self) -> String {
        String::new()
    }
    fn ordered_item_prefix(&self, i: i64) -> String {
        format!("{i}. ")
    }
    fn make_subblock_decorator(&self) -> Self {
        Self
    }
    fn decorate_superscript_start(&self) -> (String, Tag) {
        (String::new(), Tag::Plain)
    }
    fn decorate_superscript_end(&self) -> String {
        String::new()
    }
    fn finalise(&mut self, _links: Vec<String>) -> Vec<TaggedLine<Tag>> {
        Vec::new()
    }
}

/// Which of the three styles (italic, bold, strikethrough) a character has.
type Flags = [bool; 3];

const STYLES: [TextStyle; 3] = [TextStyle::Italic, TextStyle::Bold, TextStyle::Strikethrough];

fn flags_of(tags: &[Tag]) -> Flags {
    [
        tags.contains(&Tag::Italic),
        tags.contains(&Tag::Bold),
        tags.contains(&Tag::Strike),
    ]
}

/// Converts one chapter's raw XHTML into clean body text plus formatting
/// spans: the decorator writes no markup characters, and each line's tags
/// say which stretches are italic, bold, or struck through. Lines are then
/// grouped into paragraphs (a blank line ends one) and whitespace is
/// collapsed — the shape `domain::segmentation::segment` expects (it splits
/// paragraphs on `"\n\n"` and never re-wraps within one). `WRAP_WIDTH`
/// already makes wrapping rare, but this normalization doesn't depend on
/// that being perfect.
///
/// Spans are byte ranges into the returned text, sorted by start.
pub(crate) fn to_marked_text(xhtml: &str) -> Result<(String, Vec<StyleSpan>), BookExtractorError> {
    let lines = html2text::config::with_decorator(MarkDecorator)
        .lines_from_read(xhtml.as_bytes(), WRAP_WIDTH)
        .map_err(err)?;

    // Paragraphs of (char, flags), lines within one joined by a space.
    let mut paragraphs: Vec<Vec<(char, Flags)>> = Vec::new();
    let mut current: Vec<(char, Flags)> = Vec::new();
    for line in &lines {
        let mut chars: Vec<(char, Flags)> = Vec::new();
        for tagged in line.tagged_strings() {
            let flags = flags_of(&tagged.tag);
            chars.extend(tagged.s.chars().map(|c| (c, flags)));
        }
        if chars.iter().all(|(c, _)| c.is_whitespace()) {
            if !current.is_empty() {
                paragraphs.push(std::mem::take(&mut current));
            }
        } else {
            if !current.is_empty() {
                // Neutral flags: `collapse` gives a joining space only the
                // styles both neighbours share, so a run of italics that
                // wraps or crosses a `<br>` stays one span.
                current.push((' ', [true; 3]));
            }
            current.extend(chars);
        }
    }
    if !current.is_empty() {
        paragraphs.push(current);
    }

    let mut text = String::new();
    let mut spans = Vec::new();
    let mut wrote_any = false;
    for paragraph in &paragraphs {
        let collapsed = collapse(paragraph);
        if collapsed.is_empty() {
            continue;
        }
        if wrote_any {
            text.push_str("\n\n");
        }
        wrote_any = true;

        let mut open: [Option<usize>; 3] = [None; 3];
        for (c, flags) in &collapsed {
            for (slot, &on) in flags.iter().enumerate() {
                match (on, open[slot]) {
                    (true, None) => open[slot] = Some(text.len()),
                    (false, Some(start)) => {
                        spans.push(StyleSpan {
                            range: start..text.len(),
                            style: STYLES[slot],
                        });
                        open[slot] = None;
                    }
                    _ => {}
                }
            }
            text.push(*c);
        }
        for (slot, start) in open.iter().enumerate() {
            if let Some(start) = *start {
                spans.push(StyleSpan {
                    range: start..text.len(),
                    style: STYLES[slot],
                });
            }
        }
    }
    spans.sort_by_key(|span| (span.range.start, span.style));
    Ok((text, spans))
}

/// Drops leading and trailing whitespace and turns each inner run into one
/// space, whose flags are those both neighbours share.
fn collapse(chars: &[(char, Flags)]) -> Vec<(char, Flags)> {
    let mut out: Vec<(char, Flags)> = Vec::with_capacity(chars.len());
    let mut pending: Option<Flags> = None;
    for &(c, flags) in chars {
        if c.is_whitespace() {
            pending = Some(pending.map_or(flags, |p| and(p, flags)));
        } else {
            if let Some(p) = pending.take()
                && let Some(&(_, before)) = out.last()
            {
                out.push((' ', and(and(p, before), flags)));
            }
            out.push((c, flags));
        }
    }
    out
}

const fn and(a: Flags, b: Flags) -> Flags {
    [a[0] && b[0], a[1] && b[1], a[2] && b[2]]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covered<'a>(text: &'a str, spans: &[StyleSpan], style: TextStyle) -> Vec<&'a str> {
        spans
            .iter()
            .filter(|s| s.style == style)
            .map(|s| &text[s.range.clone()])
            .collect()
    }

    #[test]
    fn emphasis_spans_exclude_surrounding_spaces() {
        let (text, spans) =
            to_marked_text("<p>their bodies <em> disintegrated, </em> turning</p>").unwrap();
        assert_eq!(text, "their bodies disintegrated, turning");
        assert_eq!(
            covered(&text, &spans, TextStyle::Italic),
            vec!["disintegrated,"]
        );
    }

    #[test]
    fn nested_bold_and_italic() {
        let (text, spans) = to_marked_text("<p><strong>Bold <em>both</em></strong></p>").unwrap();
        assert_eq!(text, "Bold both");
        assert_eq!(covered(&text, &spans, TextStyle::Bold), vec!["Bold both"]);
        assert_eq!(covered(&text, &spans, TextStyle::Italic), vec!["both"]);
    }

    #[test]
    fn structure_writes_no_markup_characters() {
        let (text, spans) = to_marked_text(
            r#"<h2>Heading</h2><ul><li>item</li></ul><p>See <a href="http://x">this</a>.</p>"#,
        )
        .unwrap();
        assert_eq!(text, "Heading\n\nitem\n\nSee this.");
        for bad in ["#", "*", "[", "]", "http"] {
            assert!(!text.contains(bad), "{bad} in {text:?}");
        }
        assert!(spans.is_empty());
    }

    #[test]
    fn images_contribute_no_text() {
        let (text, _) = to_marked_text(
            r#"<figure><img alt="Images" src="a.jpg"/><figcaption/></figure><p>Take a <img alt="logo" src="b.jpg"/> look.</p>"#,
        )
        .unwrap();
        assert_eq!(text, "Take a look.");
    }

    #[test]
    fn emphasis_across_a_line_break_stays_one_span() {
        let (text, spans) = to_marked_text("<p>plain <em>one<br>two</em> end</p>").unwrap();
        assert_eq!(text, "plain one two end");
        assert_eq!(covered(&text, &spans, TextStyle::Italic), vec!["one two"]);
    }

    #[test]
    fn spans_are_byte_ranges() {
        let (text, spans) = to_marked_text("<p>caf\u{e9} <em>au</em> lait</p>").unwrap();
        assert_eq!(text, "caf\u{e9} au lait");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].range, 6..8);
        assert_eq!(&text[spans[0].range.clone()], "au");
    }
}
