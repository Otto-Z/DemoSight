//! Puts frames and sound together into one file.

use crate::mp4::{self, SoundTrack, VideoTrack};
use crate::video::{VideoEncoder, VideoSettings};
use crate::yuv::{self, YuvFrame};
use crate::{ClipError, Result};
use rusty_aac::{AacEncoder, AacEncoderConfig, audio_specific_config_bytes};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SOUND_SAMPLE_RATE: u32 = 48_000;
const SOUND_BITRATE: u32 = 160_000;
const SOUND_CHANNELS: u16 = 2;

#[derive(Debug, Clone, PartialEq)]
pub struct ClipSummary {
    pub path: PathBuf,
    /// Width and height in pixels.
    pub size: [u32; 2],
    pub frames: usize,
    pub seconds: f64,
    pub bytes: u64,
}

/// Collects a clip and writes it when it is complete. Dropping it earlier leaves no file.
pub struct ClipWriter {
    settings: VideoSettings,
    video: VideoEncoder,
    sound: Vec<f32>,
    frames: usize,
}

impl ClipWriter {
    pub fn new(settings: VideoSettings) -> Result<Self> {
        Ok(Self {
            settings,
            video: VideoEncoder::new(settings)?,
            sound: Vec::new(),
            frames: 0,
        })
    }

    /// Add a frame as read back from the GPU, with rows `stride` bytes apart. `is_cut` says
    /// that it does not continue the frame before.
    pub fn push_rgba(&mut self, rgba: &[u8], stride: usize, is_cut: bool) -> Result<()> {
        let (width, height) = (self.settings.width as usize, self.settings.height as usize);
        self.push(yuv::from_rgba(rgba, stride, width, height), is_cut)
    }

    pub fn push(&mut self, frame: YuvFrame, is_cut: bool) -> Result<()> {
        if is_cut {
            self.video.cut()?;
        }
        self.video.push(frame)?;
        self.frames += 1;
        Ok(())
    }

    /// The sound of the whole clip: interleaved stereo at [`SOUND_SAMPLE_RATE`].
    pub fn set_sound(&mut self, samples: Vec<f32>) {
        self.sound = samples;
    }

    /// How much of a file the sound of `seconds` takes.
    pub fn sound_bytes(seconds: f64) -> f64 {
        seconds * f64::from(SOUND_BITRATE) / 8.0
    }

    /// Finish encoding and write the file. An existing file is only replaced by a complete one.
    pub fn finish(self, path: &Path) -> Result<ClipSummary> {
        let video = self.video.finish()?;
        let sound = (!self.sound.is_empty())
            .then(|| encode_sound(&self.sound))
            .transpose()?;
        let video_track = VideoTrack {
            width: self.settings.width,
            height: self.settings.height,
            fps: self.settings.fps,
            video: &video,
        };
        let sound_track = sound.as_ref().map(|sound| SoundTrack {
            sample_rate: SOUND_SAMPLE_RATE,
            channels: SOUND_CHANNELS,
            bitrate: SOUND_BITRATE,
            config: &sound.config,
            packets: &sound.packets,
            samples_per_packet: 1024,
            priming: sound.priming,
        });
        let created = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());

        if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(folder)?;
        }
        let mut partial_name = path.file_name().unwrap_or_default().to_os_string();
        partial_name.push(".part");
        let partial = path.with_file_name(partial_name);
        let written = (|| {
            let mut file = std::io::BufWriter::new(std::fs::File::create(&partial)?);
            mp4::write(&mut file, &video_track, sound_track.as_ref(), created)?;
            file.flush()?;
            file.get_ref().sync_all()?;
            drop(file);
            std::fs::rename(&partial, path)
        })();
        if let Err(error) = written {
            // The reason the file is missing matters more than the leftover.
            let _ = std::fs::remove_file(&partial);
            return Err(error.into());
        }
        Ok(ClipSummary {
            path: path.to_path_buf(),
            size: [self.settings.width, self.settings.height],
            frames: self.frames,
            seconds: self.frames as f64 / f64::from(self.settings.fps),
            bytes: std::fs::metadata(path)?.len(),
        })
    }
}

struct EncodedSound {
    config: Vec<u8>,
    packets: Vec<Vec<u8>>,
    priming: u32,
}

fn encode_sound(samples: &[f32]) -> Result<EncodedSound> {
    let failed = |error: rusty_aac::Error| ClipError::Sound(error.to_string());
    let mut encoder = AacEncoder::new(AacEncoderConfig {
        bitrate_bps: SOUND_BITRATE,
        ..AacEncoderConfig::default()
    });
    encoder
        .push_pcm(samples, SOUND_CHANNELS, SOUND_SAMPLE_RATE)
        .map_err(failed)?;
    encoder.finish();
    let mut packets = Vec::new();
    loop {
        match encoder.next_packet() {
            Ok(packet) => packets.push(packet.data),
            Err(rusty_aac::Error::Eof) => break,
            Err(error) => return Err(failed(error)),
        }
    }
    if packets.is_empty() {
        return Err(ClipError::Sound("没有编码出声音".into()));
    }
    Ok(EncodedSound {
        config: audio_specific_config_bytes(SOUND_SAMPLE_RATE, SOUND_CHANNELS),
        packets,
        priming: encoder.priming_samples(),
    })
}
