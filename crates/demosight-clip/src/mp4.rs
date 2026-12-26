//! Writes one H.264 track and one AAC track into an MP4 file.
//!
//! The index comes before the pictures, so chat programs and browsers can start playing before
//! the whole file has arrived.

use crate::video::{EncodedVideo, START_DELAY, VideoSample};
use std::io::{self, Write};

const MOVIE_TIMESCALE: u32 = 1000;
/// Time units per video frame; any frame rate is exact with it.
const FRAME_UNITS: u32 = 512;
/// The unit transformation, as MP4 writes it.
const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];
/// "und": no language given.
const LANGUAGE: u16 = 0x55c4;

pub struct VideoTrack<'a> {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video: &'a EncodedVideo,
}

pub struct SoundTrack<'a> {
    pub sample_rate: u32,
    pub channels: u16,
    pub bitrate: u32,
    /// The decoder settings AAC calls `AudioSpecificConfig`.
    pub config: &'a [u8],
    pub packets: &'a [Vec<u8>],
    pub samples_per_packet: u32,
    /// Samples the encoder put before the actual sound.
    pub priming: u32,
}

/// Write the file. `created` is in seconds since 1970.
pub fn write(
    out: &mut impl Write,
    video: &VideoTrack<'_>,
    sound: Option<&SoundTrack<'_>>,
    created: u64,
) -> io::Result<()> {
    let runs = interleave(video, sound);
    let head = file_type();
    // The index holds positions in the file, and its own length does not depend on them.
    let length = head.len() + movie(video, sound, &runs, 0, created)?.len();
    let payload: usize = runs.iter().map(|run| run.bytes).sum();
    let data_start = length as u64 + 8;
    if data_start + payload as u64 > u64::from(u32::MAX) {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, "视频超过 4 GB"));
    }
    out.write_all(&head)?;
    out.write_all(&movie(video, sound, &runs, data_start as u32, created)?)?;
    out.write_all(&(payload as u32 + 8).to_be_bytes())?;
    out.write_all(b"mdat")?;
    for run in &runs {
        for index in run.samples.clone() {
            match (run.is_sound, sound) {
                (true, Some(sound)) => out.write_all(&sound.packets[index])?,
                _ => out.write_all(&video.video.samples[index].data)?,
            }
        }
    }
    Ok(())
}

/// Consecutive samples of one track.
struct Run {
    is_sound: bool,
    samples: std::ops::Range<usize>,
    bytes: usize,
}

/// Alternate between half a second of picture and the sound that goes with it.
fn interleave(video: &VideoTrack<'_>, sound: Option<&SoundTrack<'_>>) -> Vec<Run> {
    let per_run = (video.fps as usize / 2).max(1);
    let frames = &video.video.samples;
    let mut runs = Vec::new();
    let mut sound_done = 0;
    for first in (0..frames.len()).step_by(per_run) {
        let samples = first..(first + per_run).min(frames.len());
        let is_last = samples.end == frames.len();
        runs.push(Run {
            is_sound: false,
            bytes: frames[samples.clone()].iter().map(|s| s.data.len()).sum(),
            samples: samples.clone(),
        });
        let Some(sound) = sound else {
            continue;
        };
        let heard = samples.end as u64 * u64::from(sound.sample_rate) / u64::from(video.fps);
        let packets = (heard + u64::from(sound.priming)) / u64::from(sound.samples_per_packet);
        let until = if is_last {
            sound.packets.len()
        } else {
            (packets as usize).clamp(sound_done, sound.packets.len())
        };
        if until > sound_done {
            runs.push(Run {
                is_sound: true,
                bytes: sound.packets[sound_done..until].iter().map(Vec::len).sum(),
                samples: sound_done..until,
            });
            sound_done = until;
        }
    }
    runs
}

/// A box under construction: a four-letter name, then its contents.
struct Atom(Vec<u8>);

impl Atom {
    fn new(name: &[u8; 4]) -> Self {
        let mut bytes = vec![0; 4];
        bytes.extend_from_slice(name);
        Self(bytes)
    }

    /// A box that also has a version and flags.
    fn full(name: &[u8; 4], version: u8, flags: u32) -> Self {
        Self::new(name).u32(u32::from(version) << 24 | flags)
    }

    fn bytes(mut self, bytes: &[u8]) -> Self {
        self.0.extend_from_slice(bytes);
        self
    }

    fn u8(self, value: u8) -> Self {
        self.bytes(&[value])
    }

    fn u16(self, value: u16) -> Self {
        self.bytes(&value.to_be_bytes())
    }

    fn u32(self, value: u32) -> Self {
        self.bytes(&value.to_be_bytes())
    }

    fn u32s(self, values: impl IntoIterator<Item = u32>) -> Self {
        values.into_iter().fold(self, Self::u32)
    }

    fn zeros(mut self, count: usize) -> Self {
        self.0.resize(self.0.len() + count, 0);
        self
    }

    fn done(mut self) -> Vec<u8> {
        let length = self.0.len() as u32;
        self.0[..4].copy_from_slice(&length.to_be_bytes());
        self.0
    }
}

fn file_type() -> Vec<u8> {
    Atom::new(b"ftyp")
        .bytes(b"isom")
        .u32(0x200)
        .bytes(b"isomiso2avc1mp41")
        .done()
}

fn movie(
    video: &VideoTrack<'_>,
    sound: Option<&SoundTrack<'_>>,
    runs: &[Run],
    data_start: u32,
    created: u64,
) -> io::Result<Vec<u8>> {
    // MP4 counts seconds from 1904.
    let created = u32::try_from(created + 2_082_844_800)
        .map_err(|_| io::Error::other("系统时间超出 MP4 能表示的范围"))?;
    let frames = video.video.samples.len() as u32;
    let length = (u64::from(frames) * u64::from(MOVIE_TIMESCALE)).div_ceil(u64::from(video.fps));
    let length = length as u32;
    let header = Atom::full(b"mvhd", 0, 0)
        .u32s([created, created, MOVIE_TIMESCALE, length])
        .u32(0x10000)
        .u16(0x100)
        .zeros(10)
        .u32s(MATRIX)
        .zeros(24)
        .u32(if sound.is_some() { 3 } else { 2 })
        .done();
    let mut movie = Atom::new(b"moov").bytes(&header);

    let shown = &video.video.samples;
    let video_media = Media {
        id: 1,
        handler: *b"vide",
        timescale: video.fps * FRAME_UNITS,
        units_per_sample: FRAME_UNITS,
        skip: START_DELAY * FRAME_UNITS,
        length,
        created,
        size: [video.width, video.height],
        media_header: Atom::full(b"vmhd", 0, 1).zeros(8).done(),
        description: video_description(video),
        sample_sizes: shown.iter().map(|s| s.data.len() as u32).collect(),
        waits: shown.iter().map(|s| s.wait * FRAME_UNITS).collect(),
        keys: Some(key_numbers(shown)),
    };
    movie = movie.bytes(&video_media.track(runs, data_start));
    if let Some(sound) = sound {
        let sound_media = Media {
            id: 2,
            handler: *b"soun",
            timescale: sound.sample_rate,
            units_per_sample: sound.samples_per_packet,
            skip: sound.priming,
            length,
            created,
            size: [0, 0],
            media_header: Atom::full(b"smhd", 0, 0).zeros(4).done(),
            description: sound_description(sound),
            sample_sizes: sound.packets.iter().map(|p| p.len() as u32).collect(),
            waits: Vec::new(),
            keys: None,
        };
        movie = movie.bytes(&sound_media.track(runs, data_start));
    }
    Ok(movie.done())
}

/// Numbers, from 1, of the pictures playback can start at.
fn key_numbers(samples: &[VideoSample]) -> Vec<u32> {
    (1..)
        .zip(samples)
        .filter(|(_, sample)| sample.is_key)
        .map(|(number, _)| number)
        .collect()
}

struct Media {
    id: u32,
    handler: [u8; 4],
    timescale: u32,
    units_per_sample: u32,
    /// Units at the start that are not to be played.
    skip: u32,
    /// In movie time.
    length: u32,
    created: u32,
    size: [u32; 2],
    media_header: Vec<u8>,
    description: Vec<u8>,
    sample_sizes: Vec<u32>,
    /// Units from the turn of a sample until it is played; empty where all play in turn.
    waits: Vec<u32>,
    keys: Option<Vec<u32>>,
}

impl Media {
    fn is_sound(&self) -> bool {
        &self.handler == b"soun"
    }

    fn track(&self, runs: &[Run], data_start: u32) -> Vec<u8> {
        let header = Atom::full(b"tkhd", 0, 3)
            .u32s([self.created, self.created, self.id, 0, self.length])
            .zeros(12)
            .u16(if self.is_sound() { 0x100 } else { 0 })
            .zeros(2)
            .u32s(MATRIX)
            .u32s(self.size.map(|size| size << 16))
            .done();
        let edits = Atom::full(b"elst", 0, 0)
            .u32s([1, self.length, self.skip, 0x10000])
            .done();
        Atom::new(b"trak")
            .bytes(&header)
            .bytes(&Atom::new(b"edts").bytes(&edits).done())
            .bytes(&self.media(runs, data_start))
            .done()
    }

    fn media(&self, runs: &[Run], data_start: u32) -> Vec<u8> {
        let units = self.sample_sizes.len() as u32 * self.units_per_sample;
        let header = Atom::full(b"mdhd", 0, 0)
            .u32s([self.created, self.created, self.timescale, units])
            .u16(LANGUAGE)
            .zeros(2)
            .done();
        let name: &[u8] = if self.is_sound() {
            b"SoundHandler\0"
        } else {
            b"VideoHandler\0"
        };
        let handler = Atom::full(b"hdlr", 0, 0)
            .zeros(4)
            .bytes(&self.handler)
            .zeros(12)
            .bytes(name)
            .done();
        let in_this_file = Atom::full(b"url ", 0, 1).done();
        let references = Atom::full(b"dref", 0, 0).u32(1).bytes(&in_this_file).done();
        let information = Atom::new(b"minf")
            .bytes(&self.media_header)
            .bytes(&Atom::new(b"dinf").bytes(&references).done())
            .bytes(&self.sample_table(runs, data_start))
            .done();
        Atom::new(b"mdia")
            .bytes(&header)
            .bytes(&handler)
            .bytes(&information)
            .done()
    }

    fn sample_table(&self, runs: &[Run], data_start: u32) -> Vec<u8> {
        let count = self.sample_sizes.len() as u32;
        let descriptions = Atom::full(b"stsd", 0, 0)
            .u32(1)
            .bytes(&self.description)
            .done();
        let times = Atom::full(b"stts", 0, 0)
            .u32s([1, count, self.units_per_sample])
            .done();
        let mut table = Atom::new(b"stbl").bytes(&descriptions).bytes(&times);
        if !self.waits.is_empty() {
            let runs: Vec<[u32; 2]> = self
                .waits
                .chunk_by(|a, b| a == b)
                .map(|run| [run.len() as u32, run[0]])
                .collect();
            let waits = Atom::full(b"ctts", 0, 0)
                .u32(runs.len() as u32)
                .u32s(runs.into_iter().flatten())
                .done();
            table = table.bytes(&waits);
        }
        if let Some(keys) = &self.keys {
            let keys = Atom::full(b"stss", 0, 0)
                .u32(keys.len() as u32)
                .u32s(keys.iter().copied())
                .done();
            table = table.bytes(&keys);
        }
        let mut offsets = Vec::new();
        // Only written where the number of samples in a run changes.
        let mut run_lengths: Vec<[u32; 3]> = Vec::new();
        let mut at = data_start;
        for run in runs {
            if run.is_sound == self.is_sound() {
                offsets.push(at);
                let samples = run.samples.len() as u32;
                if run_lengths.last().is_none_or(|last| last[1] != samples) {
                    run_lengths.push([offsets.len() as u32, samples, 1]);
                }
            }
            at += run.bytes as u32;
        }
        let run_table = Atom::full(b"stsc", 0, 0)
            .u32(run_lengths.len() as u32)
            .u32s(run_lengths.into_iter().flatten())
            .done();
        let sizes = Atom::full(b"stsz", 0, 0)
            .u32s([0, count])
            .u32s(self.sample_sizes.iter().copied())
            .done();
        let offsets = Atom::full(b"stco", 0, 0)
            .u32(offsets.len() as u32)
            .u32s(offsets)
            .done();
        table.bytes(&run_table).bytes(&sizes).bytes(&offsets).done()
    }
}

fn video_description(video: &VideoTrack<'_>) -> Vec<u8> {
    let sequence = &video.video.sequence_parameters;
    let picture = &video.video.picture_parameters;
    let profile = sequence[1];
    let mut config = Atom::new(b"avcC")
        .u8(1)
        .bytes(&sequence[1..4])
        // Lengths take four bytes; one sequence parameter set follows.
        .bytes(&[0xff, 0xe1])
        .u16(sequence.len() as u16)
        .bytes(sequence)
        .u8(1)
        .u16(picture.len() as u16)
        .bytes(picture);
    if profile >= 100 {
        // High profile repeats: 4:2:0 colour, eight bits.
        config = config.bytes(&[0xfd, 0xf8, 0xf8, 0]);
    }
    // BT.709 colours in the narrowed range, matching `yuv`.
    let colours = Atom::new(b"colr")
        .bytes(b"nclx")
        .u16(1)
        .u16(1)
        .u16(1)
        .u8(0)
        .done();
    Atom::new(b"avc1")
        .zeros(6)
        .u16(1)
        .zeros(16)
        .u16(video.width as u16)
        .u16(video.height as u16)
        .u32s([0x48_0000, 0x48_0000, 0])
        .u16(1)
        .zeros(32)
        .u16(24)
        .u16(0xffff)
        .bytes(&config.done())
        .bytes(&colours)
        .done()
}

fn sound_description(sound: &SoundTrack<'_>) -> Vec<u8> {
    // Nested descriptors: tag, length, contents.
    let descriptor = |tag: u8, contents: &[u8]| {
        let mut bytes = vec![tag, contents.len() as u8];
        bytes.extend_from_slice(contents);
        bytes
    };
    // AAC sound stream; decoder buffer size left open.
    let mut decoder = vec![0x40, 0x15, 0, 0, 0];
    decoder.extend_from_slice(&sound.bitrate.to_be_bytes());
    decoder.extend_from_slice(&sound.bitrate.to_be_bytes());
    decoder.extend(descriptor(5, sound.config));
    let mut stream = vec![0, 2, 0];
    stream.extend(descriptor(4, &decoder));
    stream.extend(descriptor(6, &[2]));
    let config = Atom::full(b"esds", 0, 0)
        .bytes(&descriptor(3, &stream))
        .done();
    Atom::new(b"mp4a")
        .zeros(6)
        .u16(1)
        .zeros(8)
        .u16(sound.channels)
        .u16(16)
        .zeros(4)
        .u32(sound.sample_rate << 16)
        .bytes(&config)
        .done()
}
