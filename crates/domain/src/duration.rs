//! Millisecond-precision durations.

use std::{iter::Sum, ops::Add};

/// A duration in milliseconds.
///
/// # Examples
///
/// ```
/// use domain::duration::Millis;
///
/// let a = Millis::new(500);
/// let b = Millis::new(250);
/// assert_eq!((a + b).get(), 750);
///
/// let total: Millis = [a, b].into_iter().sum();
/// assert_eq!(total.get(), 750);
///
/// assert!(Millis::ZERO.is_zero());
/// assert!(!a.is_zero());
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Millis(u64);

impl Millis {
    /// A duration of zero milliseconds.
    pub const ZERO: Self = Self(0);

    /// Creates a duration of `ms` milliseconds.
    #[must_use]
    pub const fn new(ms: u64) -> Self {
        Self(ms)
    }

    /// Returns the duration in milliseconds.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Returns `true` if the duration is zero.
    #[must_use]
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }
}

impl Add for Millis {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        Self(self.0 + rhs.0)
    }
}

impl Sum for Millis {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::ZERO, Add::add)
    }
}
