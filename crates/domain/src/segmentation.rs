//! Splitting a book's chapters into not-yet-rendered segments.

use crate::{
    attribution::{Attribution, SpeakerLabel},
    book::Book,
    ids::ChapterIdx,
    markup::{Marks, StyleSpan},
};

/// A soft target for segment length, in characters.
///
/// This is an aim for roughly equal batching/auditing units, not a hard
/// cap: a TTS engine accepts text of arbitrary length, so nothing requires
/// segments to stay under any particular size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentLimits {
    /// The target segment length, in characters.
    pub target_chars: usize,
}

/// One not-yet-rendered segment: a chapter, a speaker, and its text.
///
/// `speaker` is the *raw* label from an [`Attribution`] — not yet resolved
/// to a [`crate::ids::SpeakerId`], since that resolution happens later, at
/// plan time (see `plan_generation`'s label resolution), using a roster of
/// known speakers that [`segment`] doesn't have access to. A segment's
/// position in the `Vec` [`segment`] returns is its eventual position, the
/// same "id = position" rule [`crate::transcript::Segment`] uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentDraft {
    /// Which chapter this segment is from.
    pub chapter: ChapterIdx,
    /// Who speaks it — `None` for the narrator, `Some` for a raw,
    /// unresolved speaker label.
    pub speaker: Option<SpeakerLabel>,
    /// The segment's text.
    pub text: String,
    /// Formatting spans, as byte ranges into `text`.
    pub marks: Marks,
}

/// Splits `book`'s chapters into [`SegmentDraft`]s, using `attribution` to
/// find speaker changes and `limits` to size the result.
///
/// The only hard boundary is a speaker change: text outside any dialogue
/// span (the narrator) and each dialogue span always start a new segment.
/// Within one speaker's stretch of text, whole paragraphs (separated by a
/// blank line) are packed together greedily toward `limits.target_chars`,
/// without ever splitting a paragraph — a paragraph that alone exceeds the
/// target just becomes its own, larger-than-target segment.
///
/// # Examples
///
/// ```
/// use domain::attribution::{Attribution, ContentHash, DialogueSpan, SpeakerLabel};
/// use domain::book::{Book, BookSource, Chapter};
/// use domain::ids::{BookId, ChapterIdx};
/// use domain::markup::{Marks, StyleSpan, TextStyle};
/// use domain::segmentation::{segment, SegmentLimits};
/// use uuid::Uuid;
///
/// let dialogue = "Hello there.";
/// let body = format!("Intro one.\n\nIntro two.\n\n{dialogue}\n\nThen she left.");
/// let start = body.find(dialogue).unwrap();
///
/// let two = body.find("two").unwrap();
/// let marks = Marks::new(vec![
///     StyleSpan { range: two..two + 3, style: TextStyle::Italic },
///     StyleSpan { range: start..start + dialogue.len(), style: TextStyle::Italic },
/// ])
/// .unwrap();
/// let chapters = vec![Chapter::with_marks(None, body, marks).unwrap()];
/// let book = Book::new(
///     BookId::from_uuid(Uuid::nil()),
///     "Title",
///     "Author",
///     BookSource::Epub,
///     chapters.clone(),
/// )
/// .unwrap();
///
/// let spans = vec![DialogueSpan {
///     chapter: ChapterIdx::new(0),
///     range: start..start + dialogue.len(),
///     label: SpeakerLabel::parse("SHE").unwrap(),
/// }];
/// let attribution = Attribution::new(
///     book.id(),
///     &chapters,
///     ContentHash::new("hash-v1").unwrap(),
///     spans,
/// )
/// .unwrap();
///
/// // A generous target merges the two intro paragraphs into one segment;
/// // the dialogue still forces its own segment on either side.
/// let generous = segment(&book, &attribution, SegmentLimits { target_chars: 100 });
/// assert_eq!(generous.len(), 3);
/// assert_eq!(generous[0].speaker, None);
/// assert_eq!(generous[0].text, "Intro one.\n\nIntro two.");
/// assert_eq!(generous[1].speaker.as_ref().map(SpeakerLabel::as_str), Some("SHE"));
/// assert_eq!(generous[1].text, dialogue);
/// assert_eq!(generous[2].speaker, None);
/// assert_eq!(generous[2].text, "Then she left.");
///
/// // Marks follow the text into the draft that now holds it.
/// let at = "Intro one.\n\nIntro ".len();
/// assert_eq!(
///     generous[0].marks.spans(),
///     [StyleSpan { range: at..at + 3, style: TextStyle::Italic }]
/// );
/// assert_eq!(
///     generous[1].marks.spans(),
///     [StyleSpan { range: 0..dialogue.len(), style: TextStyle::Italic }]
/// );
/// assert!(generous[2].marks.is_empty());
///
/// // A tight target keeps every paragraph separate instead.
/// let tight = segment(&book, &attribution, SegmentLimits { target_chars: 5 });
/// assert_eq!(tight.len(), 4);
/// assert_eq!(tight[0].text, "Intro one.");
/// assert_eq!(tight[1].text, "Intro two.");
/// assert_eq!(tight[2].speaker.as_ref().map(SpeakerLabel::as_str), Some("SHE"));
/// assert_eq!(tight[3].text, "Then she left.");
/// ```
#[must_use]
pub fn segment(book: &Book, attribution: &Attribution, limits: SegmentLimits) -> Vec<SegmentDraft> {
    let mut drafts = Vec::new();

    for (index, chapter) in book.chapters().iter().enumerate() {
        let Ok(raw_idx) = u32::try_from(index) else {
            continue;
        };
        let chapter_idx = ChapterIdx::new(raw_idx);
        let body = chapter.body();

        let mut pos = 0;
        for span in attribution
            .spans()
            .iter()
            .filter(|s| s.chapter == chapter_idx)
        {
            push_run(
                &mut drafts,
                chapter_idx,
                None,
                &body[pos..span.range.start],
                pos,
                chapter.marks(),
                limits.target_chars,
            );
            push_run(
                &mut drafts,
                chapter_idx,
                Some(&span.label),
                &body[span.range.start..span.range.end],
                span.range.start,
                chapter.marks(),
                limits.target_chars,
            );
            pos = span.range.end;
        }
        push_run(
            &mut drafts,
            chapter_idx,
            None,
            &body[pos..],
            pos,
            chapter.marks(),
            limits.target_chars,
        );
    }

    drafts
}

/// Splits `text` into blank-line-separated paragraphs and packs them into
/// one or more [`SegmentDraft`]s, greedily, toward `target_chars`, pushing
/// each onto `drafts`. Produces nothing if `text` has no non-empty
/// paragraphs. `base` is where `text` starts in the chapter body, and
/// `marks` are the chapter's, re-based onto each draft's text.
fn push_run(
    drafts: &mut Vec<SegmentDraft>,
    chapter: ChapterIdx,
    speaker: Option<&SpeakerLabel>,
    text: &str,
    base: usize,
    marks: &Marks,
    target_chars: usize,
) {
    // (offset of the trimmed paragraph in the chapter body, its text)
    let mut paragraphs = Vec::new();
    let mut offset = base;
    for part in text.split("\n\n") {
        let trimmed = part.trim();
        if !trimmed.is_empty() {
            let lead = part.len() - part.trim_start().len();
            paragraphs.push((offset + lead, trimmed));
        }
        offset += part.len() + 2;
    }

    let mut current = String::new();
    let mut spans: Vec<StyleSpan> = Vec::new();
    let last = paragraphs.len().saturating_sub(1);
    for (i, &(start, paragraph)) in paragraphs.iter().enumerate() {
        if current.is_empty() {
            // First paragraph of a draft: nothing to separate from.
        } else if current.len() + 2 + paragraph.len() <= target_chars {
            current.push_str("\n\n");
        } else {
            drafts.push(SegmentDraft {
                chapter,
                speaker: speaker.cloned(),
                text: std::mem::take(&mut current),
                marks: Marks::from_trusted(std::mem::take(&mut spans)),
            });
        }
        let at = current.len();
        current.push_str(paragraph);
        spans.extend(marks.window(start..start + paragraph.len(), at));

        if i == last {
            drafts.push(SegmentDraft {
                chapter,
                speaker: speaker.cloned(),
                text: std::mem::take(&mut current),
                marks: Marks::from_trusted(std::mem::take(&mut spans)),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        attribution::ContentHash,
        book::{BookSource, Chapter},
        ids::BookId,
        markup::TextStyle,
    };
    use uuid::Uuid;

    fn drafts_for(body: &str, marks: Vec<StyleSpan>, target_chars: usize) -> Vec<SegmentDraft> {
        let chapters =
            vec![Chapter::with_marks(None, body.to_owned(), Marks::new(marks).unwrap()).unwrap()];
        let book = Book::new(
            BookId::from_uuid(Uuid::nil()),
            "Title",
            "Author",
            BookSource::Epub,
            chapters.clone(),
        )
        .unwrap();
        let attribution = Attribution::new(
            book.id(),
            &chapters,
            ContentHash::new("h").unwrap(),
            Vec::new(),
        )
        .unwrap();
        segment(&book, &attribution, SegmentLimits { target_chars })
    }

    #[test]
    fn mark_across_two_paragraphs_splits_into_one_span_per_paragraph() {
        // "alpha\n\nbeta": italic from 2 ("pha") through 9 ("be").
        let drafts = drafts_for(
            "alpha\n\nbeta",
            vec![StyleSpan {
                range: 2..9,
                style: TextStyle::Italic,
            }],
            100,
        );
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].text, "alpha\n\nbeta");
        assert_eq!(
            drafts[0].marks.spans(),
            [
                StyleSpan {
                    range: 2..5,
                    style: TextStyle::Italic
                },
                StyleSpan {
                    range: 7..9,
                    style: TextStyle::Italic
                },
            ]
        );
    }

    #[test]
    fn trimmed_leading_whitespace_shifts_the_span() {
        // "  word": the paragraph is trimmed to "word"; italic covers "word".
        let drafts = drafts_for(
            "first\n\n  word",
            vec![StyleSpan {
                range: 9..13,
                style: TextStyle::Italic,
            }],
            5,
        );
        assert_eq!(drafts.len(), 2);
        assert_eq!(drafts[1].text, "word");
        assert_eq!(
            drafts[1].marks.spans(),
            [StyleSpan {
                range: 0..4,
                style: TextStyle::Italic
            }]
        );
        assert!(drafts[0].marks.is_empty());
    }
}
