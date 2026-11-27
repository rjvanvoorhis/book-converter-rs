//! Cutting a book's clips into parts that can be encoded independently.

use std::ops::Range;

use app::ports::media::MuxClip;
use domain::{duration::Millis, m4b::M4bSpec};

/// A run of consecutive clips encoded as one unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// Which clips (indices into the list given to [`plan_parts`]).
    pub clips: Range<usize>,
    /// Which of the spec's chapter marks begin exactly where this part
    /// does. Empty for a part that continues a chapter.
    pub marks: Range<usize>,
}

/// Cuts `clips` into parts: a new part starts at every chapter mark in
/// `spec`, and within a chapter whenever the current part already holds
/// `target` of audio. A clip is never split, so a part can run over
/// `target` by up to one clip.
///
/// A chapter mark's start is a sum of whole clip durations (that is how
/// [`M4bSpec::build`] computes it), so it always lands on a clip boundary;
/// should one somehow not, it attaches to the next boundary after it.
pub fn plan_parts(spec: &M4bSpec, clips: &[MuxClip], target: Millis) -> Vec<Part> {
    let marks = spec.chapters();
    let mut parts: Vec<Part> = Vec::new();
    let mut next_mark = 0;
    let mut clock = Millis::ZERO;
    let mut part_len = Millis::ZERO;

    for (index, clip) in clips.iter().enumerate() {
        let first_mark = next_mark;
        while marks.get(next_mark).is_some_and(|mark| mark.start <= clock) {
            next_mark += 1;
        }
        let begins_chapter = next_mark > first_mark;

        if parts.is_empty() || begins_chapter || part_len >= target {
            parts.push(Part {
                clips: index..index,
                marks: first_mark..next_mark,
            });
            part_len = Millis::ZERO;
        }
        if let Some(part) = parts.last_mut() {
            part.clips.end = index + 1;
        }
        clock = clock + clip.duration;
        part_len = part_len + clip.duration;
    }
    parts
}

#[cfg(test)]
mod tests {
    use app::ports::media::MuxClip;
    use domain::{
        book::Chapter,
        duration::Millis,
        ids::{BookId, ChapterIdx, ClipRef, EngineId, SegmentId, TranscriptId, VoiceId},
        m4b::M4bSpec,
        transcript::{Rendered, Segment, SpeakerRef, Transcript},
        utterances::Utterance,
    };
    use uuid::Uuid;

    use super::{Part, plan_parts};

    /// A spec and matching clip list for segments given as
    /// `(chapter, duration_ms)`.
    fn book(segments: &[(u32, u64)]) -> (M4bSpec, Vec<MuxClip>) {
        let segments: Vec<Segment> = segments
            .iter()
            .zip(0..)
            .map(|(&(chapter, duration), id)| Segment {
                id: SegmentId::new(id),
                chapter: ChapterIdx::new(chapter),
                speaker: SpeakerRef::Narrator,
                text: "Text.".to_owned(),
                marks: domain::markup::Marks::none(),
                spoken: None,
                render: Rendered {
                    voice: VoiceId::parse("voice").unwrap(),
                    utterance: Utterance::plain("Text."),
                    clip: ClipRef::from_uuid(Uuid::from_u128(u128::from(id))),
                    duration: Millis::new(duration),
                },
            })
            .collect();
        let clips = segments
            .iter()
            .map(|segment| MuxClip {
                handle: format!("clip-{}", segment.id),
                duration: segment.render.duration,
            })
            .collect();
        let transcript = Transcript::new(
            TranscriptId::from_uuid(Uuid::nil()),
            BookId::from_uuid(Uuid::nil()),
            EngineId::parse("engine").unwrap(),
            vec![],
            segments,
        )
        .unwrap();
        let chapters: Vec<Chapter> = Vec::new();
        (M4bSpec::build(&transcript, &chapters), clips)
    }

    #[test]
    fn a_new_part_starts_at_every_chapter() {
        let (spec, clips) = book(&[(0, 1000), (0, 1000), (1, 1000), (2, 1000), (2, 1000)]);
        assert_eq!(
            plan_parts(&spec, &clips, Millis::new(60_000)),
            vec![
                Part {
                    clips: 0..2,
                    marks: 0..1
                },
                Part {
                    clips: 2..3,
                    marks: 1..2
                },
                Part {
                    clips: 3..5,
                    marks: 2..3
                },
            ]
        );
    }

    #[test]
    fn a_long_chapter_is_cut_once_a_part_reaches_the_target() {
        let (spec, clips) = book(&[(0, 400), (0, 400), (0, 400), (0, 400), (0, 400)]);
        // 400 + 400 is short of 1000, so a third clip joins; then the part
        // is full and the next clip starts a new one, which marks nothing.
        assert_eq!(
            plan_parts(&spec, &clips, Millis::new(1000)),
            vec![
                Part {
                    clips: 0..3,
                    marks: 0..1
                },
                Part {
                    clips: 3..5,
                    marks: 1..1
                },
            ]
        );
    }

    #[test]
    fn no_clips_means_no_parts() {
        let (spec, _) = book(&[(0, 1000)]);
        assert_eq!(plan_parts(&spec, &[], Millis::new(1000)), vec![]);
    }
}
