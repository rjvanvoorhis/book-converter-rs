//! Minimal HATEOAS support, applied uniformly across every route module:
//!
//! - Every resource response carries a `_links` array (at least a `self`
//!   link, plus whatever related resources/actions apply) so a client can
//!   navigate without hard-coding this API's URL structure.
//! - Every collection response is wrapped in `{"data": [...], "total":
//!   ..., "page": ..., "_links": [...]}` rather than a bare JSON array, so
//!   pagination can be added later without an incompatible response shape
//!   change. None of this API's `List*` use cases paginate server-side yet
//!   (each returns its full result set), so `page` is always `1` and
//!   `total` always equals `data.len()` for now — the wrapper shape is
//!   forward-compatible with real pagination once a use case needs it.
//! - Every resource-shaped DTO's own identifier field is named plainly
//!   `id`, never e.g. `book_id` — the caller already knows which kind of
//!   id it is from the endpoint it called.
//!
//! Hrefs are path-relative (`/books/{id}`, not an absolute URL): this
//! server doesn't track its own externally-visible host/port, and a
//! relative href resolves correctly against whatever origin the client
//! actually used to reach it.

use serde::Serialize;

/// One HATEOAS link: a relation name, the (path-relative) URL, and the
/// HTTP method a client should use against it.
#[derive(Debug, Clone, Serialize)]
pub struct Link {
    pub rel: String,
    pub href: String,
    pub method: String,
}

impl Link {
    #[must_use]
    pub fn new(rel: impl Into<String>, href: impl Into<String>, method: impl Into<String>) -> Self {
        Self {
            rel: rel.into(),
            href: href.into(),
            method: method.into(),
        }
    }

    /// A `GET` link — the common case (`self`, and most "see related
    /// resource" links).
    #[must_use]
    pub fn get(rel: impl Into<String>, href: impl Into<String>) -> Self {
        Self::new(rel, href, "GET")
    }
}

/// A resource's `_links` array.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Links(pub Vec<Link>);

impl Links {
    /// A `_links` array with just a `self` link — the minimum every
    /// resource gets.
    #[must_use]
    pub fn just_self(href: impl Into<String>) -> Self {
        Self(vec![Link::get("self", href)])
    }
}

impl FromIterator<Link> for Links {
    fn from_iter<I: IntoIterator<Item = Link>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

/// A collection response: `data` plus pagination metadata and `_links`.
#[derive(Serialize)]
pub struct Collection<T> {
    pub data: Vec<T>,
    pub total: usize,
    pub page: u32,
    #[serde(rename = "_links")]
    pub links: Links,
}

impl<T> Collection<T> {
    /// Wraps `data` as page 1 of (currently) its own entire result set, with
    /// a `self` link at `self_href`.
    #[must_use]
    pub fn new(data: Vec<T>, self_href: impl Into<String>) -> Self {
        let total = data.len();
        Self {
            data,
            total,
            page: 1,
            links: Links::just_self(self_href),
        }
    }
}
