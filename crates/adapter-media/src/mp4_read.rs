//! Reading back an m4b's audio frame table and chapter positions, so a
//! later write can copy its leading chapters byte for byte instead of
//! re-encoding them.
//!
//! This reads the layout [`crate::mp4`] writes, and no other: one `soun`
//! track with a per-frame `stsz`, and chapters in a `text` track (or, failing
//! that, the Nero `chpl` list). Anything else is [`Mp4Error::Unreadable`].
//! Only the top-level boxes are walked from disk, by seeking; `moov` alone is
//! read into memory.

use std::path::Path;

use tokio::io::{AsyncReadExt, AsyncSeekExt};

use crate::{adts::AudioFormat, mp4::Mp4Error};

/// The audio of an existing m4b, as a frame table.
pub struct SourceAudio {
    /// The AAC parameters of every frame.
    pub format: AudioFormat,
    /// Every frame's size, in order.
    pub sizes: Vec<u32>,
    /// Each chunk: its file offset and how many frames it holds, in order.
    pub chunks: Vec<(u64, u32)>,
    /// The frame each chapter starts at, in order.
    pub chapter_starts: Vec<u64>,
}

/// More chapters than any real book has; a file claiming more is damaged.
const MAX_CHAPTERS: u64 = 65_536;

/// Reads `path`'s frame table and chapter starts. The file is closed before
/// this returns.
///
/// # Errors
/// [`Mp4Error::Unreadable`] if the file isn't an audiobook this app wrote;
/// [`Mp4Error::Io`] if it can't be read.
pub async fn read(path: &Path) -> Result<SourceAudio, Mp4Error> {
    let display = path.to_string_lossy().into_owned();
    let unreadable = |reason: &'static str| Mp4Error::Unreadable {
        path: display.clone(),
        reason,
    };

    let moov = {
        let mut file = tokio::fs::File::open(path).await?;
        let len = file.metadata().await?.len();
        let mut pos = 0_u64;
        loop {
            if pos + 8 > len {
                return Err(unreadable("no moov box"));
            }
            file.seek(std::io::SeekFrom::Start(pos)).await?;
            let mut header = [0_u8; 8];
            file.read_exact(&mut header).await?;
            let short = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
            let kind = [header[4], header[5], header[6], header[7]];
            let (header_len, size) = match short {
                1 => {
                    let mut wide = [0_u8; 8];
                    file.read_exact(&mut wide).await?;
                    (16, u64::from_be_bytes(wide))
                }
                0 => (8, len - pos),
                n => (8, u64::from(n)),
            };
            if size < header_len || pos + size > len {
                return Err(unreadable("truncated box"));
            }
            if &kind == b"moov" {
                let body = usize::try_from(size - header_len)
                    .map_err(|_| unreadable("moov box too large"))?;
                let mut moov = vec![0_u8; body];
                file.seek(std::io::SeekFrom::Start(pos + header_len))
                    .await?;
                file.read_exact(&mut moov).await?;
                break moov;
            }
            pos += size;
        }
        // `file` is dropped here, before anything else happens: the caller
        // may rename a new file over this one.
    };

    parse(&moov).map_err(unreadable)
}

type Parsed<T> = Result<T, &'static str>;
type BoxList<'a> = Vec<([u8; 4], &'a [u8])>;

/// The boxes laid end to end in `data`.
fn children(data: &[u8]) -> Parsed<BoxList<'_>> {
    let mut boxes = Vec::new();
    let mut pos = 0_usize;
    while pos < data.len() {
        let short = u32_at(data, pos)?;
        let kind: [u8; 4] = data
            .get(pos + 4..pos + 8)
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or("truncated box header")?;
        let (header_len, size) = match short {
            1 => (
                16,
                usize::try_from(u64_at(data, pos + 8)?).map_err(|_| "box too large")?,
            ),
            0 => (8, data.len() - pos),
            n => (8, usize::try_from(n).map_err(|_| "box too large")?),
        };
        if size < header_len {
            return Err("box smaller than its own header");
        }
        let body = data
            .get(pos + header_len..pos + size)
            .ok_or("truncated box")?;
        boxes.push((kind, body));
        pos += size;
    }
    Ok(boxes)
}

fn child<'a>(boxes: &BoxList<'a>, kind: [u8; 4]) -> Option<&'a [u8]> {
    boxes
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|&(_, body)| body)
}

fn u32_at(data: &[u8], at: usize) -> Parsed<u32> {
    data.get(at..at + 4)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u32::from_be_bytes)
        .ok_or("truncated box")
}

fn u64_at(data: &[u8], at: usize) -> Parsed<u64> {
    data.get(at..at + 8)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u64::from_be_bytes)
        .ok_or("truncated box")
}

fn count_at(data: &[u8], at: usize) -> Parsed<usize> {
    usize::try_from(u32_at(data, at)?).map_err(|_| "count too large")
}

/// One track's handler type, timescale, and sample tables.
struct Track<'a> {
    handler: [u8; 4],
    timescale: u32,
    stbl: BoxList<'a>,
}

fn track(trak: &[u8]) -> Parsed<Track<'_>> {
    let mdia = children(child(&children(trak)?, *b"mdia").ok_or("a track without media")?)?;
    let hdlr = child(&mdia, *b"hdlr").ok_or("a track without a handler")?;
    let handler: [u8; 4] = hdlr
        .get(8..12)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or("truncated box")?;
    let mdhd = child(&mdia, *b"mdhd").ok_or("a track without a header")?;
    // Version 1 has 64-bit times, which pushes the timescale four bytes
    // further in.
    let timescale = match mdhd.first() {
        Some(1) => u32_at(mdhd, 20)?,
        Some(_) => u32_at(mdhd, 12)?,
        None => return Err("truncated box"),
    };
    let minf = children(child(&mdia, *b"minf").ok_or("a track without media info")?)?;
    let stbl = children(child(&minf, *b"stbl").ok_or("a track without sample tables")?)?;
    Ok(Track {
        handler,
        timescale,
        stbl,
    })
}

fn parse(moov: &[u8]) -> Parsed<SourceAudio> {
    let moov = children(moov)?;
    let mut audio = None;
    let mut text = None;
    for (kind, body) in &moov {
        if kind != b"trak" {
            continue;
        }
        let track = track(body)?;
        match &track.handler {
            b"soun" => {
                if audio.replace(track).is_some() {
                    return Err("more than one audio track");
                }
            }
            b"text" => {
                if text.is_none() {
                    text = Some(track);
                }
            }
            _ => {}
        }
    }
    let audio = audio.ok_or("no audio track")?;

    let format = audio_format(&audio.stbl)?;
    let sizes = frame_sizes(&audio.stbl)?;
    let chunks = chunks(&audio.stbl, sizes.len())?;

    let timed_starts: Vec<(u64, u32)> = match &text {
        Some(text) => text_starts(text)?,
        None => chpl_starts(&moov)?,
    };
    let rate = u128::from(format.sample_rate());
    let chapter_starts = timed_starts
        .iter()
        .map(|&(start, timescale)| {
            if timescale == 0 {
                return Err("a zero timescale");
            }
            let denominator = u128::from(timescale) * u128::from(AudioFormat::SAMPLES_PER_FRAME);
            let frame = (u128::from(start) * rate).div_ceil(denominator);
            u64::try_from(frame).map_err(|_| "a chapter start out of range")
        })
        .collect::<Parsed<Vec<u64>>>()?;
    if chapter_starts.is_empty() {
        return Err("no chapters");
    }

    Ok(SourceAudio {
        format,
        sizes,
        chunks,
        chapter_starts,
    })
}

/// The AAC parameters, from the first sample entry's `esds`.
fn audio_format(stbl: &BoxList<'_>) -> Parsed<AudioFormat> {
    let stsd = child(stbl, *b"stsd").ok_or("no sample description")?;
    let entries = children(stsd.get(8..).ok_or("truncated box")?)?;
    let (kind, entry) = entries.first().ok_or("no sample entry")?;
    if kind != b"mp4a" {
        return Err("the audio is not AAC");
    }
    // A 28-byte audio sample entry, then its child boxes.
    let inner = children(entry.get(28..).ok_or("truncated box")?)?;
    let esds = child(&inner, *b"esds").ok_or("no decoder configuration")?;

    // Version/flags, then nested descriptors: ES, decoder config, and in it
    // the AudioSpecificConfig.
    let es = descriptor(esds.get(4..).ok_or("truncated box")?, 0x03)?;
    let decoder = descriptor(es.get(3..).ok_or("truncated box")?, 0x04)?;
    let config = descriptor(decoder.get(13..).ok_or("truncated box")?, 0x05)?;
    let (&b0, &b1) = config
        .first()
        .zip(config.get(1))
        .ok_or("truncated decoder configuration")?;
    let format = AudioFormat {
        object_type: b0 >> 3,
        frequency_index: ((b0 & 7) << 1) | (b1 >> 7),
        channel_config: (b1 >> 3) & 0x0F,
    };
    if format.frequency_index >= 13 {
        return Err("an unknown sample rate");
    }
    Ok(format)
}

/// The body of the first MPEG-4 descriptor tagged `tag` among those laid end
/// to end in `data`. Lengths are 1 to 4 bytes of 7 bits each, the high bit
/// set on all but the last.
fn descriptor(data: &[u8], tag: u8) -> Parsed<&[u8]> {
    let mut pos = 0_usize;
    while pos < data.len() {
        let found = data[pos];
        pos += 1;
        let mut size = 0_usize;
        for _ in 0..4 {
            let byte = *data.get(pos).ok_or("truncated descriptor")?;
            pos += 1;
            size = (size << 7) | usize::from(byte & 0x7F);
            if byte & 0x80 == 0 {
                break;
            }
        }
        let body = data.get(pos..pos + size).ok_or("truncated descriptor")?;
        if found == tag {
            return Ok(body);
        }
        pos += size;
    }
    Err("a missing descriptor")
}

fn frame_sizes(stbl: &BoxList<'_>) -> Parsed<Vec<u32>> {
    let stsz = child(stbl, *b"stsz").ok_or("no frame sizes")?;
    let uniform = u32_at(stsz, 4)?;
    let count = count_at(stsz, 8)?;
    if uniform != 0 {
        // Capped by what the chunk table can address.
        return Ok(vec![uniform; count]);
    }
    (0..count)
        .map(|i| u32_at(stsz, 12 + i * 4))
        .collect::<Parsed<Vec<u32>>>()
}

/// Each chunk's offset and frame count.
fn chunks(stbl: &BoxList<'_>, frames: usize) -> Parsed<Vec<(u64, u32)>> {
    let offsets: Vec<u64> = if let Some(stco) = child(stbl, *b"stco") {
        let count = count_at(stco, 4)?;
        (0..count)
            .map(|i| u32_at(stco, 8 + i * 4).map(u64::from))
            .collect::<Parsed<_>>()?
    } else if let Some(co64) = child(stbl, *b"co64") {
        let count = count_at(co64, 4)?;
        (0..count)
            .map(|i| u64_at(co64, 8 + i * 8))
            .collect::<Parsed<_>>()?
    } else {
        return Err("no chunk offsets");
    };

    let stsc = child(stbl, *b"stsc").ok_or("no chunk table")?;
    let runs = count_at(stsc, 4)?;
    let mut table = Vec::with_capacity(runs);
    for i in 0..runs {
        let first_chunk = u32_at(stsc, 8 + i * 12)?;
        let per_chunk = u32_at(stsc, 12 + i * 12)?;
        table.push((first_chunk, per_chunk));
    }

    let mut chunks = Vec::with_capacity(offsets.len());
    let mut total = 0_usize;
    for (index, offset) in offsets.into_iter().enumerate() {
        let number = u32::try_from(index + 1).map_err(|_| "too many chunks")?;
        let per_chunk = table
            .iter()
            .rev()
            .find(|&&(first, _)| first <= number)
            .map(|&(_, per_chunk)| per_chunk)
            .ok_or("a chunk before the first run")?;
        total += usize::try_from(per_chunk).map_err(|_| "count too large")?;
        chunks.push((offset, per_chunk));
    }
    if total != frames {
        return Err("the chunk table doesn't match the frame table");
    }
    Ok(chunks)
}

/// Chapter starts from the `text` track's sample durations, in that track's
/// timescale.
fn text_starts(text: &Track<'_>) -> Parsed<Vec<(u64, u32)>> {
    let stts = child(&text.stbl, *b"stts").ok_or("no chapter times")?;
    let entries = count_at(stts, 4)?;
    let mut starts = Vec::new();
    let mut clock = 0_u64;
    for i in 0..entries {
        let samples = u32_at(stts, 8 + i * 8)?;
        let duration = u32_at(stts, 12 + i * 8)?;
        for _ in 0..samples {
            if starts.len() as u64 >= MAX_CHAPTERS {
                return Err("too many chapters");
            }
            starts.push((clock, text.timescale));
            clock += u64::from(duration);
        }
    }
    Ok(starts)
}

/// Chapter starts from the Nero `chpl` list, in 100 ns units. Used when
/// there is no text track.
fn chpl_starts(moov: &BoxList<'_>) -> Parsed<Vec<(u64, u32)>> {
    let udta = child(moov, *b"udta").ok_or("no chapters")?;
    let chpl = child(&children(udta)?, *b"chpl").ok_or("no chapters")?;
    // Version and flags, four reserved bytes, then a one-byte count.
    let count = usize::from(*chpl.get(8).ok_or("truncated box")?);
    let mut pos = 9_usize;
    let mut starts = Vec::with_capacity(count);
    for _ in 0..count {
        let start = u64_at(chpl, pos)?;
        let title_len = usize::from(*chpl.get(pos + 8).ok_or("truncated box")?);
        starts.push((start, 10_000_000));
        pos += 9 + title_len;
    }
    Ok(starts)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use app::testing::RecordingMuxProgress;

    use super::read;
    use crate::{
        adts::{AudioFormat, tests::frame},
        mp4::{self, BaseAudio, Chapter, ChapterStart, PartFile, Tags},
    };

    /// Writes an ADTS part of `frames` frames, each carrying `size` bytes
    /// of payload, and returns its path.
    fn part(dir: &Path, name: &str, frames: usize, size: u8) -> PathBuf {
        let bytes: Vec<u8> = (0..frames)
            .flat_map(|i| {
                frame(&vec![
                    size.wrapping_add(u8::try_from(i % 7).unwrap());
                    usize::from(size)
                ])
            })
            .collect();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[tokio::test]
    async fn a_written_book_reads_back_with_its_frames_and_chapter_starts() {
        let dir = tempfile::tempdir().unwrap();
        let first = part(dir.path(), "a.aac", 5, 40);
        let second = part(dir.path(), "b.aac", 3, 50);
        let out = dir.path().join("book.m4b");

        mp4::write(
            &out,
            None,
            &[
                PartFile {
                    path: &first,
                    clips: 1,
                },
                PartFile {
                    path: &second,
                    clips: 1,
                },
            ],
            &[
                Chapter {
                    title: "One",
                    start: ChapterStart::Part(0),
                },
                Chapter {
                    title: "Two",
                    start: ChapterStart::Part(1),
                },
            ],
            &Tags::default(),
            &RecordingMuxProgress::default(),
        )
        .await
        .unwrap();

        let source = read(&out).await.unwrap();
        assert_eq!(
            source.format,
            AudioFormat {
                object_type: 2,
                frequency_index: 6,
                channel_config: 1
            }
        );
        assert_eq!(source.sizes.len(), 8);
        assert_eq!(&source.sizes[..5], &[40; 5]);
        assert_eq!(&source.sizes[5..], &[50; 3]);
        let in_chunks: u64 = source.chunks.iter().map(|&(_, n)| u64::from(n)).sum();
        assert_eq!(in_chunks, 8);
        assert_eq!(source.chapter_starts, [0, 5]);
    }

    #[tokio::test]
    async fn a_base_cut_after_its_first_chapter_takes_a_new_part_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let first = part(dir.path(), "a.aac", 5, 40);
        let second = part(dir.path(), "b.aac", 3, 50);
        let third = part(dir.path(), "c.aac", 4, 60);
        let base_path = dir.path().join("base.m4b");
        let progress = RecordingMuxProgress::default();

        mp4::write(
            &base_path,
            None,
            &[
                PartFile {
                    path: &first,
                    clips: 1,
                },
                PartFile {
                    path: &second,
                    clips: 1,
                },
            ],
            &[
                Chapter {
                    title: "One",
                    start: ChapterStart::Part(0),
                },
                Chapter {
                    title: "Two",
                    start: ChapterStart::Part(1),
                },
            ],
            &Tags::default(),
            &progress,
        )
        .await
        .unwrap();
        let base = read(&base_path).await.unwrap();

        let out = dir.path().join("extended.m4b");
        mp4::write(
            &out,
            Some(BaseAudio {
                path: &base_path,
                source: &base,
                frames: base.chapter_starts[1],
            }),
            &[PartFile {
                path: &third,
                clips: 1,
            }],
            &[
                Chapter {
                    title: "One",
                    start: ChapterStart::Frame(base.chapter_starts[0]),
                },
                Chapter {
                    title: "Three",
                    start: ChapterStart::Part(0),
                },
            ],
            &Tags::default(),
            &progress,
        )
        .await
        .unwrap();

        let extended = read(&out).await.unwrap();
        assert_eq!(extended.sizes.len(), 9);
        assert_eq!(&extended.sizes[..5], &[40; 5]);
        assert_eq!(&extended.sizes[5..], &[60; 4]);
        assert_eq!(extended.chapter_starts, [0, 5]);
    }

    #[test]
    fn a_chapter_start_converts_to_a_millisecond_time_and_back_to_its_frame() {
        for rate in [24_000_u64, 44_100] {
            for frame in 0..10_000_u64 {
                let ms = frame * 1024 * 1000 / rate;
                let back = (u128::from(ms) * u128::from(rate)).div_ceil(1000 * 1024);
                assert_eq!(back, u128::from(frame), "frame {frame} at {rate} Hz");
            }
        }
    }
}
