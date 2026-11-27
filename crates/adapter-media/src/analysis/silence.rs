//! Dead air: unexpectedly long silence inside a clip.
//!
//! No predecessor exists for this; the thresholds come from measuring this
//! project's real clips (2,177 WAVs, mono 16-bit 24 kHz, 53 s median), using
//! 20 ms frames and calling a frame silent when its level is more than 40 dB
//! below the clip's loudest frame:
//!
//! - leading silence: median 0.42 s, max 0.76 s;
//! - trailing silence: median 0.18 s, max 1.74 s (3 clips >= 1.0 s, none
//!   >= 2.0 s);
//! - longest interior silence: median 1.40 s, p99 1.86 s, max 2.40 s (5
//!   clips >= 2.0 s, none >= 2.5 s). The ~1.4 s median looks like the
//!   engine's paragraph pause.
//!
//! So dead air is an interior silent run of at least 3.0 s, or a leading or
//! trailing run of at least 2.0 s. On that corpus this flags nothing, which
//! is right: those clips were already listened to.

use std::ops::Range;

/// A frame is silent when it is this far below the clip's loudest frame.
const SILENCE_BELOW_PEAK_DB: f64 = 40.0;
/// A frame this quiet is silent however quiet the clip is (rms <= ~9 of
/// 32768), so an all-silent clip still counts.
const ABSOLUTE_SILENCE_DB: f64 = 20.0;
const MIN_INTERIOR_SECONDS: f64 = 3.0;
const MIN_EDGE_SECONDS: f64 = 2.0;

/// Silent runs long enough to be dead air, as frame ranges.
pub(crate) fn dead_air(db: &[f64], frame_seconds: f64) -> Vec<Range<usize>> {
    let peak = db.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let silent = |value: f64| value < peak - SILENCE_BELOW_PEAK_DB || value < ABSOLUTE_SILENCE_DB;

    let mut runs = Vec::new();
    let mut start = None;
    for (i, &value) in db.iter().enumerate() {
        match (silent(value), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                runs.push(s..i);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        runs.push(s..db.len());
    }

    runs.retain(|run| {
        let is_edge = run.start == 0 || run.end == db.len();
        let threshold = if is_edge {
            MIN_EDGE_SECONDS
        } else {
            MIN_INTERIOR_SECONDS
        };
        #[allow(clippy::cast_precision_loss)]
        let seconds = run.len() as f64 * frame_seconds;
        seconds >= threshold
    });
    runs
}

#[cfg(test)]
mod tests {
    use super::dead_air;

    const FRAME: f64 = 0.02;
    const LOUD: f64 = 70.0;
    const QUIET: f64 = 0.0;

    /// Frames of `level` lasting `seconds`.
    fn run(level: f64, seconds: f64) -> Vec<f64> {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let n = (seconds / FRAME).round() as usize;
        vec![level; n]
    }

    fn join(parts: &[Vec<f64>]) -> Vec<f64> {
        parts.concat()
    }

    #[test]
    fn a_four_second_interior_gap_is_one_run() {
        let db = join(&[run(LOUD, 2.0), run(QUIET, 4.0), run(LOUD, 2.0)]);
        assert_eq!(dead_air(&db, FRAME), vec![100..300]);
    }

    #[test]
    fn exactly_three_seconds_interior_qualifies() {
        let db = join(&[run(LOUD, 1.0), run(QUIET, 3.0), run(LOUD, 1.0)]);
        assert_eq!(dead_air(&db, FRAME), vec![50..200]);
    }

    #[test]
    fn a_two_and_a_half_second_interior_gap_is_not_dead_air() {
        let db = join(&[run(LOUD, 2.0), run(QUIET, 2.5), run(LOUD, 2.0)]);
        assert!(dead_air(&db, FRAME).is_empty());
    }

    #[test]
    fn two_and_a_half_seconds_of_trailing_silence_is_one_run() {
        let db = join(&[run(LOUD, 3.0), run(QUIET, 2.5)]);
        assert_eq!(dead_air(&db, FRAME), vec![150..275]);
    }

    #[test]
    fn one_second_of_leading_silence_is_not_dead_air() {
        let db = join(&[run(QUIET, 1.0), run(LOUD, 3.0)]);
        assert!(dead_air(&db, FRAME).is_empty());
    }

    #[test]
    fn an_all_silent_clip_is_one_run_covering_it() {
        let db = run(QUIET, 2.5);
        assert_eq!(dead_air(&db, FRAME), vec![0..125]);
    }

    #[test]
    fn low_level_noise_far_below_the_peak_counts_as_silence() {
        // rms ~ 20 is ~26 dB; the peak (rms ~ 3000) is ~70 dB, so more than
        // 40 dB above it. (At rms ~ 30 the gap would be 39.7 dB: not enough.)
        let db = join(&[run(LOUD, 2.0), run(26.0, 4.0), run(LOUD, 2.0)]);
        assert_eq!(dead_air(&db, FRAME), vec![100..300]);
    }

    #[test]
    fn an_empty_clip_has_no_dead_air() {
        assert!(dead_air(&[], FRAME).is_empty());
    }
}
