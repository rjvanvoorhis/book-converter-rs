//! A minimal MP4 writer: one AAC track plus chapters, as an `.m4b`.
//!
//! This exists because ffmpeg's own MP4 writer takes time proportional to
//! the *square* of the file's length (measured: 10 s for 6 hours of this
//! audio, 356 s for 59), which made it the slowest step of finalizing a
//! long book. The job here is narrow enough to do directly: the audio
//! arrives already encoded, as ADTS files, so writing the m4b is copying
//! the frames into an `mdat` box and describing them in a `moov` box.
//!
//! The box layout mirrors, field for field, what ffmpeg's `ipod` muxer
//! writes for the same input (it was read off a file ffmpeg produced), so
//! that anything that played the old files plays these:
//!
//! ```text
//! ftyp
//! free            8 bytes, so `mdat` can grow a 64-bit size in place
//! mdat            chapter titles, then every AAC frame
//! moov
//!   mvhd
//!   trak          audio
//!   trak          chapter titles as a `QuickTime` text track (Apple players)
//!   udta/chpl     the same chapters as a Nero chapter list (most others)
//! ```
//!
//! The layout is the same however the audio arrives: it may begin with
//! frames copied, as they are, from an earlier m4b this writer produced (see
//! [`BaseAudio`]), followed by frames from ADTS parts.

use std::path::Path;

use app::ports::media::{MuxControl, MuxProgress};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::{
    adts::{self, AudioFormat},
    mp4_read::SourceAudio,
};

/// One encoded part to copy in, in order.
pub struct PartFile<'a> {
    /// An ADTS file.
    pub path: &'a Path,
    /// How many of the book's clips this part holds, for progress.
    pub clips: usize,
}

/// Leading audio copied, frame for frame, from an existing m4b.
pub struct BaseAudio<'a> {
    /// The m4b.
    pub path: &'a Path,
    /// Its frame table, from [`crate::mp4_read::read`].
    pub source: &'a SourceAudio,
    /// How many leading frames to copy.
    pub frames: u64,
}

/// Where a chapter begins.
#[derive(Clone, Copy)]
pub enum ChapterStart {
    /// At this frame of the finished file (a chapter kept from the base).
    Frame(u64),
    /// Where this part (an index into the parts given to [`write`]) begins.
    Part(usize),
}

/// One chapter mark.
pub struct Chapter<'a> {
    pub title: &'a str,
    pub start: ChapterStart,
}

/// What a player shows for the book as a whole.
#[derive(Default)]
pub struct Tags<'a> {
    pub title: Option<&'a str>,
    pub author: Option<&'a str>,
}

impl Tags<'_> {
    fn is_empty(&self) -> bool {
        self.title.is_none() && self.author.is_none()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Mp4Error {
    /// There were no parts, or no frames in them.
    #[error("there is no audio to write")]
    NoAudio,
    /// A part isn't a well-formed ADTS stream.
    #[error("audio part is not a readable AAC stream: {path}")]
    UnreadablePart { path: String },
    /// A part's sample rate, channels, or AAC profile differs from the
    /// parts before it; one track can't hold both.
    #[error("audio part has a different audio format than the parts before it: {path}")]
    MixedFormats { path: String },
    /// A file that was meant to be an audiobook this writer produced isn't
    /// one it can read back.
    #[error("can't read {path} as an audiobook this app wrote: {reason}")]
    Unreadable { path: String, reason: &'static str },
    /// A file has fewer chapters than the caller wanted to keep from it.
    #[error("{path} has {found} chapters, but {wanted} were to be kept")]
    TooFewChapters {
        path: String,
        wanted: usize,
        found: usize,
    },
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// `ftyp`, 28 bytes: major brand `M4A `, then the compatible brands.
const FTYP: &[u8] = b"\0\0\0\x1cftypM4A \0\0\x02\0M4A isomiso2";
/// Reserved after `ftyp` for `mdat`'s header: a `free` box and a 32-bit
/// `mdat` header, or one 64-bit `mdat` header.
const MDAT_HEADER_LEN: usize = 16;
/// Chunks (runs of samples addressed by one file offset) are cut at about
/// this many bytes, as ffmpeg does.
const CHUNK_TARGET: u64 = 1024 * 1024;
/// The movie-level timescale: milliseconds.
const MOVIE_TIMESCALE: u32 = 1000;

/// Writes `base`'s leading frames (if any) and then `parts`, in order, as one
/// m4b at `destination` with `chapters`, telling `progress` how many clips
/// are in the file after each part.
///
/// `base`'s file is closed before this returns, so the caller may rename
/// `destination` over it (Windows refuses to replace an open file).
///
/// Answers [`MuxControl::Stop`] as soon as `progress` does. Then, and on
/// any error, `destination` is left incomplete for the caller to delete.
pub async fn write(
    destination: &Path,
    base: Option<BaseAudio<'_>>,
    parts: &[PartFile<'_>],
    chapters: &[Chapter<'_>],
    tags: &Tags<'_>,
    progress: &dyn MuxProgress,
) -> Result<MuxControl, Mp4Error> {
    let mut file = tokio::fs::File::create(destination).await?;

    // Chapter titles go first in `mdat`: their bytes are known up front,
    // while where each chapter *starts* only is once the audio is counted.
    let titles: Vec<Vec<u8>> = chapters
        .iter()
        .map(|chapter| text_sample(chapter.title))
        .collect();
    let mut head = FTYP.to_vec();
    head.resize(FTYP.len() + MDAT_HEADER_LEN, 0);
    let titles_offset = head.len() as u64;
    head.extend(titles.iter().flatten());
    file.write_all(&head).await?;

    let mut audio = Audio::starting_at(head.len() as u64);
    if let Some(base) = &base {
        copy_base(&mut file, &mut audio, base).await?;
    }
    let mut part_starts = Vec::with_capacity(parts.len());
    let mut clips_written = 0;
    for part in parts {
        let bytes = tokio::fs::read(part.path).await?;
        part_starts.push(audio.frames());
        let payload = audio.take_part(&bytes, part.path)?;
        file.write_all(&payload).await?;

        clips_written += part.clips;
        if progress.clips_written(clips_written).await == MuxControl::Stop {
            return Ok(MuxControl::Stop);
        }
    }
    let format = audio.format.ok_or(Mp4Error::NoAudio)?;
    audio.end_chunk();

    let chapter_starts: Vec<u64> = chapters
        .iter()
        .map(|chapter| match chapter.start {
            ChapterStart::Frame(frame) => frame,
            ChapterStart::Part(part) => part_starts.get(part).copied().unwrap_or(0),
        })
        .collect();
    let titles = Titles {
        offset: titles_offset,
        sizes: titles.iter().map(Vec::len).collect(),
        texts: chapters.iter().map(|chapter| chapter.title).collect(),
        start_frames: chapter_starts,
    };
    file.write_all(&moov(format, &audio, &titles, tags)).await?;

    // Now that its length is known, give `mdat` its header.
    let mdat_len = audio.end_offset() - FTYP.len() as u64;
    file.seek(std::io::SeekFrom::Start(FTYP.len() as u64))
        .await?;
    file.write_all(&mdat_header(mdat_len)).await?;
    file.flush().await?;
    file.sync_all().await?;
    Ok(MuxControl::Continue)
}

/// Copies the first `base.frames` frames of an earlier m4b into the file,
/// chunk by chunk, and records them in `audio`. The base file is closed when
/// this returns.
async fn copy_base(
    file: &mut tokio::fs::File,
    audio: &mut Audio,
    base: &BaseAudio<'_>,
) -> Result<(), Mp4Error> {
    let mut input = tokio::fs::File::open(base.path).await?;
    let mut copied = 0_usize;
    let wanted = usize::try_from(base.frames).unwrap_or(usize::MAX);
    for &(offset, count) in &base.source.chunks {
        if copied >= wanted {
            break;
        }
        let take = usize::try_from(count)
            .unwrap_or(usize::MAX)
            .min(wanted - copied);
        let sizes = &base.source.sizes[copied..copied + take];
        let bytes: u64 = sizes.iter().map(|&size| u64::from(size)).sum();
        input.seek(std::io::SeekFrom::Start(offset)).await?;
        let mut payload = vec![0; usize::try_from(bytes).unwrap_or(usize::MAX)];
        input.read_exact(&mut payload).await?;
        audio.take_frames(base.source.format, sizes, base.path)?;
        file.write_all(&payload).await?;
        copied += take;
    }
    Ok(())
}

/// The 16 bytes between `ftyp` and `mdat`'s contents, for an `mdat` that
/// (with those 16 bytes) spans `len` bytes.
fn mdat_header(len: u64) -> [u8; MDAT_HEADER_LEN] {
    let mut header = [0; MDAT_HEADER_LEN];
    if let Ok(short) = u32::try_from(len - 8) {
        header[..8].copy_from_slice(b"\0\0\0\x08free");
        header[8..12].copy_from_slice(&short.to_be_bytes());
        header[12..].copy_from_slice(b"mdat");
    } else {
        // A size field of 1 means "the real size is the 64 bits after the
        // box type".
        header[..8].copy_from_slice(b"\0\0\0\x01mdat");
        header[8..].copy_from_slice(&len.to_be_bytes());
    }
    header
}

/// A chapter title as a `QuickTime` text sample: length-prefixed UTF-8, then
/// an `encd` atom declaring it UTF-8.
fn text_sample(title: &str) -> Vec<u8> {
    let title = truncated(title, usize::from(u16::MAX));
    let mut sample = Vec::with_capacity(title.len() + 14);
    sample.extend(u16::try_from(title.len()).unwrap_or(u16::MAX).to_be_bytes());
    sample.extend(title.as_bytes());
    sample.extend(b"\0\0\0\x0cencd\0\0\x01\0");
    sample
}

/// `text` cut to at most `max` bytes without splitting a character.
fn truncated(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// What has been copied into `mdat` so far, and the tables describing it.
struct Audio {
    format: Option<AudioFormat>,
    /// Every frame's size in bytes, in order.
    sizes: Vec<u32>,
    /// Each finished chunk: its file offset and how many frames it holds.
    chunks: Vec<(u64, u32)>,
    chunk_start: u64,
    chunk_frames: u32,
    /// Where the next frame will land in the file.
    offset: u64,
    first_offset: u64,
}

impl Audio {
    fn starting_at(offset: u64) -> Self {
        Self {
            format: None,
            sizes: Vec::new(),
            chunks: Vec::new(),
            chunk_start: offset,
            chunk_frames: 0,
            offset,
            first_offset: offset,
        }
    }

    fn frames(&self) -> u64 {
        self.sizes.len() as u64
    }

    fn end_offset(&self) -> u64 {
        self.offset
    }

    fn bytes(&self) -> u64 {
        self.offset - self.first_offset
    }

    /// Records the frames of one ADTS part and returns their payloads laid
    /// end to end, ready to append to the file.
    fn take_part(&mut self, adts: &[u8], path: &Path) -> Result<Vec<u8>, Mp4Error> {
        let display = || path.to_string_lossy().into_owned();
        let mut payload = Vec::with_capacity(adts.len());
        for frame in adts::frames(adts) {
            let frame = frame.map_err(|_| Mp4Error::UnreadablePart { path: display() })?;
            if *self.format.get_or_insert(frame.format) != frame.format {
                return Err(Mp4Error::MixedFormats { path: display() });
            }
            let size =
                u32::try_from(frame.payload.len()).expect("an ADTS frame is at most 8191 bytes");
            payload.extend_from_slice(frame.payload);
            self.push_frame(size);
        }
        Ok(payload)
    }

    /// Records frames copied from an existing m4b, of the given `sizes`, as
    /// `take_part` does for an ADTS part's.
    fn take_frames(
        &mut self,
        format: AudioFormat,
        sizes: &[u32],
        path: &Path,
    ) -> Result<(), Mp4Error> {
        if *self.format.get_or_insert(format) != format {
            return Err(Mp4Error::MixedFormats {
                path: path.to_string_lossy().into_owned(),
            });
        }
        for &size in sizes {
            self.push_frame(size);
        }
        Ok(())
    }

    /// Records one frame of `size` bytes landing at the current offset.
    fn push_frame(&mut self, size: u32) {
        self.sizes.push(size);
        self.offset += u64::from(size);
        self.chunk_frames += 1;
        if self.offset - self.chunk_start >= CHUNK_TARGET {
            self.end_chunk();
        }
    }

    fn end_chunk(&mut self) {
        if self.chunk_frames > 0 {
            self.chunks.push((self.chunk_start, self.chunk_frames));
        }
        self.chunk_start = self.offset;
        self.chunk_frames = 0;
    }
}

/// The chapter-title samples at the start of `mdat`.
struct Titles<'a> {
    offset: u64,
    sizes: Vec<usize>,
    texts: Vec<&'a str>,
    /// The audio frame each chapter starts at.
    start_frames: Vec<u64>,
}

/// Appends a box of type `kind` whose contents `body` writes, filling in
/// its size afterwards.
fn atom(out: &mut Vec<u8>, kind: [u8; 4], body: impl FnOnce(&mut Vec<u8>)) {
    let start = out.len();
    out.extend([0; 4]);
    out.extend(kind);
    body(out);
    let size =
        u32::try_from(out.len() - start).expect("everything outside mdat is far below 4 GiB");
    out[start..start + 4].copy_from_slice(&size.to_be_bytes());
}

fn u16be(out: &mut Vec<u8>, value: u16) {
    out.extend(value.to_be_bytes());
}

fn u32be(out: &mut Vec<u8>, value: u32) {
    out.extend(value.to_be_bytes());
}

fn u64be(out: &mut Vec<u8>, value: u64) {
    out.extend(value.to_be_bytes());
}

fn zeros(out: &mut Vec<u8>, count: usize) {
    out.resize(out.len() + count, 0);
}

/// A count or duration for a 32-bit field. Nothing here approaches the
/// limit (a 32-bit millisecond duration is 49 days), so saturating is only
/// a way to stay total.
fn clamp32(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// The identity transformation matrix every `mvhd`/`tkhd` carries.
const MATRIX: &[u8] =
    b"\0\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x40\0\0\0";

fn moov(format: AudioFormat, audio: &Audio, titles: &Titles<'_>, tags: &Tags<'_>) -> Vec<u8> {
    let rate = u64::from(format.sample_rate());
    let samples = audio.frames() * AudioFormat::SAMPLES_PER_FRAME;
    let to_ms = |samples: u64| samples * u64::from(MOVIE_TIMESCALE) / rate;
    let duration_ms = to_ms(samples);
    let chapter_starts_ms: Vec<u64> = titles
        .start_frames
        .iter()
        .map(|frame| to_ms(frame * AudioFormat::SAMPLES_PER_FRAME))
        .collect();
    let has_chapters = !titles.texts.is_empty();

    // Sized for the one large table, the 4 bytes per frame of `stsz`.
    let mut out = Vec::with_capacity(audio.sizes.len() * 4 + 64 * 1024);
    atom(&mut out, *b"moov", |out| {
        atom(out, *b"mvhd", |out| {
            zeros(out, 12); // version, flags, creation, modification
            u32be(out, MOVIE_TIMESCALE);
            u32be(out, clamp32(duration_ms));
            u32be(out, 0x0001_0000); // rate 1.0
            u16be(out, 0x0100); // volume 1.0
            zeros(out, 10);
            out.extend(MATRIX);
            zeros(out, 24);
            u32be(out, if has_chapters { 3 } else { 2 }); // next track id
        });
        atom(out, *b"trak", |out| {
            // Flags 3: enabled, and part of the presentation.
            tkhd(out, 3, 1, duration_ms, true);
            edts(out, duration_ms);
            if has_chapters {
                atom(out, *b"tref", |out| {
                    atom(out, *b"chap", |out| u32be(out, 2));
                });
            }
            atom(out, *b"mdia", |out| {
                mdhd(out, format.sample_rate(), samples, 0x55c4); // "und"
                hdlr(out, *b"soun", b"SoundHandler\0");
                atom(out, *b"minf", |out| {
                    atom(out, *b"smhd", |out| zeros(out, 8));
                    dinf(out);
                    atom(out, *b"stbl", |out| {
                        audio_tables(out, format, audio, samples);
                    });
                });
            });
        });
        if has_chapters {
            atom(out, *b"trak", |out| {
                // Flags 2: part of the presentation, but not enabled — the
                // titles aren't subtitles to draw.
                tkhd(out, 2, 2, duration_ms, false);
                edts(out, duration_ms);
                atom(out, *b"mdia", |out| {
                    mdhd(out, MOVIE_TIMESCALE, duration_ms, 0);
                    hdlr(out, *b"text", b"SubtitleHandler\0");
                    atom(out, *b"minf", |out| {
                        atom(out, *b"gmhd", |out| {
                            atom(out, *b"gmin", |out| {
                                out.extend(b"\0\0\0\0\0\x40\x80\0\x80\0\x80\0\0\0\0\0");
                            });
                            atom(out, *b"text", |out| out.extend(MATRIX));
                        });
                        dinf(out);
                        atom(out, *b"stbl", |out| {
                            title_tables(out, titles, &chapter_starts_ms, duration_ms);
                        });
                    });
                });
            });
        }
        if has_chapters || !tags.is_empty() {
            atom(out, *b"udta", |out| {
                if has_chapters {
                    chpl(out, titles, &chapter_starts_ms);
                }
                if !tags.is_empty() {
                    meta(out, tags);
                }
            });
        }
    });
    out
}

fn tkhd(out: &mut Vec<u8>, flags: u32, track_id: u32, duration_ms: u64, audible: bool) {
    atom(out, *b"tkhd", |out| {
        u32be(out, flags); // version 0 in the top byte
        zeros(out, 8); // creation, modification
        u32be(out, track_id);
        zeros(out, 4);
        u32be(out, clamp32(duration_ms));
        zeros(out, 8);
        u16be(out, 0); // layer
        u16be(out, u16::from(audible)); // alternate group
        u16be(out, if audible { 0x0100 } else { 0 }); // volume
        zeros(out, 2);
        out.extend(MATRIX);
        zeros(out, 8); // width, height
    });
}

/// An edit list presenting the whole track from its start.
fn edts(out: &mut Vec<u8>, duration_ms: u64) {
    atom(out, *b"edts", |out| {
        atom(out, *b"elst", |out| {
            u32be(out, 0); // version, flags
            u32be(out, 1); // one edit
            u32be(out, clamp32(duration_ms));
            u32be(out, 0); // starting at media time 0
            u32be(out, 0x0001_0000); // at rate 1.0
        });
    });
}

fn mdhd(out: &mut Vec<u8>, timescale: u32, duration: u64, language: u16) {
    atom(out, *b"mdhd", |out| {
        if let Ok(short) = u32::try_from(duration) {
            zeros(out, 12); // version 0, flags, creation, modification
            u32be(out, timescale);
            u32be(out, short);
        } else {
            // Version 1: 64-bit times. A 24 kHz track passes 2^32 samples
            // at about 49.7 hours.
            u32be(out, 0x0100_0000);
            zeros(out, 16);
            u32be(out, timescale);
            u64be(out, duration);
        }
        u16be(out, language);
        u16be(out, 0);
    });
}

fn hdlr(out: &mut Vec<u8>, kind: [u8; 4], name: &[u8]) {
    atom(out, *b"hdlr", |out| {
        zeros(out, 8);
        out.extend(kind);
        zeros(out, 12);
        out.extend(name);
    });
}

/// "The media is in this same file."
fn dinf(out: &mut Vec<u8>) {
    atom(out, *b"dinf", |out| {
        atom(out, *b"dref", |out| {
            u32be(out, 0);
            u32be(out, 1);
            atom(out, *b"url ", |out| u32be(out, 1));
        });
    });
}

fn audio_tables(out: &mut Vec<u8>, format: AudioFormat, audio: &Audio, samples: u64) {
    let frames = clamp32(audio.frames());
    atom(out, *b"stsd", |out| {
        u32be(out, 0);
        u32be(out, 1);
        atom(out, *b"mp4a", |out| {
            zeros(out, 6);
            u16be(out, 1); // data reference index
            zeros(out, 8);
            u16be(out, u16::from(format.channel_config));
            u16be(out, 16); // bits per sample
            zeros(out, 4);
            // 16.16 fixed point; rates that don't fit are written as 0,
            // and readers take the real rate from the config below.
            u32be(
                out,
                u32::from(u16::try_from(format.sample_rate()).unwrap_or(0)) << 16,
            );
            esds(
                out,
                format,
                audio.bytes() * 8 * u64::from(format.sample_rate()) / samples.max(1),
            );
        });
    });
    atom(out, *b"stts", |out| {
        u32be(out, 0);
        u32be(out, 1); // every frame lasts the same
        u32be(out, frames);
        u32be(out, clamp32(AudioFormat::SAMPLES_PER_FRAME));
    });
    samples_per_chunk(out, &audio.chunks);
    atom(out, *b"stsz", |out| {
        u32be(out, 0);
        u32be(out, 0); // sizes vary; listed below
        u32be(out, frames);
        for size in &audio.sizes {
            u32be(out, *size);
        }
    });
    chunk_offsets(out, &audio.chunks);
    // "A decoder joining mid-stream needs one frame of run-in": every AAC
    // frame overlaps the one before it.
    atom(out, *b"sgpd", |out| {
        u32be(out, 0x0100_0000);
        out.extend(b"roll");
        u32be(out, 2);
        u32be(out, 1);
        out.extend((-1_i16).to_be_bytes());
    });
    atom(out, *b"sbgp", |out| {
        u32be(out, 0);
        out.extend(b"roll");
        u32be(out, 1);
        u32be(out, frames);
        u32be(out, 1);
    });
}

/// The decoder configuration: MPEG-4 descriptors, each a tag, a length
/// (ffmpeg's four-byte form), and a body.
fn esds(out: &mut Vec<u8>, format: AudioFormat, bitrate: u64) {
    fn descriptor(out: &mut Vec<u8>, tag: u8, body: &[u8]) {
        out.push(tag);
        out.extend([0x80, 0x80, 0x80]);
        out.push(u8::try_from(body.len()).expect("descriptors here are a few dozen bytes"));
        out.extend(body);
    }

    // AudioSpecificConfig: 5 bits object type, 4 bits frequency index,
    // 4 bits channel configuration, 3 bits zero.
    let config = (u16::from(format.object_type) << 11)
        | (u16::from(format.frequency_index) << 7)
        | (u16::from(format.channel_config) << 3);
    let bitrate = clamp32(bitrate);

    let mut decoder = vec![
        0x40, // MPEG-4 audio
        0x15, // an audio stream
        0, 0, 0, // buffer size: unspecified
    ];
    decoder.extend(bitrate.to_be_bytes()); // maximum
    decoder.extend(bitrate.to_be_bytes()); // average
    descriptor(&mut decoder, 0x05, &config.to_be_bytes());

    let mut stream = vec![0, 1, 0]; // ES id 1, no flags
    descriptor(&mut stream, 0x04, &decoder);
    descriptor(&mut stream, 0x06, &[0x02]);

    atom(out, *b"esds", |out| {
        u32be(out, 0);
        descriptor(out, 0x03, &stream);
    });
}

/// `stsc`: how many samples each chunk holds, run-length encoded.
fn samples_per_chunk(out: &mut Vec<u8>, chunks: &[(u64, u32)]) {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for (&(_, frames), number) in chunks.iter().zip(1_u32..) {
        if runs.last().is_none_or(|&(_, previous)| previous != frames) {
            runs.push((number, frames));
        }
    }
    atom(out, *b"stsc", |out| {
        u32be(out, 0);
        u32be(out, clamp32(runs.len() as u64));
        for (first_chunk, frames) in runs {
            u32be(out, first_chunk);
            u32be(out, frames);
            u32be(out, 1); // sample description index
        }
    });
}

/// Where each chunk starts in the file: `stco`, or `co64` once any offset
/// passes 4 GiB.
fn chunk_offsets(out: &mut Vec<u8>, chunks: &[(u64, u32)]) {
    let count = clamp32(chunks.len() as u64);
    if chunks
        .iter()
        .all(|&(offset, _)| u32::try_from(offset).is_ok())
    {
        atom(out, *b"stco", |out| {
            u32be(out, 0);
            u32be(out, count);
            for &(offset, _) in chunks {
                u32be(out, clamp32(offset));
            }
        });
    } else {
        atom(out, *b"co64", |out| {
            u32be(out, 0);
            u32be(out, count);
            for &(offset, _) in chunks {
                u64be(out, offset);
            }
        });
    }
}

fn title_tables(out: &mut Vec<u8>, titles: &Titles<'_>, starts_ms: &[u64], duration_ms: u64) {
    let count = clamp32(titles.sizes.len() as u64);
    atom(out, *b"stsd", |out| {
        u32be(out, 0);
        u32be(out, 1);
        atom(out, *b"text", |out| {
            zeros(out, 6);
            u16be(out, 1); // data reference index
            // QuickTime's text description, with ffmpeg's values.
            u32be(out, 1); // display flags
            zeros(out, 16); // justification, background color, text box
            u32be(out, 1);
            zeros(out, 8);
            // A one-entry font table.
            u16be(out, 13);
            out.extend(b"ftab");
            u16be(out, 1);
            u16be(out, 1);
            out.push(0);
        });
    });
    atom(out, *b"stts", |out| {
        u32be(out, 0);
        u32be(out, count);
        for (index, start) in starts_ms.iter().enumerate() {
            let end = starts_ms.get(index + 1).copied().unwrap_or(duration_ms);
            u32be(out, 1);
            u32be(out, clamp32(end.saturating_sub(*start)));
        }
    });
    // All the titles sit together in one chunk at the start of `mdat`.
    atom(out, *b"stsc", |out| {
        u32be(out, 0);
        u32be(out, 1);
        u32be(out, 1);
        u32be(out, count);
        u32be(out, 1);
    });
    atom(out, *b"stsz", |out| {
        u32be(out, 0);
        u32be(out, 0);
        u32be(out, count);
        for size in &titles.sizes {
            u32be(out, clamp32(*size as u64));
        }
    });
    atom(out, *b"stco", |out| {
        u32be(out, 0);
        u32be(out, 1);
        u32be(out, clamp32(titles.offset));
    });
}

/// The Nero chapter list: for each chapter a start time in 100 ns units and
/// a title. The format counts chapters, and title bytes, in a single byte.
fn chpl(out: &mut Vec<u8>, titles: &Titles<'_>, starts_ms: &[u64]) {
    const MAX: usize = u8::MAX as usize;
    atom(out, *b"chpl", |out| {
        u32be(out, 0x0100_0000);
        u32be(out, 0);
        out.push(u8::try_from(titles.texts.len().min(MAX)).unwrap_or(u8::MAX));
        for (title, start_ms) in titles.texts.iter().zip(starts_ms).take(MAX) {
            let title = truncated(title, MAX);
            u64be(out, start_ms * 10_000);
            out.push(u8::try_from(title.len()).unwrap_or(u8::MAX));
            out.extend(title.as_bytes());
        }
    });
}

/// The iTunes-style tag list (`meta` > `ilst`) that players and library
/// servers read a book's title and author from. Laid out as ffmpeg's `ipod`
/// muxer writes it: the title as both track name and album, the author as
/// both artist and album artist, the genre, and `stik` 2 ("audiobook").
fn meta(out: &mut Vec<u8>, tags: &Tags<'_>) {
    atom(out, *b"meta", |out| {
        zeros(out, 4); // version, flags
        atom(out, *b"hdlr", |out| {
            zeros(out, 8);
            out.extend(b"mdir");
            out.extend(b"appl");
            zeros(out, 9);
        });
        atom(out, *b"ilst", |out| {
            if let Some(title) = tags.title {
                text_item(out, *b"\xa9nam", title);
                text_item(out, *b"\xa9alb", title);
            }
            if let Some(author) = tags.author {
                text_item(out, *b"\xa9ART", author);
                text_item(out, *b"aART", author);
            }
            text_item(out, *b"\xa9gen", "Audiobook");
            atom(out, *b"stik", |out| {
                atom(out, *b"data", |out| {
                    u32be(out, 21); // an integer
                    zeros(out, 4); // locale
                    out.push(2);
                });
            });
        });
    });
}

/// One `ilst` entry holding UTF-8 text.
fn text_item(out: &mut Vec<u8>, kind: [u8; 4], text: &str) {
    atom(out, kind, |out| {
        atom(out, *b"data", |out| {
            u32be(out, 1); // UTF-8 text
            zeros(out, 4); // locale
            out.extend(text.as_bytes());
        });
    });
}

#[cfg(test)]
mod tests {
    use super::{
        FTYP, Tags, chunk_offsets, mdat_header, meta, samples_per_chunk, text_sample, truncated,
    };

    #[test]
    fn tags_become_an_ilst_with_title_artist_and_the_audiobook_flag() {
        let mut out = Vec::new();
        meta(
            &mut out,
            &Tags {
                title: Some("A Tale"),
                author: Some("Someone"),
            },
        );
        assert_eq!(&out[4..8], b"meta");
        let has = |needle: &[u8]| out.windows(needle.len()).any(|window| window == needle);
        assert!(has(b"mdir"));
        assert!(has(b"ilst"));
        assert!(has(b"\xa9nam"));
        assert!(has(b"A Tale"));
        assert!(has(b"Someone"));
        assert!(has(b"stik"));
        // The declared size covers the whole box, nothing short or long.
        assert_eq!(out[..4], u32::try_from(out.len()).unwrap().to_be_bytes());
    }

    #[test]
    fn a_missing_author_writes_no_artist() {
        let mut out = Vec::new();
        meta(
            &mut out,
            &Tags {
                title: Some("A Tale"),
                author: None,
            },
        );
        let has = |needle: &[u8]| out.windows(needle.len()).any(|window| window == needle);
        assert!(!has(b"aART"));
        assert!(!has(b"\xa9ART"));
    }

    #[test]
    fn samples_per_chunk_lists_only_where_the_count_changes() {
        let mut out = Vec::new();
        samples_per_chunk(&mut out, &[(100, 7), (200, 7), (300, 7), (400, 2)]);
        let expected = [
            &28_u32.to_be_bytes()[..],
            b"stsc",
            &[0; 4],
            &2_u32.to_be_bytes(), // two runs
            &1_u32.to_be_bytes(), // from chunk 1: 7 samples each
            &7_u32.to_be_bytes(),
            &1_u32.to_be_bytes(),
            &4_u32.to_be_bytes(), // from chunk 4: 2 samples
            &2_u32.to_be_bytes(),
            &1_u32.to_be_bytes(),
        ]
        .concat();
        // 16 bytes of box header, version/flags and count, 12 per run.
        assert_eq!(out.len(), 40);
        assert_eq!(out[4..], expected[4..]);
    }

    #[test]
    fn chunk_offsets_switch_to_64_bits_past_4_gib() {
        let mut small = Vec::new();
        chunk_offsets(&mut small, &[(44, 1), (u64::from(u32::MAX), 1)]);
        assert_eq!(&small[4..8], b"stco");
        assert_eq!(small.len(), 16 + 2 * 4);

        let mut large = Vec::new();
        let past = u64::from(u32::MAX) + 1;
        chunk_offsets(&mut large, &[(44, 1), (past, 1)]);
        assert_eq!(&large[4..8], b"co64");
        assert_eq!(large[large.len() - 8..], past.to_be_bytes());
    }

    #[test]
    fn ftyp_declares_its_own_length() {
        assert_eq!(FTYP.len(), 28);
        assert_eq!(FTYP[..4], 28_u32.to_be_bytes());
    }

    #[test]
    fn a_small_mdat_gets_a_32_bit_header_after_a_free_box() {
        let header = mdat_header(1016);
        assert_eq!(&header[..8], b"\0\0\0\x08free");
        assert_eq!(header[8..12], 1008_u32.to_be_bytes());
        assert_eq!(&header[12..], b"mdat");
    }

    #[test]
    fn a_huge_mdat_gets_a_64_bit_header_in_the_same_space() {
        let len = 6 * 1024 * 1024 * 1024_u64;
        let header = mdat_header(len);
        assert_eq!(&header[..8], b"\0\0\0\x01mdat");
        assert_eq!(header[8..], len.to_be_bytes());
    }

    #[test]
    fn a_text_sample_is_a_length_prefixed_title_and_an_encoding_atom() {
        assert_eq!(text_sample("One"), b"\0\x03One\0\0\0\x0cencd\0\0\x01\0");
    }

    #[test]
    fn truncation_never_splits_a_character() {
        assert_eq!(truncated("héllo", 2), "h");
        assert_eq!(truncated("héllo", 3), "hé");
        assert_eq!(truncated("hi", 10), "hi");
    }
}
