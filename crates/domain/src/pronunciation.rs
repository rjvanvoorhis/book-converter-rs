//! Pronunciation dictionaries. A dict is *either* respellings *or* IPA, never
//! a mix, so engine compatibility is a property of the whole dict.

use std::collections::{BTreeMap, BTreeSet};

use crate::{engine::Capability, ids::DictId};

/// Errors returned when parsing or constructing pronunciation types.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PronunciationError {
    /// A [`Term`] was empty after trimming, or didn't start and end with an
    /// alphanumeric character.
    #[error("term must be non-empty and start and end with a letter or digit")]
    InvalidTerm,
    /// A [`Respelling`] was empty after trimming, or contained a control
    /// character.
    #[error("respelling must be non-empty and contain no control characters")]
    InvalidRespelling,
    /// An [`Ipa`] transcription was empty, or contained characters outside
    /// the accepted IPA/diacritic ranges.
    #[error("not valid IPA: {0:?}")]
    InvalidIpa(String),
    /// A [`PronunciationDict`] name was empty after trimming.
    #[error("dict name must not be empty")]
    EmptyName,
}

/// A word or phrase to match in book text. Case-sensitive. The first and last
/// characters must be alphanumeric so word-boundary matching is well defined.
///
/// # Examples
///
/// ```
/// use domain::pronunciation::{PronunciationError, Term};
///
/// let term = Term::parse("Ruby")?;
/// assert_eq!(term.as_str(), "Ruby");
///
/// assert!(matches!(Term::parse(""), Err(PronunciationError::InvalidTerm)));
/// assert!(matches!(Term::parse("-Ruby-"), Err(PronunciationError::InvalidTerm)));
/// # Ok::<(), PronunciationError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Term(String);

impl Term {
    /// Parses and validates `raw` as a [`Term`].
    ///
    /// # Errors
    /// Returns [`PronunciationError::InvalidTerm`] if, after trimming, `raw`
    /// is empty or its first or last character is not alphanumeric.
    pub fn parse(raw: &str) -> Result<Self, PronunciationError> {
        let t: &str = raw.trim();
        let ok: bool = t.chars().next().is_some_and(char::is_alphanumeric)
            && t.chars().next_back().is_some_and(char::is_alphanumeric)
            && !t.chars().any(char::is_control);
        if ok {
            Ok(Self(t.to_owned()))
        } else {
            Err(PronunciationError::InvalidTerm)
        }
    }

    /// Returns the term text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A phonetic respelling, e.g. `"ROO-by"` for "Ruby".
///
/// # Examples
///
/// ```
/// use domain::pronunciation::{PronunciationError, Respelling};
///
/// let r = Respelling::parse("ROO-by")?;
/// assert_eq!(r.as_str(), "ROO-by");
///
/// assert!(matches!(Respelling::parse(""), Err(PronunciationError::InvalidRespelling)));
/// # Ok::<(), PronunciationError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Respelling(String);

impl Respelling {
    /// Parses and validates `raw` as a [`Respelling`].
    ///
    /// # Errors
    /// Returns [`PronunciationError::InvalidRespelling`] if, after trimming,
    /// `raw` is empty or contains a control character.
    pub fn parse(raw: &str) -> Result<Self, PronunciationError> {
        let t: &str = raw.trim();
        if t.is_empty() || t.chars().any(char::is_control) {
            Err(PronunciationError::InvalidRespelling)
        } else {
            Ok(Self(t.to_owned()))
        }
    }

    /// Returns the respelling text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An IPA transcription. May be wrapped in `/slashes/` or `[brackets]`, which
/// are stripped during parsing.
///
/// # Examples
///
/// ```
/// use domain::pronunciation::{Ipa, PronunciationError};
///
/// let ipa = Ipa::parse("/ˈɹʌst/")?;
/// assert_eq!(ipa.as_str(), "ˈɹʌst");
///
/// // Standard IPA letters outside the contiguous Unicode blocks (core
/// // English phonemes: "cat", "sing").
/// assert_eq!(Ipa::parse("kæt")?.as_str(), "kæt");
/// assert_eq!(Ipa::parse("ˈsɪŋɪŋ")?.as_str(), "ˈsɪŋɪŋ");
///
/// assert!(matches!(Ipa::parse(""), Err(PronunciationError::InvalidIpa(_))));
/// assert!(matches!(Ipa::parse("123"), Err(PronunciationError::InvalidIpa(_))));
/// # Ok::<(), PronunciationError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ipa(String);

impl Ipa {
    /// Parses and validates `raw` as an [`Ipa`] transcription, stripping a
    /// surrounding `/.../ ` or `[...]` pair if present.
    ///
    /// # Errors
    /// Returns [`PronunciationError::InvalidIpa`] if the (unwrapped) content
    /// is empty or contains a character outside the accepted IPA, modifier,
    /// or combining-diacritic ranges.
    pub fn parse(raw: &str) -> Result<Self, PronunciationError> {
        let t: &str = raw.trim();
        let inner: &str = t
            .strip_prefix('/')
            .and_then(|s: &str| s.strip_suffix('/'))
            .or_else(|| t.strip_prefix('[').and_then(|s: &str| s.strip_suffix(']')))
            .unwrap_or(t);
        if !inner.is_empty() && inner.chars().all(is_ipa_char) {
            Ok(Self(inner.to_owned()))
        } else {
            Err(PronunciationError::InvalidIpa(raw.to_owned()))
        }
    }

    /// Returns the IPA transcription text, without surrounding delimiters.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Whether `c` is accepted in an IPA transcription: ASCII letters, a small
/// set of IPA punctuation/fricatives plus standard IPA letters that live in
/// Latin-1 Supplement/Latin Extended-A instead of the IPA Extensions block,
/// and the Unicode ranges for IPA extensions, spacing modifier letters,
/// combining diacritics, and phonetic extensions.
fn is_ipa_char(c: char) -> bool {
    c.is_ascii_alphabetic()
        || matches!(
            c,
            '.' | '‿' | '|' | '‖' | ' ' | 'β' | 'θ' | 'χ'
                // Standard IPA letters that predate the IPA Extensions block and
                // live in Latin-1 Supplement / Latin Extended-A instead: without
                // these, core English phonemes ("cat" æ, "this" ð, "sing" ŋ) and
                // common loanword vowels (ø, œ) or ç are unrepresentable.
                | 'æ' | 'ð' | 'ŋ' | 'ø' | 'œ' | 'ç'
        )
        || ('\u{0250}'..='\u{02FF}').contains(&c) // IPA ext. + modifier letters (ˈ ˌ ː ʰ)
        || ('\u{0300}'..='\u{036F}').contains(&c) // combining diacritics
        || ('\u{1D00}'..='\u{1DBF}').contains(&c) // phonetic extensions
}

/// The pronunciation entries in a [`PronunciationDict`], keyed by [`Term`].
/// A dict is either all respellings or all IPA — see the module
/// documentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DictContent {
    /// Entries given as plain-text respellings, e.g. `"ROO-by"`.
    Respelling(BTreeMap<Term, Respelling>),
    /// Entries given as IPA transcriptions.
    Ipa(BTreeMap<Term, Ipa>),
}

/// A named, identified collection of pronunciation overrides for book text.
///
/// # Examples
///
/// ```
/// use std::collections::BTreeMap;
/// use uuid::Uuid;
/// use domain::ids::DictId;
/// use domain::pronunciation::{DictContent, PronunciationDict, PronunciationError, Respelling, Term};
///
/// let mut entries = BTreeMap::new();
/// entries.insert(Term::parse("Ruby")?, Respelling::parse("ROO-by")?);
///
/// let dict = PronunciationDict::new(
///     DictId::from_uuid(Uuid::nil()),
///     "my respellings",
///     DictContent::Respelling(entries),
/// )?;
///
/// assert_eq!(dict.name(), "my respellings");
/// assert!(dict.required_capabilities().is_empty());
/// # Ok::<(), PronunciationError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PronunciationDict {
    id: DictId,
    name: String,
    content: DictContent,
}

impl PronunciationDict {
    /// Creates a dict with the given `id`, `name`, and `content`.
    ///
    /// # Errors
    /// Returns [`PronunciationError::EmptyName`] if, after trimming, `name`
    /// is empty.
    pub fn new(id: DictId, name: &str, content: DictContent) -> Result<Self, PronunciationError> {
        let name: &str = name.trim();
        if name.is_empty() {
            return Err(PronunciationError::EmptyName);
        }

        Ok(Self {
            id,
            name: name.to_owned(),
            content,
        })
    }

    /// Returns the dict's identifier.
    #[must_use]
    pub const fn id(&self) -> DictId {
        self.id
    }

    /// Returns the dict's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the dict's entries.
    #[must_use]
    pub const fn content(&self) -> &DictContent {
        &self.content
    }

    /// Returns the engine capabilities required to use this dict — empty for
    /// respelling dicts, since every engine supports those, and
    /// [`Capability::Ipa`] for IPA dicts.
    #[must_use]
    pub fn required_capabilities(&self) -> BTreeSet<Capability> {
        match self.content {
            DictContent::Respelling(_) => BTreeSet::new(),
            DictContent::Ipa(_) => BTreeSet::from([Capability::Ipa]),
        }
    }
}
