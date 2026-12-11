# Plan 015 — Real audio analysis: noise-artifact and dead-air detection

Status: ready for implementation
Planned by: strong-model session, 2026-11-20. Builds on plan 014 (the
audit page's "Add flagged" batches whatever analysis finds).

## Context / why

`AnalyzeSegments` is built end to end and the audit page can start it, but
production runs it against `app::testing::FakeAudioProcessor`, which always
reports nothing (`crates/adapter-http/src/state.rs`, `AppState::new`). So
the analyze step of the user's generate -> analyze -> regenerate -> finalize
loop is silently a no-op.

This plan adds the real `AudioProcessor`, `PcmClipAnalyzer`, in
`adapter-media`, detecting the domain's two `IssueKind`s:

- **`NoiseArtifact`**: the confirmed pocket-tts failure, where a segment
  that should end cleanly instead devolves into seconds of loud broadband
  noise and then a quieter steady tonal murk. The Python predecessor's
  detector (`book_converter/src/book_converter/infrastructure/
  speech_generation/noise_artifact_filter.py`, 286 lines) was tuned against
  an 8.5-hour book and a 45-candidate labelled set. **Port it faithfully**;
  its constants and the reasons for them are in that file's comments.
- **`DeadAir`**: unexpectedly long silence. No predecessor exists; this
  plan defines a simple silence-run detector, with thresholds taken from
  measurements of this project's real clips.

### Findings that shaped it (verified while planning; do not rediscover)

- **Clip format.** All 2,177 clips in `forge-out/clips` are WAV, mono,
  16-bit PCM, 24 kHz, 53 s median (max 87 s). The predecessor also only
  handled mono 16-bit.
- **WAV headers can lie.** The predecessor's `notes/*.wav` samples declare a
  data length of 0x7FFFFFFF frames (streamed output). A reader must clamp
  the `data` chunk size to the bytes actually present, not trust it.
  `hound` refuses such files, so the plan writes a ~60-line reader, the
  same choice this crate made for its MP4 writer.
- **Natural silence in real clips** (20 ms frames, a frame is silent when
  its level is more than 40 dB below the clip's loudest frame):
  - leading silence: median 0.42 s, max 0.76 s;
  - trailing silence: median 0.18 s, max 1.74 s (3 clips >= 1.0 s, 0 >= 2.0 s);
  - longest interior silence: median 1.40 s, p99 1.86 s, max 2.40 s
    (5 clips >= 2.0 s, 0 >= 2.5 s). The ~1.4 s median looks like the
    engine's paragraph pause.

  So **dead air = an interior silent run >= 3.0 s, or a leading/trailing
  run >= 2.0 s**. On this corpus that flags nothing, which is right: these
  clips were already listened to.
- **The Python noise detector finds 0 artifacts in all 2,177 clips.** The
  same reason applies.
- **Synthetic artifacts it does catch** (built by appending to 15 s of a
  real clip): 6 s of low-passed noise at the clip's RMS -> cut
  `(15.48, 21.0)`; a 220 Hz tone plus light noise -> `(15.48, 21.0)`; the
  same tone inserted mid-clip -> `(8.48, 17.84)` (the extension stage runs
  on into the following speech until speech is clearly sustained for
  0.5 s, by design); a 2.5 s tone -> `(15.48, 17.5)` (under the 3.2 s
  gate, caught by the strong-centroid fallback). Plain white noise is
  **not** caught (its centroid jitters above 150 Hz), matching the
  predecessor's "tonal murk" description.
- **The Python detector flags digital silence as an artifact**: 4 s of
  zeros mid-clip gave `(7.5, 15.84)`; 3 s of trailing zeros gave
  `(15.42, 18.0)`. Silence has no dips and a perfectly still (zero)
  centroid. That overlaps dead air, so this plan adds one rule the
  predecessor didn't need (it had no dead-air detector): **a noise span
  overlapping any dead-air span is dropped; dead air wins.**
- **Derived frame constants**, computed exactly as Python's `int()` does:
  frame length 480 samples (20 ms at 24 kHz), trigger window 50 frames,
  minimum core 75 frames, local-stability window 15 frames, extension
  confirm 25 frames, FFT length 2048, and the 3.2 s gate is
  `(end - start) * 0.02 >= 3.2`, i.e. >= 160 frames. Compute them from the
  sample rate, don't hard-code 24 kHz.
- **A clip's recorded duration comes from the engine's `X-Duration-Ms`
  header**, not its samples (`adapter-tts-pockettts`'s `render`), so a
  finding ending at the last frame may exceed `Rendered::duration` by a
  millisecond and fail `Analysis::new`'s bounds check. `RunAnalyzeSegments`
  therefore clamps findings to the segment's duration.
- `adapter-http` holds real adapters through shadow traits in
  `dynports.rs` (`DynM4bWriter` + `M4bWriterHandle`, etc.), because
  adapters never depend on each other. `AudioProcessor` gets the same pair.

### Design

- `PcmClipAnalyzer` (in `adapter-media`, the audio-processing adapter)
  implements `AudioProcessor::probe(handle)`: read the file
  (`tokio::fs::read`), then do all decoding and analysis in
  `tokio::task::spawn_blocking`.
- Pure, synchronous analysis code in `adapter-media/src/analysis/`, unit
  tested on synthetic signals.
- **A clip in another format is an error**, not "no findings" (the
  predecessor silently passed it through). Every clip this app renders is
  mono 16-bit; a different one means something upstream changed, and the
  user should hear about it rather than get a clean-looking analysis.
- **New external crate in `adapter-media`: `realfft`** (MIT; pulls in
  `rustfft`, MIT OR Apache-2.0) for the spectral centroid's real FFT.
  `domain`/`app` gain no dependency. No new port, no new dependency edge.

## Files to touch (and nothing else)

| Path | Layer | Change |
|---|---|---|
| `crates/adapter-media/Cargo.toml` | adapter | `realfft` |
| `crates/adapter-media/src/analysis/mod.rs` (new) | adapter | `analyze(samples, rate) -> Vec<Finding>`, merging the two detectors |
| `crates/adapter-media/src/analysis/wav.rs` (new) | adapter | minimal PCM WAV reader |
| `crates/adapter-media/src/analysis/levels.rs` (new) | adapter | per-frame dB, shared by both detectors |
| `crates/adapter-media/src/analysis/silence.rs` (new) | adapter | dead-air detector |
| `crates/adapter-media/src/analysis/noise.rs` (new) | adapter | the noise-artifact port |
| `crates/adapter-media/src/lib.rs` | adapter | `mod analysis;`, `PcmClipAnalyzer`, its `AudioProcessor` impl |
| `crates/adapter-media/tests/analysis.rs` (new) | adapter | `PcmClipAnalyzer` through the port, on WAV files written at test time |
| `crates/app/src/use_cases/jobs/analyze_segments.rs` | app | clamp findings to the segment's duration |
| `crates/adapter-http/src/dynports.rs` | adapter | `DynAudioProcessor`, `AudioProcessorHandle` |
| `crates/adapter-http/src/state.rs` | adapter | `processor: AudioProcessorHandle`, a required `AppState::new` argument |
| `crates/adapter-http/src/routes/*.rs` | adapter | only if a route names `state.processor`'s old type |
| `crates/bin/src/main.rs` | bin | construct `PcmClipAnalyzer`; update the module doc |
| `crates/bin/tests/http_smoke.rs` | bin | pass `FakeAudioProcessor::default()` to `AppState::new` |
| `CLAUDE.md` | docs | `adapter-media` (ffmpeg: m4b; clip analysis) |
| `docs/architecture.md` | docs | Decisions; the `IssueKind::DeadAir` Decision; Ports |

Must **not** be modified: `crates/domain` (the `Finding`/`IssueKind`/
`Analysis` types are used as they are), `app/src/ports/media.rs` (the port
is unchanged), `app/src/testing.rs` (the fake stays, for tests),
`web/`, `adapter-tts-pockettts`, the m4b code in `adapter-media`
(`mp4.rs`, `adts.rs`, `plan.rs`, the writer), and every other plan file.

## Steps

### Step 1 — `analysis/wav.rs`

```rust
/// Mono 16-bit PCM samples and their rate.
pub(crate) struct Pcm { pub samples: Vec<i16>, pub rate: u32 }

#[derive(Debug, thiserror::Error)]
pub(crate) enum WavError {
    #[error("not a RIFF/WAVE file")]
    NotWave,
    #[error("WAV file has no fmt chunk")]
    NoFormat,
    #[error("WAV file has no data chunk")]
    NoData,
    #[error("unsupported WAV format (format tag {format}, {channels} channel(s), {bits} bits); expected mono 16-bit PCM")]
    Unsupported { format: u16, channels: u16, bits: u16 },
}

pub(crate) fn read(bytes: &[u8]) -> Result<Pcm, WavError>;
```

Walk chunks after the 12-byte `RIFF....WAVE` header: each is a 4-byte id,
a little-endian `u32` size, the body, and a pad byte if the size is odd.
`fmt `: format tag (1 = PCM; also accept 0xFFFE `WAVE_FORMAT_EXTENSIBLE`
when its sub-format GUID's first two bytes are 1), channels, rate, bits.
`data`: **clamp its size to the bytes remaining** and stop walking (it's
the last chunk that matters). A trailing odd byte is ignored. Unit tests:
a well-formed file; a `data` size of 0x7FFFFFFF over a short body reads
the body; stereo -> `Unsupported`; 8-bit -> `Unsupported`; garbage ->
`NotWave`; an `fmt `-less file -> `NoFormat`.

### Step 2 — `analysis/levels.rs`

```rust
/// One 20 ms frame's level in dB: `20 * log10(rms + 1.0)`, as the
/// predecessor computes it, over whole frames only.
pub(crate) fn frame_db(samples: &[i16], frame_len: usize) -> Vec<f64>;
pub(crate) fn frame_len(rate: u32) -> usize; // max(1, (rate as f64 * 0.02) as usize)
```

### Step 3 — `analysis/silence.rs` (dead air)

```rust
const SILENCE_BELOW_PEAK_DB: f64 = 40.0;
/// A frame this quiet is silent however quiet the clip is (rms <= ~9 of
/// 32768), so an all-silent clip still counts.
const ABSOLUTE_SILENCE_DB: f64 = 20.0;
const MIN_INTERIOR_SECONDS: f64 = 3.0;
const MIN_EDGE_SECONDS: f64 = 2.0;

/// Silent runs long enough to be dead air, as frame ranges.
pub(crate) fn dead_air(db: &[f64], frame_seconds: f64) -> Vec<Range<usize>>;
```

A frame is silent when `db < peak - 40` or `db < 20` (`peak` = the clip's
max frame dB). Collect maximal runs of silent frames. A run touching frame
0 or the last frame is an edge run and qualifies at >= 2.0 s; any other run
qualifies at >= 3.0 s; a run covering the whole clip is an edge run.
Compare durations as `len as f64 * frame_seconds >= threshold` (so 150
frames = 3.0 s qualifies). Document the measured corpus numbers from
Context in the module doc, so the next person knows where 3.0/2.0 came from.

Unit tests on synthetic sample vectors: a 4 s gap of zeros between two
loud stretches -> one interior run; a 2.5 s gap -> none; 2.5 s of trailing
zeros -> one; 1.0 s leading -> none; an all-zero clip -> one run covering
it; low-level noise (rms ~ 30) for 4 s between loud stretches (rms ~ 3000)
-> one run (it is > 40 dB below the peak).

### Step 4 — `analysis/noise.rs` (the port)

Port `noise_artifact_filter.py`'s detection half (`_find_artifact_spans`
and its helpers) **line for line**. Not the splice/fade half: nothing cuts
audio yet (`CleanSegments` is not built). Copy the module-level comments
explaining the constants into the Rust module doc and constant docs — they
are the only record of how the thresholds were tuned.

```rust
/// Artifact spans as frame ranges, exactly as the predecessor's
/// `_find_artifact_spans` returns them (in frames, before conversion).
pub(crate) fn artifact_spans(samples: &[i16], rate: u32, db: &[f64]) -> Vec<Range<usize>>;
```

Matching Python's semantics exactly matters for the parity check
(acceptance check 5):

- `rms + 1.0` before `log10` (from `levels::frame_db`).
- `_rolling_near_silence_ratio` and `_rolling_std` slice
  `[max(0, i - half), min(n, i + half))` — half-open, `half = window / 2`,
  so a 50-frame window covers 50 frames in the middle and fewer at the
  edges. `np.std` is the population std (divide by count).
- `near_silence_ratio[i]` = fraction of the local slice with
  `value < local_max - 30.0`.
- Core spans: runs with `ratio <= 0.02` of length >= 75 frames, including
  a run reaching the end.
- The centroid track is computed **only if** there is a core span, as in
  Python.
- `_spectral_centroid_track`: `fft_len = max(frame_len, (rate as f64 *
  (2048.0 / 24000.0)) as usize)`; `half = fft_len / 2`; zero-pad the
  samples with `half + fft_len` zeros on the left and `half + fft_len` on
  the right (Python pads both sides by `half + fft_len`); frame `k`'s
  window starts at `k * frame_len + frame_len / 2 + half + fft_len - half`
  in the padded buffer. Window: **symmetric** Hann,
  `0.5 - 0.5 * cos(2πn / (N - 1))` (numpy's `hanning`). Power =
  `|rfft|²`; frequencies `k * rate / fft_len` for `k in 0..=fft_len/2`;
  centroid = `Σ power·freq / (Σ power + 1e-9)`. Use `realfft`'s
  `RealFftPlanner::<f64>`, planning once per clip.
- Confirmation per core span `[s, e)`: `median(local_std[s..e]) < 150`
  **and** `percentile75(local_std[s..e]) < 150` **and**
  (`(e - s) as f64 * 0.02 >= 3.2` **or** `median < 50`). `np.median` of an
  even count averages the two middle values; `np.percentile(_, 75)` uses
  linear interpolation: index `0.75 * (len - 1)`, interpolate between its
  floor and ceil.
- Extension: `is_clearly_speech = local_std >= 300`; each confirmed span's
  end becomes `_first_sustained_true(is_clearly_speech, end, 25)` (the first
  index `j >= end` starting 25 consecutive trues, else `n`).

Unit tests, with a small deterministic generator in the test module (an
LCG for noise, so no `rand` dependency):
- 15 s of "syllables" (200 ms tone bursts at varying pitch, separated by
  100 ms of silence) -> no spans;
- the same followed by 6 s of a steady 220 Hz tone plus light noise ->
  one span starting within 0.1 s of the 15 s mark;
- the same with only 1.0 s of tone -> no spans (under 75 frames);
- 6 s of white noise after the syllables -> no spans (centroid jitter),
  matching the predecessor.

### Step 5 — `analysis/mod.rs`

```rust
/// Every issue in one clip, sorted by start, non-overlapping.
pub(crate) fn analyze(pcm: &Pcm) -> Vec<Finding>;
```

1. `db = frame_db(...)`; `air = silence::dead_air(&db, 0.02)`;
   `noise = noise::artifact_spans(...)`.
2. Drop every noise span that overlaps any dead-air span (half-open
   overlap: `a.start < b.end && b.start < a.end`).
3. Merge the remaining noise spans where they overlap or touch (extension
   can carry one span past the next one's start).
4. Convert frames to `Millis`: `frame * frame_ms` with
   `frame_ms = 1000 * frame_len / rate` computed in integer arithmetic
   (20 at 24 kHz); emit `Finding { range, kind }`, dead air as
   `IssueKind::DeadAir`, noise as `IssueKind::NoiseArtifact`; sort by
   start.

Unit test: a clip with a 4 s zero gap followed later by a tonal artifact
yields one `DeadAir` then one `NoiseArtifact`, non-overlapping; the zero
gap alone yields `DeadAir` only (not the `NoiseArtifact` the predecessor
would report).

### Step 6 — `PcmClipAnalyzer`

In `lib.rs` (or `analysis/mod.rs`, re-exported from `lib.rs`):

```rust
/// [`AudioProcessor`] over this app's rendered clips (mono 16-bit PCM WAV
/// files): finds noise artifacts and dead air.
#[derive(Debug, Default, Clone, Copy)]
pub struct PcmClipAnalyzer;
```

`probe(clip)`: `tokio::fs::read(clip)`, then `spawn_blocking` running
`wav::read` + `analyze`. Errors (I/O, `WavError`, a join error) map into
`AudioProcessorError` the way the writer maps its errors into
`M4bWriterError`.

`tests/analysis.rs`: write WAV files into a `tempfile` dir with a tiny
test-local WAV writer, then probe through the port: a clean syllable clip
-> empty; a clip with a 4 s silence gap -> one `DeadAir` finding near
4.0 s long; a clip with a tonal tail -> one `NoiseArtifact`; a stereo
file -> `Err`; a missing file -> `Err`.

### Step 7 — `app`: clamp to the segment's duration

In `RunAnalyzeSegments`, after `probe`, map each finding's range to
`start.min(d)..end.min(d)` with `d = segment.render.duration`, dropping
any that become empty. Comment why (the duration comes from the engine,
not the samples). Add a `#[cfg(test)]` test with a `FakeAudioProcessor`
whose finding ends 5 ms past the segment's duration: the job succeeds and
the stored finding ends at the duration.

### Step 8 — wiring

- `dynports.rs`: `DynAudioProcessor` (`async fn probe(&self, clip: &str) ->
  Result<Vec<Finding>, AudioProcessorError>`, blanket impl for
  `T: AudioProcessor + Send + Sync`) and
  `pub struct AudioProcessorHandle(pub Arc<dyn DynAudioProcessor>)`
  implementing `AudioProcessor`, exactly like `M4bWriterHandle`.
- `state.rs`: `processor: AudioProcessorHandle`; `AppState::new` takes a
  new generic `processor: Pr` (`Pr: AudioProcessor + Send + Sync +
  'static`) in the same style as its other adapter arguments. Remove
  `FakeAudioProcessor` from this file's imports and docs; update the
  module doc, which lists `processor` as a stand-in.
- Fix whatever route used `state.processor` (it should only need
  `&state.processor` or `state.processor.clone()`).
- `bin/src/main.rs`: pass `PcmClipAnalyzer`; update the module doc's
  "remaining in-memory pieces" sentence (only the job queue remains).
- `bin/tests/http_smoke.rs`: both `AppState::new` calls pass
  `app::testing::FakeAudioProcessor::default()`.

### Step 9 — docs

- `CLAUDE.md` "Built:" paragraph: `adapter-media` (ffmpeg: m4b; clip
  analysis).
- `docs/architecture.md`:
  - In the `IssueKind::DeadAir` Decision, add that both detectors are now
    built (pointing at the new Decision).
  - New Decision **"Audio analysis is real: `PcmClipAnalyzer` ports the
    predecessor's noise detector and adds a dead-air detector."** Cover:
    analysis was a no-op in production before; the port is faithful
    (constants unchanged, the 8.5-hour tuning provenance); dead-air
    thresholds and the corpus measurements behind them; dead air wins over
    an overlapping noise span, and why (the predecessor flags digital
    silence); unsupported formats are errors; findings are clamped to
    `Rendered::duration`, and why; `realfft` as a new crate in
    `adapter-media`; parity with the Python detector was checked on
    synthetic artifacts (by the verifier); there are still no real
    artifacts in the corpus to test against.
  - The `bin`/`adapter-http` Decisions that call `FakeAudioProcessor` the
    remaining production fake: note it's replaced.

## Acceptance checks

The root `/check` suite is implied. Use `CARGO_TARGET_DIR=
C:/Users/RVANVO~1/AppData/Local/Temp/claude/fe5b0da8a434009a/f9ee3fee-3b98-4216-8292-c1ef8b634c72/scratchpad/target`
if `target/debug/bin.exe` is locked. Never kill a user process.

1. `cargo test -p adapter-media` passes, including every unit test in
   Steps 1–5 and the five integration tests in Step 6.
2. `cargo test -p app analyze_segments` passes, including the clamp test.
3. `cargo test -p bin --test http_smoke` passes.
4. `grep -rn "FakeAudioProcessor" crates/adapter-http/src crates/bin/src`
   finds nothing.
5. **Done by the verifier — parity with the predecessor.** From a scratch
   program outside the repo, run `PcmClipAnalyzer` over:
   (a) the synthetic WAVs in the verifier's scratchpad `synth/` (low-passed
   noise tail, tone tail, tone mid-clip, 2.5 s tone, white noise, 4 s
   zero gap, 3 s zero tail, clean), comparing `NoiseArtifact` spans with
   the Python detector's cuts: equal to the frame (20 ms), except that
   spans overlapping dead air are absent and reported as `DeadAir`;
   (b) every clip in `forge-out/clips` (read only): zero findings,
   matching both the Python detector and the silence measurements.
   Report timings for (b).
6. **Done by the verifier, if the user's stack runs the new build:** run
   Analyze on one transcript in the UI and confirm it completes; otherwise
   report it as not done.

## Out of scope

- Cutting artifacts out of audio (`CleanSegments`, the predecessor's
  splice/fade half).
- Re-tuning the predecessor's thresholds, or any new `IssueKind`.
- Analyzing a finalized m4b (finalized transcripts can't be analyzed by
  design).
- Running analysis in parallel; `RunAnalyzeSegments` stays sequential.
- Analyzing during generation (automatic analysis after each render).

## Risks / notes for the implementer

- **Faithfulness over elegance in `noise.rs`.** Keep the predecessor's
  structure (rolling helpers, the explicit `O(n·window)` loops) so the
  parity check means something. Optimise only if a 60 s clip takes over
  ~200 ms in release mode, and then without changing results.
- **Half-open, uneven windows** are the classic porting bug here:
  `[i - half, i + half)`, clamped, not centred-inclusive.
- **Integer frame math, not float `Millis`.** Never round seconds; convert
  frame indices with integer arithmetic.
- **Don't add `rand`**: an inline LCG is enough for tests.
- If `realfft` doesn't build on this toolchain (rustc 1.89), stop and
  report; don't hand-roll an FFT.
- If something in this plan doesn't match the code, stop and report it.

## Routing log

- **Implementer:** the `plan-implementer` agent (cheaper model), one
  dispatch, ~19 minutes, 34 tool calls.
- **Round-trips:** 0. No hand-fixes.
- **Diff audit.** Files modified after this plan was written are exactly
  the files table (16 files). `domain`, the port, `app::testing`, `web/`
  and the m4b code are untouched. `analyze` drops noise spans overlapping
  dead air, merges the rest, converts frames with integer math, sorts.
  `RunAnalyzeSegments` clamps to `render.duration`. `realfft` 3.5.1 is the
  only new crate.
- **Deviations (accepted):** the low-noise dead-air test uses rms ~20
  rather than ~30 (30 vs 3000 is 39.7 dB, not over 40); the tonal-tail
  test allows a start of 14.9–15.6 s (the 1 s trigger window delays the
  core by half a window, as Python's 15.48 shows); extra tests for the
  derived constants and numpy-style median/percentile; frame counts as
  constants with a test that the float derivation agrees; cast allows in
  the integration test's signal generator.
- **Check suite, re-run independently** (scratch `CARGO_TARGET_DIR`):
  `cargo fmt --check` clean; clippy zero warnings (upstream `esaxx-rs` note
  only); `cargo test --workspace` 368 passed, 0 failed; `check-deps.py` OK.
- **Acceptance check 5 (verifier), through `PcmClipAnalyzer` in a scratch
  release build outside the repo:**
  - (a) Synthetic set vs. the Python detector: `lowpass_tail` 15.48–21.00,
    `tone_tail` 15.48–21.00, `tone_mid` 8.48–17.84, `tone_short`
    15.48–17.50 — identical to Python. `white_tail` and `clean` empty in
    both. `zero_gap` → `DeadAir` 7.00–11.00 and `zero_tail` → `DeadAir`
    14.90–18.00 (the clip's own quiet ending joins the zeros) where Python
    reported noise, as designed.
  - (b) All 2,177 clips in `forge-out/clips` (read only): 0 findings, 0
    errors, 22.7 s total, 10.4 ms per clip.
- **Acceptance check 6: not done**; the user's running `bin` predates
  plans 014 and 015.
