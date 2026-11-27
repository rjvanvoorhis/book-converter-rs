//! Minimal HATEOAS support, applied uniformly across every route module:
//!
//! - Every resource response carries a `_links` array (at least a `self`
//!   link, plus whatever related resources/actions apply) so a client can
//!   navigate without hard-coding this API's URL structure.
//! - Every collection response is wrapped in `{"data": [...], "total":
//!   ..., "page": ..., "_links": [...]}` rather than a bare JSON array, so
//!   a collection can be paged without changing its shape. A paged
//!   collection ([`Collection::paged`], so far only `GET /books`) reports
//!   the whole listing's `total`, its `page` and `per_page`, and `prev` /
//!   `next` links where those pages exist. The rest still return their full
//!   result set as page 1, with no `per_page`.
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
    /// How many items the whole collection holds, across every page.
    pub total: u64,
    pub page: u32,
    /// The page size; absent on a collection that isn't paged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_page: Option<u32>,
    #[serde(rename = "_links")]
    pub links: Links,
}

impl<T> Collection<T> {
    /// Wraps `data` as page 1 of (currently) its own entire result set, with
    /// a `self` link at `self_href`.
    #[must_use]
    pub fn new(data: Vec<T>, self_href: impl Into<String>) -> Self {
        let total = data.len() as u64;
        Self {
            data,
            total,
            page: 1,
            per_page: None,
            links: Links::just_self(self_href),
        }
    }

    /// Wraps `data` as page `page` (1-based) of a collection of `total`
    /// items served `per_page` at a time from `base_href`. Adds `prev` and
    /// `next` links where those pages hold something.
    #[must_use]
    pub fn paged(data: Vec<T>, total: u64, page: u32, per_page: u32, base_href: &str) -> Self {
        let href = |n: u32| format!("{base_href}?page={n}&per_page={per_page}");
        let mut links = vec![Link::get("self", href(page))];
        if page > 1 {
            links.push(Link::get("prev", href(page - 1)));
        }
        if u64::from(page) * u64::from(per_page) < total {
            links.push(Link::get("next", href(page + 1)));
        }
        Self {
            data,
            total,
            page,
            per_page: Some(per_page),
            links: Links(links),
        }
    }
}
