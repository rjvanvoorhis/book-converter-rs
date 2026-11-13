//! Parses path/body id strings into `domain` id types, as `ApiError::bad_request`
//! on failure — the HTTP boundary's equivalent of `domain`'s own `parse`
//! constructors, since every id crosses this boundary as plain JSON text.

use domain::ids::{EmptyId, EngineId, VoiceId};
use uuid::Uuid;

use crate::error::ApiError;

/// Parses `raw` as a `Uuid` and wraps it via `ctor`, for the `Uuid`-backed id
/// types (`BookId`, `SeriesId`, `SpeakerId`, `DictId`, `TranscriptId`,
/// `ClipRef`, `JobId`).
///
/// # Errors
/// [`ApiError::bad_request`] if `raw` isn't a valid UUID.
pub fn uuid_id<T>(raw: &str, ctor: impl FnOnce(Uuid) -> T) -> Result<T, ApiError> {
    Uuid::parse_str(raw)
        .map(ctor)
        .map_err(|e| ApiError::bad_request(format!("invalid id {raw:?}: {e}")))
}

fn opaque_id<T>(raw: &str, parse: impl FnOnce(&str) -> Result<T, EmptyId>) -> Result<T, ApiError> {
    parse(raw).map_err(|e| ApiError::bad_request(e.to_string()))
}

/// Parses `raw` as an [`EngineId`].
///
/// # Errors
/// [`ApiError::bad_request`] if `raw` is empty.
pub fn engine_id(raw: &str) -> Result<EngineId, ApiError> {
    opaque_id(raw, |s| EngineId::parse(s))
}

/// Parses `raw` as a [`VoiceId`].
///
/// # Errors
/// [`ApiError::bad_request`] if `raw` is empty.
pub fn voice_id(raw: &str) -> Result<VoiceId, ApiError> {
    opaque_id(raw, |s| VoiceId::parse(s))
}
