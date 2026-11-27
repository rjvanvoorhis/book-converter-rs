//! `LibraryPublisher`: places finished audiobooks in the audiobook library a
//! listener uses (e.g. an Audiobookshelf server's library folder), and gets
//! them back out. `LibraryCatalog`: finds the library's ebooks that have no
//! audiobook yet and fetches them, so they can be extracted here.

use std::future::Future;

use domain::publication::Placement;

/// An opaque failure from a [`LibraryPublisher`]'s backing library.
#[derive(Debug, thiserror::Error)]
#[error("library publisher error: {0}")]
pub struct LibraryPublisherError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Places finished audiobooks in the audiobook library a listener uses, and
/// gets them back out.
///
/// Two kinds of handle cross this port. A *local* handle is a
/// `domain::finalized_audio::FinalizedAudio::path`. A *library* handle is
/// whatever [`Self::upload`] returned; only this port's implementation knows
/// what it means.
pub trait LibraryPublisher {
    /// Copies the local audio at `audio` into the library at `placement`,
    /// makes it visible there only once complete, and asks the library to
    /// pick it up. Replaces audio of the same name already there. Returns
    /// the library handle. Leaves `audio` in place; see [`Self::discard`].
    /// If `audio` already *is* that library copy, nothing is copied; the
    /// library is still asked to rescan, and the same handle is returned.
    ///
    /// A [`Placement::Existing`] must land beside what the library already
    /// holds for that work, or fail: an implementation never falls back to
    /// filing the audio somewhere else, since that is the duplicate the
    /// link exists to prevent.
    ///
    /// # Errors
    /// [`LibraryPublisherError`] if the copy or the rescan fails, or the
    /// existing work can't be found or can't take audio.
    fn upload(
        &self,
        audio: &str,
        placement: &Placement,
    ) -> impl Future<Output = Result<String, LibraryPublisherError>> + Send;

    /// Returns a handle this machine can read as a file for the library
    /// copy at `published`, without loading it into memory. An
    /// implementation whose library is a mounted folder returns the
    /// library's own path and copies nothing; one that reaches its library
    /// over a network API fetches into a local cache file and returns that.
    ///
    /// # Errors
    /// [`LibraryPublisherError`] if there is no copy at `published` or it
    /// can't be made readable.
    fn download(
        &self,
        published: &str,
    ) -> impl Future<Output = Result<String, LibraryPublisherError>> + Send;

    /// Copies the library copy at `published` to the local handle
    /// `destination`, which appears only once complete. Leaves the library
    /// copy in place; see [`Self::remove`].
    ///
    /// # Errors
    /// [`LibraryPublisherError`] if there is no copy at `published` or the
    /// copy fails.
    fn retrieve(
        &self,
        published: &str,
        destination: &str,
    ) -> impl Future<Output = Result<(), LibraryPublisherError>> + Send;

    /// Deletes the library copy at `published`. Deleting one that doesn't
    /// exist succeeds.
    ///
    /// # Errors
    /// [`LibraryPublisherError`] if the deletion fails.
    fn remove(
        &self,
        published: &str,
    ) -> impl Future<Output = Result<(), LibraryPublisherError>> + Send;

    /// Deletes the local audio at `audio`, a copy [`Self::upload`] has
    /// superseded. Deleting audio that doesn't exist succeeds.
    ///
    /// # Errors
    /// [`LibraryPublisherError`] if the deletion fails.
    fn discard(
        &self,
        audio: &str,
    ) -> impl Future<Output = Result<(), LibraryPublisherError>> + Send;
}

impl<T: LibraryPublisher + Sync> LibraryPublisher for &T {
    fn upload(
        &self,
        audio: &str,
        placement: &Placement,
    ) -> impl Future<Output = Result<String, LibraryPublisherError>> + Send {
        (**self).upload(audio, placement)
    }

    fn download(
        &self,
        published: &str,
    ) -> impl Future<Output = Result<String, LibraryPublisherError>> + Send {
        (**self).download(published)
    }

    fn retrieve(
        &self,
        published: &str,
        destination: &str,
    ) -> impl Future<Output = Result<(), LibraryPublisherError>> + Send {
        (**self).retrieve(published, destination)
    }

    fn remove(
        &self,
        published: &str,
    ) -> impl Future<Output = Result<(), LibraryPublisherError>> + Send {
        (**self).remove(published)
    }

    fn discard(
        &self,
        audio: &str,
    ) -> impl Future<Output = Result<(), LibraryPublisherError>> + Send {
        (**self).discard(audio)
    }
}

/// An ebook in the audiobook library that has no audio yet, as the library
/// describes it. Raw, like every port's output: `title` and `author` are the
/// library's own metadata, not validated `domain` values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryEbook {
    /// The library's own reference to the work: what
    /// [`LibraryCatalog::fetch_ebook`] takes, and what a
    /// `domain::publication::LibraryLink` records so the book's audio is
    /// later published beside this ebook.
    pub id: String,
    /// The work's title.
    pub title: String,
    /// The work's author(s), as one display string; empty if unknown.
    pub author: String,
    /// The work's series, as the library displays it (e.g. `"The Saga #2"`).
    pub series: Option<String>,
}

/// An opaque failure from a [`LibraryCatalog`]'s backing library.
#[derive(Debug, thiserror::Error)]
#[error("library catalog error: {0}")]
pub struct LibraryCatalogError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Reads what the audiobook library holds, to find works still waiting for
/// an audiobook.
pub trait LibraryCatalog {
    /// Lists the library's works that have an epub and no audio.
    ///
    /// # Errors
    /// [`LibraryCatalogError`] if the library can't be read.
    fn ebooks_without_audio(
        &self,
    ) -> impl Future<Output = Result<Vec<LibraryEbook>, LibraryCatalogError>> + Send;

    /// Copies the epub of the work `item` (a [`LibraryEbook::id`]) to the
    /// local path `destination`, which appears only once complete.
    ///
    /// # Errors
    /// [`LibraryCatalogError`] if the library has no such work or ebook, or
    /// the copy fails.
    fn fetch_ebook(
        &self,
        item: &str,
        destination: &str,
    ) -> impl Future<Output = Result<(), LibraryCatalogError>> + Send;
}

impl<T: LibraryCatalog + Sync> LibraryCatalog for &T {
    fn ebooks_without_audio(
        &self,
    ) -> impl Future<Output = Result<Vec<LibraryEbook>, LibraryCatalogError>> + Send {
        (**self).ebooks_without_audio()
    }

    fn fetch_ebook(
        &self,
        item: &str,
        destination: &str,
    ) -> impl Future<Output = Result<(), LibraryCatalogError>> + Send {
        (**self).fetch_ebook(item, destination)
    }
}
