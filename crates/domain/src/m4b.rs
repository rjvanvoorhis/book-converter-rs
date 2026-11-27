//! Pure computation of an m4b's chapter marks. Only the ffmpeg call that
//! actually produces the m4b file is I/O, and that lives in `adapter-media`.

use crate::{book::Chapter, duration::Millis, ids::ChapterIdx, transcript::Transcript};

/// One chapter's extent within the finished audio, as computed by
/// [`M4bSpec::build`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterMark {
    /// Which chapter this mark covers.
    pub idx: ChapterIdx,
    /// When the chapter starts, relative to the start of the audio.
    pub start: Millis,
    /// When the chapter ends, relative to the start of the audio.
    pub end: Millis,
    /// The chapter's title, if it has one.
    pub title: Option<String>,
}

/// The chapter marks for a transcript's finished audio.
///
/// # Examples
///
/// ```
/// use domain::book::Chapter;
/// use domain::duration::Millis;
/// use domain::ids::{BookId, ChapterIdx, ClipRef, DictId, EngineId, SegmentId, TranscriptId, VoiceId};
/// use domain::m4b::M4bSpec;
/// use domain::markup::Marks;
/// use domain::transcript::{Rendered, Segment, SpeakerRef, Transcript};
/// use domain::utterances::Utterance;
/// use uuid::Uuid;
///
/// fn segment(id: u32, chapter: u32, duration_ms: u64) -> Segment {
///     Segment {
///         id: SegmentId::new(id),
///         chapter: ChapterIdx::new(chapter),
///         speaker: SpeakerRef::Narrator,
///         text: "Hello, world!".to_owned(),
///         marks: Marks::none(),
///         spoken: None,
///         render: Rendered {
///             voice: VoiceId::parse("en-US-Jenny").unwrap(),
///             utterance: Utterance::plain("Hello, world!"),
///             clip: ClipRef::from_uuid(Uuid::nil()),
///             duration: Millis::new(duration_ms),
///         },
///     }
/// }
///
/// let chapters = vec![
///     Chapter::new(Some("Prologue"), "Once upon a time...".to_owned()).unwrap(),
///     Chapter::new(Some("Chapter 1"), "It begins.".to_owned()).unwrap(),
/// ];
///
/// let transcript = Transcript::new(
///     TranscriptId::from_uuid(Uuid::nil()),
///     BookId::from_uuid(Uuid::nil()),
///     EngineId::parse("azure-tts").unwrap(),
///     vec![DictId::from_uuid(Uuid::nil())],
///     vec![segment(0, 0, 1000), segment(1, 0, 500), segment(2, 1, 2000)],
/// )?;
///
/// let spec = M4bSpec::build(&transcript, &chapters);
/// let marks = spec.chapters();
///
/// assert_eq!(marks.len(), 2);
/// assert_eq!(marks[0].idx, ChapterIdx::new(0));
/// assert_eq!((marks[0].start, marks[0].end), (Millis::new(0), Millis::new(1500)));
/// assert_eq!(marks[0].title.as_deref(), Some("Prologue"));
/// assert_eq!((marks[1].start, marks[1].end), (Millis::new(1500), Millis::new(3500)));
/// assert_eq!(marks[1].title.as_deref(), Some("Chapter 1"));
///
/// // Tags are opt-in: a built spec has none until `with_tags` is called.
/// assert_eq!(spec.title(), None);
/// let spec = spec.with_tags("A Tale", "Someone");
/// assert_eq!(spec.title(), Some("A Tale"));
/// assert_eq!(spec.author(), Some("Someone"));
///
/// // An empty author (a book needn't have one) is simply not tagged.
/// let spec = spec.with_tags("A Tale", "");
/// assert_eq!(spec.author(), None);
/// # Ok::<(), domain::transcript::TranscriptError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M4bSpec {
    chapters: Vec<ChapterMark>,
    title: Option<String>,
    author: Option<String>,
}

impl M4bSpec {
    /// Computes chapter marks from `transcript`'s timeline, grouping
    /// consecutive segments by chapter and looking up each chapter's title in
    /// `chapters` (by position — `chapters[idx.get()]`).
    ///
    /// A chapter missing from `chapters` (out of range) just gets `title:
    /// None` rather than failing; titles are cosmetic metadata, not something
    /// worth rejecting a whole build over.
    #[must_use]
    pub fn build(transcript: &Transcript, chapters: &[Chapter]) -> Self {
        let mut marks: Vec<ChapterMark> = Vec::new();

        for entry in transcript.timeline() {
            let idx = entry.segment.chapter;
            let end = entry.end();

            if let Some(mark) = marks.last_mut().filter(|mark| mark.idx == idx) {
                mark.end = end;
            } else {
                let title = usize::try_from(idx.get())
                    .ok()
                    .and_then(|i| chapters.get(i))
                    .and_then(Chapter::title)
                    .map(ToOwned::to_owned);
                marks.push(ChapterMark {
                    idx,
                    start: entry.start,
                    end,
                    title,
                });
            }
        }

        Self {
            chapters: marks,
            title: None,
            author: None,
        }
    }

    /// Sets the title and author the finished file should be tagged with, so
    /// players and library servers can name it. An empty `author` is left
    /// untagged rather than written as a blank artist.
    #[must_use]
    pub fn with_tags(mut self, title: &str, author: &str) -> Self {
        let non_empty = |text: &str| (!text.is_empty()).then(|| text.to_owned());
        self.title = non_empty(title);
        self.author = non_empty(author);
        self
    }

    /// The title to tag the file with, if any.
    #[must_use]
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// The author to tag the file with, if any.
    #[must_use]
    pub fn author(&self) -> Option<&str> {
        self.author.as_deref()
    }

    /// Returns the computed chapter marks, in order.
    #[must_use]
    pub fn chapters(&self) -> &[ChapterMark] {
        &self.chapters
    }
}
