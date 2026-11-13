//! A compiled, case-sensitive, whole-word lookup table built from one or
//! more [`PronunciationDict`]s, used to rewrite book text before it's sent
//! to a TTS engine.

use std::collections::BTreeMap;

use crate::{
    pronunciation::{DictContent, Ipa, PronunciationDict},
    utterances::{IpaSpan, Utterance},
};

/// What to do with text that matches an [`Entry`]'s term.
#[derive(Debug, Clone)]
enum Replacement {
    /// Replace the matched text with this respelling.
    Respell(String),
    /// Keep the matched text as-is, but attach this IPA transcription as a
    /// span.
    Ipa(Ipa),
}

/// A single compiled dictionary entry: a term to match and what to do when
/// it matches.
#[derive(Debug, Clone)]
struct Entry {
    term: String,
    replacement: Replacement,
}

/// A compiled set of pronunciation overrides, ready to apply to book text.
///
/// Build one with [`Lexicon::compile`], then rewrite text with
/// [`Lexicon::apply`].
///
/// # Examples
///
/// ```
/// use std::collections::BTreeMap;
/// use uuid::Uuid;
/// use domain::ids::DictId;
/// use domain::lexicon::Lexicon;
/// use domain::pronunciation::{DictContent, Ipa, PronunciationDict, PronunciationError, Respelling, Term};
///
/// let mut respellings = BTreeMap::new();
/// respellings.insert(Term::parse("Ruby")?, Respelling::parse("ROO-by")?);
/// let respelling_dict = PronunciationDict::new(
///     DictId::from_uuid(Uuid::nil()),
///     "respellings",
///     DictContent::Respelling(respellings),
/// )?;
///
/// let mut ipa = BTreeMap::new();
/// ipa.insert(Term::parse("Rust")?, Ipa::parse("/ɹʌst/")?);
/// let ipa_dict = PronunciationDict::new(
///     DictId::from_uuid(Uuid::nil()),
///     "ipa",
///     DictContent::Ipa(ipa),
/// )?;
///
/// let lexicon = Lexicon::compile(&[respelling_dict, ipa_dict]);
/// assert!(!lexicon.is_empty());
///
/// let utterance = lexicon.apply("Rust and Ruby are languages.");
///
/// // "Rust" keeps its original text but gains an IPA span; "Ruby" is
/// // replaced outright with its respelling.
/// assert_eq!(utterance.text(), "Rust and ROO-by are languages.");
/// assert_eq!(utterance.ipa_spans().len(), 1);
/// let span = &utterance.ipa_spans()[0];
/// assert_eq!(&utterance.text()[span.range.clone()], "Rust");
/// assert_eq!(span.ipa.as_str(), "ɹʌst");
/// # Ok::<(), PronunciationError>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct Lexicon {
    entries: Vec<Entry>,
}

/// Whether `c` can be part of a word, for word-boundary matching: letters,
/// digits, and underscore.
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `rest` starts with `term` as a whole word — i.e. `term` is an
/// exact (case-sensitive) prefix of `rest`, and whatever follows it is
/// either the end of the string or a non-word character.
fn matches_at(rest: &str, term: &str) -> bool {
    rest.strip_prefix(term)
        .is_some_and(|after| after.chars().next().is_none_or(|c| !is_word_char(c)))
}

impl Lexicon {
    /// Compiles `dicts` into a [`Lexicon`].
    ///
    /// Entries from every dict are merged into one table; if two dicts
    /// define the same term, the dict later in `dicts` wins. Entries are
    /// tried longest-term-first when matching, so a multi-word or longer
    /// term is preferred over a shorter one that shares a prefix.
    #[must_use]
    pub fn compile(dicts: &[PronunciationDict]) -> Self {
        let mut merged: BTreeMap<&str, Replacement> = BTreeMap::new();
        for dict in dicts {
            match dict.content() {
                DictContent::Respelling(map) => {
                    for (term, r) in map {
                        merged.insert(term.as_str(), Replacement::Respell(r.as_str().to_owned()));
                    }
                }
                DictContent::Ipa(map) => {
                    for (term, ipa) in map {
                        merged.insert(term.as_str(), Replacement::Ipa(ipa.clone()));
                    }
                }
            }
        }

        let mut entries: Vec<Entry> = merged
            .into_iter()
            .map(|(term, replacement)| Entry {
                term: term.to_owned(),
                replacement,
            })
            .collect();

        entries.sort_by_key(|e| std::cmp::Reverse(e.term.len()));

        Self { entries }
    }

    /// Returns `true` if this lexicon has no entries, i.e. [`Self::apply`]
    /// would return its input unchanged.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Rewrites `text` by applying this lexicon's entries.
    ///
    /// Scans `text` once, left to right, only attempting a match at word
    /// boundaries. On a match, a respelling replaces the matched text
    /// outright; an IPA override leaves the matched text as-is and records
    /// it as an [`IpaSpan`] on the returned [`Utterance`] instead.
    #[must_use]
    pub fn apply(&self, text: &str) -> Utterance {
        let mut out = String::with_capacity(text.len());
        let mut spans = Vec::new();
        let mut prev: Option<char> = None;
        let mut i = 0;

        while i < text.len() {
            let rest = &text[i..];
            let Some(ch) = rest.chars().next() else { break };

            let at_boundary = prev.is_none_or(|p| !is_word_char(p));
            let hit = at_boundary
                .then(|| self.entries.iter().find(|e| matches_at(rest, &e.term)))
                .flatten();

            if let Some(entry) = hit {
                match &entry.replacement {
                    Replacement::Respell(s) => out.push_str(s),
                    Replacement::Ipa(ipa) => {
                        let start = out.len();
                        out.push_str(&entry.term);
                        spans.push(IpaSpan {
                            range: start..out.len(),
                            ipa: ipa.clone(),
                        });
                    }
                }
                i += entry.term.len();
                prev = entry.term.chars().next_back();
            } else {
                out.push(ch);
                i += ch.len_utf8();
                prev = Some(ch);
            }
        }
        Utterance::from_valid_parts(out, spans)
    }
}
