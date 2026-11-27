//! Just enough ADTS (raw AAC stream) parsing to walk an encoded part frame
//! by frame: each frame's audio parameters and its payload.

/// The audio parameters every ADTS frame header repeats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFormat {
    /// The MPEG-4 audio object type (2 = AAC-LC, what ffmpeg's encoder
    /// produces).
    pub object_type: u8,
    /// The 4-bit index into the standard sample-rate table.
    pub frequency_index: u8,
    /// The 3-bit channel configuration (1 = mono, 2 = stereo, ...).
    pub channel_config: u8,
}

impl AudioFormat {
    /// Samples in one AAC frame.
    pub const SAMPLES_PER_FRAME: u64 = 1024;

    /// Samples per second.
    pub fn sample_rate(self) -> u32 {
        SAMPLE_RATES[usize::from(self.frequency_index)]
    }
}

/// The sample rates an ADTS header's 4-bit frequency index can name.
const SAMPLE_RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
    7_350,
];

/// One ADTS frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame<'a> {
    pub format: AudioFormat,
    /// The raw AAC frame, without its ADTS header — what an MP4 sample
    /// holds.
    pub payload: &'a [u8],
}

/// Iterates the frames of an ADTS stream. Yields `None` items never; yields
/// `Err(Malformed)` once, then stops, at the first byte that isn't the
/// start of a complete, well-formed frame.
pub fn frames(bytes: &[u8]) -> Frames<'_> {
    Frames { rest: bytes }
}

/// The stream isn't a run of complete, well-formed ADTS frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed;

pub struct Frames<'a> {
    rest: &'a [u8],
}

impl<'a> Frames<'a> {
    fn parse(&mut self) -> Option<Frame<'a>> {
        const HEADER_LEN: usize = 7;
        const CRC_LEN: usize = 2;

        let header = self.rest.get(..HEADER_LEN)?;
        // Twelve set bits open every frame.
        if header[0] != 0xFF || header[1] & 0xF0 != 0xF0 {
            return None;
        }
        // The low bit of the second byte is set when there is *no* CRC
        // after the fixed header.
        let header_len = if header[1] & 0x01 == 0 {
            HEADER_LEN + CRC_LEN
        } else {
            HEADER_LEN
        };
        let format = AudioFormat {
            object_type: (header[2] >> 6) + 1,
            frequency_index: (header[2] >> 2) & 0x0F,
            channel_config: ((header[2] & 0x01) << 2) | (header[3] >> 6),
        };
        if usize::from(format.frequency_index) >= SAMPLE_RATES.len() {
            return None;
        }
        // 13 bits spanning three bytes; counts the header itself.
        let len = (usize::from(header[3] & 0x03) << 11)
            | (usize::from(header[4]) << 3)
            | usize::from(header[5] >> 5);
        let payload = self.rest.get(..len)?.get(header_len..)?;
        self.rest = &self.rest[len..];
        Some(Frame { format, payload })
    }
}

impl<'a> Iterator for Frames<'a> {
    type Item = Result<Frame<'a>, Malformed>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        let frame = self.parse();
        if frame.is_none() {
            // Nothing after a bad frame can be trusted to be aligned.
            self.rest = &[];
        }
        Some(frame.ok_or(Malformed))
    }
}

/// Whether `bytes` is a non-empty run of complete, well-formed ADTS frames
/// that all share one audio format.
pub fn is_valid(bytes: &[u8]) -> bool {
    let mut format = None;
    for frame in frames(bytes) {
        let Ok(frame) = frame else {
            return false;
        };
        if *format.get_or_insert(frame.format) != frame.format {
            return false;
        }
    }
    format.is_some()
}

#[cfg(test)]
pub mod tests {
    use super::{AudioFormat, Malformed, frames, is_valid};

    /// A syntactically valid mono 24 kHz AAC-LC ADTS frame carrying
    /// `payload`.
    pub fn frame(payload: &[u8]) -> Vec<u8> {
        let len = payload.len() + 7;
        let mut bytes = vec![
            0xFF,
            0xF1,                                             // no CRC
            0x40 | (6 << 2),                                  // AAC-LC, frequency index 6 = 24 kHz
            0x40 | u8::try_from((len >> 11) & 0x03).unwrap(), // mono
            u8::try_from((len >> 3) & 0xFF).unwrap(),
            u8::try_from((len & 0x07) << 5).unwrap(),
            0,
        ];
        bytes.extend_from_slice(payload);
        bytes
    }

    #[test]
    fn walks_frames_yielding_format_and_payload() {
        let stream = [frame(b""), frame(b"abc"), frame(&[7; 2500])].concat();
        let frames: Vec<_> = frames(&stream).map(Result::unwrap).collect();

        assert_eq!(frames.len(), 3);
        assert_eq!(frames[1].payload, b"abc");
        assert_eq!(frames[2].payload.len(), 2500);
        assert_eq!(
            frames[0].format,
            AudioFormat {
                object_type: 2,
                frequency_index: 6,
                channel_config: 1,
            }
        );
        assert_eq!(frames[0].format.sample_rate(), 24_000);
    }

    #[test]
    fn a_crc_is_skipped_as_part_of_the_header() {
        let mut with_crc = frame(b"\xAA\xBBpayload");
        with_crc[1] = 0xF0; // CRC present: two more header bytes
        let frames: Vec<_> = frames(&with_crc).map(Result::unwrap).collect();
        assert_eq!(frames[0].payload, b"payload");
    }

    #[test]
    fn stops_with_an_error_at_the_first_bad_frame() {
        let mut truncated = [frame(b"one"), frame(b"two")].concat();
        truncated.pop();
        let walked: Vec<_> = frames(&truncated).collect();
        assert_eq!(walked.len(), 2);
        assert!(walked[0].is_ok());
        assert_eq!(walked[1], Err(Malformed));
    }

    #[test]
    fn validity_needs_whole_frames_of_one_format() {
        assert!(is_valid(&[frame(b"a"), frame(b"b")].concat()));
        assert!(!is_valid(&[]));
        assert!(!is_valid(b"RIFF....WAVEfmt "));

        let mut stereo = frame(b"b");
        stereo[3] = (stereo[3] & 0x3F) | 0x80;
        assert!(!is_valid(&[frame(b"a"), stereo].concat()));
    }
}
