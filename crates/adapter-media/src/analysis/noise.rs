//! Noise-artifact detection, ported from the predecessor's
//! `noise_artifact_filter.py` (`_find_artifact_spans` and its helpers; the
//! splice/fade half is not ported, since nothing cuts audio yet).
//!
//! Originally tuned against one confirmed pocket-tts failure, then validated
//! against a full 8.5-hour audiobook: a short input segment that, instead of
//! ending cleanly, devolves into several seconds of noise before the model
//! finally stops - starting as loud broadband noise, then decaying into a
//! quieter tonal murk that isn't silence but isn't real speech either.
//!
//! Detection is three-stage:
//!
//! - *Trigger* on amplitude: real speech almost always has some near-silent
//!   dip within any 1-second window (a stop consonant, a breath, a word
//!   boundary); the confirmed artifact's loud broadband core showed zero
//!   such dips for 6.6 straight seconds. But amplitude alone isn't precise
//!   enough to act on - scanning a full audiobook with only this trigger
//!   produced 543 candidates in 8.5 hours, most of them sustained
//!   loud/emphatic speech (shouting, emphatic dialogue) that also happens
//!   not to dip in a given window. So this stage is over-sensitive on
//!   purpose, to avoid missing anything, and stage two cleans up after it.
//! - *Confirm* on spectral centroid stability: real speech's pitch/timbre
//!   center is always moving (formants, prosody) even when it's loud and
//!   amplitude-flat; this artifact's centroid stays locked in place whether
//!   it's loud or quiet. Requiring both the median *and* the 75th-percentile
//!   local centroid stability within a candidate span to stay low cut the
//!   full-book candidate count from 543 to 46, and spot-checking a sample of
//!   those 46 across the book (different volumes, different chapters)
//!   showed the same loud-broadband-then-murky-tail signature every time -
//!   this stage is doing the real precision work.
//! - *Extend* the confirmed span using the same centroid signal, since the
//!   quieter tail isn't loud-flat (amplitude can't see it) but is still
//!   centroid-flat.
//!
//! These thresholds are tuned from one audiobook, not a general theory of
//! speech.
//!
//! The windows are half-open and uneven at the edges, as in the original:
//! the window for frame `i` is `[max(0, i - half), min(n, i + half))`.

use std::ops::Range;

use realfft::RealFftPlanner;

use super::levels::frame_len as frame_len_for;

/// Seconds per analysis frame.
const FRAME_SECONDS: f64 = 0.02;
/// The trigger's window: 1.0 s / 20 ms = 50 frames.
const WINDOW_FRAMES: usize = 50;
/// A frame is "near silent" when this far below its window's own peak.
const DROP_BELOW_PEAK_DB: f64 = 30.0;
/// The most near-silent frames a window may have and still be flat.
const NEAR_SILENCE_RATIO_THRESHOLD: f64 = 0.02;
/// The shortest core span: 1.5 s / 20 ms = 75 frames.
const MIN_ARTIFACT_FRAMES: usize = 75;

/// The FFT window for the centroid, as a fraction of 24 kHz's 2048 samples.
const CENTROID_FFT_SECONDS: f64 = 2048.0 / 24000.0;
/// The local-stability window: 0.3 s / 20 ms = 15 frames.
const LOCAL_WINDOW_FRAMES: usize = 15;
const CONFIRM_CENTROID_STD_MEDIAN_HZ: f64 = 150.0;
const CONFIRM_CENTROID_STD_P75_HZ: f64 = 150.0;
/// A frame whose local centroid std is at least this is clearly speech.
const EXTEND_CLEAR_STD_HZ: f64 = 300.0;
/// Speech must be clear for this long (0.5 s / 20 ms = 25 frames) to end
/// an extension.
const EXTEND_CONFIRM_FRAMES: usize = 25;

/// Even after the centroid-stability gate above, a full-book run against 45
/// user-labeled candidates (27 real, 18 ordinary pauses misfiring the
/// amplitude trigger) showed the centroid gate alone wasn't enough: ordinary
/// ambient/room-tone during ordinary pauses can also look "centroid-flat".
/// What actually separated the two groups was core (pre-extension) span
/// duration: every mislabeled pause topped out at 3.02s, while all but 3 of
/// the real artifacts ran 3.66s or longer - a clean 0.6s gap between the two
/// groups. The 3 short real artifacts that duration alone would miss all had
/// a dramatically lower centroid median (<50Hz, vs a pause's 70-125Hz), so
/// that's kept as a fallback for the short-but-unambiguous case.
const CONFIRM_MIN_DURATION_SECONDS: f64 = 3.2;
const CONFIRM_STRONG_CENTROID_STD_HZ: f64 = 50.0;

/// Artifact spans as frame ranges, exactly as the predecessor's
/// `_find_artifact_spans` returns them (in frames, before conversion to
/// seconds). `db` is [`super::levels::frame_db`] of `samples`.
pub(crate) fn artifact_spans(samples: &[i16], rate: u32, db: &[f64]) -> Vec<Range<usize>> {
    let n_frames = db.len();
    if n_frames == 0 {
        return Vec::new();
    }

    let near_silence_ratio = rolling_near_silence_ratio(db, WINDOW_FRAMES);
    let mut core_spans: Vec<Range<usize>> = Vec::new();
    let mut start = None;
    for (i, &ratio) in near_silence_ratio.iter().enumerate() {
        let flagged = ratio <= NEAR_SILENCE_RATIO_THRESHOLD;
        if flagged && start.is_none() {
            start = Some(i);
        } else if !flagged
            && let Some(s) = start.take()
            && i - s >= MIN_ARTIFACT_FRAMES
        {
            core_spans.push(s..i);
        }
    }
    if let Some(s) = start
        && n_frames - s >= MIN_ARTIFACT_FRAMES
    {
        core_spans.push(s..n_frames);
    }

    if core_spans.is_empty() {
        return Vec::new();
    }

    let centroid = spectral_centroid_track(samples, rate, frame_len_for(rate));
    let local_std = rolling_std(&centroid, LOCAL_WINDOW_FRAMES);

    let confirmed: Vec<Range<usize>> = core_spans
        .into_iter()
        .filter(|span| {
            let slice = &local_std[span.clone()];
            let median = median(slice);
            #[allow(clippy::cast_precision_loss)]
            let seconds = span.len() as f64 * FRAME_SECONDS;
            median < CONFIRM_CENTROID_STD_MEDIAN_HZ
                && percentile75(slice) < CONFIRM_CENTROID_STD_P75_HZ
                && (seconds >= CONFIRM_MIN_DURATION_SECONDS
                    || median < CONFIRM_STRONG_CENTROID_STD_HZ)
        })
        .collect();
    if confirmed.is_empty() {
        return Vec::new();
    }

    let is_clearly_speech: Vec<bool> = local_std
        .iter()
        .map(|&std| std >= EXTEND_CLEAR_STD_HZ)
        .collect();

    confirmed
        .into_iter()
        .map(|span| {
            span.start..first_sustained_true(&is_clearly_speech, span.end, EXTEND_CONFIRM_FRAMES)
        })
        .collect()
}

/// For each frame, the fraction of frames in a window of `window_frames`
/// around it that fall more than [`DROP_BELOW_PEAK_DB`] below that window's
/// own peak. Real speech's natural pauses keep this well above zero almost
/// everywhere; sustained noise holds it at zero.
fn rolling_near_silence_ratio(db: &[f64], window_frames: usize) -> Vec<f64> {
    let n = db.len();
    let half = window_frames / 2;
    (0..n)
        .map(|i| {
            let local = &db[i.saturating_sub(half)..(i + half).min(n)];
            let max = local.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let below = local
                .iter()
                .filter(|&&v| v < max - DROP_BELOW_PEAK_DB)
                .count();
            #[allow(clippy::cast_precision_loss)]
            let ratio = below as f64 / local.len() as f64;
            ratio
        })
        .collect()
}

/// Spectral centroid (power-weighted mean frequency) of a window centered on
/// each `frame_len`-spaced frame. Uses a wider FFT window than the frame
/// spacing for enough frequency resolution to track real pitch/timbre
/// movement rather than bin-hopping noise.
fn spectral_centroid_track(samples: &[i16], rate: u32, frame_len: usize) -> Vec<f64> {
    let n_frames = samples.len() / frame_len;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fft_len = frame_len.max((f64::from(rate) * CENTROID_FFT_SECONDS) as usize);
    let half = fft_len / 2;

    let pad = half + fft_len;
    let mut padded = vec![0.0_f64; samples.len() + 2 * pad];
    for (slot, &s) in padded[pad..].iter_mut().zip(samples) {
        *slot = f64::from(s);
    }

    // numpy's `hanning`: symmetric.
    #[allow(clippy::cast_precision_loss)]
    let window: Vec<f64> = (0..fft_len)
        .map(|n| {
            if fft_len == 1 {
                1.0
            } else {
                0.5 - 0.5 * (2.0 * std::f64::consts::PI * n as f64 / (fft_len - 1) as f64).cos()
            }
        })
        .collect();
    #[allow(clippy::cast_precision_loss)]
    let freqs: Vec<f64> = (0..=fft_len / 2)
        .map(|k| k as f64 * f64::from(rate) / fft_len as f64)
        .collect();

    let fft = RealFftPlanner::<f64>::new().plan_fft_forward(fft_len);
    let mut input = fft.make_input_vec();
    let mut output = fft.make_output_vec();

    (0..n_frames)
        .map(|k| {
            let center = k * frame_len + frame_len / 2 + pad;
            let start = center - half;
            for ((slot, &sample), &w) in input.iter_mut().zip(&padded[start..]).zip(&window) {
                *slot = sample * w;
            }
            fft.process(&mut input, &mut output)
                .expect("buffers come from this plan, so their lengths match");
            let mut weighted = 0.0;
            let mut total = 0.0;
            for (bin, &freq) in output.iter().zip(&freqs) {
                let power = bin.norm_sqr();
                weighted += power * freq;
                total += power;
            }
            weighted / (total + 1e-9)
        })
        .collect()
}

/// Population standard deviation over `[max(0, i - half), min(n, i + half))`.
fn rolling_std(x: &[f64], window_frames: usize) -> Vec<f64> {
    let n = x.len();
    let half = window_frames / 2;
    (0..n)
        .map(|i| {
            let local = &x[i.saturating_sub(half)..(i + half).min(n)];
            #[allow(clippy::cast_precision_loss)]
            let count = local.len() as f64;
            let mean = local.iter().sum::<f64>() / count;
            let variance = local.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / count;
            variance.sqrt()
        })
        .collect()
}

fn sorted(values: &[f64]) -> Vec<f64> {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    v
}

/// `np.median`: the mean of the two middle values for an even count.
fn median(values: &[f64]) -> f64 {
    let v = sorted(values);
    let mid = v.len() / 2;
    if v.len() % 2 == 0 {
        f64::midpoint(v[mid - 1], v[mid])
    } else {
        v[mid]
    }
}

/// `np.percentile(values, 75)`: linear interpolation at index
/// `0.75 * (len - 1)`.
fn percentile75(values: &[f64]) -> f64 {
    let v = sorted(values);
    #[allow(clippy::cast_precision_loss)]
    let index = 0.75 * (v.len() - 1) as f64;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (lo, hi) = (index.floor() as usize, index.ceil() as usize);
    #[allow(clippy::cast_precision_loss)]
    let fraction = index - lo as f64;
    v[lo] + (v[hi] - v[lo]) * fraction
}

/// First index at/after `from` where a run of `run_frames` consecutive
/// `true` values in `mask` begins, or the end of the array if no such run
/// occurs.
fn first_sustained_true(mask: &[bool], from: usize, run_frames: usize) -> usize {
    let n = mask.len();
    if from >= n {
        return n;
    }
    (from..(n + 1).saturating_sub(run_frames))
        .find(|&j| mask[j..j + run_frames].iter().all(|&m| m))
        .unwrap_or(n)
}

#[cfg(test)]
mod tests {
    use super::{
        artifact_spans, first_sustained_true, median, percentile75, spectral_centroid_track,
    };
    use crate::analysis::levels::{frame_db, frame_len};
    use crate::analysis::synth;

    const RATE: u32 = 24_000;

    fn spans(samples: &[i16]) -> Vec<std::ops::Range<usize>> {
        let db = frame_db(samples, frame_len(RATE));
        artifact_spans(samples, RATE, &db)
    }

    #[test]
    fn derived_constants_match_the_predecessors_arithmetic() {
        assert_eq!(frame_len(RATE), 480);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let fft = (f64::from(RATE) * super::CENTROID_FFT_SECONDS) as usize;
        assert_eq!(fft, 2048);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            assert_eq!((1.0 / super::FRAME_SECONDS) as usize, super::WINDOW_FRAMES);
            assert_eq!(
                (1.5 / super::FRAME_SECONDS) as usize,
                super::MIN_ARTIFACT_FRAMES
            );
            assert_eq!(
                (0.3 / super::FRAME_SECONDS) as usize,
                super::LOCAL_WINDOW_FRAMES
            );
            assert_eq!(
                (0.5 / super::FRAME_SECONDS) as usize,
                super::EXTEND_CONFIRM_FRAMES
            );
        }
    }

    #[test]
    fn median_and_percentile_match_numpy() {
        assert!((median(&[3.0, 1.0, 2.0]) - 2.0).abs() < 1e-12);
        assert!((median(&[4.0, 1.0, 2.0, 3.0]) - 2.5).abs() < 1e-12);
        // np.percentile([1, 2, 3, 4], 75) == 3.25
        assert!((percentile75(&[4.0, 1.0, 3.0, 2.0]) - 3.25).abs() < 1e-12);
    }

    #[test]
    fn first_sustained_true_finds_the_start_of_a_long_enough_run() {
        let mask = [false, true, true, false, true, true, true, true];
        assert_eq!(first_sustained_true(&mask, 0, 3), 4);
        assert_eq!(first_sustained_true(&mask, 0, 5), mask.len());
        assert_eq!(first_sustained_true(&mask, 9, 2), mask.len());
    }

    #[test]
    fn centroid_of_a_pure_tone_sits_near_its_frequency() {
        let samples = synth::tone(RATE, 220.0, 8000.0, 2.0);
        let track = spectral_centroid_track(&samples, RATE, frame_len(RATE));
        let mid = track[track.len() / 2];
        assert!((mid - 220.0).abs() < 20.0, "centroid {mid}");
    }

    #[test]
    fn syllables_alone_have_no_artifact() {
        assert!(spans(&synth::syllables(RATE, 15.0)).is_empty());
    }

    #[test]
    fn a_steady_tone_tail_is_one_artifact_starting_after_the_syllables() {
        let mut samples = synth::syllables(RATE, 15.0);
        samples.extend(synth::tone_with_noise(RATE, 220.0, 8000.0, 60.0, 6.0));
        let found = spans(&samples);
        assert_eq!(found.len(), 1, "{found:?}");
        // The trigger's window reaches 0.5 s back, so the flat core cannot
        // begin until half a window after the last dip in the syllables.
        #[allow(clippy::cast_precision_loss)]
        let start_seconds = found[0].start as f64 * 0.02;
        assert!(
            (14.9..=15.6).contains(&start_seconds),
            "starts at {start_seconds}"
        );
        assert_eq!(found[0].end, samples.len() / 480);
    }

    #[test]
    fn a_tone_shorter_than_the_minimum_core_is_not_an_artifact() {
        let mut samples = synth::syllables(RATE, 15.0);
        samples.extend(synth::tone_with_noise(RATE, 220.0, 8000.0, 60.0, 1.0));
        assert!(spans(&samples).is_empty());
    }

    #[test]
    fn white_noise_is_not_an_artifact() {
        let mut samples = synth::syllables(RATE, 15.0);
        samples.extend(synth::white_noise(RATE, 8000.0, 6.0));
        assert!(spans(&samples).is_empty());
    }
}
