//! CS2 crosshair share-code decoding and pure data types.
//!
//! The current `CS` container (prefix `CS` + 44 base57 characters) stores
//! 32 bytes with a one-byte checksum and a version byte. Legacy
//! `CSGO-xxxxx-xxxxx-xxxxx-xxxxx-xxxxx` codes store 18 bytes in the same
//! base57 alphabet. All decoding here is pure data logic: no UI, GPU, or
//! process access.

use serde::{Deserialize, Serialize};
use std::fmt;

const DICTIONARY: &[u8; 57] = b"ABCDEFGHJKLMNOPQRSTUVWXYZabcdefhijkmnopqrstuvwxyz23456789";
const CS2_BYTE_LENGTH: usize = 32;
const CS2_CHAR_COUNT: usize = 44;
const LEGACY_BYTE_LENGTH: usize = 18;
const LEGACY_CHAR_COUNT: usize = 25;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CrosshairFormat {
    Cs2V1,
    LegacyV1,
    LegacyV3,
    LegacyV4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CrosshairStyle {
    DynamicCross = 0,
    DynamicCircle = 1,
    DynamicCrossLegacy = 2,
    StaticCircle = 3,
    StaticCross = 4,
    StaticCrossFeedback = 5,
    DotOnly = 6,
    DynamicQuad = 7,
    StaticSquare = 8,
    StaticQuad = 9,
}

impl CrosshairStyle {
    pub const ALL: [Self; 10] = [
        Self::DynamicCross,
        Self::DynamicCircle,
        Self::DynamicCrossLegacy,
        Self::StaticCircle,
        Self::StaticCross,
        Self::StaticCrossFeedback,
        Self::DotOnly,
        Self::DynamicQuad,
        Self::StaticSquare,
        Self::StaticQuad,
    ];

    pub fn from_u8(value: u8) -> Option<Self> {
        Self::ALL.get(value as usize).copied()
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutlineMode {
    None = 0,
    Full = 1,
    Half = 2,
}

impl OutlineMode {
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::None),
            1 => Some(Self::Full),
            2 => Some(Self::Half),
            _ => None,
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrosshairSpec {
    pub format: CrosshairFormat,
    pub style: CrosshairStyle,
    pub follow_recoil: bool,
    pub center_dot: bool,
    pub t_style: bool,
    pub outline_mode: OutlineMode,
    pub color: [u8; 4],
    pub outline_color: [u8; 4],
    pub gap: i16,
    pub length: u8,
    pub thickness: u8,
    pub dynamic_spread_limit: u8,
    pub split_distance: u8,
    pub inner_split_alpha: f32,
    pub outer_split_alpha: f32,
    pub split_size_ratio: f32,
    pub screen_height: u16,
    pub scope_dot_scale: f32,
    pub scope_dot_use_crosshair_color: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrosshairError {
    Empty,
    InvalidPrefix,
    InvalidLength,
    InvalidCharacter,
    InvalidChecksum,
    UnsupportedVersion,
    InvalidScreenHeight,
    InvalidValue,
}

impl fmt::Display for CrosshairError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Empty => "crosshair share code is empty",
            Self::InvalidPrefix => "crosshair share code has an invalid prefix",
            Self::InvalidLength => "crosshair share code has an invalid length",
            Self::InvalidCharacter => "crosshair share code contains an invalid character",
            Self::InvalidChecksum => "crosshair share code checksum mismatch",
            Self::UnsupportedVersion => "unsupported crosshair share code version",
            Self::InvalidScreenHeight => "crosshair screen height is invalid",
            Self::InvalidValue => "crosshair field value is invalid",
        };
        f.write_str(message)
    }
}

impl std::error::Error for CrosshairError {}

/// Decode a CS2 (`CS` + 44 chars) or legacy (`CSGO-...`) crosshair share code.
pub fn decode_crosshair_share_code(code: &str) -> Result<CrosshairSpec, CrosshairError> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return Err(CrosshairError::Empty);
    }
    if trimmed.starts_with("CSGO-") {
        return decode_legacy_code(trimmed);
    }
    if trimmed.starts_with("CS") {
        return decode_cs2_code(trimmed);
    }
    Err(CrosshairError::InvalidPrefix)
}

fn decode_cs2_code(code: &str) -> Result<CrosshairSpec, CrosshairError> {
    let payload = code
        .strip_prefix("CS")
        .ok_or(CrosshairError::InvalidPrefix)?;
    if payload.chars().count() != CS2_CHAR_COUNT {
        return Err(CrosshairError::InvalidLength);
    }
    let bytes = decode_base57(payload, CS2_BYTE_LENGTH)?;
    validate_checksum(&bytes)?;
    if bytes[1] != 1 {
        return Err(CrosshairError::UnsupportedVersion);
    }
    let screen_height = u16::from_le_bytes([bytes[2], bytes[3]]);
    if screen_height < 240 {
        return Err(CrosshairError::InvalidScreenHeight);
    }
    let style_raw = bytes[4] & 0x1f;
    let style = CrosshairStyle::from_u8(style_raw).ok_or(CrosshairError::InvalidValue)?;
    let outline_mode = OutlineMode::from_u8(bytes[13] >> 6).ok_or(CrosshairError::InvalidValue)?;
    let bits = u32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
    let split_distance = (bits & 0x7f) as u8;
    let inner_steps = ((bits >> 7) & 0x7f).min(100);
    let outer_steps = ((bits >> 14) & 0x7f).min(70) + 30;
    let ratio_steps = ((bits >> 21) & 0x7f).min(100);
    let scope_dot_scale = ((f32::from(bytes[22]) + 10.0) / 100.0).min(2.0);

    Ok(CrosshairSpec {
        format: CrosshairFormat::Cs2V1,
        style,
        follow_recoil: bytes[4] & 0x20 != 0,
        center_dot: bytes[4] & 0x40 != 0,
        t_style: bytes[4] & 0x80 != 0,
        outline_mode,
        color: [bytes[5], bytes[6], bytes[7], bytes[8]],
        outline_color: [bytes[9], bytes[10], bytes[11], bytes[12]],
        gap: i16::from_le_bytes([bytes[14], bytes[15]]),
        length: bytes[16],
        thickness: (bytes[13] & 0x3f).min(32),
        dynamic_spread_limit: bytes[17],
        split_distance,
        inner_split_alpha: inner_steps as f32 / 100.0,
        outer_split_alpha: outer_steps as f32 / 100.0,
        split_size_ratio: ratio_steps as f32 / 100.0,
        screen_height,
        scope_dot_scale,
        scope_dot_use_crosshair_color: (bits >> 28) & 1 != 0,
    })
}

fn decode_legacy_code(code: &str) -> Result<CrosshairSpec, CrosshairError> {
    let rest = code
        .strip_prefix("CSGO-")
        .ok_or(CrosshairError::InvalidPrefix)?;
    let groups: Vec<&str> = rest.split('-').collect();
    if groups.len() != 5 || groups.iter().any(|group| group.chars().count() != 5) {
        return Err(CrosshairError::InvalidLength);
    }
    let payload: String = groups.concat();
    if payload.chars().count() != LEGACY_CHAR_COUNT {
        return Err(CrosshairError::InvalidLength);
    }
    let bytes = decode_base57(&payload, LEGACY_BYTE_LENGTH)?;
    validate_checksum(&bytes)?;
    match bytes[1] {
        1 => decode_legacy_v1(&bytes),
        3 => decode_legacy_pixel(&bytes, CrosshairFormat::LegacyV3, None),
        4 => {
            let outline_mode = (bytes[13] >> 4) & 3;
            let outline_mode =
                OutlineMode::from_u8(outline_mode).ok_or(CrosshairError::InvalidValue)?;
            decode_legacy_pixel(&bytes, CrosshairFormat::LegacyV4, Some(outline_mode))
        }
        _ => Err(CrosshairError::UnsupportedVersion),
    }
}

fn decode_legacy_v1(bytes: &[u8]) -> Result<CrosshairSpec, CrosshairError> {
    let gap_units = i8::from_ne_bytes([bytes[2]]) as f32 / 10.0;
    let style_raw = (bytes[13] & 0x0f) >> 1;
    let style = CrosshairStyle::from_u8(style_raw).ok_or(CrosshairError::InvalidValue)?;
    let outline_enabled = bytes[10] & 0x08 != 0;
    let alpha_enabled = bytes[13] & 0x40 != 0;
    let alpha = if alpha_enabled { bytes[7] } else { 255 };
    Ok(CrosshairSpec {
        format: CrosshairFormat::LegacyV1,
        style,
        follow_recoil: bytes[8] & 0x80 != 0,
        center_dot: bytes[13] & 0x10 != 0,
        t_style: bytes[13] & 0x80 != 0,
        outline_mode: if outline_enabled {
            OutlineMode::Full
        } else {
            OutlineMode::None
        },
        color: [bytes[4], bytes[5], bytes[6], alpha],
        outline_color: if outline_enabled {
            [0, 0, 0, 255]
        } else {
            [0, 0, 0, 0]
        },
        gap: gap_units.floor() as i16,
        length: (f32::from(bytes[14]) / 10.0).round().clamp(0.0, 255.0) as u8,
        thickness: (f32::from(bytes[12]) / 10.0).round().clamp(0.0, 32.0) as u8,
        dynamic_spread_limit: 0,
        split_distance: bytes[8] & 0x07,
        inner_split_alpha: (f32::from(bytes[10] >> 4) / 10.0).clamp(0.0, 1.0),
        outer_split_alpha: (f32::from(bytes[11] & 0x0f) / 10.0).clamp(0.3, 1.0),
        split_size_ratio: (f32::from(bytes[11] >> 4) / 10.0).clamp(0.0, 1.0),
        screen_height: 480,
        scope_dot_scale: 1.0,
        scope_dot_use_crosshair_color: false,
    })
}

fn decode_legacy_pixel(
    bytes: &[u8],
    format: CrosshairFormat,
    outline_mode: Option<OutlineMode>,
) -> Result<CrosshairSpec, CrosshairError> {
    let screen_height = u16::from_le_bytes([bytes[14], bytes[15]]);
    if screen_height < 240 {
        return Err(CrosshairError::InvalidScreenHeight);
    }
    let style = CrosshairStyle::from_u8(bytes[2] & 0x0f).ok_or(CrosshairError::InvalidValue)?;
    let bits = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]);
    let outline = outline_mode.unwrap_or_else(|| {
        if bytes[2] & 0x20 != 0 {
            OutlineMode::Full
        } else {
            OutlineMode::None
        }
    });
    Ok(CrosshairSpec {
        format,
        style,
        follow_recoil: bytes[2] & 0x10 != 0,
        center_dot: bytes[2] & 0x40 != 0,
        t_style: bytes[2] & 0x80 != 0,
        outline_mode: outline,
        color: [bytes[3], bytes[4], bytes[5], bytes[6]],
        outline_color: if outline == OutlineMode::None {
            [0, 0, 0, 0]
        } else {
            [0, 0, 0, 255]
        },
        gap: i16::from(bytes[7]),
        length: bytes[8],
        thickness: ((bits >> 23) & 0x1f).min(32) as u8,
        dynamic_spread_limit: bytes[9],
        split_distance: (bits & 0x7f) as u8,
        inner_split_alpha: ((bits >> 7) & 0x1f) as f32 / 20.0,
        outer_split_alpha: ((((bits >> 12) & 0x0f) + 6) as f32 / 20.0).min(1.0),
        split_size_ratio: ((bits >> 16) & 0x7f) as f32 / 100.0,
        screen_height,
        scope_dot_scale: 1.0,
        scope_dot_use_crosshair_color: false,
    })
}

fn decode_base57(payload: &str, out_len: usize) -> Result<Vec<u8>, CrosshairError> {
    let mut bytes = vec![0u8; out_len];
    for ch in payload.chars().rev() {
        let byte = u8::try_from(ch).map_err(|_| CrosshairError::InvalidCharacter)?;
        let digit = DICTIONARY
            .iter()
            .position(|candidate| *candidate == byte)
            .ok_or(CrosshairError::InvalidCharacter)? as u32;
        let mut carry = digit;
        for byte in bytes.iter_mut().rev() {
            let value = u32::from(*byte) * 57 + carry;
            *byte = (value & 0xff) as u8;
            carry = value >> 8;
        }
        if carry != 0 {
            return Err(CrosshairError::InvalidLength);
        }
    }
    Ok(bytes)
}

fn validate_checksum(bytes: &[u8]) -> Result<(), CrosshairError> {
    let sum = bytes
        .iter()
        .skip(1)
        .fold(0u8, |acc, byte| acc.wrapping_add(*byte));
    if bytes.first().copied() != Some(sum) {
        return Err(CrosshairError::InvalidChecksum);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL_STATIC_GREEN: &str = "CSSmnd8iTefE5LiSP5wjDOfVBK2svDaneTNacPqNiDXmQi";
    const REAL_FOLLOW_RECOIL: &str = "CS9tUjYa6c597kaLJP9GDCFAhOeeujDBVJvuB2JHs4E2yD";

    #[test]
    fn decodes_real_cs2_codes() {
        let first = decode_crosshair_share_code(REAL_STATIC_GREEN).unwrap();
        assert_eq!(first.format, CrosshairFormat::Cs2V1);
        assert_eq!(first.style, CrosshairStyle::StaticCross);
        assert_eq!(first.color, [0, 255, 0, 255]);
        assert_eq!(first.outline_mode, OutlineMode::Full);
        assert_eq!(first.thickness, 2);
        assert_eq!(first.gap, 4);
        assert_eq!(first.length, 8);
        assert_eq!(first.screen_height, 1024);
        assert!(!first.follow_recoil);
        assert!(!first.center_dot);

        let second = decode_crosshair_share_code(REAL_FOLLOW_RECOIL).unwrap();
        assert_eq!(second.style, CrosshairStyle::StaticCross);
        assert!(second.follow_recoil);
        assert!(second.center_dot);
        assert_eq!(second.color, [232, 233, 162, 255]);
        assert_eq!(second.thickness, 1);
        assert_eq!(second.gap, 0);
        assert_eq!(second.length, 3);
        assert_eq!(second.screen_height, 960);
    }

    #[test]
    fn rejects_empty_prefix_length_character_checksum_version_and_height() {
        assert_eq!(
            decode_crosshair_share_code("  "),
            Err(CrosshairError::Empty)
        );
        assert_eq!(
            decode_crosshair_share_code("XXabcdefghijklmnopqrstuvwxyz23456789abcdefghijkl"),
            Err(CrosshairError::InvalidPrefix)
        );
        assert_eq!(
            decode_crosshair_share_code("CSshort"),
            Err(CrosshairError::InvalidLength)
        );
        let mut bad_char = REAL_STATIC_GREEN.to_string();
        bad_char.replace_range(2..3, "0");
        assert_eq!(
            decode_crosshair_share_code(&bad_char),
            Err(CrosshairError::InvalidCharacter)
        );
        let mut bad_checksum = REAL_STATIC_GREEN.to_string();
        bad_checksum.replace_range(2..3, "A");
        assert_eq!(
            decode_crosshair_share_code(&bad_checksum),
            Err(CrosshairError::InvalidChecksum)
        );
    }

    #[test]
    fn rejects_unsupported_cs2_version_and_low_screen_height() {
        let mut bytes = decode_cs2_payload(REAL_STATIC_GREEN);
        bytes[1] = 2;
        bytes[0] = bytes[1..].iter().fold(0u8, |acc, b| acc.wrapping_add(*b));
        let code = format!("CS{}", encode_base57(&bytes, CS2_CHAR_COUNT));
        assert_eq!(
            decode_crosshair_share_code(&code),
            Err(CrosshairError::UnsupportedVersion)
        );

        let mut bytes = decode_cs2_payload(REAL_STATIC_GREEN);
        bytes[2] = 100;
        bytes[3] = 0;
        bytes[0] = bytes[1..].iter().fold(0u8, |acc, b| acc.wrapping_add(*b));
        let code = format!("CS{}", encode_base57(&bytes, CS2_CHAR_COUNT));
        assert_eq!(
            decode_crosshair_share_code(&code),
            Err(CrosshairError::InvalidScreenHeight)
        );
    }

    #[test]
    fn decodes_legacy_v1_and_v4_roundtrip_layouts() {
        let v1_bytes = [
            0u8, 1, 0xfe, 0, 10, 20, 30, 200, 0x81, 0, 0x8f, 0x53, 10, 0x51, 50, 0, 0, 0,
        ];
        let mut v1 = v1_bytes;
        v1[0] = v1[1..].iter().fold(0u8, |acc, b| acc.wrapping_add(*b));
        let v1_code = format!("CSGO-{}", group5(&encode_base57(&v1, LEGACY_CHAR_COUNT)));
        let spec = decode_crosshair_share_code(&v1_code).unwrap();
        assert_eq!(spec.format, CrosshairFormat::LegacyV1);
        assert_eq!(spec.style, CrosshairStyle::DynamicCross);
        assert_eq!(spec.color, [10, 20, 30, 200]);
        assert_eq!(spec.gap, -1);
        assert_eq!(spec.length, 5);
        assert_eq!(spec.thickness, 1);
        assert_eq!(spec.screen_height, 480);
        assert_eq!(spec.outline_mode, OutlineMode::Full);

        let mut v4_bytes = [0u8; 18];
        v4_bytes[1] = 4;
        v4_bytes[2] = 0x40 | 4;
        v4_bytes[3..7].copy_from_slice(&[1, 2, 3, 255]);
        v4_bytes[7] = 6;
        v4_bytes[8] = 7;
        v4_bytes[9] = 8;
        let bits = 9u32 | (10u32 << 7) | (4u32 << 12) | (50u32 << 16) | (2u32 << 23) | (1u32 << 28);
        v4_bytes[10..14].copy_from_slice(&bits.to_le_bytes());
        v4_bytes[14..16].copy_from_slice(&1080u16.to_le_bytes());
        v4_bytes[0] = v4_bytes[1..]
            .iter()
            .fold(0u8, |acc, b| acc.wrapping_add(*b));
        let v4_code = format!(
            "CSGO-{}",
            group5(&encode_base57(&v4_bytes, LEGACY_CHAR_COUNT))
        );
        let spec = decode_crosshair_share_code(&v4_code).unwrap();
        assert_eq!(spec.format, CrosshairFormat::LegacyV4);
        assert_eq!(spec.style, CrosshairStyle::StaticCross);
        assert_eq!(spec.gap, 6);
        assert_eq!(spec.screen_height, 1080);
        assert_eq!(spec.outline_mode, OutlineMode::Full);
        assert_eq!(spec.thickness, 2);
        assert_eq!(spec.split_distance, 9);
    }

    #[test]
    fn decode_base57_rejects_non_ascii_low_byte_collision() {
        // U+0141 has low byte 0x41 ('A') which is in base57 alphabet, but is not ASCII.
        assert_eq!(
            decode_base57("\u{0141}", 4),
            Err(CrosshairError::InvalidCharacter)
        );
    }

    fn decode_cs2_payload(code: &str) -> [u8; 32] {
        let bytes = decode_base57(&code[2..], CS2_BYTE_LENGTH).unwrap();
        bytes.try_into().unwrap()
    }

    fn encode_base57(bytes: &[u8], char_count: usize) -> String {
        let mut digits = vec![0u8; char_count];
        let mut current = bytes.to_vec();
        for digit in &mut digits {
            let mut rem = 0u32;
            for byte in &mut current {
                let value = (rem << 8) | u32::from(*byte);
                *byte = (value / 57) as u8;
                rem = value % 57;
            }
            *digit = DICTIONARY[rem as usize];
        }
        String::from_utf8(digits).unwrap()
    }

    fn group5(chars: &str) -> String {
        chars
            .as_bytes()
            .chunks(5)
            .map(|chunk| std::str::from_utf8(chunk).unwrap())
            .collect::<Vec<_>>()
            .join("-")
    }
}
