//! H.264 encoding, spread over the processor's cores.
//!
//! Frames are collected into groups that each start with a complete picture, so groups do not
//! depend on each other and are encoded at the same time.

use crate::yuv::YuvFrame;
use crate::{ClipError, Result};
use rusty_h264_encoder::{Encoder, EncoderConfig, Preset};
use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Frames waiting to be encoded may take this much memory.
const FRAME_MEMORY: usize = 1 << 30;
const MAX_WORKERS: usize = 8;
/// Beyond this the picture is hard to recognise.
const COARSEST_QUANTIZER: u8 = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoQuality {
    /// Small files, for quick sharing.
    Small,
    #[default]
    Good,
    /// Close to the original picture.
    Best,
}

impl VideoQuality {
    /// H.264's quantizer: lower keeps more detail.
    pub fn quantizer(self) -> u8 {
        match self {
            Self::Small => 29,
            Self::Good => 25,
            Self::Best => 20,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoSettings {
    /// Even numbers of pixels.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// See [`VideoQuality::quantizer`] and [`quantizer_for_size`].
    pub quantizer: u8,
}

impl VideoSettings {
    pub fn check(&self) -> Result<()> {
        let size_ok = |size: u32| (16..=4096).contains(&size) && size.is_multiple_of(2);
        if !(size_ok(self.width) && size_ok(self.height)) {
            return Err(ClipError::InvalidPlan(format!(
                "画面大小 {}x{}",
                self.width, self.height
            )));
        }
        if !(1..=240).contains(&self.fps) {
            return Err(ClipError::InvalidPlan(format!("帧率 {}", self.fps)));
        }
        Ok(())
    }

    fn frame_bytes(&self) -> usize {
        self.width as usize * self.height as usize * 3 / 2
    }

    /// Players may refuse or stutter on a stream that promises less than it needs.
    fn level(&self) -> u8 {
        let blocks = u64::from(self.width.div_ceil(16)) * u64::from(self.height.div_ceil(16));
        let per_second = blocks * u64::from(self.fps);
        // Level, macroblocks per second, macroblocks per frame (H.264 table A-1).
        const LEVELS: [(u8, u64, u64); 7] = [
            (30, 40_500, 1_620),
            (31, 108_000, 3_600),
            (32, 216_000, 5_120),
            (40, 245_760, 8_192),
            (42, 522_240, 8_704),
            (51, 983_040, 36_864),
            (52, 2_073_600, 36_864),
        ];
        LEVELS
            .iter()
            .find(|(_, rate, size)| per_second <= *rate && blocks <= *size)
            .map_or(62, |(level, _, _)| *level)
    }

    fn encoder(&self) -> EncoderConfig {
        let mut config = EncoderConfig::new(self.width as usize, self.height as usize);
        config.level_idc = self.level();
        config.qp = self.quantizer.min(51);
        // Clips of demo21 became a fifth to a quarter smaller than with `Fast` and no B-frames, and
        // looked the same.
        config.preset = Preset::Balanced;
        config.bframes = 1;
        // A group is one such unit already.
        config.gop_size = u32::MAX;
        config.scenecut = 0;
        config.framerate = self.fps as f32;
        config
    }
}

/// One encoded picture in the form MP4 files store: every part prefixed with its length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoSample {
    pub data: Vec<u8>,
    /// Can be shown without the pictures before it.
    pub is_key: bool,
    /// How many frames after its turn in the stream it is shown. See [`START_DELAY`].
    pub wait: u32,
}

/// What the first picture waits. Every second picture is predicted from the ones on both sides,
/// so the later one comes first in the stream, and showing has to start one frame late.
pub const START_DELAY: u32 = 1;

/// The places in the clip of the pictures of a group, in the order of the stream.
fn stream_order(count: usize) -> impl Iterator<Item = usize> {
    (0..count).map(move |turn| match turn {
        0 => 0,
        // Without a later picture, the last one is predicted from the past alone.
        _ if turn + 1 == count && count.is_multiple_of(2) => turn,
        _ if turn % 2 == 1 => turn + 1,
        _ => turn - 1,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedVideo {
    pub sequence_parameters: Vec<u8>,
    pub picture_parameters: Vec<u8>,
    pub samples: Vec<VideoSample>,
}

type Group = (usize, Vec<YuvFrame>);
type GroupResult = (usize, Result<EncodedVideo>);

pub struct VideoEncoder {
    settings: VideoSettings,
    pending: Vec<YuvFrame>,
    groups: Option<SyncSender<Group>>,
    sent: usize,
    results: Receiver<GroupResult>,
    done: Vec<Option<EncodedVideo>>,
    workers: Vec<JoinHandle<()>>,
}

impl VideoEncoder {
    pub fn new(settings: VideoSettings) -> Result<Self> {
        settings.check()?;
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let group_bytes = settings.frame_bytes() * settings.fps as usize;
        let count = cores
            .saturating_sub(1)
            .min(MAX_WORKERS)
            // One more group is being filled, and one is waiting.
            .min((FRAME_MEMORY / group_bytes).saturating_sub(2))
            .max(1);
        let (groups, queue) = sync_channel::<Group>(1);
        let queue = Arc::new(Mutex::new(queue));
        let (sender, results) = channel();
        let workers = (0..count)
            .map(|index| {
                let (queue, sender) = (queue.clone(), sender.clone());
                std::thread::Builder::new()
                    .name(format!("clip-encoder-{index}"))
                    .spawn(move || encode_groups(&settings, &queue, &sender))
            })
            .collect::<std::io::Result<Vec<_>>>()?;
        Ok(Self {
            settings,
            pending: Vec::new(),
            groups: Some(groups),
            sent: 0,
            results,
            done: Vec::new(),
            workers,
        })
    }

    /// Add the next frame. Waits while all workers are busy, which bounds the memory in use.
    pub fn push(&mut self, frame: YuvFrame) -> Result<()> {
        let size = (self.settings.width as usize, self.settings.height as usize);
        if (frame.width, frame.height) != size {
            return Err(ClipError::Video(format!(
                "画面大小从 {}x{} 变成 {}x{}",
                size.0, size.1, frame.width, frame.height
            )));
        }
        self.pending.push(frame);
        // One second in a group: jumping around in the finished video stays quick.
        if self.pending.len() >= self.settings.fps as usize {
            self.send_group()?;
        }
        while let Ok(result) = self.results.try_recv() {
            self.keep(result)?;
        }
        Ok(())
    }

    /// Start a new group with the next frame, because the picture jumps there.
    pub fn cut(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        self.send_group()
    }

    /// Wait for the remaining groups and put everything in order.
    pub fn finish(mut self) -> Result<EncodedVideo> {
        self.cut()?;
        self.groups = None;
        while let Ok(result) = self.results.recv() {
            self.keep(result)?;
        }
        for worker in self.workers.drain(..) {
            worker
                .join()
                .map_err(|_| ClipError::Video("编码线程意外停止".into()))?;
        }
        let groups: Option<Vec<EncodedVideo>> = self.done.into_iter().collect();
        let mut groups = groups
            .filter(|groups| groups.len() == self.sent)
            .ok_or_else(|| ClipError::Video("有画面没有编码完成".into()))?
            .into_iter();
        let mut video = groups
            .next()
            .ok_or_else(|| ClipError::Video("没有画面".into()))?;
        for group in groups {
            // The file describes the stream once, for all groups.
            if (&group.sequence_parameters, &group.picture_parameters)
                != (&video.sequence_parameters, &video.picture_parameters)
            {
                return Err(ClipError::Video("各段的编码参数不一致".into()));
            }
            video.samples.extend(group.samples);
        }
        Ok(video)
    }

    fn send_group(&mut self) -> Result<()> {
        let frames = std::mem::take(&mut self.pending);
        let sent = self
            .groups
            .as_ref()
            .is_some_and(|groups| groups.send((self.sent, frames)).is_ok());
        if !sent {
            return Err(ClipError::Video("编码线程意外停止".into()));
        }
        self.sent += 1;
        Ok(())
    }

    fn keep(&mut self, (index, video): GroupResult) -> Result<()> {
        if self.done.len() <= index {
            self.done.resize(index + 1, None);
        }
        self.done[index] = Some(video?);
        Ok(())
    }
}

fn encode_groups(
    settings: &VideoSettings,
    queue: &Mutex<Receiver<Group>>,
    results: &std::sync::mpsc::Sender<GroupResult>,
) {
    loop {
        // The lock is only held while waiting for work, never while encoding.
        let next = match queue.lock() {
            Ok(queue) => queue.recv(),
            Err(_) => return,
        };
        let Ok((index, frames)) = next else {
            return;
        };
        if results
            .send((index, encode_group(settings, &frames)))
            .is_err()
        {
            return;
        }
    }
}

fn encode_group(settings: &VideoSettings, frames: &[YuvFrame]) -> Result<EncodedVideo> {
    encode(settings.encoder(), frames)
}

/// The finest quantizer, no finer than that of `settings`, at which a clip like `samples`
/// needs at most `bytes_per_second`. Every sample is a run of consecutive frames.
pub fn quantizer_for_size(
    settings: &VideoSettings,
    samples: &[Vec<YuvFrame>],
    bytes_per_second: f64,
) -> Result<u8> {
    let mut settings = *settings;
    loop {
        let mut needed = 0.0;
        for frames in samples {
            let video = encode_group(&settings, frames)?;
            let sizes: Vec<f64> = video.samples.iter().map(|s| s.data.len() as f64).collect();
            let (first, following) = sizes.split_first().unwrap_or((&0.0, &[]));
            let average = following.iter().sum::<f64>() / following.len().max(1) as f64;
            // As `VideoEncoder` has it: one complete picture each second, then differences.
            needed += first + average * f64::from(settings.fps - 1);
        }
        let excess = needed / samples.len().max(1) as f64 / bytes_per_second.max(1.0);
        if excess <= 1.0 || settings.quantizer >= COARSEST_QUANTIZER {
            return Ok(settings.quantizer);
        }
        // Six steps halve the size, roughly.
        let steps = (excess.log2() * 6.0 * 0.8).ceil().clamp(1.0, 12.0) as u8;
        settings.quantizer = (settings.quantizer + steps).min(COARSEST_QUANTIZER);
    }
}

fn encode(config: EncoderConfig, frames: &[YuvFrame]) -> Result<EncodedVideo> {
    let failed = |error: rusty_h264_encoder::EncodeError| ClipError::Video(error.to_string());
    let pictures = Encoder::new(config)
        .map_err(failed)?
        .encode_all(frames)
        .map_err(failed)?;
    if pictures.len() != frames.len() {
        return Err(ClipError::Video("有画面没有编码完成".into()));
    }
    let mut video = EncodedVideo {
        sequence_parameters: Vec::new(),
        picture_parameters: Vec::new(),
        samples: Vec::with_capacity(pictures.len()),
    };
    for (turn, (picture, place)) in pictures.iter().zip(stream_order(frames.len())).enumerate() {
        let mut sample = VideoSample {
            data: Vec::with_capacity(picture.len() + 8),
            is_key: false,
            wait: (place + START_DELAY as usize - turn) as u32,
        };
        for unit in units(picture) {
            match unit.first().map(|header| header & 0x1f) {
                Some(7) => video.sequence_parameters = unit.to_vec(),
                Some(8) => video.picture_parameters = unit.to_vec(),
                // Separators between pictures: MP4 has its own.
                None | Some(9) => {}
                Some(kind) => {
                    sample.is_key |= kind == 5;
                    sample
                        .data
                        .extend_from_slice(&(unit.len() as u32).to_be_bytes());
                    sample.data.extend_from_slice(unit);
                }
            }
        }
        video.samples.push(sample);
    }
    let starts_with_key = video.samples.first().is_some_and(|sample| sample.is_key);
    if video.sequence_parameters.len() < 4 || video.picture_parameters.is_empty() {
        return Err(ClipError::Video("编码结果缺少参数".into()));
    }
    if !starts_with_key {
        return Err(ClipError::Video("一段视频没有从完整画面开始".into()));
    }
    Ok(video)
}

/// Split a byte stream at its start codes (`00 00 01`, or `00 00 00 01`).
fn units(stream: &[u8]) -> Vec<&[u8]> {
    let mut starts: VecDeque<usize> = stream
        .windows(3)
        .enumerate()
        .filter(|(_, bytes)| *bytes == [0, 0, 1])
        .map(|(at, _)| at)
        .collect();
    let mut units = Vec::with_capacity(starts.len());
    while let Some(start) = starts.pop_front() {
        let end = starts.front().copied().unwrap_or(stream.len());
        let mut unit = &stream[start + 3..end];
        // The zero before the next start code, or padding. A unit itself never ends in zero.
        while let Some((0, rest)) = unit.split_last() {
            unit = rest;
        }
        units.push(unit);
    }
    units
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn moving_frame(width: usize, height: usize, step: usize) -> YuvFrame {
        let y = (0..width * height)
            .map(|at| {
                let (x, y) = (at % width + step * 3, at / width);
                (((x / 8 + y / 8) % 2) * 120 + (x * 7 + y * 13) % 40 + 40) as u8
            })
            .collect();
        YuvFrame {
            width,
            height,
            y,
            u: vec![110; width * height / 4],
            v: vec![140; width * height / 4],
        }
    }

    fn settings() -> VideoSettings {
        VideoSettings {
            width: 320,
            height: 180,
            fps: 10,
            quantizer: 25,
        }
    }

    fn encode_moving(settings: VideoSettings, frames: usize, cut: usize) -> EncodedVideo {
        let mut encoder = VideoEncoder::new(settings).expect("encoder");
        for step in 0..frames {
            if step == cut {
                encoder.cut().expect("cut");
            }
            let frame = moving_frame(settings.width as usize, settings.height as usize, step);
            encoder.push(frame).expect("push");
        }
        encoder.finish().expect("finish")
    }

    #[test]
    fn pictures_between_two_others_come_after_both() {
        assert_eq!(stream_order(1).collect::<Vec<_>>(), [0]);
        assert_eq!(stream_order(2).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(stream_order(5).collect::<Vec<_>>(), [0, 2, 1, 4, 3]);
        for count in [1, 2, 9, 10] {
            let settings = VideoSettings {
                fps: count as u32,
                ..settings()
            };
            let video = encode_moving(settings, count, 0);
            for ((turn, sample), place) in video.samples.iter().enumerate().zip(stream_order(count))
            {
                assert_eq!(sample.wait as usize + turn, place + 1);
                // The two bits after the first say whether other pictures build on this one.
                let is_between = sample.data[4] & 0x60 == 0;
                assert_eq!(is_between, place < turn, "{count} frames, picture {place}");
            }
        }
    }

    #[test]
    fn groups_come_back_in_order_with_a_complete_picture_at_each_start() {
        let video = encode_moving(settings(), 36, 13);
        let keys: Vec<usize> = video
            .samples
            .iter()
            .enumerate()
            .filter(|(_, sample)| sample.is_key)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(video.samples.len(), 36);
        assert_eq!(keys, [0, 10, 13, 23, 33]);
        assert!(video.samples.iter().all(|sample| !sample.data.is_empty()));
        for sample in &video.samples {
            let mut rest = sample.data.as_slice();
            while let Some((length, tail)) = rest.split_first_chunk::<4>() {
                rest = &tail[u32::from_be_bytes(*length) as usize..];
            }
            assert!(rest.is_empty());
        }
    }

    #[test]
    fn a_size_limit_coarsens_the_picture_only_as_far_as_needed() {
        let settings = VideoSettings {
            fps: 30,
            ..settings()
        };
        let frames = |from: usize, count: usize| -> Vec<YuvFrame> {
            let frame = |step| moving_frame(320, 180, step);
            (from..from + count).map(frame).collect()
        };
        let per_second = |settings: &VideoSettings| -> f64 {
            let video = encode_group(settings, &frames(0, 30)).expect("group");
            video.samples.iter().map(|s| s.data.len() as f64).sum()
        };
        let samples = [frames(0, 6), frames(20, 6)];
        let free = per_second(&settings);
        let same = quantizer_for_size(&settings, &samples, free * 1.5).expect("quantizer");
        assert_eq!(same, settings.quantizer);
        let quantizer = quantizer_for_size(&settings, &samples, free * 0.5).expect("quantizer");
        let ratio = per_second(&VideoSettings {
            quantizer,
            ..settings
        }) / free;
        assert!((0.25..0.6).contains(&ratio), "{quantizer}: {ratio}");
    }

    #[test]
    fn levels_cover_the_usual_sizes() {
        let level = |width, height, fps| {
            VideoSettings {
                width,
                height,
                fps,
                ..settings()
            }
            .level()
        };
        assert_eq!(level(1280, 720, 30), 31);
        assert_eq!(level(1280, 720, 60), 32);
        assert_eq!(level(1920, 1080, 30), 40);
        assert_eq!(level(1920, 1080, 60), 42);
        assert_eq!(level(2560, 1440, 60), 51);
    }

    #[test]
    fn odd_sizes_and_changing_sizes_are_refused() {
        let odd = VideoSettings {
            width: 321,
            ..settings()
        };
        assert!(VideoEncoder::new(odd).is_err());
        let mut encoder = VideoEncoder::new(settings()).expect("encoder");
        assert!(encoder.push(moving_frame(160, 90, 0)).is_err());
    }

    #[test]
    fn units_are_split_at_both_kinds_of_start_code() {
        let stream = [0, 0, 0, 1, 7, 1, 2, 0, 0, 1, 8, 3, 0, 0, 0, 1, 5, 9, 9];
        assert_eq!(units(&stream), [&[7, 1, 2][..], &[8, 3], &[5, 9, 9]]);
    }

    #[test]
    fn invalid_video_dimensions_and_fps_return_invalid_plan_err() {
        let invalid = [
            ("zero width", 0, 180, 30),
            ("zero height", 320, 0, 30),
            ("zero both", 0, 0, 30),
            ("odd width", 321, 180, 30),
            ("odd height", 320, 181, 30),
            ("odd both", 17, 17, 30),
            ("below min", 14, 14, 30),
            ("above max width", 4098, 1080, 30),
            ("above max height", 1920, 4098, 30),
            ("zero fps", 320, 180, 0),
            ("fps above max", 320, 180, 241),
            ("fps u32 max", 320, 180, u32::MAX),
        ];
        for (label, width, height, fps) in invalid {
            let cfg = VideoSettings {
                width,
                height,
                fps,
                quantizer: 25,
            };
            let err = cfg
                .check()
                .expect_err(&format!("check should reject {label}"));
            assert!(
                matches!(err, ClipError::InvalidPlan(_)),
                "{label}: unexpected {err:?}"
            );
            assert!(
                VideoEncoder::new(cfg).is_err(),
                "VideoEncoder::new should reject {label}"
            );
            assert!(
                crate::ClipWriter::new(cfg).is_err(),
                "ClipWriter::new should reject {label}"
            );
        }
    }
}
