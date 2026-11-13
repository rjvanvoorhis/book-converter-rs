//! A random-`Uuid`-backed `IdGenerator`. Lives here (rather than `bin`)
//! because [`crate::state::AppState`] needs a concrete field type for it,
//! and adapter crates can't depend on `bin` (wrong dependency direction) —
//! `bin`'s one-shot CLI pipeline imports this same type rather than keeping
//! its own copy, so both modes mint ids the same way.
//!
//! Deliberately *not* `app::testing::SequentialIds`: that counter resets to
//! zero every process start, which would mint colliding ids across separate
//! runs against the same persisted `adapter_store::SqliteStore` — fine for
//! an in-memory test, a real bug against durable storage.

use app::ports::system::IdGenerator;
use domain::ids::{BookId, ClipRef, DictId, JobId, SeriesId, SpeakerId, TranscriptId};
use uuid::Uuid;

/// Mints fresh, random (`Uuid::new_v4`) ids.
#[derive(Debug, Default, Clone, Copy)]
pub struct RandomIds;

impl IdGenerator for RandomIds {
    fn new_speaker_id(&self) -> SpeakerId {
        SpeakerId::from_uuid(Uuid::new_v4())
    }

    fn new_series_id(&self) -> SeriesId {
        SeriesId::from_uuid(Uuid::new_v4())
    }

    fn new_dict_id(&self) -> DictId {
        DictId::from_uuid(Uuid::new_v4())
    }

    fn new_job_id(&self) -> JobId {
        JobId::from_uuid(Uuid::new_v4())
    }

    fn new_book_id(&self) -> BookId {
        BookId::from_uuid(Uuid::new_v4())
    }

    fn new_clip_ref(&self) -> ClipRef {
        ClipRef::from_uuid(Uuid::new_v4())
    }

    fn new_transcript_id(&self) -> TranscriptId {
        TranscriptId::from_uuid(Uuid::new_v4())
    }
}
