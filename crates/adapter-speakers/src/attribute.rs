//! Paragraph labeling: explicit attribution tags (a speech verb adjacent to
//! a person mention, in either order) and two-party conversational
//! alternation for paragraphs a tag doesn't reach.
//!
//! This module is pure *given* mentions: it never calls a [`MentionFinder`]
//! itself (that's `crate::lib`'s job, since batching every chapter's gaps
//! through one call is an orchestration concern) — it only consumes
//! [`Mention`]s a caller already found.

use crate::mentions::{Mention, Token, tokenize};
use crate::quotes::QuoteSpan;

/// Speech verbs recognized in an attribution tag, lowercase.
const SPEECH_VERBS: &[&str] = &[
    "said",
    "says",
    "asked",
    "asks",
    "replied",
    "replies",
    "answered",
    "whispered",
    "shouted",
    "cried",
    "called",
    "muttered",
    "murmured",
    "exclaimed",
    "demanded",
    "added",
    "continued",
    "began",
    "observed",
    "remarked",
    "repeated",
    "inquired",
    "insisted",
    "protested",
    "snapped",
    "growled",
    "sighed",
    "laughed",
    "agreed",
    "admitted",
    "suggested",
    "warned",
    "yelled",
    "screamed",
    "hissed",
    "stammered",
    "retorted",
    "responded",
    "declared",
    "announced",
    "interrupted",
    "urged",
    "pleaded",
    "groaned",
    "grumbled",
    "mused",
    "noted",
    "offered",
    "scoffed",
    "sneered",
    "sobbed",
    "wondered",
    "ventured",
    "echoed",
    "drawled",
    "croaked",
];

/// Maximum number of tokens looked at from either end of a narration gap
/// when searching for a speech verb.
const GAP_WINDOW: usize = 8;

/// Maximum byte slack between a speech verb's token boundary and an
/// adjacent mention's boundary — absorbs a single space or comma.
const VERB_MENTION_SLACK: usize = 2;

/// One paragraph's dialogue-relevant facts, ready for label resolution.
pub(crate) struct ParaRecord {
    /// The paragraph's start offset within the chapter body.
    pub offset: usize,
    /// Qualified quote spans, paragraph-relative.
    pub spans: Vec<QuoteSpan>,
    /// The paragraph's own explicit attribution tag, if one was found.
    pub explicit: Option<String>,
    /// Whether the previous paragraph ended with an unclosed quote that
    /// this paragraph's first quote continues.
    pub opens_as_continuation: bool,
}

/// Which side of a quote a narration gap sits on.
#[derive(Clone, Copy)]
pub(crate) enum GapSide {
    /// Text after the quote closes, up to the next quote or paragraph end.
    Post,
    /// Text before the quote opens, back to the previous quote's end or
    /// paragraph start.
    Pre,
}

/// One narration gap adjacent to a quote, ready to be batched through a
/// [`crate::mentions::MentionFinder`].
pub(crate) struct GapEntry<'a> {
    pub para_idx: usize,
    pub text: &'a str,
    side: GapSide,
}

/// Collects every narration gap across a chapter's paragraphs, in a fixed,
/// reproducible order (paragraph, then quote, post-gap before pre-gap) —
/// this order is what lets [`build_para_records`] walk the matching
/// `mention_results` in lockstep.
pub(crate) fn collect_gap_entries<'a>(
    paragraphs: &[(usize, &'a str)],
    spans_per_para: &[Vec<QuoteSpan>],
) -> Vec<GapEntry<'a>> {
    let mut entries = Vec::new();
    for (para_idx, (_, text)) in paragraphs.iter().enumerate() {
        let spans = &spans_per_para[para_idx];
        for (quote_idx, span) in spans.iter().enumerate() {
            if !span.unclosed {
                let gap_end = spans
                    .get(quote_idx + 1)
                    .map_or(text.len(), |s| s.range.start);
                entries.push(GapEntry {
                    para_idx,
                    text: &text[span.range.end..gap_end],
                    side: GapSide::Post,
                });
            }
            let gap_start = if quote_idx == 0 {
                0
            } else {
                spans[quote_idx - 1].range.end
            };
            entries.push(GapEntry {
                para_idx,
                text: &text[gap_start..span.range.start],
                side: GapSide::Pre,
            });
        }
    }
    entries
}

/// Builds every paragraph's [`ParaRecord`], given `gap_entries` (from
/// [`collect_gap_entries`]) and `mention_results` (index-aligned with
/// `gap_entries`, from one batched [`crate::mentions::MentionFinder::find`]
/// call over `gap_entries`' texts).
///
/// A paragraph's explicit label is the first tag found scanning its gap
/// entries in their collection order — post-gap before pre-gap, quotes in
/// order — which is exactly why `gap_entries`' order matters here.
pub(crate) fn build_para_records(
    paragraphs: Vec<(usize, &str)>,
    spans_per_para: Vec<Vec<QuoteSpan>>,
    gap_entries: &[GapEntry<'_>],
    mention_results: &[Vec<Mention>],
) -> Vec<ParaRecord> {
    let mut explicit: Vec<Option<String>> = vec![None; paragraphs.len()];
    for (entry, mentions) in gap_entries.iter().zip(mention_results) {
        if explicit[entry.para_idx].is_some() {
            continue;
        }
        if let Some(label) = find_tag(entry.text, mentions, entry.side) {
            explicit[entry.para_idx] = Some(label);
        }
    }

    let mut prev_ended_unclosed = false;
    paragraphs
        .into_iter()
        .zip(spans_per_para)
        .zip(explicit)
        .map(|(((offset, _), spans), explicit)| {
            let opens_as_continuation = prev_ended_unclosed && !spans.is_empty();
            prev_ended_unclosed = spans.last().is_some_and(|s| s.unclosed);
            ParaRecord {
                offset,
                spans,
                explicit,
                opens_as_continuation,
            }
        })
        .collect()
}

/// Whether `stripped`, lowercased, is a recognized speech verb.
fn is_speech_verb(stripped: &str) -> bool {
    let lower = stripped.to_lowercase();
    SPEECH_VERBS.contains(&lower.as_str())
}

fn windowed_from_start<'a, 'b>(tokens: &'b [Token<'a>]) -> &'b [Token<'a>] {
    &tokens[..tokens.len().min(GAP_WINDOW)]
}

fn windowed_from_end<'a, 'b>(tokens: &'b [Token<'a>]) -> &'b [Token<'a>] {
    &tokens[tokens.len().saturating_sub(GAP_WINDOW)..]
}

/// Finds a speech verb in `gap` (within the first [`GAP_WINDOW`] tokens for
/// [`GapSide::Post`], the last `GAP_WINDOW` for [`GapSide::Pre`]) and, if
/// one of `mentions` sits adjacent to it (`VERB NAME` or `NAME VERB`,
/// within [`VERB_MENTION_SLACK`] bytes), returns that mention's label.
fn find_tag(gap: &str, mentions: &[Mention], side: GapSide) -> Option<String> {
    let tokens = tokenize(gap);
    let windowed = match side {
        GapSide::Post => windowed_from_start(&tokens),
        GapSide::Pre => windowed_from_end(&tokens),
    };
    let verb = windowed.iter().find(|t| is_speech_verb(t.stripped))?;

    mentions.iter().find_map(|m| {
        let after_verb =
            m.range.start >= verb.range.end && m.range.start - verb.range.end <= VERB_MENTION_SLACK;
        let before_verb =
            m.range.end <= verb.range.start && verb.range.start - m.range.end <= VERB_MENTION_SLACK;
        (after_verb || before_verb).then(|| m.text.clone())
    })
}

/// Fills unlabeled dialogue paragraphs by two-party alternation and returns
/// each paragraph's final label (index-aligned with the input).
///
/// A *dialogue run* is a maximal sequence of consecutive `paras` with
/// non-empty `spans` (a quoteless paragraph between them breaks the run).
/// Within a run: a continuation paragraph takes its predecessor's resolved
/// label without flipping the alternation state; if the run's explicit
/// labels (case-sensitive) are exactly two distinct values, every other
/// unlabeled, non-continuation paragraph alternates between them based on
/// its immediate predecessor's resolved label (forward-only — a run of
/// unlabeled paragraphs before the first resolved one stays `None`); with
/// 0, 1, or 3+ distinct explicit labels, only explicit and continuation
/// paragraphs resolve and everything else stays `None` — an unattributed
/// quote is read by the narrator, which is always safe.
pub(crate) fn resolve_labels(paras: &[ParaRecord]) -> Vec<Option<String>> {
    let mut resolved: Vec<Option<String>> = vec![None; paras.len()];

    let mut i = 0;
    while i < paras.len() {
        if paras[i].spans.is_empty() {
            i += 1;
            continue;
        }
        let start = i;
        let mut end = i;
        while end + 1 < paras.len() && !paras[end + 1].spans.is_empty() {
            end += 1;
        }
        resolve_run(&paras[start..=end], &mut resolved[start..=end]);
        i = end + 1;
    }

    resolved
}

fn resolve_run(paras: &[ParaRecord], out: &mut [Option<String>]) {
    let mut distinct: Vec<&str> = Vec::new();
    for p in paras {
        if let Some(label) = &p.explicit
            && !distinct.contains(&label.as_str())
        {
            distinct.push(label.as_str());
        }
    }
    let two_party = match distinct.as_slice() {
        [a, b] => Some(((*a).to_owned(), (*b).to_owned())),
        _ => None,
    };

    for idx in 0..paras.len() {
        let para = &paras[idx];

        if let Some(label) = &para.explicit {
            out[idx] = Some(label.clone());
            continue;
        }

        if para.opens_as_continuation {
            out[idx] = if idx == 0 { None } else { out[idx - 1].clone() };
            continue;
        }

        if let Some((a, b)) = &two_party
            && idx > 0
            && let Some(prev) = &out[idx - 1]
        {
            out[idx] = if prev == a {
                Some(b.clone())
            } else if prev == b {
                Some(a.clone())
            } else {
                None
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{GapSide, ParaRecord, build_para_records, find_tag, resolve_labels};
    use crate::mentions::{Mention, MentionFinder};
    use crate::quotes::{paragraphs, quote_spans};

    /// Builds one chapter's `ParaRecord`s from raw paragraph texts, driven
    /// by `MentionFinder::Heuristic` — mirrors what `lib.rs`'s
    /// `chapter_records` does, without needing a whole `Book`.
    fn records_for(body: &str) -> Vec<ParaRecord> {
        let paragraphs: Vec<(usize, &str)> = paragraphs(body);
        let spans_per_para: Vec<_> = paragraphs
            .iter()
            .map(|(_, text)| quote_spans(text))
            .collect();
        let gap_entries = super::collect_gap_entries(&paragraphs, &spans_per_para);
        let gap_texts: Vec<&str> = gap_entries.iter().map(|e| e.text).collect();
        let mentions = MentionFinder::Heuristic.find(&gap_texts).unwrap();
        build_para_records(paragraphs, spans_per_para, &gap_entries, &mentions)
    }

    fn explicit_label(paragraph: &str) -> Option<String> {
        records_for(paragraph).into_iter().next().unwrap().explicit
    }

    #[test]
    fn post_tag_resolves_plain_name() {
        assert_eq!(
            explicit_label("\"Hello,\" said Marius."),
            Some("Marius".to_owned())
        );
    }

    #[test]
    fn pre_tag_resolves_name_with_honorific() {
        assert_eq!(
            explicit_label("Mr. Darcy replied, \"Indeed.\""),
            Some("Mr. Darcy".to_owned())
        );
    }

    #[test]
    fn pronoun_tags_are_not_resolved() {
        assert_eq!(explicit_label("\"Fine,\" he said."), None);
    }

    #[test]
    fn find_tag_requires_an_adjacent_mention() {
        let mentions = vec![Mention {
            range: 20..26,
            text: "Marius".to_owned(),
        }];
        // Mention is far from the verb: not a tag.
        assert_eq!(
            find_tag(
                "said something else entirely, Marius",
                &mentions,
                GapSide::Post
            ),
            None
        );
    }

    #[test]
    fn two_party_alternation_fills_the_untagged_middle() {
        let body = "\"One,\" said Marius.\n\n\"Two,\" said Cosette.\n\n\"Three.\"\n\n\"Four.\"";
        let labels = resolve_labels(&records_for(body));
        assert_eq!(
            labels,
            vec![
                Some("Marius".to_owned()),
                Some("Cosette".to_owned()),
                Some("Marius".to_owned()),
                Some("Cosette".to_owned()),
            ]
        );
    }

    #[test]
    fn three_speaker_run_leaves_untagged_paragraphs_unresolved() {
        let body = "\"One,\" said Marius.\n\n\"Two,\" said Cosette.\n\n\"Three,\" said Gavroche.\n\n\"Four.\"";
        let labels = resolve_labels(&records_for(body));
        assert_eq!(labels[3], None);
    }

    #[test]
    fn continuation_inherits_the_label_without_flipping_alternation() {
        // Marius speaks across two paragraphs (the quote continues), then
        // Cosette's untagged reply must alternate off of Marius, not get
        // skipped as if the continuation paragraph had "used up" a turn.
        let body = "\"Part one,\" said Marius, \"and continuing...\n\n\"and so it went.\" Cosette waited quietly.\n\n\"Is that so?\"\n\n\"Agreed,\" said Cosette.";
        let labels = resolve_labels(&records_for(body));

        assert_eq!(labels[0], Some("Marius".to_owned()));
        assert_eq!(labels[1], Some("Marius".to_owned()));
        assert_eq!(labels[2], Some("Cosette".to_owned()));
        assert_eq!(labels[3], Some("Cosette".to_owned()));
    }

    #[test]
    fn lone_untagged_quote_with_no_run_partner_stays_unresolved() {
        assert_eq!(resolve_labels(&records_for("\"Just this.\"")), vec![None]);
    }

    #[test]
    fn narration_paragraphs_dont_participate_and_break_the_run() {
        let body = "\"One,\" said Marius.\n\nJust narration here, no quotes at all.\n\n\"Two.\"";
        let labels = resolve_labels(&records_for(body));
        assert_eq!(labels[0], Some("Marius".to_owned()));
        assert_eq!(labels[1], None);
        // "Two." is a lone-paragraph run (the narration paragraph broke the
        // run), so with 0 explicit labels in its own run it stays None.
        assert_eq!(labels[2], None);
    }

    #[test]
    fn gap_entries_collect_in_post_then_pre_order() {
        let body = "\"Hello,\" said Marius.";
        let paragraphs: Vec<(usize, &str)> = paragraphs(body);
        let spans_per_para: Vec<_> = paragraphs
            .iter()
            .map(|(_, text)| quote_spans(text))
            .collect();
        let entries = super::collect_gap_entries(&paragraphs, &spans_per_para);
        // One quote, closed: post-gap then pre-gap.
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].text, " said Marius.");
        assert_eq!(entries[1].text, "");
    }
}
