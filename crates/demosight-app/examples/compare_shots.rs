//! Compares the pictures of two capture folders pixel by pixel.
//!
//! `cargo run --release -p demosight-app --example compare_shots -- <folder A> <folder B> [name prefix]`
//!
//! Every png in A is looked up by the same name in B. A pixel counts as different when the
//! largest difference among its three colour channels is greater than 2 (out of 255). The mean
//! and the maximum are over that same per-pixel largest channel difference, in the same units.
//! With a prefix only the pictures whose file name starts with it are compared.
//! Exits with 1 when a picture is missing, has another size, cannot be read, or no picture was found.

use std::error::Error;
use std::path::{Path, PathBuf};

type Outcome<T> = Result<T, Box<dyn Error>>;

const DIFFERENT_ABOVE: u8 = 2;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (first, second, prefix) = match arguments.as_slice() {
        [first, second] => (first, second, None),
        [first, second, prefix] => (first, second, Some(prefix.as_str())),
        _ => {
            eprintln!("用法：compare_shots <文件夹A> <文件夹B> [文件名开头]");
            std::process::exit(2);
        }
    };
    match run(Path::new(first), Path::new(second), prefix) {
        Ok(true) => {}
        Ok(false) => std::process::exit(1),
        Err(error) => {
            eprintln!("出错：{error}");
            std::process::exit(1);
        }
    }
}

/// Returns whether every picture could be compared and was identical enough.
fn run(first: &Path, second: &Path, prefix: Option<&str>) -> Outcome<bool> {
    let mut names: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(first)? {
        let path = entry?.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("png") {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("文件名的编码不是 UTF-8")?;
        if prefix.is_some_and(|prefix| !name.starts_with(prefix)) {
            continue;
        }
        names.push(path);
    }
    names.sort();
    if names.is_empty() {
        println!("{} 里没有找到要比较的 png。", first.display());
        return Ok(false);
    }
    let mut all_ok = true;
    for path in names {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let other = second.join(name);
        if !other.is_file() {
            println!("{name}  缺少：{} 里没有这个文件", second.display());
            all_ok = false;
            continue;
        }
        let left = match read_png(&path) {
            Ok(picture) => picture,
            Err(error) => {
                println!("{name}  读不了 {}：{error}", path.display());
                all_ok = false;
                continue;
            }
        };
        let right = match read_png(&other) {
            Ok(picture) => picture,
            Err(error) => {
                println!("{name}  读不了 {}：{error}", other.display());
                all_ok = false;
                continue;
            }
        };
        if left.width != right.width || left.height != right.height {
            println!(
                "{name}  尺寸不同：{}x{} 对 {}x{}",
                left.width, left.height, right.width, right.height
            );
            all_ok = false;
            continue;
        }
        let stats = compare(&left.rgb, &right.rgb);
        println!(
            "{name:<32} 不同像素 {:>7.3}%  平均差 {:>6.3}  最大差 {:>3}",
            stats.percent_different, stats.mean, stats.max
        );
    }
    Ok(all_ok)
}

struct Picture {
    width: u32,
    height: u32,
    /// Three bytes per pixel, rows from top to bottom.
    rgb: Vec<u8>,
}

fn read_png(path: &Path) -> Outcome<Picture> {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path)?));
    let mut reader = decoder.read_info()?;
    let mut buffer = vec![0; reader.output_buffer_size().ok_or("png 头里的尺寸不对")?];
    let info = reader.next_frame(&mut buffer)?;
    let (width, height) = (info.width, info.height);
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or("png 太大")?;
    let data = &buffer[..info.buffer_size()];
    let rgb = match info.color_type {
        png::ColorType::Rgb => {
            if data.len() != pixels * 3 {
                return Err("RGB 像素数量对不上".into());
            }
            data.to_vec()
        }
        png::ColorType::Rgba => {
            if data.len() != pixels * 4 {
                return Err("RGBA 像素数量对不上".into());
            }
            data.as_chunks::<4>()
                .0
                .iter()
                .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
                .collect()
        }
        other => return Err(format!("不支持的 png 颜色类型：{other:?}").into()),
    };
    Ok(Picture { width, height, rgb })
}

#[derive(Debug, PartialEq)]
struct Stats {
    percent_different: f64,
    mean: f64,
    max: u8,
}

fn compare(left: &[u8], right: &[u8]) -> Stats {
    debug_assert_eq!(left.len(), right.len());
    debug_assert_eq!(left.len() % 3, 0);
    let mut different = 0usize;
    let mut sum = 0u64;
    let mut max = 0u8;
    let mut count = 0usize;
    for (a, b) in left.as_chunks::<3>().0.iter().zip(right.as_chunks::<3>().0) {
        let largest = a
            .iter()
            .zip(b)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        if largest > DIFFERENT_ABOVE {
            different += 1;
        }
        sum += u64::from(largest);
        max = max.max(largest);
        count += 1;
    }
    Stats {
        percent_different: if count == 0 {
            0.0
        } else {
            different as f64 * 100.0 / count as f64
        },
        mean: if count == 0 {
            0.0
        } else {
            sum as f64 / count as f64
        },
        max,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_pixels_are_all_zero() {
        let pixels = [10, 20, 30, 200, 100, 50];
        assert_eq!(
            compare(&pixels, &pixels),
            Stats {
                percent_different: 0.0,
                mean: 0.0,
                max: 0,
            }
        );
    }

    #[test]
    fn a_difference_of_two_does_not_count_but_three_does() {
        let left = [10, 20, 30, 10, 20, 30, 10, 20, 30, 10, 20, 30];
        let right = [12, 20, 30, 13, 20, 30, 10, 22, 30, 10, 20, 30];
        let stats = compare(&left, &right);
        assert_eq!(stats.max, 3);
        assert!((stats.percent_different - 25.0).abs() < 1e-9);
        assert!((stats.mean - 1.25).abs() < 1e-9);
    }

    #[test]
    fn an_empty_picture_is_not_a_division_by_zero() {
        let stats = compare(&[], &[]);
        assert_eq!(stats.max, 0);
        assert_eq!(stats.mean, 0.0);
        assert_eq!(stats.percent_different, 0.0);
    }
}
