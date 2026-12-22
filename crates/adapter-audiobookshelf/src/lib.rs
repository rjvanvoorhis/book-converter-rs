//! `LibraryPublisher` for an Audiobookshelf (ABS) server's library folder,
//! and `LibraryCatalog` over the same server's API.
//!
//! # Layout
//!
//! A book is a folder in the library: `{Author}/{Series}/{Book}` or
//! `{Author}/{Book}`. An ordered series' book folder is prefixed
//! `Vol {n} - `, which ABS reads as the series sequence. The m4b inside is
//! named after the title. ABS ranks the tags inside the audio file above
//! folder names, so the folder names only need to be reasonable; every
//! component is made safe for Windows, SMB and Linux paths.
//!
//! That layout is only for a book the library holds nothing for
//! (`Placement::New`). A book linked to a work already in the library
//! (`Placement::Existing`, the work being an ABS library item id) goes into
//! that item's own folder, wherever it is: `GET /api/items/{id}` gives the
//! item's `relPath`, which is joined onto the library folder. ABS groups
//! files into one item by folder, so that is what puts the audio and the
//! ebook on the same item. If the item is gone, is a single loose file, or
//! its folder isn't under the library folder as mounted here, the upload
//! fails; it never falls back to the layout above.
//!
//! # The two-phase move
//!
//! [`LibraryPublisher::upload`] copies the file next to its destination as
//! `<name>.m4b.part`, checks the copy's size, renames it into place (a
//! folder holding only a `.part` file is not a book to ABS, so a scan that
//! runs mid-copy sees nothing), and then asks ABS to rescan. It leaves the
//! source alone. The caller records the new location and only then calls
//! [`LibraryPublisher::discard`] on the old copy, so a crash never leaves
//! the database pointing at a missing file.
//!
//! # Why the rescan is required
//!
//! The library folder is typically a network mount on another machine's ABS
//! server, and ABS's file watcher does not see writes made from other
//! machines there. `POST /api/libraries/{id}/scan` (an admin API key as the
//! bearer token) makes it look. A rejected scan is an error, even though the
//! file is already in the library; uploading again overwrites the same
//! destination. The scan is asynchronous, so `upload` then polls the item
//! list until the server shows the audio (see "What the library holds"),
//! failing with `ScanNotSeen` if it never does. [`LibraryPublisher::remove`]
//! does not scan: it only ever runs just before an upload, whose scan covers
//! it.
//!
//! # What the library holds
//!
//! [`LibraryPublisher::present`] is the only statement of what is in the
//! library. It asks the server's item list once and confirms a handle by
//! *folder*, not by file name: the handle's folder, relative to the library
//! folder, must equal the `relPath` of an item that has audio and is not
//! marked missing. A handle outside the library folder is never confirmed.
//! An item folder moved or renamed on the server therefore reads as missing.
//! [`LibraryPublisher::upload`] waits, after its scan request, until the
//! server lists the audio, so a book doesn't read as missing right after a
//! successful publish.
//!
//! # Moved audio
//!
//! [`LibraryPublisher::moved`] runs after an upload that replaced a library
//! copy. If the new audio is in another folder, the old folder is gone, and
//! the server lists an item at exactly that folder marked missing, it deletes
//! that item's record (`DELETE /api/items/{id}`, never with `hard`, so no
//! file is touched). Audio replaced in the same folder keeps its item, and
//! the listener's progress with it.
//!
//! # Handles
//!
//! `audio` handles are read as local filesystem paths, the same assumption
//! `adapter-http`'s byte routes make. The handle `upload` returns is the
//! absolute destination path, built lexically with [`std::path::absolute`]
//! (not `canonicalize`, which would rewrite a mapped drive as `\\?\UNC\…`
//! and break the republish equality check). [`LibraryPublisher::download`]
//! returns that library path itself, because the folder is mounted on this
//! machine and nothing needs copying; [`LibraryPublisher::retrieve`] and
//! [`LibraryPublisher::remove`] are how a replaced book leaves the library.
//!
//! # The catalog
//!
//! [`LibraryCatalog`] goes through the server's API only, never the mounted
//! folder: `GET /api/libraries/{id}/items?limit=0&minified=1` lists every
//! item with its audio-file count and ebook format, and
//! `GET /api/items/{id}/ebook` serves an item's primary ebook file. The API
//! knows which file is the ebook and where it is (a library can span several
//! folders), which path arithmetic against one mount point would have to
//! guess. Only `epub` ebooks are listed, since that is the one ebook format
//! this app extracts. An item counts as having audio if it has any audio
//! file at all.

use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
    time::Duration,
};

use app::ports::library::{
    LibraryCatalog, LibraryCatalogError, LibraryEbook, LibraryPublisher, LibraryPublisherError,
};
use domain::publication::{Placement, ShelfLocation};
use tokio::io::AsyncWriteExt;

/// Failures from [`AudiobookshelfLibrary`].
#[derive(Debug, thiserror::Error)]
pub enum AudiobookshelfError {
    /// The audio to publish doesn't exist.
    #[error("audio to publish not found: {path}")]
    SourceMissing {
        /// The missing path.
        path: String,
    },
    /// The copy isn't the size of the original.
    #[error("copy of {path} is {actual} bytes, expected {expected}")]
    SizeMismatch {
        /// The source path.
        path: String,
        /// The source's size.
        expected: u64,
        /// The copy's size.
        actual: u64,
    },
    /// ABS refused the rescan request.
    #[error(
        "Audiobookshelf refused the library scan ({status}): {body} — check that the token is an admin's API key and the library id is right"
    )]
    ScanRejected {
        /// The HTTP status.
        status: u16,
        /// The response body.
        body: String,
    },
    /// The scan request failed to complete.
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    /// The library has no file at the handle.
    #[error("no audio in the library at {path}")]
    LibraryCopyMissing {
        /// The missing library path.
        path: String,
    },
    /// A handle to remove is not inside the library folder.
    #[error("refusing to remove {path}: it is not inside the library folder")]
    OutsideLibrary {
        /// The offending path.
        path: String,
    },
    /// ABS refused to delete a library item's record.
    #[error("Audiobookshelf refused to delete item {item} ({status}): {body}")]
    DeleteRejected {
        /// The item id.
        item: String,
        /// The HTTP status.
        status: u16,
        /// The response body.
        body: String,
    },
    /// ABS refused to list the library's items.
    #[error(
        "Audiobookshelf refused to list the library ({status}): {body} — check the token and the library id"
    )]
    ListRejected {
        /// The HTTP status.
        status: u16,
        /// The response body.
        body: String,
    },
    /// ABS didn't serve an item's ebook.
    #[error("Audiobookshelf has no ebook for item {item} ({status})")]
    EbookRejected {
        /// The item asked for.
        item: String,
        /// The HTTP status.
        status: u16,
    },
    /// The work a book is linked to is no longer in the library.
    #[error(
        "the library work this book is linked to ({work}) is no longer in Audiobookshelf; nothing was published"
    )]
    WorkMissing {
        /// The work's item id.
        work: String,
    },
    /// ABS wouldn't describe the linked work.
    #[error("Audiobookshelf refused to describe library work {work} ({status})")]
    WorkRejected {
        /// The work's item id.
        work: String,
        /// The HTTP status.
        status: u16,
    },
    /// The linked work is one loose file, so it has no folder to add audio to.
    #[error(
        "library work {work} is a single file with no folder of its own, so audio can't be added beside it; move the ebook into its own folder in the library first"
    )]
    WorkIsLooseFile {
        /// The work's item id.
        work: String,
    },
    /// The linked work's folder isn't where the library folder says it is.
    #[error(
        "library work {work} is at {path:?} on the server, which is not a folder under this machine's library folder; check --library-dir"
    )]
    WorkFolderNotFound {
        /// The work's item id.
        work: String,
        /// The item's path relative to its library folder, per the server.
        path: String,
    },
    /// The file is in place, but the server never listed its audio.
    #[error(
        "copied to {path}, but Audiobookshelf did not list audio there within {seconds}s; check the server's scan, then send again"
    )]
    ScanNotSeen {
        /// The destination the audio was copied to.
        path: String,
        /// How long the server was given, in seconds.
        seconds: u64,
    },
    /// An item id that can't be one of ABS's.
    #[error("not an Audiobookshelf item id: {item:?}")]
    InvalidItemId {
        /// The offending id.
        item: String,
    },
    /// A filesystem operation failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

fn err(e: AudiobookshelfError) -> LibraryPublisherError {
    LibraryPublisherError(Box::new(e))
}

fn catalog_err(e: AudiobookshelfError) -> LibraryCatalogError {
    LibraryCatalogError(Box::new(e))
}

/// `GET /api/libraries/{id}/items`, as far as this adapter reads it. Every
/// field is optional: a podcast library's items have none of the book ones.
#[derive(serde::Deserialize)]
struct ItemsPage {
    #[serde(default)]
    results: Vec<ItemDto>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItemDto {
    id: String,
    /// The item's folder relative to the library folder, forward slashes.
    #[serde(default)]
    rel_path: Option<String>,
    #[serde(default)]
    is_missing: Option<bool>,
    #[serde(default)]
    media: MediaDto,
}

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct MediaDto {
    #[serde(default)]
    metadata: MetadataDto,
    num_audio_files: Option<u64>,
    num_tracks: Option<u64>,
    ebook_format: Option<String>,
}

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct MetadataDto {
    title: Option<String>,
    author_name: Option<String>,
    series_name: Option<String>,
}

/// `GET /api/items/{id}`, as far as this adapter reads it.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkDto {
    /// The item's path relative to its library folder.
    rel_path: Option<String>,
    /// Whether the item is one file directly in a library folder.
    is_file: Option<bool>,
}

impl MediaDto {
    /// Whether the item has any audio file at all.
    fn has_audio(&self) -> bool {
        self.num_audio_files.unwrap_or(0) > 0 || self.num_tracks.unwrap_or(0) > 0
    }
}

impl ItemDto {
    /// This item as a [`LibraryEbook`], if it is an epub with no audio.
    fn into_ebook(self) -> Option<LibraryEbook> {
        let media = self.media;
        let has_audio = media.has_audio();
        let is_epub = media
            .ebook_format
            .is_some_and(|f| f.eq_ignore_ascii_case("epub"));
        (is_epub && !has_audio).then(|| LibraryEbook {
            id: self.id,
            title: media.metadata.title.unwrap_or_default(),
            author: media.metadata.author_name.unwrap_or_default(),
            series: media.metadata.series_name.filter(|s| !s.trim().is_empty()),
        })
    }
}

/// Publishes into an ABS library folder and asks the server to rescan.
///
/// Not `Debug`-derived: it holds the API token.
#[derive(Clone)]
pub struct AudiobookshelfLibrary {
    library_dir: PathBuf,
    client: reqwest::Client,
    base_url: String,
    library_id: String,
    token: String,
    scan_wait: Duration,
    scan_poll: Duration,
}

/// How long a request for the item list may take before the server counts as
/// unreachable.
const LIST_TIMEOUT: Duration = Duration::from_secs(5);

impl AudiobookshelfLibrary {
    /// Creates a publisher writing under `library_dir` (the library folder
    /// as this machine sees it) and rescanning library `library_id` on the
    /// server at `base_url` with the bearer `token`.
    pub fn new(
        client: reqwest::Client,
        base_url: impl Into<String>,
        library_id: impl Into<String>,
        token: impl Into<String>,
        library_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            library_dir: library_dir.into(),
            client,
            base_url: base_url.into(),
            library_id: library_id.into(),
            token: token.into(),
            scan_wait: Duration::from_secs(120),
            scan_poll: Duration::from_secs(1),
        }
    }

    /// Sets how long [`LibraryPublisher::upload`] waits for the server to
    /// list the uploaded audio after the scan request (default 120 s).
    #[must_use]
    pub const fn with_scan_wait(mut self, wait: Duration) -> Self {
        self.scan_wait = wait;
        self
    }

    /// Sets how often [`LibraryPublisher::upload`] asks while waiting
    /// (default 1 s).
    #[must_use]
    pub const fn with_scan_poll(mut self, poll: Duration) -> Self {
        self.scan_poll = poll;
        self
    }

    async fn upload_inner(
        &self,
        audio: &str,
        placement: &Placement,
    ) -> Result<String, AudiobookshelfError> {
        let root = std::path::absolute(&self.library_dir)?;
        let dest = match placement {
            Placement::New(location) => root
                .join(relative_dir(location))
                .join(file_name(location.title())),
            Placement::Existing { work, title } => {
                self.work_dir(&root, work).await?.join(file_name(title))
            }
        };

        if Path::new(audio) != dest {
            copy_verified(
                audio,
                &dest,
                AudiobookshelfError::SourceMissing {
                    path: audio.to_owned(),
                },
            )
            .await?;
        }

        let response = self
            .client
            .post(format!(
                "{}/api/libraries/{}/scan",
                self.base_url.trim_end_matches('/'),
                self.library_id
            ))
            .bearer_auth(&self.token)
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(AudiobookshelfError::ScanRejected {
                status: status.as_u16(),
                body: response.text().await.unwrap_or_default(),
            });
        }

        let published = dest.to_string_lossy().into_owned();
        self.wait_for_scan(&published).await?;
        Ok(published)
    }

    /// Polls the server's item list until it shows audio at `published`, for
    /// at most `scan_wait`. A poll that fails is retried until the deadline.
    async fn wait_for_scan(&self, published: &str) -> Result<(), AudiobookshelfError> {
        let deadline = tokio::time::Instant::now() + self.scan_wait;
        let handles = [published.to_owned()];
        loop {
            if let Ok(answers) = self.present_inner(&handles).await
                && answers.first() == Some(&true)
            {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(AudiobookshelfError::ScanNotSeen {
                    path: published.to_owned(),
                    seconds: self.scan_wait.as_secs(),
                });
            }
            tokio::time::sleep(self.scan_poll).await;
        }
    }

    /// Asks the server once for its items and answers, per handle, whether
    /// an item with audio (not marked missing) lives in the handle's folder.
    async fn present_inner(&self, published: &[String]) -> Result<Vec<bool>, AudiobookshelfError> {
        let root = std::path::absolute(&self.library_dir)?;
        let with_audio: HashSet<String> = self
            .items()
            .await?
            .into_iter()
            .filter(|item| item.is_missing != Some(true) && item.media.has_audio())
            .filter_map(|item| item.rel_path)
            .collect();
        Ok(published
            .iter()
            .map(|handle| rel_dir(&root, handle).is_some_and(|dir| with_audio.contains(&dir)))
            .collect())
    }

    async fn download_inner(published: &str) -> Result<String, AudiobookshelfError> {
        match tokio::fs::metadata(published).await {
            Ok(meta) if meta.is_file() => Ok(published.to_owned()),
            Ok(_) => Err(AudiobookshelfError::LibraryCopyMissing {
                path: published.to_owned(),
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(AudiobookshelfError::LibraryCopyMissing {
                    path: published.to_owned(),
                })
            }
            Err(e) => Err(e.into()),
        }
    }

    async fn retrieve_inner(published: &str, destination: &str) -> Result<(), AudiobookshelfError> {
        if published == destination {
            return Ok(());
        }
        copy_verified(
            published,
            Path::new(destination),
            AudiobookshelfError::LibraryCopyMissing {
                path: published.to_owned(),
            },
        )
        .await
    }

    async fn remove_inner(&self, published: &str) -> Result<(), AudiobookshelfError> {
        let root = std::path::absolute(&self.library_dir)?;
        let path = Path::new(published);
        if !path.starts_with(&root) {
            return Err(AudiobookshelfError::OutsideLibrary {
                path: published.to_owned(),
            });
        }
        match tokio::fs::remove_file(path).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        if let Some(parent) = path.parent() {
            // Refuses a non-empty folder, which is the check: a book folder
            // holding anything else is left alone.
            let _ = tokio::fs::remove_dir(parent).await;
        }
        Ok(())
    }

    /// Deletes the record of an item ABS reports missing at `old`'s folder,
    /// when `new` is in another folder and `old`'s folder is gone. Never
    /// sends `hard`, so no file is touched.
    async fn moved_inner(&self, old: &str, new: &str) -> Result<(), AudiobookshelfError> {
        let root = std::path::absolute(&self.library_dir)?;
        let Some(old_dir) = rel_dir(&root, old) else {
            return Ok(());
        };
        if rel_dir(&root, new).as_deref() == Some(old_dir.as_str()) {
            return Ok(());
        }
        if let Some(folder) = Path::new(old).parent()
            && tokio::fs::try_exists(folder).await?
        {
            // The folder still holds something (an ebook, say): the item is
            // still real.
            return Ok(());
        }
        let items = self.items().await?;
        for item in items
            .iter()
            .filter(|i| i.is_missing == Some(true) && i.rel_path.as_deref() == Some(&old_dir))
        {
            check_item_id(&item.id)?;
            let response = self
                .client
                .delete(self.api(&format!("items/{}", item.id)))
                .bearer_auth(&self.token)
                .send()
                .await?;
            let status = response.status();
            // A 404 means someone already removed it.
            if !status.is_success() && status != reqwest::StatusCode::NOT_FOUND {
                return Err(AudiobookshelfError::DeleteRejected {
                    item: item.id.clone(),
                    status: status.as_u16(),
                    body: response.text().await.unwrap_or_default(),
                });
            }
        }
        Ok(())
    }

    async fn discard_inner(audio: &str) -> Result<(), AudiobookshelfError> {
        match tokio::fs::remove_file(audio).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    fn api(&self, path: &str) -> String {
        format!("{}/api/{path}", self.base_url.trim_end_matches('/'))
    }

    /// Every item in the library, from one request.
    async fn items(&self) -> Result<Vec<ItemDto>, AudiobookshelfError> {
        let response = self
            .client
            .get(self.api(&format!(
                "libraries/{}/items?limit=0&minified=1",
                self.library_id
            )))
            .bearer_auth(&self.token)
            .timeout(LIST_TIMEOUT)
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(AudiobookshelfError::ListRejected {
                status: status.as_u16(),
                body: response.text().await.unwrap_or_default(),
            });
        }
        let page: ItemsPage = response.json().await?;
        Ok(page.results)
    }

    async fn ebooks_inner(&self) -> Result<Vec<LibraryEbook>, AudiobookshelfError> {
        let mut ebooks: Vec<LibraryEbook> = self
            .items()
            .await?
            .into_iter()
            .filter_map(ItemDto::into_ebook)
            .collect();
        ebooks.sort_by_cached_key(|e| (e.author.to_lowercase(), e.title.to_lowercase()));
        Ok(ebooks)
    }

    /// The folder, under `root`, of the library item `work`: where audio
    /// for an existing work goes. Asks the server on every call rather than
    /// remembering a path, so an item moved or renamed inside ABS is still
    /// found. Fails, never guesses, when the item is gone, is a single loose
    /// file with no folder of its own, or isn't a folder under `root`.
    async fn work_dir(&self, root: &Path, work: &str) -> Result<PathBuf, AudiobookshelfError> {
        check_item_id(work)?;
        let response = self
            .client
            .get(self.api(&format!("items/{work}")))
            .bearer_auth(&self.token)
            .send()
            .await?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(AudiobookshelfError::WorkMissing {
                work: work.to_owned(),
            });
        }
        if !status.is_success() {
            return Err(AudiobookshelfError::WorkRejected {
                work: work.to_owned(),
                status: status.as_u16(),
            });
        }
        let item: WorkDto = response.json().await?;
        if item.is_file.unwrap_or(false) {
            return Err(AudiobookshelfError::WorkIsLooseFile {
                work: work.to_owned(),
            });
        }

        let rel = item.rel_path.unwrap_or_default();
        let relative = Path::new(&rel);
        let plain = relative.components().next().is_some()
            && relative
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)));
        let dir = root.join(relative);
        let is_dir = plain
            && tokio::fs::metadata(&dir)
                .await
                .is_ok_and(|meta| meta.is_dir());
        if !is_dir {
            return Err(AudiobookshelfError::WorkFolderNotFound {
                work: work.to_owned(),
                path: rel,
            });
        }
        Ok(dir)
    }

    async fn fetch_inner(&self, item: &str, destination: &str) -> Result<(), AudiobookshelfError> {
        check_item_id(item)?;
        let mut response = self
            .client
            .get(self.api(&format!("items/{item}/ebook")))
            .bearer_auth(&self.token)
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(AudiobookshelfError::EbookRejected {
                item: item.to_owned(),
                status: status.as_u16(),
            });
        }

        let dest = Path::new(destination);
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let partial = part_path(dest);
        let written: Result<(), AudiobookshelfError> = async {
            let mut file = tokio::fs::File::create(&partial).await?;
            while let Some(chunk) = response.chunk().await? {
                file.write_all(&chunk).await?;
            }
            file.flush().await?;
            drop(file);
            tokio::fs::rename(&partial, dest).await?;
            Ok(())
        }
        .await;
        if written.is_err() {
            let _ = tokio::fs::remove_file(&partial).await;
        }
        written
    }
}

impl LibraryCatalog for AudiobookshelfLibrary {
    async fn ebooks_without_audio(&self) -> Result<Vec<LibraryEbook>, LibraryCatalogError> {
        self.ebooks_inner().await.map_err(catalog_err)
    }

    async fn fetch_ebook(&self, item: &str, destination: &str) -> Result<(), LibraryCatalogError> {
        self.fetch_inner(item, destination)
            .await
            .map_err(catalog_err)
    }
}

/// `<dest>.part`: where a file is written before it is renamed into place.
fn part_path(dest: &Path) -> PathBuf {
    let mut partial = dest.as_os_str().to_owned();
    partial.push(".part");
    PathBuf::from(partial)
}

impl LibraryPublisher for AudiobookshelfLibrary {
    async fn upload(
        &self,
        audio: &str,
        placement: &Placement,
    ) -> Result<String, LibraryPublisherError> {
        self.upload_inner(audio, placement).await.map_err(err)
    }

    async fn download(&self, published: &str) -> Result<String, LibraryPublisherError> {
        Self::download_inner(published).await.map_err(err)
    }

    async fn retrieve(
        &self,
        published: &str,
        destination: &str,
    ) -> Result<(), LibraryPublisherError> {
        Self::retrieve_inner(published, destination)
            .await
            .map_err(err)
    }

    async fn remove(&self, published: &str) -> Result<(), LibraryPublisherError> {
        self.remove_inner(published).await.map_err(err)
    }

    async fn discard(&self, audio: &str) -> Result<(), LibraryPublisherError> {
        Self::discard_inner(audio).await.map_err(err)
    }

    async fn present(&self, published: &[String]) -> Result<Vec<bool>, LibraryPublisherError> {
        self.present_inner(published).await.map_err(err)
    }

    async fn moved(&self, old: &str, new: &str) -> Result<(), LibraryPublisherError> {
        self.moved_inner(old, new).await.map_err(err)
    }
}

/// The library-relative folder of the audio at `published`, as the server
/// writes `relPath` (forward slashes), or `None` if `published` isn't a file
/// inside the library folder. Built from path components, never by string
/// replacement on the whole path.
fn rel_dir(root: &Path, published: &str) -> Option<String> {
    let relative = Path::new(published).strip_prefix(root).ok()?;
    let folder = relative.parent()?;
    let mut parts = Vec::new();
    for c in folder.components() {
        match c {
            Component::Normal(name) => parts.push(name.to_str()?),
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Copies `source` to `dest` so that `dest` appears only once complete:
/// into `<dest>.part`, size-checked, then renamed. Creates `dest`'s parent.
/// `missing` is returned if `source` doesn't exist.
async fn copy_verified(
    source: &str,
    dest: &Path,
    missing: AudiobookshelfError,
) -> Result<(), AudiobookshelfError> {
    let expected = match tokio::fs::metadata(source).await {
        Ok(meta) => meta.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(missing),
        Err(e) => return Err(e.into()),
    };

    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let partial = part_path(dest);
    if let Err(e) = copy_contents(source, &partial).await {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(e.into());
    }
    let actual = tokio::fs::metadata(&partial).await?.len();
    if actual != expected {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(AudiobookshelfError::SizeMismatch {
            path: source.to_owned(),
            expected,
            actual,
        });
    }
    if let Err(e) = tokio::fs::rename(&partial, dest).await {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(e.into());
    }
    Ok(())
}

/// Copies `source`'s bytes into a new file at `dest`, and nothing else.
///
/// Not `tokio::fs::copy`: that also copies the source's permission bits,
/// and a library folder on an SMB share mounted through GVFS refuses
/// `chmod` with `EOPNOTSUPP` (os error 95), failing the whole copy. The new
/// file takes the destination's default mode instead.
async fn copy_contents(source: &str, dest: &Path) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt as _;

    let mut from = tokio::fs::File::open(source).await?;
    let mut to = tokio::fs::File::create(dest).await?;
    tokio::io::copy(&mut from, &mut to).await?;
    to.flush().await
}

const FORBIDDEN: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];
const MAX_COMPONENT_CHARS: usize = 120;

/// Makes `raw` one safe path component on Windows, SMB, and Linux.
fn component(raw: &str) -> String {
    let replaced: String = raw
        .chars()
        .map(|c| {
            if FORBIDDEN.contains(&c) || c < ' ' {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trim = |s: &str| {
        s.trim_end_matches(['.', ' '])
            .trim_start_matches(' ')
            .to_owned()
    };
    let trimmed = trim(&replaced);
    let truncated: String = trimmed.chars().take(MAX_COMPONENT_CHARS).collect();
    let mut out = trim(&truncated);
    if out.is_empty() {
        "_".clone_into(&mut out);
    }
    let stem = out.split('.').next().unwrap_or_default();
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem)) {
        out.push('_');
    }
    out
}

/// The book's folder, relative to the library root.
fn relative_dir(location: &ShelfLocation) -> PathBuf {
    let mut dir = PathBuf::from(component(location.author()));
    let title = component(location.title());
    match location.series() {
        Some(series) => {
            dir.push(component(series.name()));
            match series.sequence() {
                Some(n) => dir.push(format!("Vol {n} - {title}")),
                None => dir.push(title),
            }
        }
        None => dir.push(title),
    }
    dir
}

/// The m4b's file name inside the book's folder.
fn file_name(title: &str) -> String {
    format!("{}.m4b", component(title))
}

/// Refuses an id that can't be one of ABS's. The id becomes a URL path
/// segment; ABS ids are UUIDs (older servers: `li_` plus letters and digits).
fn check_item_id(item: &str) -> Result<(), AudiobookshelfError> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if item.is_empty() || !item.chars().all(plain) {
        return Err(AudiobookshelfError::InvalidItemId {
            item: item.to_owned(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use domain::publication::ShelfSeries;

    use super::*;

    #[test]
    fn forbidden_characters_become_underscores() {
        assert_eq!(component(r#"a<b>c:d"e/f\g|h?i*j"#), "a_b_c_d_e_f_g_h_i_j");
        assert_eq!(component("tab\there"), "tab_here");
    }

    #[test]
    fn trailing_dots_and_spaces_are_trimmed() {
        assert_eq!(component("Title. . "), "Title");
        assert_eq!(component("  Title"), "Title");
    }

    #[test]
    fn reserved_names_get_a_suffix() {
        assert_eq!(component("CON"), "CON_");
        assert_eq!(component("com1.txt"), "com1.txt_");
        assert_eq!(component("Console"), "Console");
    }

    #[test]
    fn empty_becomes_underscore() {
        assert_eq!(component(""), "_");
        assert_eq!(component(" . "), "_");
    }

    #[test]
    fn long_multibyte_names_truncate_on_a_char_boundary() {
        let long = "é".repeat(200);
        let out = component(&long);
        assert_eq!(out.chars().count(), MAX_COMPONENT_CHARS);
    }

    #[test]
    fn relative_dir_shapes() {
        let ordered = ShelfLocation::new(
            "Jane Doe",
            "First Light",
            Some(ShelfSeries::new("The Saga", NonZeroU32::new(2)).unwrap()),
        )
        .unwrap();
        assert_eq!(
            relative_dir(&ordered),
            Path::new("Jane Doe")
                .join("The Saga")
                .join("Vol 2 - First Light")
        );
        assert_eq!(file_name(ordered.title()), "First Light.m4b");

        let unordered = ShelfLocation::new(
            "Jane Doe",
            "First Light",
            Some(ShelfSeries::new("The Saga", None).unwrap()),
        )
        .unwrap();
        assert_eq!(
            relative_dir(&unordered),
            Path::new("Jane Doe").join("The Saga").join("First Light")
        );

        let none = ShelfLocation::new("Jane Doe", "First Light", None).unwrap();
        assert_eq!(
            relative_dir(&none),
            Path::new("Jane Doe").join("First Light")
        );
    }
}
