//! Finds problems in a rendered clip: noise artifacts and dead air.
//!
//! Pure, synchronous code over decoded samples; [`crate::PcmClipAnalyzer`]
//! does the file I/O around it.

use std::ops::Range;

use domain::{
    analysis::{Finding, IssueKind},
    duration::Millis,
};

mod levels;
mod noise;
mod silence;
pub(crate) mod wav;

use wav::Pcm;

/// Seconds per analysis frame, for the dead-air detector.
const FRAME_SECONDS: f64 = 0.02;

/// Every issue in one clip, sorted by start, non-overlapping.
///
/// A noise span that overlaps dead air is dropped: dead air wins. The
/// predecessor's noise detector flags digital silence (no dips, a perfectly
/// still centroid) as an artifact, which is really dead air.
pub(crate) fn analyze(pcm: &Pcm) -> Vec<Finding> {
    let frame_len = levels::frame_len(pcm.rate);
    let db = levels::frame_db(&pcm.samples, frame_len);
    let air = silence::dead_air(&db, FRAME_SECONDS);
    let noise: Vec<Range<usize>> = noise::artifact_spans(&pcm.samples, pcm.rate, &db)
        .into_iter()
        .filter(|span| {
            !air.iter()
                .any(|gap| span.start < gap.end && gap.start < span.end)
        })
        .collect();

    // Extension can carry one span past the start of the next.
    let mut merged: Vec<Range<usize>> = Vec::new();
    for span in noise {
        match merged.last_mut() {
            Some(last) if span.start <= last.end => last.end = last.end.max(span.end),
            _ => merged.push(span),
        }
    }

    // Integer arithmetic, never rounded seconds: 20 ms at 24 kHz.
    let frame_ms = 1000 * u64::try_from(frame_len).unwrap_or(u64::MAX) / u64::from(pcm.rate);
    let to_range = |span: &Range<usize>| {
        let at = |frame: usize| Millis::new(u64::try_from(frame).unwrap_or(u64::MAX) * frame_ms);
        at(span.start)..at(span.end)
    };

    let mut findings: Vec<Finding> = air
        .iter()
        .map(|span| Finding {
            range: to_range(span),
            kind: IssueKind::DeadAir,
        })
        .chain(merged.iter().map(|span| Finding {
            range: to_range(span),
            kind: IssueKind::NoiseArtifact,
        }))
        .collect();
    findings.sort_by_key(|finding| finding.range.start);
    findings
}

/// Deterministic synthetic signals for the detectors' tests. An LCG stands in
/// for a random source, so the crate needs no `rand` dependency.
#[cfg(test)]
pub(crate) mod synth {
    use std::f64::consts::TAU;

    struct Lcg(u64);

    impl Lcg {
        /// A value in `[-1, 1)`.
        fn next(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            #[allow(clippy::cast_precision_loss)]
            let unit = (self.0 >> 11) as f64 / (1u64 << 53) as f64;
            unit * 2.0 - 1.0
        }
    }

    fn count(rate: u32, seconds: f64) -> usize {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let n = (f64::from(rate) * seconds).round() as usize;
        n
    }

    #[allow(clippy::cast_possible_truncation)]
    fn sample(value: f64) -> i16 {
        value.clamp(-32768.0, 32767.0) as i16
    }

    pub(crate) fn silence(rate: u32, seconds: f64) -> Vec<i16> {
        vec![0; count(rate, seconds)]
    }

    pub(crate) fn tone(rate: u32, freq: f64, amplitude: f64, seconds: f64) -> Vec<i16> {
        tone_with_noise(rate, freq, amplitude, 0.0, seconds)
    }

    pub(crate) fn tone_with_noise(
        rate: u32,
        freq: f64,
        amplitude: f64,
        noise: f64,
        seconds: f64,
    ) -> Vec<i16> {
        let mut lcg = Lcg(0x5EED);
        (0..count(rate, seconds))
            .map(|n| {
                #[allow(clippy::cast_precision_loss)]
                let t = n as f64 / f64::from(rate);
                sample(amplitude * (TAU * freq * t).sin() + noise * lcg.next())
            })
            .collect()
    }

    pub(crate) fn white_noise(rate: u32, amplitude: f64, seconds: f64) -> Vec<i16> {
        let mut lcg = Lcg(0xBEEF);
        (0..count(rate, seconds))
            .map(|_| sample(amplitude * lcg.next()))
            .collect()
    }

    /// Speech-like: 200 ms tone bursts at varying pitch, each followed by
    /// 100 ms of silence, for `seconds` in total.
    pub(crate) fn syllables(rate: u32, seconds: f64) -> Vec<i16> {
        let mut out = Vec::new();
        let mut k = 0_u32;
        while out.len() < count(rate, seconds) {
            let freq = 150.0 + 25.0 * f64::from(k % 9);
            out.extend(tone(rate, freq, 8000.0, 0.2));
            out.extend(silence(rate, 0.1));
            k += 1;
        }
        out.truncate(count(rate, seconds));
        out
    }
}

#[cfg(test)]
mod tests {
    use domain::{analysis::IssueKind, duration::Millis};

    use super::{analyze, synth, wav::Pcm};

    const RATE: u32 = 24_000;

    fn pcm(samples: Vec<i16>) -> Pcm {
        Pcm {
            samples,
            rate: RATE,
        }
    }

    #[test]
    fn dead_air_then_a_tonal_artifact_are_both_reported_in_order() {
        let mut samples = synth::syllables(RATE, 6.0);
        samples.extend(synth::silence(RATE, 4.0));
        samples.extend(synth::syllables(RATE, 12.0));
        samples.extend(synth::tone_with_noise(RATE, 220.0, 8000.0, 60.0, 6.0));

        let findings = analyze(&pcm(samples));
        assert_eq!(findings.len(), 2, "{findings:?}");
        assert_eq!(findings[0].kind, IssueKind::DeadAir);
        assert_eq!(findings[1].kind, IssueKind::NoiseArtifact);
        assert!(findings[0].range.end <= findings[1].range.start);
        // Syllables end on a 100 ms gap, which joins the 4 s of zeros.
        let air_ms = findings[0].range.end.get() - findings[0].range.start.get();
        assert!((4000..=4200).contains(&air_ms), "{air_ms}");
    }

    #[test]
    fn a_zero_gap_alone_is_dead_air_not_a_noise_artifact() {
        let mut samples = synth::syllables(RATE, 6.0);
        samples.extend(synth::silence(RATE, 4.0));
        samples.extend(synth::syllables(RATE, 6.0));

        let findings = analyze(&pcm(samples));
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].kind, IssueKind::DeadAir);
    }

    #[test]
    fn a_clean_clip_has_no_findings() {
        assert!(analyze(&pcm(synth::syllables(RATE, 15.0))).is_empty());
    }

    #[test]
    fn findings_are_in_integer_milliseconds_on_frame_boundaries() {
        let mut samples = synth::syllables(RATE, 3.0);
        samples.extend(synth::silence(RATE, 3.0));
        let findings = analyze(&pcm(samples));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].range.end, Millis::new(6000));
        assert_eq!(findings[0].range.start.get() % 20, 0);
    }
}
