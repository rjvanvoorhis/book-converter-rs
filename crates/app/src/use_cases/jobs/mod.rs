//! The job-backed pipeline: a `Start*` (preflight, persist, enqueue) and
//! `Run*` (worker-called, resumable) half per job kind. Round 7 of the
//! app-layer backlog, built in `JobKind` order since each depends on the
//! previous (`GenerateAudiobook` needs an extracted `Book`, `FinalizeAudiobook`
//! needs a rendered `Transcript`, ...).

pub mod analyze_segments;
pub mod clean_segments;
pub mod extract_book;
pub mod extract_speakers;
pub mod finalize_audiobook;
pub mod generate_audiobook;
pub mod generate_sample;
pub mod regenerate_segments;
