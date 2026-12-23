//! `BookOverviews` on `SqliteStore`: paging, ordering, the facts joined in
//! from the other tables, and that a database written before the summary
//! columns existed is filled in when opened.

use std::num::NonZeroU32;

use adapter_store::SqliteStore;
use app::ports::jobs::{JobRepository, JobSubject};
use app::ports::persistence::{
    AttributionRepository, BookOverviews, BookRepository, FinalizedAudioRepository,
    LibraryEntryRepository, NarrationJob, PageRequest, TranscriptRepository,
};
use domain::attribution::{Attribution, ContentHash};
use domain::book::{Book, BookSource, Chapter};
use domain::duration::Millis;
use domain::finalized_audio::FinalizedAudio;
use domain::ids::{BookId, ChapterIdx, ClipRef, EngineId, JobId, SegmentId, TranscriptId, VoiceId};
use domain::job::{Job, JobKind};
use domain::markup::Marks;
use domain::publication::{LibraryEntry, LibraryLink};
use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
use domain::utterances::Utterance;
use uuid::Uuid;

fn book_id(n: u128) -> BookId {
    BookId::from_uuid(Uuid::from_u128(n))
}

fn book(n: u128, title: &str, bodies: &[&str]) -> Book {
    let chapters = bodies
        .iter()
        .map(|body| Chapter::new(None, (*body).to_owned()).unwrap())
        .collect();
    Book::new(book_id(n), title, "Jane Doe", BookSource::Ao3, chapters).unwrap()
}

fn rendered(clip: u128) -> Rendered {
    Rendered {
        voice: VoiceId::parse("alba").unwrap(),
        utterance: Utterance::plain("Once."),
        clip: ClipRef::from_uuid(Uuid::from_u128(clip)),
        duration: Millis::new(1000),
    }
}

fn transcript(n: u128, of: BookId) -> Transcript {
    Transcript::new(
        TranscriptId::from_uuid(Uuid::from_u128(n)),
        of,
        EngineId::parse("pocket-tts-fast").unwrap(),
        vec![],
        vec![Segment {
            id: SegmentId::new(0),
            chapter: ChapterIdx::new(0),
            speaker: SpeakerRef::Narrator,
            text: "Once.".to_owned(),
            marks: Marks::none(),
            spoken: None,
            render: rendered(n),
        }],
    )
    .unwrap()
}

fn page(number: u32, size: u32) -> PageRequest {
    PageRequest {
        number: NonZeroU32::new(number).unwrap(),
        size: NonZeroU32::new(size).unwrap(),
    }
}

#[tokio::test]
async fn pages_are_ordered_by_title_ignoring_case_and_report_the_total() {
    let store = SqliteStore::open_in_memory().unwrap();
    for (n, title) in [(1, "zebra"), (2, "Apple"), (3, "mango"), (4, "Banana")] {
        BookRepository::save(&store, &book(n, title, &["Once."]))
            .await
            .unwrap();
    }

    let titles = |items: &[app::ports::persistence::BookOverview]| {
        items.iter().map(|o| o.title.clone()).collect::<Vec<_>>()
    };
    let first = BookOverviews::list(&store, page(1, 3)).await.unwrap();
    assert_eq!(first.total, 4);
    assert_eq!(titles(&first.items), ["Apple", "Banana", "mango"]);
    let second = BookOverviews::list(&store, page(2, 3)).await.unwrap();
    assert_eq!(second.total, 4);
    assert_eq!(titles(&second.items), ["zebra"]);
    let beyond = BookOverviews::list(&store, page(3, 3)).await.unwrap();
    assert_eq!(beyond.total, 4);
    assert!(beyond.items.is_empty());
}

#[tokio::test]
async fn an_empty_library_is_an_empty_page() {
    let store = SqliteStore::open_in_memory().unwrap();
    let listed = BookOverviews::list(&store, page(1, 50)).await.unwrap();
    assert_eq!(listed.total, 0);
    assert!(listed.items.is_empty());
}

#[tokio::test]
async fn an_overview_carries_stored_counts_and_every_pipeline_fact() {
    let store = SqliteStore::open_in_memory().unwrap();
    let plain = book(1, "Plain", &["One two three."]);
    let mut busy = book(2, "Busy", &["Once upon a time.", "The  end.\nReally."]);
    busy.set_tags(["travel", "Star Trek"]);
    BookRepository::save(&store, &plain).await.unwrap();
    BookRepository::save(&store, &busy).await.unwrap();

    let attribution = Attribution::new(
        busy.id(),
        busy.chapters(),
        ContentHash::new("abc123").unwrap(),
        vec![],
    )
    .unwrap();
    AttributionRepository::save(&store, &attribution)
        .await
        .unwrap();

    // Two transcripts: one finalized and then edited (a stale m4b), one
    // never finalized.
    let mut edited = transcript(10, busy.id());
    FinalizedAudioRepository::save(&store, &FinalizedAudio::new(&edited, "out/a.m4b").unwrap())
        .await
        .unwrap();
    edited
        .replace_render(SegmentId::new(0), rendered(99), None)
        .unwrap();
    TranscriptRepository::save(&store, &edited).await.unwrap();
    let fresh = transcript(11, busy.id());
    TranscriptRepository::save(&store, &fresh).await.unwrap();

    LibraryEntryRepository::save(
        &store,
        &LibraryEntry::new(busy.id(), edited.id(), "lib/a.m4b").unwrap(),
    )
    .await
    .unwrap();
    store
        .save_link(&LibraryLink::new(busy.id(), "work-7").unwrap())
        .await
        .unwrap();

    let listed = BookOverviews::list(&store, page(1, 50))
        .await
        .unwrap()
        .items;
    let busy_row = &listed[0];
    assert_eq!(busy_row.id, busy.id());
    assert_eq!(busy_row.title, "Busy");
    assert_eq!(busy_row.author, "Jane Doe");
    assert_eq!(busy_row.source, BookSource::Ao3);
    assert_eq!(busy_row.tags, ["Star Trek", "travel"]);
    assert_eq!(
        BookRepository::get(&store, busy.id()).await.unwrap(),
        Some(busy.clone())
    );
    assert_eq!(busy_row.chapters, 2);
    assert_eq!(busy_row.words, 7);
    assert!(busy_row.speakers_detected);
    let claim = busy_row.library_claim.as_ref().unwrap();
    assert_eq!(claim.transcript, edited.id());
    assert_eq!(claim.handle, "lib/a.m4b");
    assert_eq!(busy_row.library_work.as_deref(), Some("work-7"));
    let mut transcripts = busy_row.transcripts.clone();
    transcripts.sort_by_key(|t| t.summary.id);
    assert_eq!(transcripts.len(), 2);
    assert_eq!(transcripts[0].summary.id, edited.id());
    assert_eq!(transcripts[0].summary.revision, 1);
    assert_eq!(transcripts[0].m4b_revision, Some(0));
    assert_eq!(transcripts[1].summary.id, fresh.id());
    assert_eq!(transcripts[1].m4b_revision, None);
    assert!(transcripts.iter().all(|t| t.created_ms.is_some()));

    let plain_row = &listed[1];
    assert_eq!(plain_row.id, plain.id());
    assert_eq!((plain_row.chapters, plain_row.words), (1, 3));
    assert!(plain_row.tags.is_empty());
    assert!(!plain_row.speakers_detected);
    assert!(plain_row.transcripts.is_empty());
    assert_eq!(plain_row.library_claim, None);
    assert_eq!(plain_row.library_work, None);
}

#[tokio::test]
async fn saving_a_book_again_updates_its_stored_summary() {
    let store = SqliteStore::open_in_memory().unwrap();
    BookRepository::save(&store, &book(1, "Draft", &["One."]))
        .await
        .unwrap();
    BookRepository::save(&store, &book(1, "Final", &["One two.", "Three."]))
        .await
        .unwrap();

    let listed = BookOverviews::list(&store, page(1, 50)).await.unwrap();
    assert_eq!(listed.total, 1);
    assert_eq!(listed.items[0].title, "Final");
    assert_eq!((listed.items[0].chapters, listed.items[0].words), (2, 3));
}

/// The recorded generation time of the first listed book's first transcript.
async fn first_transcript_created(db: &SqliteStore) -> Option<u64> {
    BookOverviews::list(db, page(1, 50)).await.unwrap().items[0].transcripts[0].created_ms
}

#[tokio::test]
async fn a_transcript_keeps_the_time_of_its_first_save() {
    let store = SqliteStore::open_in_memory().unwrap();
    let tale = book(1, "Tale", &["Once."]);
    BookRepository::save(&store, &tale).await.unwrap();
    let mut narrated = transcript(10, tale.id());
    TranscriptRepository::save(&store, &narrated).await.unwrap();

    let first = first_transcript_created(&store).await;
    assert!(first.is_some());

    std::thread::sleep(std::time::Duration::from_millis(5));
    narrated
        .replace_render(SegmentId::new(0), rendered(99), None)
        .unwrap();
    TranscriptRepository::save(&store, &narrated).await.unwrap();
    assert_eq!(first_transcript_created(&store).await, first);
}

/// A database file as this crate wrote it before the summary columns:
/// `(id, data)` only. Opening it must add and fill the columns, leave the
/// JSON alone, and do nothing on the next open.
#[tokio::test]
async fn a_database_from_before_the_summary_columns_is_filled_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("forge.db");
    let old_book = book(1, "Old Book", &["Once upon a time.", "The end."]);
    let old_transcript = {
        let mut t = transcript(10, old_book.id());
        t.replace_render(SegmentId::new(0), rendered(98), None)
            .unwrap();
        t.mark_finalized();
        t
    };

    // Write current-format JSON through a scratch store, then move just
    // the `(id, data)` pairs into old-shaped tables.
    {
        let scratch = SqliteStore::open_in_memory().unwrap();
        BookRepository::save(&scratch, &old_book).await.unwrap();
        TranscriptRepository::save(&scratch, &old_transcript)
            .await
            .unwrap();
        let scratch_path = dir.path().join("scratch.db");
        let scratch_file = SqliteStore::open(&scratch_path).unwrap();
        BookRepository::save(&scratch_file, &old_book)
            .await
            .unwrap();
        TranscriptRepository::save(&scratch_file, &old_transcript)
            .await
            .unwrap();
        drop(scratch_file);

        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(&format!(
            "CREATE TABLE books (id TEXT PRIMARY KEY, data TEXT NOT NULL);
             CREATE TABLE transcripts (id TEXT PRIMARY KEY, data TEXT NOT NULL);
             ATTACH DATABASE '{}' AS src;
             INSERT INTO books (id, data) SELECT id, data FROM src.books;
             INSERT INTO transcripts (id, data) SELECT id, data FROM src.transcripts;
             DETACH DATABASE src;",
            scratch_path.display()
        ))
        .unwrap();
    }

    for _ in 0..2 {
        let store = SqliteStore::open(&path).unwrap();
        let listed = BookOverviews::list(&store, page(1, 50)).await.unwrap();
        assert_eq!(listed.total, 1);
        let row = &listed.items[0];
        assert_eq!(row.title, "Old Book");
        assert_eq!(row.source, BookSource::Ao3);
        assert!(row.tags.is_empty());
        assert_eq!((row.chapters, row.words), (2, 6));
        assert_eq!(row.transcripts.len(), 1);
        assert_eq!(row.transcripts[0].summary.revision, 1);
        assert!(row.transcripts[0].summary.finalized);

        // The full rows are untouched, and a book's transcripts are found
        // through the new column.
        assert_eq!(
            BookRepository::get(&store, old_book.id()).await.unwrap(),
            Some(old_book.clone())
        );
        let found = store.find_by_book(old_book.id()).await.unwrap();
        assert_eq!(found, vec![old_transcript.clone()]);
        assert!(store.find_by_book(book_id(42)).await.unwrap().is_empty());
        assert_eq!(store.list_summaries().await.unwrap().len(), 1);
    }
}

#[tokio::test]
async fn an_overview_reports_unfinished_narration_jobs_only() {
    let store = SqliteStore::open_in_memory().unwrap();
    let tale = book(1, "Tale", &["Once."]);
    BookRepository::save(&store, &tale).await.unwrap();
    BookRepository::save(&store, &book(2, "Untouched", &["Once."]))
        .await
        .unwrap();
    let narration = async || {
        let items = BookOverviews::list(&store, page(1, 50))
            .await
            .unwrap()
            .items;
        assert_eq!(items[1].narration_job, None);
        items[0].narration_job
    };
    let job = |n: u128, kind| Job::new(JobId::from_uuid(Uuid::from_u128(n)), kind);
    let about = JobSubject::Book(tale.id());

    // Another kind of job is not narration.
    store
        .save_about(&job(1, JobKind::ExtractSpeakers), about)
        .await
        .unwrap();
    assert_eq!(narration().await, None);

    let mut first = job(2, JobKind::GenerateAudiobook);
    let mut second = job(3, JobKind::ExtendTranscript);
    store.save_about(&first, about).await.unwrap();
    store.save_about(&second, about).await.unwrap();
    assert_eq!(narration().await, Some(NarrationJob::Queued));

    // Running wins over one queued behind it; a plain save keeps the book.
    first.start().unwrap();
    JobRepository::save(&store, &first).await.unwrap();
    assert_eq!(narration().await, Some(NarrationJob::Running));

    first.succeed().unwrap();
    JobRepository::save(&store, &first).await.unwrap();
    assert_eq!(narration().await, Some(NarrationJob::Queued));

    second.cancel().unwrap();
    JobRepository::save(&store, &second).await.unwrap();
    assert_eq!(narration().await, None);
}

#[tokio::test]
async fn a_job_about_a_transcript_keeps_its_book_after_the_transcript_is_deleted() {
    let store = SqliteStore::open_in_memory().unwrap();
    let tale = book(1, "Tale", &["Once."]);
    BookRepository::save(&store, &tale).await.unwrap();
    let narrated = transcript(10, tale.id());
    TranscriptRepository::save(&store, &narrated).await.unwrap();

    let job = Job::new(
        JobId::from_uuid(Uuid::from_u128(1)),
        JobKind::FinalizeAudiobook,
    );
    store
        .save_about(&job, JobSubject::Transcript(narrated.id()))
        .await
        .unwrap();
    TranscriptRepository::delete(&store, narrated.id())
        .await
        .unwrap();

    let record = store.record(job.id()).await.unwrap().unwrap();
    let about = record.book.clone().unwrap();
    assert_eq!((about.id, about.title.as_str()), (tale.id(), "Tale"));
    assert_eq!(JobRepository::list(&store).await.unwrap(), [record]);

    // A job about nothing, and one about a transcript that doesn't exist.
    let sample = Job::new(
        JobId::from_uuid(Uuid::from_u128(2)),
        JobKind::GenerateSample,
    );
    JobRepository::save(&store, &sample).await.unwrap();
    assert_eq!(store.record(sample.id()).await.unwrap().unwrap().book, None);
    let stray = Job::new(
        JobId::from_uuid(Uuid::from_u128(3)),
        JobKind::AnalyzeSegments,
    );
    store
        .save_about(&stray, JobSubject::Transcript(narrated.id()))
        .await
        .unwrap();
    assert_eq!(store.record(stray.id()).await.unwrap().unwrap().book, None);
}
