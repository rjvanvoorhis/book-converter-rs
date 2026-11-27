//! Persistence for Audiobook Forge: [`SqliteStore`], a SQLite-backed
//! document store — one `(id, json)` table per entity, since none of these
//! need real relational queries — implementing every repository port in
//! `app::ports::persistence` (`Book`, `Series`, `Speaker`, `Attribution`,
//! `Casting`, `PronunciationDict`, `Transcript`, `FinalizedAudio`,
//! `Analysis`, `Review`, `LibraryEntry`, plus `Job`) and the `BookOverviews`
//! read port, [`InMemoryJobQueue`],
//! [`FileClipStore`] (clip paths as a pure function of their `ClipRef`), and
//! [`FileVoiceSampleStore`] (sample paths as a pure function of a
//! `(EngineId, VoiceId)` pair).

mod analysis;
mod attribution;
mod book;
mod casting;
mod clip;
mod finalized_audio;
mod job;
mod library_entry;
mod markup;
mod overview;
mod pronunciation_dict;
mod queue;
mod review;
mod series;
mod speaker;
mod store;
mod transcript;
mod voice_sample;

pub use clip::FileClipStore;
pub use queue::InMemoryJobQueue;
pub use store::{SqliteStore, StoreError};
pub use voice_sample::FileVoiceSampleStore;
