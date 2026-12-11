//! `GetLibraryStanding`: where a book's audio stands in the audiobook
//! library, as the library itself reports it. The app's own record
//! (`LibraryEntry`) says which transcript; the library says whether that is
//! still true.

use domain::{ids::BookId, publication::LibraryEntry};

use crate::ports::{
    library::{LibraryPublisher, LibraryStanding},
    persistence::{LibraryEntryRepository, LibraryEntryRepositoryError},
};
use domain::ids::TranscriptId;

/// Checks recorded `(transcript, handle)` claims against the library in one
/// request. Shared by [`standings_of`] and the books listing, so neither
/// duplicates the rules.
pub(crate) async fn standings_of_claims<P: LibraryPublisher>(
    publisher: Option<&P>,
    claims: &[Option<(TranscriptId, String)>],
) -> Vec<LibraryStanding> {
    let handles: Vec<String> = claims
        .iter()
        .flatten()
        .map(|(_, handle)| handle.clone())
        .collect();
    if handles.is_empty() {
        return vec![LibraryStanding::NotInLibrary; claims.len()];
    }
    let answers = match publisher {
        Some(publisher) => publisher
            .present(&handles)
            .await
            .ok()
            .filter(|a| a.len() == handles.len()),
        None => None,
    };
    let mut answers = answers.map(Vec::into_iter);
    claims
        .iter()
        .map(|claim| match claim {
            None => LibraryStanding::NotInLibrary,
            Some((transcript, _)) => match answers.as_mut() {
                None => LibraryStanding::Unknown(*transcript),
                Some(it) => {
                    if it.next() == Some(true) {
                        LibraryStanding::InLibrary(*transcript)
                    } else {
                        LibraryStanding::Missing(*transcript)
                    }
                }
            },
        })
        .collect()
}

/// Checks each recorded entry against the library, in one request.
/// `publisher` is `None` when no library is configured. Never fails: an
/// unanswered question is [`LibraryStanding::Unknown`].
///
/// # Examples
///
/// ```
/// use domain::ids::{BookId, TranscriptId};
/// use domain::publication::LibraryEntry;
/// use uuid::Uuid;
/// use app::ports::library::LibraryStanding;
/// use app::testing::FakeLibraryPublisher;
/// use app::use_cases::library_state::standings_of;
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let entry = |n: u128| {
///     LibraryEntry::new(
///         BookId::from_uuid(Uuid::from_u128(n)),
///         TranscriptId::from_uuid(Uuid::from_u128(n)),
///         &format!("/library/{n}.m4b"),
///     )
/// };
/// let t = |n: u128| TranscriptId::from_uuid(Uuid::from_u128(n));
/// let publisher = FakeLibraryPublisher::default();
///
/// // No entries: the library is never asked.
/// let none = standings_of(Some(&publisher), &[None]).await;
/// assert_eq!(none, [LibraryStanding::NotInLibrary]);
/// assert!(publisher.presence_checks().is_empty());
///
/// publisher.mark_absent("/library/2.m4b");
/// let entries = [Some(entry(1)?), Some(entry(2)?), None];
/// let standings = standings_of(Some(&publisher), &entries).await;
/// assert_eq!(
///     standings,
///     [
///         LibraryStanding::InLibrary(t(1)),
///         LibraryStanding::Missing(t(2)),
///         LibraryStanding::NotInLibrary,
///     ],
/// );
/// // One request covers every recorded entry.
/// assert_eq!(publisher.presence_checks().len(), 1);
///
/// // No library configured: recorded entries are unknown.
/// let unknown = standings_of(None::<&FakeLibraryPublisher>, &entries).await;
/// assert_eq!(
///     unknown,
///     [
///         LibraryStanding::Unknown(t(1)),
///         LibraryStanding::Unknown(t(2)),
///         LibraryStanding::NotInLibrary,
///     ],
/// );
/// # Ok(())
/// # }
/// ```
pub async fn standings_of<P: LibraryPublisher>(
    publisher: Option<&P>,
    entries: &[Option<LibraryEntry>],
) -> Vec<LibraryStanding> {
    let claims: Vec<Option<(TranscriptId, String)>> = entries
        .iter()
        .map(|e| e.as_ref().map(|e| (e.transcript(), e.handle().to_owned())))
        .collect();
    standings_of_claims(publisher, &claims).await
}

/// A book's [`LibraryStanding`].
pub struct GetLibraryStanding<E, P> {
    entries: E,
    publisher: Option<P>,
}

impl<E: LibraryEntryRepository, P: LibraryPublisher> GetLibraryStanding<E, P> {
    /// Creates the use case over `entries` and, if a library is configured,
    /// `publisher`.
    pub const fn new(entries: E, publisher: Option<P>) -> Self {
        Self { entries, publisher }
    }

    /// Returns where `book`'s audio stands in the library.
    ///
    /// # Errors
    /// [`LibraryEntryRepositoryError`] if the entry can't be read. A library
    /// that can't be asked is [`LibraryStanding::Unknown`], not an error.
    ///
    /// # Examples
    ///
    /// ```
    /// use domain::ids::{BookId, TranscriptId};
    /// use domain::publication::LibraryEntry;
    /// use uuid::Uuid;
    /// use app::ports::library::LibraryStanding;
    /// use app::testing::{FakeLibraryPublisher, InMemoryLibraryEntryRepository};
    /// use app::use_cases::library_state::GetLibraryStanding;
    ///
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let book = BookId::from_uuid(Uuid::nil());
    /// let transcript = TranscriptId::from_uuid(Uuid::nil());
    /// let entries = InMemoryLibraryEntryRepository::default();
    /// let publisher = FakeLibraryPublisher::default();
    /// let standing = GetLibraryStanding::new(&entries, Some(&publisher));
    /// assert_eq!(standing.run(book).await?, LibraryStanding::NotInLibrary);
    ///
    /// entries.seed(LibraryEntry::new(book, transcript, "/library/b.m4b")?);
    /// assert_eq!(standing.run(book).await?, LibraryStanding::InLibrary(transcript));
    ///
    /// publisher.mark_absent("/library/b.m4b");
    /// assert_eq!(standing.run(book).await?, LibraryStanding::Missing(transcript));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(&self, book: BookId) -> Result<LibraryStanding, LibraryEntryRepositoryError> {
        let entry = self.entries.get(book).await?;
        let standings = standings_of(self.publisher.as_ref(), &[entry]).await;
        Ok(standings[0])
    }
}

#[cfg(test)]
mod tests {
    use domain::ids::{BookId, TranscriptId};
    use domain::publication::LibraryEntry;
    use uuid::Uuid;

    use super::standings_of;
    use crate::ports::library::LibraryStanding;
    use crate::testing::FakeLibraryPublisher;

    #[tokio::test]
    async fn an_unanswered_library_is_unknown_not_an_error() {
        let transcript = TranscriptId::from_uuid(Uuid::from_u128(1));
        let entry = LibraryEntry::new(
            BookId::from_uuid(Uuid::from_u128(1)),
            transcript,
            "/library/a.m4b",
        )
        .unwrap();
        let publisher = FakeLibraryPublisher::default();
        publisher.fail_presence();

        let standings = standings_of(Some(&publisher), &[Some(entry)]).await;
        assert_eq!(standings, [LibraryStanding::Unknown(transcript)]);
    }
}
