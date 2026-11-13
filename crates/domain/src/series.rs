//! A named grouping of books, which may span authors.

use std::collections::BTreeSet;

use crate::ids::{BookId, SeriesId};

/// How a [`Series`]'s books relate to each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Membership {
    /// The books have a defined reading order.
    Ordered(Vec<BookId>),
    /// The books have no defined reading order.
    Unordered(BTreeSet<BookId>),
}

/// Errors returned by [`Series::new`], [`Series::rename`],
/// [`Series::add_book`], and [`Series::reorder`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SeriesError {
    /// The series name was empty after trimming.
    #[error("series name must not be empty")]
    EmptyName,
    /// The same book appeared more than once in a [`Membership::Ordered`]
    /// list, or [`Series::add_book`] was given a book already in an
    /// [`Membership::Ordered`] series.
    #[error("book {0} appears more than once in the series")]
    DuplicateMember(BookId),
    /// [`Series::reorder`] was called on a [`Membership::Unordered`] series.
    #[error("series has no defined reading order to reorder")]
    NotOrdered,
    /// [`Series::reorder`]'s given order doesn't contain exactly the books
    /// currently in the series — one was added, dropped, or duplicated.
    #[error("reorder must contain exactly the series' current books")]
    MismatchedMembers,
}

/// A named series of books. Books are referenced by id, so a series can span
/// authors.
///
/// # Examples
///
/// ```
/// use domain::ids::{BookId, SeriesId};
/// use domain::series::{Membership, Series, SeriesError};
/// use uuid::Uuid;
///
/// let book_a = BookId::from_uuid(Uuid::from_u128(1));
/// let book_b = BookId::from_uuid(Uuid::from_u128(2));
///
/// let series = Series::new(
///     SeriesId::from_uuid(Uuid::nil()),
///     "The Great Trilogy",
///     Membership::Ordered(vec![book_a, book_b]),
/// )?;
/// assert_eq!(series.name(), "The Great Trilogy");
///
/// let duplicate = Series::new(
///     SeriesId::from_uuid(Uuid::nil()),
///     "The Great Trilogy",
///     Membership::Ordered(vec![book_a, book_a]),
/// );
/// assert!(matches!(duplicate, Err(SeriesError::DuplicateMember(_))));
/// # Ok::<(), SeriesError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Series {
    id: SeriesId,
    name: String,
    members: Membership,
}

impl Series {
    /// Creates a series with the given `id`, `name`, and `members`.
    ///
    /// # Errors
    /// - [`SeriesError::EmptyName`] if `name` is empty after trimming.
    /// - [`SeriesError::DuplicateMember`] if `members` is
    ///   [`Membership::Ordered`] and the same book appears more than once.
    ///   (A [`Membership::Unordered`] set can't contain duplicates.)
    pub fn new(id: SeriesId, name: &str, members: Membership) -> Result<Self, SeriesError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(SeriesError::EmptyName);
        }

        if let Membership::Ordered(books) = &members {
            let mut seen = BTreeSet::new();
            for &book in books {
                if !seen.insert(book) {
                    return Err(SeriesError::DuplicateMember(book));
                }
            }
        }

        Ok(Self {
            id,
            name: name.to_owned(),
            members,
        })
    }

    /// Returns the series' identifier.
    #[must_use]
    pub const fn id(&self) -> SeriesId {
        self.id
    }

    /// Returns the series' name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the series' members.
    #[must_use]
    pub const fn members(&self) -> &Membership {
        &self.members
    }

    /// Renames the series.
    ///
    /// # Errors
    /// [`SeriesError::EmptyName`] if `name` is empty after trimming. `self`
    /// is left unchanged in that case.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::SeriesId;
    /// use domain::series::{Membership, Series, SeriesError};
    /// use uuid::Uuid;
    ///
    /// let mut series = Series::new(SeriesId::from_uuid(Uuid::nil()), "Draft Title", Membership::Unordered(Default::default()))?;
    /// series.rename("The Great Trilogy")?;
    /// assert_eq!(series.name(), "The Great Trilogy");
    ///
    /// assert!(matches!(series.rename("   "), Err(SeriesError::EmptyName)));
    /// assert_eq!(series.name(), "The Great Trilogy");
    /// # Ok::<(), SeriesError>(())
    /// ```
    pub fn rename(&mut self, name: &str) -> Result<(), SeriesError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(SeriesError::EmptyName);
        }

        name.clone_into(&mut self.name);
        Ok(())
    }

    /// Adds `book` to the series: appended to an [`Membership::Ordered`]
    /// list, or inserted into an [`Membership::Unordered`] set.
    ///
    /// # Errors
    /// [`SeriesError::DuplicateMember`] if `book` is already in an
    /// [`Membership::Ordered`] series. Adding an already-present book to an
    /// [`Membership::Unordered`] series is a harmless no-op, since a set
    /// can't contain duplicates.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::{BookId, SeriesId};
    /// use domain::series::{Membership, Series, SeriesError};
    /// use uuid::Uuid;
    ///
    /// let book_a = BookId::from_uuid(Uuid::from_u128(1));
    /// let book_b = BookId::from_uuid(Uuid::from_u128(2));
    ///
    /// let mut series = Series::new(SeriesId::from_uuid(Uuid::nil()), "Trilogy", Membership::Ordered(vec![book_a]))?;
    /// series.add_book(book_b)?;
    /// assert_eq!(series.members(), &Membership::Ordered(vec![book_a, book_b]));
    ///
    /// assert!(matches!(series.add_book(book_a), Err(SeriesError::DuplicateMember(_))));
    /// # Ok::<(), SeriesError>(())
    /// ```
    pub fn add_book(&mut self, book: BookId) -> Result<(), SeriesError> {
        match &mut self.members {
            Membership::Ordered(books) => {
                if books.contains(&book) {
                    return Err(SeriesError::DuplicateMember(book));
                }
                books.push(book);
            }
            Membership::Unordered(books) => {
                books.insert(book);
            }
        }
        Ok(())
    }

    /// Replaces an [`Membership::Ordered`] series' reading order with
    /// `order`, a permutation of its current books.
    ///
    /// # Errors
    /// - [`SeriesError::NotOrdered`] if the series is [`Membership::Unordered`]
    ///   (there's no reading order to replace).
    /// - [`SeriesError::DuplicateMember`] if `order` repeats a book.
    /// - [`SeriesError::MismatchedMembers`] if `order` doesn't contain
    ///   exactly the books currently in the series.
    ///
    /// `self` is left unchanged on any error.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::{BookId, SeriesId};
    /// use domain::series::{Membership, Series, SeriesError};
    /// use uuid::Uuid;
    ///
    /// let book_a = BookId::from_uuid(Uuid::from_u128(1));
    /// let book_b = BookId::from_uuid(Uuid::from_u128(2));
    ///
    /// let mut series = Series::new(SeriesId::from_uuid(Uuid::nil()), "Trilogy", Membership::Ordered(vec![book_a, book_b]))?;
    /// series.reorder(vec![book_b, book_a])?;
    /// assert_eq!(series.members(), &Membership::Ordered(vec![book_b, book_a]));
    ///
    /// // Dropping a book is rejected, and the series is left unchanged.
    /// assert!(matches!(series.reorder(vec![book_b]), Err(SeriesError::MismatchedMembers)));
    /// assert_eq!(series.members(), &Membership::Ordered(vec![book_b, book_a]));
    ///
    /// let mut unordered = Series::new(SeriesId::from_uuid(Uuid::nil()), "Trilogy", Membership::Unordered(Default::default()))?;
    /// assert!(matches!(unordered.reorder(vec![]), Err(SeriesError::NotOrdered)));
    /// # Ok::<(), SeriesError>(())
    /// ```
    pub fn reorder(&mut self, order: Vec<BookId>) -> Result<(), SeriesError> {
        let Membership::Ordered(current) = &self.members else {
            return Err(SeriesError::NotOrdered);
        };

        let mut seen = BTreeSet::new();
        for &book in &order {
            if !seen.insert(book) {
                return Err(SeriesError::DuplicateMember(book));
            }
        }

        if seen != current.iter().copied().collect() {
            return Err(SeriesError::MismatchedMembers);
        }

        self.members = Membership::Ordered(order);
        Ok(())
    }
}
