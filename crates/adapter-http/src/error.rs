//! `ApiError`: a single `IntoResponse` type every handler's `Result` ends
//! in. Each use case's own error enum gets a `From<XError> for ApiError`
//! impl, defined next to the handler that needs it (not centralized here),
//! mapping each variant to the right status code — not-found to 404,
//! domain validation to 400, an invalid job transition to 409, an opaque
//! backing-store failure to 500.

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

/// An error response: a status code plus a human-readable message, rendered
/// as `{"error": "..."}`.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    /// The requested resource doesn't exist.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: message.into(),
        }
    }

    /// The request itself is invalid (failed validation, a malformed id, ...).
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    /// The request is well-formed but conflicts with the resource's current
    /// state (e.g. cancelling an already-finished job).
    pub fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
        }
    }

    /// A server this one depends on (the audiobook library) refused the
    /// request or couldn't be reached.
    pub fn bad_gateway(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_GATEWAY,
            message: message.into(),
        }
    }

    /// An adapter (database, queue, filesystem, ...) failed.
    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ErrorBody {
                error: self.message,
            }),
        )
            .into_response()
    }
}
