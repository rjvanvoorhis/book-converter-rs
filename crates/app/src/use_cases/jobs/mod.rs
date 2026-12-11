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
pub mod publish_audiobook;
pub mod regenerate_segments;
pub mod update_book;

/// Joins preflight problems' own messages for a `Start*`/`Run*` error's
/// `Display` — "first problem; second problem" — so a client sees each
/// problem's sentence rather than its `Debug` form.
pub(crate) fn join_problems<T: std::fmt::Display>(problems: &[T]) -> String {
    problems
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use domain::{ids::SegmentId, regeneration::RegenerateProblem};

    use super::join_problems;

    #[test]
    fn join_problems_uses_each_problems_message() {
        let problems = [
            RegenerateProblem::NoSegments,
            RegenerateProblem::UnknownSegment(SegmentId::new(7)),
        ];
        assert_eq!(
            join_problems(&problems),
            "no segments were requested; no such segment: 7"
        );
        assert_eq!(join_problems::<RegenerateProblem>(&[]), "");
    }
}
