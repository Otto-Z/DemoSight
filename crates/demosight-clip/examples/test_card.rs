//! Writes a short clip with a moving picture and a beep each second, to check that a player or
//! a chat program accepts the files: `cargo run --release -p demosight-clip --example test_card -- out.mp4`

use demosight_clip::{ClipWriter, SOUND_SAMPLE_RATE, VideoQuality, VideoSettings};
use std::path::Path;

const WIDTH: usize = 1280;
const HEIGHT: usize = 720;
const FPS: usize = 60;
const SECONDS: usize = 4;

fn main() -> demosight_clip::Result<()> {
    let out = std::env::args().nth(1).unwrap_or("test-card.mp4".into());
    let mut writer = ClipWriter::new(VideoSettings {
        width: WIDTH as u32,
        height: HEIGHT as u32,
        fps: FPS as u32,
        quantizer: VideoQuality::Good.quantizer(),
    })?;
    for index in 0..FPS * SECONDS {
        // The picture flashes white exactly while the beep sounds.
        let flash = index % FPS < FPS / 10;
        let bar = index * WIDTH / (FPS * SECONDS);
        let rgba: Vec<u8> = (0..WIDTH * HEIGHT)
            .flat_map(|at| {
                let (x, y) = (at % WIDTH, at / WIDTH);
                match (flash, x.abs_diff(bar) < 8) {
                    (true, _) => [255; 4],
                    (_, true) => [255, 60, 60, 255],
                    _ => [(x / 5) as u8, (y / 3) as u8, 90, 255],
                }
            })
            .collect();
        writer.push_rgba(&rgba, WIDTH * 4, false)?;
    }
    let rate = SOUND_SAMPLE_RATE as usize;
    let sound = (0..rate * SECONDS)
        .flat_map(|at| {
            let on = at % rate < rate / 10;
            let wave = (at as f32 * 880.0 * std::f32::consts::TAU / rate as f32).sin();
            [if on { wave * 0.4 } else { 0.0 }; 2]
        })
        .collect();
    writer.set_sound(sound);
    let summary = writer.finish(Path::new(&out))?;
    println!("{} · {} 字节", summary.path.display(), summary.bytes);
    Ok(())
}
