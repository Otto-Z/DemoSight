//! Turns rendered frames and game sound into an MP4 file that can be sent to a teammate.
//!
//! Everything here is independent of the window and of the renderer: [`plan`] says which moment
//! of the demo every video frame shows, [`moments`] builds such plans from kills and deaths,
//! [`sound`] mixes the demo's sound cues for the same moments, and [`ClipWriter`] encodes
//! H.264 video and AAC sound and writes the file. No external program is needed.

pub mod moments;
pub mod mp4;
pub mod plan;
pub mod sound;
pub mod video;
mod writer;
pub mod yuv;

pub use plan::{ClipCamera, ClipFrame, ClipPlan, ClipSegment};
pub use video::{VideoQuality, VideoSettings};
pub use writer::{ClipSummary, ClipWriter, SOUND_SAMPLE_RATE};

/// Why a clip could not be planned, encoded or written.
#[derive(Debug, thiserror::Error)]
pub enum ClipError {
    #[error("片段设置无效：{0}")]
    InvalidPlan(String),
    #[error("视频编码失败：{0}")]
    Video(String),
    #[error("声音编码失败：{0}")]
    Sound(String),
    #[error("写入视频文件失败：{0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, ClipError>;
