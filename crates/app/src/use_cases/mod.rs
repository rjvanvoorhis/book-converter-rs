//! Use cases: one struct holding its ports (or a function taking `&impl
//! Port`) per use case, orchestration only. Decisions stay in `domain`'s pure
//! functions — a use case fetches, calls a pure function, persists.

pub mod audit;
pub mod catalog;
pub mod job_control;
pub mod jobs;
pub mod library;
pub mod library_import;
pub mod library_state;
pub mod narration;
pub mod speakers;
