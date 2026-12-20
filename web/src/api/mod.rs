//! A thin HTTP client over `adapter-http`'s REST API. DTOs here are plain
//! `serde` structs mirroring that crate's own `Serialize` response shapes —
//! the same "DTOs live at the edge" rule the backend follows, just applied
//! at the browser edge too. This module never imports `domain`/`app` (this
//! package has no dependency on either, by design — see `docs/architecture.md`).

pub mod audit;
pub mod jobs;
pub mod library;
pub mod library_ebooks;
pub mod narration;
pub mod speakers;
pub mod uploads;

use gloo_net::http::{Method, RequestBuilder};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

/// The running `bin` server's base URL, fixed at build time: the
/// `FORGE_API_BASE` environment variable seen by `trunk serve`/`trunk build`
/// (e.g. `FORGE_API_BASE=http://192.168.0.200:3000 trunk serve`, or a line in
/// the repo's `.env`, which `cargo xtask` exports to `trunk`). Unset, it is
/// `bin`'s default address. No trailing slash: paths are appended as
/// `/jobs`, `/clips/...`. Cargo rebuilds the UI when the variable changes.
pub const API_BASE: &str = match option_env!("FORGE_API_BASE") {
    Some(base) => base,
    None => "http://127.0.0.1:3000",
};

/// A failed API call: either the network/transport failed, or the server
/// responded with a non-2xx status and (usually) a `{"error": "..."}` body.
#[derive(Debug, Clone)]
pub struct ApiError(pub String);

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Deserialize)]
struct ErrorBody {
    error: String,
}

/// One HATEOAS link, mirroring `adapter_http::hal::Link`. Fields beyond
/// `rel`/`href` are kept even where unused today — this mirrors the full
/// server DTO shape, not just what the current pages happen to display.
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Link {
    pub rel: String,
    pub href: String,
    pub method: String,
}

/// A collection response, mirroring `adapter_http::hal::Collection`.
#[derive(Debug, Clone, Deserialize)]
pub struct Collection<T> {
    pub data: Vec<T>,
    #[allow(dead_code)]
    pub total: usize,
    #[serde(rename = "_links")]
    #[allow(dead_code)]
    pub links: Vec<Link>,
}

fn to_result(status: u16, text: String) -> Result<String, ApiError> {
    if (200..300).contains(&status) {
        Ok(text)
    } else {
        let message = serde_json::from_str::<ErrorBody>(&text)
            .map(|b| b.error)
            .unwrap_or(text);
        Err(ApiError(format!("{status}: {message}")))
    }
}

async fn send(method: Method, path: &str, body: Option<String>) -> Result<String, ApiError> {
    let url = format!("{API_BASE}{path}");
    let mut req = RequestBuilder::new(&url).method(method);
    if body.is_some() {
        req = req.header("content-type", "application/json");
    }
    let req = match body {
        Some(b) => req.body(b).map_err(|e| ApiError(e.to_string()))?,
        None => req.build().map_err(|e| ApiError(e.to_string()))?,
    };
    let resp = req.send().await.map_err(|e| ApiError(e.to_string()))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    to_result(status, text)
}

/// Like [`send`], but posts a `multipart/form-data` body (a `FormData`
/// built from a browser `File`/`FileList`) instead of JSON — used only for
/// uploads, where the body is file bytes rather than a serializable DTO.
/// The browser sets its own `Content-Type` (including the multipart
/// boundary) for a `FormData` body, so this deliberately doesn't set one
/// itself the way [`send`] does for JSON.
async fn send_multipart(path: &str, form: web_sys::FormData) -> Result<String, ApiError> {
    let url = format!("{API_BASE}{path}");
    let req = RequestBuilder::new(&url)
        .method(Method::POST)
        .body(form)
        .map_err(|e| ApiError(e.to_string()))?;
    let resp = req.send().await.map_err(|e| ApiError(e.to_string()))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    to_result(status, text)
}

fn parse<T: DeserializeOwned>(text: &str) -> Result<T, ApiError> {
    serde_json::from_str(text).map_err(|e| ApiError(format!("decoding response: {e}")))
}

pub(crate) async fn get<T: DeserializeOwned>(path: &str) -> Result<T, ApiError> {
    parse(&send(Method::GET, path, None).await?)
}

/// Like [`get`], but a 404 maps to `Ok(None)` instead of an error — for
/// resources this API documents as "doesn't exist yet" rather than a real
/// failure (a transcript with no analysis/review yet, etc).
pub(crate) async fn get_optional<T: DeserializeOwned>(path: &str) -> Result<Option<T>, ApiError> {
    match send(Method::GET, path, None).await {
        Ok(text) => Ok(Some(parse(&text)?)),
        Err(ApiError(msg)) if msg.starts_with("404") => Ok(None),
        Err(e) => Err(e),
    }
}

pub(crate) async fn post<B: Serialize, T: DeserializeOwned>(
    path: &str,
    body: &B,
) -> Result<T, ApiError> {
    let body = serde_json::to_string(body).map_err(|e| ApiError(e.to_string()))?;
    parse(&send(Method::POST, path, Some(body)).await?)
}

/// A `POST` with no body, for an action its URL fully describes.
pub(crate) async fn post_empty<T: DeserializeOwned>(path: &str) -> Result<T, ApiError> {
    parse(&send(Method::POST, path, None).await?)
}

pub(crate) async fn post_multipart<T: DeserializeOwned>(
    path: &str,
    form: web_sys::FormData,
) -> Result<T, ApiError> {
    parse(&send_multipart(path, form).await?)
}

pub(crate) async fn put<B: Serialize, T: DeserializeOwned>(
    path: &str,
    body: &B,
) -> Result<T, ApiError> {
    let body = serde_json::to_string(body).map_err(|e| ApiError(e.to_string()))?;
    parse(&send(Method::PUT, path, Some(body)).await?)
}

pub(crate) async fn patch<B: Serialize, T: DeserializeOwned>(
    path: &str,
    body: &B,
) -> Result<T, ApiError> {
    let body = serde_json::to_string(body).map_err(|e| ApiError(e.to_string()))?;
    parse(&send(Method::PATCH, path, Some(body)).await?)
}

pub(crate) async fn delete(path: &str) -> Result<(), ApiError> {
    send(Method::DELETE, path, None).await.map(|_| ())
}

/// The URL a browser `<audio>` element's `src` can point at directly for a
/// clip's rendered bytes (`GET /clips/{id}/audio`).
#[must_use]
pub fn clip_audio_url(clip_id: &str) -> String {
    format!("{API_BASE}/clips/{clip_id}/audio")
}

/// The URL a browser `<audio>` element's `src` can point at directly for a
/// voice's rendered sample clip (`GET /engines/{engine}/voices/{voice}/sample/audio`).
/// Only meaningful once a sample actually exists — see
/// `narration::Voice::has_sample`.
#[must_use]
pub fn voice_sample_audio_url(engine: &str, voice: &str) -> String {
    format!("{API_BASE}/engines/{engine}/voices/{voice}/sample/audio")
}
