//! Id generation for entities created by a use case (`domain` never generates
//! ids itself). A `Clock` port is deliberately not here yet: no current
//! domain type takes a timestamp, so there's no consumer to design it for —
//! see `docs/architecture.md`'s Open questions.

use domain::ids::{BookId, ClipRef, DictId, JobId, SeriesId, SpeakerId, TranscriptId};

/// Mints fresh ids for newly created entities. Grown one method at a time,
/// as the use case that needs each id type is built — see
/// `docs/architecture.md`'s Decisions.
///
/// Not `async`: generating an id (a random UUID, or an in-memory counter) is
/// CPU-only, never I/O.
pub trait IdGenerator {
    /// Mints a fresh, unused [`SpeakerId`].
    fn new_speaker_id(&self) -> SpeakerId;

    /// Mints a fresh, unused [`SeriesId`].
    fn new_series_id(&self) -> SeriesId;

    /// Mints a fresh, unused [`DictId`].
    fn new_dict_id(&self) -> DictId;

    /// Mints a fresh, unused [`JobId`].
    fn new_job_id(&self) -> JobId;

    /// Mints a fresh, unused [`BookId`].
    fn new_book_id(&self) -> BookId;

    /// Mints a fresh, unused [`ClipRef`].
    fn new_clip_ref(&self) -> ClipRef;

    /// Mints a fresh, unused [`TranscriptId`].
    fn new_transcript_id(&self) -> TranscriptId;
}

// Lets a use case hold `R: IdGenerator` by value while callers pass a shared
// `&SomeConcreteGenerator` — the same forwarding impl every port in this
// module gets, so one fake can be borrowed by several use cases in a test.
impl<T: IdGenerator> IdGenerator for &T {
    fn new_speaker_id(&self) -> SpeakerId {
        (**self).new_speaker_id()
    }

    fn new_series_id(&self) -> SeriesId {
        (**self).new_series_id()
    }

    fn new_dict_id(&self) -> DictId {
        (**self).new_dict_id()
    }

    fn new_job_id(&self) -> JobId {
        (**self).new_job_id()
    }

    fn new_book_id(&self) -> BookId {
        (**self).new_book_id()
    }

    fn new_clip_ref(&self) -> ClipRef {
        (**self).new_clip_ref()
    }

    fn new_transcript_id(&self) -> TranscriptId {
        (**self).new_transcript_id()
    }
}
