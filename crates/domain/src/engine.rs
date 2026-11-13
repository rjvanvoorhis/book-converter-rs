//! TTS engine capabilities.

/// An optional feature of a TTS engine.
///
/// # Examples
///
/// ```
/// use domain::engine::Capability;
///
/// assert_eq!(Capability::Ipa, Capability::Ipa);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Capability {
    /// Accepts IPA phoneme overrides.
    Ipa,
}
