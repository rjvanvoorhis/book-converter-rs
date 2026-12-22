//! A REST API over every `app`-layer use case that's actually built, via
//! `axum`. Resources are nouns, HTTP methods are the verbs, collections are
//! wrapped (`{"data": [...], "total", "page", "_links"}`), every resource
//! carries `_links` (HATEOAS), and every resource's own identifier is a
//! plain `id` field — never e.g. `book_id`.
//!
//! See `docs/architecture.md`'s Decisions for which ports lack a real
//! adapter yet (`Series`/`Speaker`/`Attribution`/`Casting`/
//! `PronunciationDict`/`Analysis`/`Review` repositories, speaker
//! detection, audio analysis) and are backed by `app::testing`'s
//! never-persisted in-memory fakes instead — a documented, called-out
//! simplification, same as `bin`'s one-shot CLI pipeline already uses,
//! not a silent gap.
//!
//! `/clips/{id}/audio` and `/transcripts/{id}/audio/file` are the only two
//! routes that serve raw bytes rather than a JSON DTO: `GET /clips/{id}`
//! and `GET /transcripts/{id}/audio` only ever return a `handle`/`path`
//! string (a local filesystem path, per `domain`'s "large data by handle"
//! decision), which isn't fetchable from a browser — a UI that wants to
//! actually play a clip needs these instead. They stream the file from
//! disk and honor `Range` requests, so a player can seek in (and a browser
//! can resume downloading) a multi-gigabyte m4b. The router also carries a
//! permissive CORS layer, since a browser UI is necessarily served from a
//! different origin than this API (no auth exists anywhere in this API
//! yet, so this isn't loosening anything that was ever tightened).

pub mod dynports;
pub mod error;
pub mod hal;
pub mod ids;
pub mod parse;
pub mod routes;
pub mod state;
pub mod worker;

use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{get, post, put},
};
use tower_http::cors::CorsLayer;

pub use state::AppState;

/// Builds the full router over every resource this API exposes.
#[allow(clippy::too_many_lines)]
pub fn router(state: AppState) -> Router {
    Router::new()
        .route(
            "/jobs",
            post(routes::jobs::create_job).get(routes::jobs::list_jobs),
        )
        .route(
            "/uploads",
            post(routes::uploads::create_upload)
                .layer(DefaultBodyLimit::max(routes::uploads::MAX_UPLOAD_BYTES)),
        )
        .route(
            "/jobs/{id}",
            get(routes::jobs::get_job)
                .patch(routes::jobs::update_job)
                .delete(routes::jobs::delete_job),
        )
        .route("/books", get(routes::library::list_books))
        .route("/books/{id}", get(routes::library::get_book))
        .route("/books/{id}/chapters", get(routes::library::list_chapters))
        .route(
            "/books/{id}/chapters/{index}",
            put(routes::library::rename_chapter),
        )
        .route("/books/{id}/tags", put(routes::library::put_tags))
        .route(
            "/books/{id}/library-link",
            get(routes::library::get_library_link).put(routes::library::put_library_link),
        )
        .route(
            "/books/{id}/attribution",
            get(routes::speakers::get_attribution),
        )
        .route(
            "/books/{id}/transcripts",
            get(routes::library::list_transcripts_for_book),
        )
        .route(
            "/series",
            post(routes::library::create_series).get(routes::library::list_series),
        )
        .route(
            "/series/{id}",
            get(routes::library::get_series)
                .patch(routes::library::update_series)
                .delete(routes::library::delete_series),
        )
        .route(
            "/series/{id}/books",
            post(routes::library::add_book_to_series),
        )
        .route("/series/{id}/order", put(routes::library::reorder_series))
        .route(
            "/library/ebooks",
            get(routes::library_ebooks::list_library_ebooks),
        )
        .route(
            "/library/ebooks/{id}/imports",
            post(routes::library_ebooks::create_library_import),
        )
        .route(
            "/speakers",
            post(routes::speakers::create_speaker).get(routes::speakers::list_speakers),
        )
        .route(
            "/speakers/{id}",
            get(routes::speakers::get_speaker).patch(routes::speakers::update_speaker),
        )
        .route(
            "/speakers/{id}/aliases",
            post(routes::speakers::create_alias),
        )
        .route(
            "/speakers/{id}/merges",
            post(routes::speakers::create_merge),
        )
        .route(
            "/dicts",
            post(routes::narration::create_dict).get(routes::narration::list_dicts),
        )
        .route(
            "/dicts/{id}",
            get(routes::narration::get_dict)
                .put(routes::narration::replace_dict)
                .delete(routes::narration::delete_dict),
        )
        .route("/engines", get(routes::narration::list_engines))
        .route("/engines/{id}/voices", get(routes::narration::list_voices))
        .route(
            "/engines/{engine}/voices/{voice}/sample/audio",
            get(routes::narration::get_voice_sample_audio),
        )
        .route(
            "/engines/{id}/voice-refreshes",
            post(routes::narration::create_voice_refresh),
        )
        .route("/engines/{id}/casting", get(routes::narration::get_casting))
        .route(
            "/engines/{engine}/casting/{speaker}",
            put(routes::narration::assign_voice).delete(routes::narration::unassign_voice),
        )
        .route(
            "/transcripts/{id}",
            get(routes::audit::get_transcript).delete(routes::audit::delete_transcript),
        )
        .route("/clips/{id}", get(routes::audit::get_clip))
        .route("/clips/{id}/audio", get(routes::audit::get_clip_audio))
        .route(
            "/transcripts/{id}/analysis",
            get(routes::audit::get_analysis),
        )
        .route(
            "/transcripts/{id}/audio",
            get(routes::audit::get_finalized_audio),
        )
        .route(
            "/transcripts/{id}/audio/file",
            get(routes::audit::get_finalized_audio_file),
        )
        .route("/transcripts/{id}/review", get(routes::audit::get_review))
        .route(
            "/transcripts/{id}/review/{segment_id}",
            put(routes::audit::update_segment_review),
        )
        .with_state(state)
        .layer(CorsLayer::permissive())
}
