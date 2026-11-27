//! Per-frame loudness, shared by both detectors.

/// The analysis frame length in samples: 20 ms at `rate`, at least one.
pub(crate) fn frame_len(rate: u32) -> usize {
    // Truncation matches the predecessor's `int(sample_rate * 0.02)`.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let len = (f64::from(rate) * 0.02) as usize;
    len.max(1)
}

/// One frame's level in dB: `20 * log10(rms + 1.0)`, as the predecessor
/// computes it, over whole frames only (a trailing partial frame is
/// dropped).
pub(crate) fn frame_db(samples: &[i16], frame_len: usize) -> Vec<f64> {
    samples
        .chunks_exact(frame_len)
        .map(|frame| {
            #[allow(clippy::cast_precision_loss)]
            let count = frame.len() as f64;
            let mean_square = frame
                .iter()
                .map(|&s| f64::from(s) * f64::from(s))
                .sum::<f64>()
                / count;
            20.0 * (mean_square.sqrt() + 1.0).log10()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{frame_db, frame_len};

    #[test]
    fn frame_len_is_twenty_milliseconds() {
        assert_eq!(frame_len(24_000), 480);
        assert_eq!(frame_len(10), 1);
    }

    #[test]
    fn silence_is_zero_db_and_partial_frames_are_dropped() {
        let db = frame_db(&[0; 25], 10);
        assert_eq!(db, vec![0.0, 0.0]);
    }

    #[test]
    fn level_is_twenty_log_rms_plus_one() {
        let db = frame_db(&[99; 4], 4);
        assert!((db[0] - 40.0).abs() < 1e-9);
    }
}
