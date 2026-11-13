//! Canonicalizing "smart" typography into plain ASCII.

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
    out
}
