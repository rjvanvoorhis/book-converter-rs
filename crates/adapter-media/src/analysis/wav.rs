//! A minimal reader for mono 16-bit PCM WAV files.
//!
//! Written by hand rather than with `hound` because real clips can declare a
//! `data` chunk of 0x7FFFFFFF frames (streamed output whose length wasn't
//! known when the header was written), which `hound` refuses. Here the
//! declared size is clamped to the bytes actually present.

/// Mono 16-bit PCM samples and their rate.
#[derive(Debug)]
pub(crate) struct Pcm {
    pub samples: Vec<i16>,
    pub rate: u32,
}

/// Why a file isn't a WAV this crate can analyze.
#[derive(Debug, thiserror::Error)]
pub(crate) enum WavError {
    #[error("not a RIFF/WAVE file")]
    NotWave,
    #[error("WAV file has no fmt chunk")]
    NoFormat,
    #[error("WAV file has no data chunk")]
    NoData,
    #[error(
        "unsupported WAV format (format tag {format}, {channels} channel(s), {bits} bits); expected mono 16-bit PCM"
    )]
    Unsupported {
        format: u16,
        channels: u16,
        bits: u16,
    },
}

const FORMAT_PCM: u16 = 1;
const FORMAT_EXTENSIBLE: u16 = 0xFFFE;

#[derive(Clone, Copy)]
struct Format {
    tag: u16,
    channels: u16,
    rate: u32,
    bits: u16,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Parses a `fmt ` chunk body. `None` if it is too short to hold the fields.
fn parse_format(body: &[u8]) -> Option<Format> {
    let mut tag = u16_at(body, 0)?;
    let channels = u16_at(body, 2)?;
    let rate = u32_at(body, 4)?;
    let bits = u16_at(body, 14)?;
    if tag == FORMAT_EXTENSIBLE {
        // The sub-format GUID starts at byte 24; its first two bytes are
        // the real format tag.
        if let Some(sub) = u16_at(body, 24) {
            tag = sub;
        }
    }
    Some(Format {
        tag,
        channels,
        rate,
        bits,
    })
}

/// Reads mono 16-bit PCM from WAV `bytes`.
pub(crate) fn read(bytes: &[u8]) -> Result<Pcm, WavError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(WavError::NotWave);
    }

    let mut format = None;
    let mut data = None;
    let mut pos = 12;
    while let (Some(id), Some(size)) = (bytes.get(pos..pos + 4), u32_at(bytes, pos + 4)) {
        let body_start = pos + 8;
        let remaining = bytes.len() - body_start;
        let size = usize::try_from(size).unwrap_or(usize::MAX);
        // Clamp: a declared size can exceed what the file holds.
        let len = size.min(remaining);
        if id == b"data" {
            data = Some(&bytes[body_start..body_start + len]);
            break;
        }
        if id == b"fmt " {
            format = parse_format(&bytes[body_start..body_start + len]);
        }
        // Bodies are padded to an even length.
        pos = body_start.saturating_add(size).saturating_add(size & 1);
    }

    let format = format.ok_or(WavError::NoFormat)?;
    if format.tag != FORMAT_PCM || format.channels != 1 || format.bits != 16 {
        return Err(WavError::Unsupported {
            format: format.tag,
            channels: format.channels,
            bits: format.bits,
        });
    }
    let data = data.ok_or(WavError::NoData)?;
    // `chunks_exact` ignores a trailing odd byte.
    let samples = data
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    Ok(Pcm {
        samples,
        rate: format.rate,
    })
}

#[cfg(test)]
mod tests {
    use super::{WavError, read};

    /// Builds a WAV file; `declared_data_len` overrides the data chunk's size.
    fn wav(
        channels: u16,
        bits: u16,
        rate: u32,
        body: &[u8],
        declared_data_len: Option<u32>,
    ) -> Vec<u8> {
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * u32::from(channels) * u32::from(bits) / 8).to_le_bytes());
        out.extend_from_slice(&(channels * bits / 8).to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(
            &declared_data_len
                .unwrap_or_else(|| u32::try_from(body.len()).unwrap())
                .to_le_bytes(),
        );
        out.extend_from_slice(body);
        out
    }

    fn body(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    #[test]
    fn reads_a_well_formed_file() {
        let bytes = wav(1, 16, 24_000, &body(&[1, -2, 3]), None);
        let pcm = read(&bytes).unwrap();
        assert_eq!(pcm.samples, vec![1, -2, 3]);
        assert_eq!(pcm.rate, 24_000);
    }

    #[test]
    fn clamps_an_oversized_data_chunk_to_the_bytes_present() {
        let bytes = wav(1, 16, 24_000, &body(&[5, 6, 7, 8]), Some(0x7FFF_FFFF));
        assert_eq!(read(&bytes).unwrap().samples, vec![5, 6, 7, 8]);
    }

    #[test]
    fn ignores_a_trailing_odd_byte() {
        let mut data = body(&[9, 10]);
        data.push(0xAB);
        let bytes = wav(1, 16, 24_000, &data, None);
        assert_eq!(read(&bytes).unwrap().samples, vec![9, 10]);
    }

    #[test]
    fn rejects_stereo() {
        let bytes = wav(2, 16, 24_000, &body(&[1, 2]), None);
        assert!(matches!(
            read(&bytes),
            Err(WavError::Unsupported { channels: 2, .. })
        ));
    }

    #[test]
    fn rejects_eight_bit() {
        let bytes = wav(1, 8, 24_000, &[1, 2, 3], None);
        assert!(matches!(
            read(&bytes),
            Err(WavError::Unsupported { bits: 8, .. })
        ));
    }

    #[test]
    fn rejects_garbage() {
        assert!(matches!(
            read(b"this is not a wave file"),
            Err(WavError::NotWave)
        ));
    }

    #[test]
    fn reports_a_missing_fmt_chunk() {
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(b"WAVEdata");
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&[0, 0]);
        assert!(matches!(read(&bytes), Err(WavError::NoFormat)));
    }
}
