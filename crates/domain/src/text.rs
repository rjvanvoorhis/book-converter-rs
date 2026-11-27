//! Canonicalizing "smart" typography into plain ASCII.

use std::collections::BTreeMap;

use crate::markup::{Marks, StyleSpan};

/// Replaces "smart"/typographic punctuation (curly quotes, en/em dashes,
/// the ellipsis character, ...) with its plain-ASCII equivalent, and drops
/// invisible formatting characters (soft hyphen, zero-width space) outright.
/// Every other character passes through unchanged.
///
/// This exists to run once, early, over every extracted chapter — before
/// [`crate::lexicon::Lexicon::apply`] or [`crate::segmentation::segment`]
/// ever see the text — for two concrete reasons:
/// - Pronunciation dict terms are typed with plain punctuation, so a book's
///   original curly apostrophes silently defeat `Lexicon::apply`'s
///   exact-match lookups unless both sides already agree on one canonical
///   form.
/// - TTS engines' tokenizers are typically trained predominantly on plain
///   ASCII punctuation and have historically mishandled the Unicode "smart"
///   variants, producing garbled or dropped speech.
///
/// # Examples
///
/// ```
/// use domain::text::canonicalize;
///
/// assert_eq!(canonicalize("\u{201C}Hello,\u{201D} she said."), "\"Hello,\" she said.");
/// assert_eq!(canonicalize("It\u{2019}s a trap\u{2014}run!"), "It's a trap-run!");
/// assert_eq!(canonicalize("Wait\u{2026} what?"), "Wait... what?");
/// assert_eq!(canonicalize("plain text stays plain"), "plain text stays plain");
/// ```
#[must_use]
pub fn canonicalize(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        push_canonical(&mut out, c);
    }
    out
}

fn push_canonical(out: &mut String, c: char) {
    match c {
        // Double quotation marks (left/right/low-9/high-reversed-9).
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => out.push('"'),
        // Single quotation marks / apostrophe variants.
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => out.push('\''),
        // En dash, em dash.
        '\u{2013}' | '\u{2014}' => out.push('-'),
        // Horizontal ellipsis.
        '\u{2026}' => out.push_str("..."),
        // No-break space.
        '\u{00A0}' => out.push(' '),
        // Soft hyphen, zero-width space: invisible formatting, not
        // speech — drop rather than passing through or substituting.
        '\u{00AD}' | '\u{200B}' => {}
        other => out.push(other),
    }
}

/// [`canonicalize`], carrying `marks` along: every span boundary moves to
/// where its character ended up. A span whose text canonicalizes to
/// nothing (it covered only a soft hyphen, say) is dropped.
///
/// `marks` must fit `raw` ([`Marks::fits`]).
///
/// # Examples
///
/// ```
/// use domain::markup::{Marks, MarkupError, StyleSpan, TextStyle};
/// use domain::text::canonicalize_marked;
///
/// let raw = "\u{201C}Hi\u{201D} there";
/// let marks = Marks::new(vec![StyleSpan { range: 0..8, style: TextStyle::Italic }])?;
/// let (text, marks) = canonicalize_marked(raw, &marks);
/// assert_eq!(text, "\"Hi\" there");
/// assert_eq!(marks.spans(), [StyleSpan { range: 0..4, style: TextStyle::Italic }]);
///
/// // A span over only a soft hyphen disappears.
/// let raw = "a\u{00AD}b";
/// let marks = Marks::new(vec![StyleSpan { range: 1..3, style: TextStyle::Bold }])?;
/// let (text, marks) = canonicalize_marked(raw, &marks);
/// assert_eq!(text, "ab");
/// assert!(marks.is_empty());
/// # Ok::<(), MarkupError>(())
/// ```
#[must_use]
pub fn canonicalize_marked(raw: &str, marks: &Marks) -> (String, Marks) {
    let mut wanted: Vec<usize> = marks
        .spans()
        .iter()
        .flat_map(|s| [s.range.start, s.range.end])
        .collect();
    wanted.sort_unstable();
    wanted.dedup();

    let mut out = String::with_capacity(raw.len());
    let mut moved = BTreeMap::new();
    let mut next = 0;
    for (at, c) in raw.char_indices() {
        while next < wanted.len() && wanted[next] <= at {
            moved.insert(wanted[next], out.len());
            next += 1;
        }
        push_canonical(&mut out, c);
    }
    for &offset in &wanted[next..] {
        moved.insert(offset, out.len());
    }

    let spans = marks
        .spans()
        .iter()
        .filter_map(|s| {
            let range = moved[&s.range.start]..moved[&s.range.end];
            (range.start < range.end).then_some(StyleSpan {
                range,
                style: s.style,
            })
        })
        .collect();
    (out, Marks::from_trusted(spans))
}
