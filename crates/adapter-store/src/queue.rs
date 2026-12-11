//! `JobQueue`, backed by in-memory maps rather than `SQLite`.
//!
//! Kept as its own small type rather than folded into [`crate::store::SqliteStore`]:
//! it isn't SQL-backed, so bundling it into that struct would mix unrelated
//! state for no benefit — every use case already takes its ports
//! separately, so a caller passing one more small object costs nothing.
//!
//! Durability doesn't matter yet: there's no separate async worker process
//! reading this back later — the pipeline is driven by calling each `Run*`
//! directly after its `Start*` in the same process (see `docs/architecture.md`).
//! This exists to satisfy `Start*`'s port bound and make what was enqueued
//! observable, the same role `app::testing::InMemoryJobQueue` plays for
//! tests — this is that same shape, as a real (if not-yet-durable) adapter.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

use app::ports::{
    extraction::ExtractionSource,
    jobs::{JobQueue, JobQueueError},
};
use domain::{
    generation::GenerateParams,
    ids::{BookId, EngineId, JobId, TranscriptId, VoiceId},
    publication::PublishParams,
    regeneration::RegenerateParams,
};

/// An in-memory [`JobQueue`]. See the module doc comment for why this isn't
/// SQLite-backed yet.
#[derive(Default)]
pub struct InMemoryJobQueue {
    cancelled: Mutex<BTreeSet<JobId>>,
    extract_book: Mutex<BTreeMap<JobId, ExtractionSource>>,
    extract_speakers: Mutex<BTreeMap<JobId, BookId>>,
    generate_audiobook: Mutex<BTreeMap<JobId, GenerateParams>>,
    analyze_segments: Mutex<BTreeMap<JobId, TranscriptId>>,
    finalize_audiobook: Mutex<BTreeMap<JobId, TranscriptId>>,
    generate_sample: Mutex<BTreeMap<JobId, (EngineId, VoiceId)>>,
    regenerate_segments: Mutex<BTreeMap<JobId, RegenerateParams>>,
    publish_audiobook: Mutex<BTreeMap<JobId, PublishParams>>,
    update_book: Mutex<BTreeMap<JobId, (BookId, ExtractionSource, bool)>>,
    extend_transcript: Mutex<BTreeMap<JobId, TranscriptId>>,
}

impl InMemoryJobQueue {
    /// Returns `true` if [`JobQueue::cancel`] has been called for `id`.
    ///
    /// # Panics
    /// If the internal lock is poisoned.
    #[must_use]
    pub fn was_cancelled(&self, id: JobId) -> bool {
        self.cancelled
            .lock()
            .expect("queue mutex poisoned")
            .contains(&id)
    }
}

impl JobQueue for InMemoryJobQueue {
    async fn enqueue_extract_book(
        &self,
        job: JobId,
        source: ExtractionSource,
    ) -> Result<(), JobQueueError> {
        self.extract_book
            .lock()
            .expect("queue mutex poisoned")
            .insert(job, source);
        Ok(())
    }

    async fn enqueue_extract_speakers(
        &self,
        job: JobId,
        book: BookId,
    ) -> Result<(), JobQueueError> {
        self.extract_speakers
            .lock()
            .expect("queue mutex poisoned")
            .insert(job, book);
        Ok(())
    }

    async fn enqueue_generate_audiobook(
        &self,
        job: JobId,
        params: GenerateParams,
    ) -> Result<(), JobQueueError> {
        self.generate_audiobook
            .lock()
            .expect("queue mutex poisoned")
            .insert(job, params);
        Ok(())
    }

    async fn enqueue_analyze_segments(
        &self,
        job: JobId,
        transcript: TranscriptId,
    ) -> Result<(), JobQueueError> {
        self.analyze_segments
            .lock()
            .expect("queue mutex poisoned")
            .insert(job, transcript);
        Ok(())
    }

    async fn enqueue_finalize_audiobook(
        &self,
        job: JobId,
        transcript: TranscriptId,
    ) -> Result<(), JobQueueError> {
        self.finalize_audiobook
            .lock()
            .expect("queue mutex poisoned")
            .insert(job, transcript);
        Ok(())
    }

    async fn enqueue_generate_sample(
        &self,
        job: JobId,
        engine: EngineId,
        voice: VoiceId,
    ) -> Result<(), JobQueueError> {
        self.generate_sample
            .lock()
            .expect("queue mutex poisoned")
            .insert(job, (engine, voice));
        Ok(())
    }

    async fn enqueue_regenerate_segments(
        &self,
        job: JobId,
        params: RegenerateParams,
    ) -> Result<(), JobQueueError> {
        self.regenerate_segments
            .lock()
            .expect("queue mutex poisoned")
            .insert(job, params);
        Ok(())
    }

    async fn enqueue_publish_audiobook(
        &self,
        job: JobId,
        params: PublishParams,
    ) -> Result<(), JobQueueError> {
        self.publish_audiobook
            .lock()
            .expect("queue mutex poisoned")
            .insert(job, params);
        Ok(())
    }

    async fn enqueue_update_book(
        &self,
        job: JobId,
        book: BookId,
        source: ExtractionSource,
        dry_run: bool,
    ) -> Result<(), JobQueueError> {
        self.update_book
            .lock()
            .expect("queue mutex poisoned")
            .insert(job, (book, source, dry_run));
        Ok(())
    }

    async fn enqueue_extend_transcript(
        &self,
        job: JobId,
        transcript: TranscriptId,
    ) -> Result<(), JobQueueError> {
        self.extend_transcript
            .lock()
            .expect("queue mutex poisoned")
            .insert(job, transcript);
        Ok(())
    }

    async fn cancel(&self, id: JobId) -> Result<(), JobQueueError> {
        self.cancelled
            .lock()
            .expect("queue mutex poisoned")
            .insert(id);
        Ok(())
    }
}
