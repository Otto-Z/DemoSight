//! Pure input-panel models: CS2 button-mask decoding, mouse trail, weapon speed
//! limits, shot markers, and counter-strafe strip logic. No UI or TickStore
//! dependency belongs here.

use demosight_domain::{ViewAngles, angular_velocity_degrees_per_second};
use std::collections::BTreeMap;

/// CS2 `InputBitMask_t` bit for primary fire (left mouse button).
pub const IN_ATTACK: u64 = 1 << 0;
/// CS2 `InputBitMask_t` bit for jump.
pub const IN_JUMP: u64 = 1 << 1;
/// CS2 `InputBitMask_t` bit for duck/crouch.
pub const IN_DUCK: u64 = 1 << 2;
/// CS2 `InputBitMask_t` bit for forward movement (W).
pub const IN_FORWARD: u64 = 1 << 3;
/// CS2 `InputBitMask_t` bit for backward movement (S).
pub const IN_BACK: u64 = 1 << 4;
/// CS2 `InputBitMask_t` bit for use.
pub const IN_USE: u64 = 1 << 5;
/// CS2 `InputBitMask_t` bit for strafe left (A).
pub const IN_MOVELEFT: u64 = 1 << 9;
/// CS2 `InputBitMask_t` bit for strafe right (D).
pub const IN_MOVERIGHT: u64 = 1 << 10;
/// CS2 `InputBitMask_t` bit for secondary fire (right mouse button).
pub const IN_ATTACK2: u64 = 1 << 11;
/// CS2 `InputBitMask_t` bit for reload.
pub const IN_RELOAD: u64 = 1 << 13;
/// CS2 `InputBitMask_t` bit for walk/slow movement (Shift).
pub const IN_SPEED: u64 = 1 << 16;
/// CS2 `InputBitMask_t` bit for inspect weapon.
pub const IN_LOOK_AT_WEAPON: u64 = 1 << 35;

/// Human-readable description of the TickStore button column source.
pub const BUTTON_SOURCE_LABEL: &str =
    "TickStore.buttons (m_nToggleButtonDownMask; InputBitMask_t 社区枚举，非 Valve 官方稳定 ABI)";

/// Community/Leetify accurate-shooting threshold expressed as a fraction of
/// `m_flMaxSpeed`. This is not a Valve-published official field.
pub const ACCURATE_SPEED_FRACTION: f32 = 0.34;

/// The twelve buttons exposed by the input panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ButtonKind {
    Fire,
    Jump,
    Duck,
    Forward,
    Back,
    MoveLeft,
    MoveRight,
    Attack2,
    Reload,
    Use,
    Walk,
    Inspect,
}

impl ButtonKind {
    /// All buttons in the stable panel display order.
    pub const ALL: [ButtonKind; 12] = [
        ButtonKind::Forward,
        ButtonKind::Back,
        ButtonKind::MoveLeft,
        ButtonKind::MoveRight,
        ButtonKind::Jump,
        ButtonKind::Duck,
        ButtonKind::Walk,
        ButtonKind::Fire,
        ButtonKind::Attack2,
        ButtonKind::Reload,
        ButtonKind::Use,
        ButtonKind::Inspect,
    ];

    /// The CS2 `InputBitMask_t` bit represented by this button.
    pub const fn bit(self) -> u64 {
        match self {
            Self::Fire => IN_ATTACK,
            Self::Jump => IN_JUMP,
            Self::Duck => IN_DUCK,
            Self::Forward => IN_FORWARD,
            Self::Back => IN_BACK,
            Self::MoveLeft => IN_MOVELEFT,
            Self::MoveRight => IN_MOVERIGHT,
            Self::Attack2 => IN_ATTACK2,
            Self::Reload => IN_RELOAD,
            Self::Use => IN_USE,
            Self::Walk => IN_SPEED,
            Self::Inspect => IN_LOOK_AT_WEAPON,
        }
    }

    /// Short label shown on the button chip.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fire => "开火",
            Self::Jump => "跳",
            Self::Duck => "蹲",
            Self::Forward => "W",
            Self::Back => "S",
            Self::MoveLeft => "A",
            Self::MoveRight => "D",
            Self::Attack2 => "右键",
            Self::Reload => "换弹",
            Self::Use => "使用",
            Self::Walk => "静步",
            Self::Inspect => "检视",
        }
    }
}

/// Decoded button state for one tick. Every bool is derived strictly from `raw_mask`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ButtonState {
    pub raw_mask: u64,
    pub fire: bool,
    pub jump: bool,
    pub duck: bool,
    pub forward: bool,
    pub back: bool,
    pub move_left: bool,
    pub move_right: bool,
    pub attack2: bool,
    pub reload: bool,
    pub use_key: bool,
    pub walk: bool,
    pub inspect: bool,
}

impl ButtonState {
    /// Decode a raw `TickStore.buttons` mask without dropping unknown bits.
    pub fn from_mask(mask: u64) -> Self {
        Self {
            raw_mask: mask,
            fire: mask & IN_ATTACK != 0,
            jump: mask & IN_JUMP != 0,
            duck: mask & IN_DUCK != 0,
            forward: mask & IN_FORWARD != 0,
            back: mask & IN_BACK != 0,
            move_left: mask & IN_MOVELEFT != 0,
            move_right: mask & IN_MOVERIGHT != 0,
            attack2: mask & IN_ATTACK2 != 0,
            reload: mask & IN_RELOAD != 0,
            use_key: mask & IN_USE != 0,
            walk: mask & IN_SPEED != 0,
            inspect: mask & IN_LOOK_AT_WEAPON != 0,
        }
    }

    /// Whether the given button is pressed in this state.
    pub fn pressed(&self, kind: ButtonKind) -> bool {
        match kind {
            ButtonKind::Fire => self.fire,
            ButtonKind::Jump => self.jump,
            ButtonKind::Duck => self.duck,
            ButtonKind::Forward => self.forward,
            ButtonKind::Back => self.back,
            ButtonKind::MoveLeft => self.move_left,
            ButtonKind::MoveRight => self.move_right,
            ButtonKind::Attack2 => self.attack2,
            ButtonKind::Reload => self.reload,
            ButtonKind::Use => self.use_key,
            ButtonKind::Walk => self.walk,
            ButtonKind::Inspect => self.inspect,
        }
    }

    /// True when none of the 12 panel buttons is pressed (unknown bits may still be set).
    pub fn no_panel_buttons_pressed(&self) -> bool {
        ButtonKind::ALL.iter().all(|kind| !self.pressed(*kind))
    }
}

/// One raw usercmd mouse sample supplied by an optional data layer.
#[derive(Debug, Clone, PartialEq)]
pub struct UserCmdMouseFrame {
    pub tick: i32,
    pub mouse_dx: i32,
    pub mouse_dy: i32,
    /// When the usercmd also carries viewangles, derive degree/sec from them;
    /// with only dx/dy, emit counts/sec and never fabricate an angle conversion.
    pub view_angles: Option<ViewAngles>,
}

/// Where the mouse trail came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseTrailSource {
    ViewAnglesDerived,
    UserCmdRaw,
}

/// One point on the 1-second mouse trail.
#[derive(Debug, Clone, PartialEq)]
pub struct MouseTrailPoint {
    pub tick: f64,
    pub pitch_rate_deg_s: Option<f32>,
    pub yaw_rate_deg_s: Option<f32>,
    pub raw_dx_per_sec: Option<f32>,
    pub raw_dy_per_sec: Option<f32>,
}

/// Recent 1-second view/mouse trail with explicit provenance.
#[derive(Debug, Clone, PartialEq)]
pub struct MouseTrail {
    pub window_start_tick: f64,
    pub window_end_tick: f64,
    pub source: MouseTrailSource,
    pub source_label: String,
    pub points: Vec<MouseTrailPoint>,
    pub raw_available: bool,
}

/// Source label for TickStore eye-angle differentiation.
pub const MOUSE_TRAIL_VIEW_LABEL: &str = "TickStore.eye 差分（度/秒）";
/// Source label for raw usercmd mouse values.
pub const MOUSE_TRAIL_RAW_LABEL: &str = "usercmd 原始值";
/// Hint shown when no raw usercmd mouse frames exist in the current window.
pub const MOUSE_TRAIL_RAW_UNAVAILABLE_HINT: &str =
    "usercmd 原始数据未录制，使用 TickStore.eye 反推";
/// Hint shown when raw usercmd carries only dx/dy counts, not angles.
pub const MOUSE_TRAIL_COUNTS_LABEL: &str = "usercmd 原始 counts/s（无灵敏度/CPI，不换算度/秒）";

fn sanitize_tick_rate(tick_rate: f32) -> Option<f32> {
    if tick_rate.is_finite() && tick_rate > 0.0 {
        Some(tick_rate)
    } else {
        None
    }
}

/// Build the recent 1-second mouse trail from TickStore eye samples.
///
/// If `raw` has at least two valid frames inside the 1-second window, raw usercmd
/// values take priority and are explicitly labeled; otherwise the trail falls back
/// to adjacent `TickStore.eye` differences in degrees per second.
pub fn build_mouse_trail(
    angle_samples: &[(i32, ViewAngles)],
    tick_rate: f32,
    current_tick: f64,
    raw: Option<&[UserCmdMouseFrame]>,
) -> MouseTrail {
    let Some(rate) = sanitize_tick_rate(tick_rate) else {
        return MouseTrail {
            window_start_tick: current_tick,
            window_end_tick: current_tick,
            source: MouseTrailSource::ViewAnglesDerived,
            source_label: MOUSE_TRAIL_VIEW_LABEL.to_string(),
            points: Vec::new(),
            raw_available: false,
        };
    };
    if !current_tick.is_finite() {
        return MouseTrail {
            window_start_tick: 0.0,
            window_end_tick: 0.0,
            source: MouseTrailSource::ViewAnglesDerived,
            source_label: MOUSE_TRAIL_VIEW_LABEL.to_string(),
            points: Vec::new(),
            raw_available: false,
        };
    }

    let window_ticks = (rate as f64).ceil().max(1.0);
    let window_start_tick = current_tick - window_ticks;
    let window_end_tick = current_tick;

    // Prefer raw usercmd frames when the caller supplied at least two valid frames in-window.
    if let Some(raw_frames) = raw {
        let mut frames: Vec<&UserCmdMouseFrame> = raw_frames
            .iter()
            .filter(|f| {
                let t = f.tick as f64;
                t >= window_start_tick
                    && t <= window_end_tick
                    && f.mouse_dx.checked_abs().is_some()
                    && f.mouse_dy.checked_abs().is_some()
            })
            .collect();
        frames.sort_by_key(|f| f.tick);
        frames.dedup_by_key(|f| f.tick);

        if frames.len() >= 2 {
            let has_angles = frames.iter().any(|f| {
                f.view_angles
                    .is_some_and(|v| v.pitch.is_finite() && v.yaw.is_finite())
            });
            let mut points = Vec::with_capacity(frames.len());
            for pair in frames.windows(2) {
                let prev = pair[0];
                let next = pair[1];
                let dt = (next.tick - prev.tick) as f32 / rate;
                let valid_dt = dt.is_finite() && dt > 0.0;
                let (pitch_rate, yaw_rate) = match (prev.view_angles, next.view_angles) {
                    (Some(a), Some(b)) if valid_dt => {
                        let v = angular_velocity_degrees_per_second(a, b, dt);
                        (Some(v[0]), Some(v[1]))
                    }
                    _ => (None, None),
                };
                let (raw_dx, raw_dy) = if valid_dt {
                    (
                        Some(next.mouse_dx as f32 / dt),
                        Some(next.mouse_dy as f32 / dt),
                    )
                } else {
                    (None, None)
                };
                points.push(MouseTrailPoint {
                    tick: next.tick as f64,
                    pitch_rate_deg_s: pitch_rate,
                    yaw_rate_deg_s: yaw_rate,
                    raw_dx_per_sec: raw_dx,
                    raw_dy_per_sec: raw_dy,
                });
            }
            return MouseTrail {
                window_start_tick,
                window_end_tick,
                source: MouseTrailSource::UserCmdRaw,
                source_label: if has_angles {
                    MOUSE_TRAIL_RAW_LABEL.to_string()
                } else {
                    MOUSE_TRAIL_COUNTS_LABEL.to_string()
                },
                points,
                raw_available: true,
            };
        }
    }

    // Fallback: adjacent TickStore.eye differences inside the recent 1-second window.
    let mut samples: Vec<(i32, ViewAngles)> = angle_samples
        .iter()
        .copied()
        .filter(|(tick, angles)| {
            let t = *tick as f64;
            t >= window_start_tick
                && t <= window_end_tick
                && angles.pitch.is_finite()
                && angles.yaw.is_finite()
        })
        .collect();
    samples.sort_by_key(|(tick, _)| *tick);
    samples.dedup_by_key(|(tick, _)| *tick);

    let mut points = Vec::with_capacity(samples.len().saturating_sub(1));
    for pair in samples.windows(2) {
        let (prev_tick, prev_angles) = pair[0];
        let (next_tick, next_angles) = pair[1];
        let dt = (next_tick - prev_tick) as f32 / rate;
        if !dt.is_finite() || dt <= 0.0 {
            continue;
        }
        let rates = angular_velocity_degrees_per_second(prev_angles, next_angles, dt);
        points.push(MouseTrailPoint {
            tick: next_tick as f64,
            pitch_rate_deg_s: Some(rates[0]),
            yaw_rate_deg_s: Some(rates[1]),
            raw_dx_per_sec: None,
            raw_dy_per_sec: None,
        });
    }

    MouseTrail {
        window_start_tick,
        window_end_tick,
        source: MouseTrailSource::ViewAnglesDerived,
        source_label: MOUSE_TRAIL_VIEW_LABEL.to_string(),
        points,
        raw_available: false,
    }
}
/// Per-weapon speed specification read from `scripts/weapons.vdata_c`.
#[derive(Debug, Clone, PartialEq)]
pub struct WeaponSpeedSpec {
    /// Normalized weapon name, e.g. `ak47` or `m4a1_silencer`.
    pub name: String,
    /// `m_flMaxSpeed`: `[primary mode, alternate/scoped mode]`.
    pub max_speed: [f32; 2],
    /// `m_flInaccuracyMove`: optional summary only, never treated as the official threshold.
    pub inaccuracy_move: Option<[f32; 2]>,
    /// Optional `_base` parent object name.
    pub base: Option<String>,
}

/// Weapon speed table indexed by normalized weapon name.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WeaponSpeedTable {
    specs: BTreeMap<String, WeaponSpeedSpec>,
    source: String,
}

impl WeaponSpeedTable {
    /// Construct a table from specs and a provenance string.
    pub fn from_specs(specs: Vec<WeaponSpeedSpec>, source: impl Into<String>) -> Self {
        let mut map = BTreeMap::new();
        for spec in specs {
            let key = normalize_weapon_name(&spec.name);
            if key.is_empty() {
                continue;
            }
            map.insert(key, spec);
        }
        Self {
            specs: map,
            source: source.into(),
        }
    }

    /// Look up a weapon by name, accepting `weapon_` prefixes and case differences.
    pub fn resolve(&self, weapon_name: &str) -> Option<&WeaponSpeedSpec> {
        let key = normalize_weapon_name(weapon_name);
        self.specs.get(&key)
    }

    /// Community/Leetify accurate-shooting speed limit: `0.34 * m_flMaxSpeed`.
    ///
    /// Uses `max_speed[1]` when `scoped` and that value is finite/positive; otherwise
    /// `max_speed[0]`. Returns `None` for unknown weapons or invalid max speeds.
    pub fn accurate_limit(&self, weapon_name: &str, scoped: bool) -> Option<f32> {
        let spec = self.resolve(weapon_name)?;
        let mode_speed = if scoped && valid_positive(spec.max_speed[1]) {
            spec.max_speed[1]
        } else {
            spec.max_speed[0]
        };
        if !valid_positive(mode_speed) {
            return None;
        }
        Some(mode_speed * ACCURATE_SPEED_FRACTION)
    }

    /// Provenance label for the table.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Number of weapon specs in the table.
    pub fn len(&self) -> usize {
        self.specs.len()
    }

    /// Whether the table has no specs.
    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }

    /// Iterate specs in deterministic normalized-name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &WeaponSpeedSpec)> {
        self.specs.iter().map(|(k, v)| (k.as_str(), v))
    }
}

fn valid_positive(value: f32) -> bool {
    value.is_finite() && value > 0.0
}

fn normalize_weapon_name(name: &str) -> String {
    let mut key = name.trim().to_ascii_lowercase();
    if let Some(stripped) = key.strip_prefix("weapon_") {
        key = stripped.to_string();
    }
    key
}

/// Speed band relative to the weapon's accurate-shooting limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeedBand {
    Unknown,
    Safe,
    OverLimit,
}

/// Current horizontal speed and its relation to the weapon limit.
#[derive(Debug, Clone, PartialEq)]
pub struct SpeedSnapshot {
    pub horizontal_speed: f32,
    pub velocity: [f32; 3],
    pub weapon: Option<String>,
    pub scoped: bool,
    pub max_speed: Option<f32>,
    pub accurate_limit: Option<f32>,
    pub band: SpeedBand,
    pub limit_source: String,
}

/// One firing instant recorded on the shot speed timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct ShotSpeedMarker {
    pub tick: i32,
    pub speed: f32,
    pub limit: Option<f32>,
    /// `None` means the limit is unknown: do not color as safe or over-limit.
    pub over_limit: Option<bool>,
    pub weapon: Option<String>,
    pub scoped: bool,
}

/// A contiguous run of ticks where a button bit was true.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickInterval {
    pub start_tick: i32,
    pub end_tick: i32,
}

/// Recent 2-second A/D strip with overlaid shot markers.
#[derive(Debug, Clone, PartialEq)]
pub struct AdStrip {
    pub window_start_tick: i32,
    pub window_end_tick: i32,
    pub current_tick: i32,
    pub a_segments: Vec<TickInterval>,
    pub d_segments: Vec<TickInterval>,
    pub shots: Vec<ShotSpeedMarker>,
    pub buttons_all_zero: bool,
}

/// One automatically detected counter-strafe candidate around a shot.
#[derive(Debug, Clone, PartialEq)]
pub struct CounterStrafeCandidate {
    pub shot: ShotSpeedMarker,
    pub a_intervals: Vec<TickInterval>,
    pub d_intervals: Vec<TickInterval>,
    pub release_tick: Option<i32>,
    pub opposite_press_tick: Option<i32>,
}

/// Build a speed snapshot from a TickStore velocity row and weapon lookup.
pub fn build_speed_snapshot(
    velocity: [f32; 3],
    weapon: Option<&str>,
    scoped: bool,
    table: &WeaponSpeedTable,
) -> SpeedSnapshot {
    let horizontal_speed = demosight_domain::horizontal_speed(velocity);
    let weapon_owned = weapon.map(str::to_string);
    let (max_speed, accurate_limit) = match weapon.and_then(|w| table.resolve(w)) {
        Some(spec) => {
            let mode_speed = if scoped && valid_positive(spec.max_speed[1]) {
                spec.max_speed[1]
            } else {
                spec.max_speed[0]
            };
            let max = valid_positive(mode_speed).then_some(mode_speed);
            let limit = max.map(|m| m * ACCURATE_SPEED_FRACTION);
            (max, limit)
        }
        None => (None, None),
    };
    let band = match accurate_limit {
        Some(limit) if horizontal_speed > limit => SpeedBand::OverLimit,
        Some(_) => SpeedBand::Safe,
        None => SpeedBand::Unknown,
    };
    let limit_source = table.source().to_string();
    SpeedSnapshot {
        horizontal_speed,
        velocity,
        weapon: weapon_owned,
        scoped,
        max_speed,
        accurate_limit,
        band,
        limit_source,
    }
}

/// Build one shot speed marker strictly from the supplied TickStore velocity row.
pub fn build_shot_speed_marker(
    tick: i32,
    velocity: [f32; 3],
    weapon: Option<&str>,
    scoped: bool,
    table: &WeaponSpeedTable,
) -> ShotSpeedMarker {
    let speed = demosight_domain::horizontal_speed(velocity);
    let limit = weapon.and_then(|w| table.accurate_limit(w, scoped));
    ShotSpeedMarker {
        tick,
        speed,
        limit,
        over_limit: limit.map(|l| speed > l),
        weapon: weapon.map(str::to_string),
        scoped,
    }
}

fn segments_from_bit(buttons: &[(i32, u64)], bit: u64) -> Vec<TickInterval> {
    let mut out = Vec::new();
    let mut start: Option<i32> = None;
    let mut prev: Option<i32> = None;
    for &(tick, mask) in buttons {
        let pressed = mask & bit != 0;
        if pressed {
            if start.is_none() {
                start = Some(tick);
            }
            prev = Some(tick);
        } else if let Some(s) = start.take() {
            out.push(TickInterval {
                start_tick: s,
                end_tick: prev.unwrap_or(s),
            });
            prev = None;
        }
    }
    if let Some(s) = start {
        out.push(TickInterval {
            start_tick: s,
            end_tick: prev.unwrap_or(s),
        });
    }
    out
}

/// Build the recent 2-second A/D strip from raw TickStore button masks.
pub fn build_ad_strip(
    buttons: &[(i32, u64)],
    tick_rate: f32,
    current_tick: i32,
    shots: &[ShotSpeedMarker],
) -> AdStrip {
    if !tick_rate.is_finite() || tick_rate <= 0.0 {
        return AdStrip {
            window_start_tick: current_tick,
            window_end_tick: current_tick,
            current_tick,
            a_segments: Vec::new(),
            d_segments: Vec::new(),
            shots: Vec::new(),
            buttons_all_zero: true,
        };
    }
    let window_ticks = (2.0 * tick_rate as f64).ceil().max(1.0) as i32;
    let window_start_tick = current_tick.saturating_sub(window_ticks);
    let window_end_tick = current_tick;
    let mut sorted: Vec<(i32, u64)> = buttons
        .iter()
        .copied()
        .filter(|(t, _)| *t >= window_start_tick && *t <= window_end_tick)
        .collect();
    sorted.sort_by_key(|(t, _)| *t);
    sorted.dedup_by_key(|(t, _)| *t);
    let buttons_all_zero = sorted.iter().all(|(_, mask)| *mask == 0);
    let a_segments = segments_from_bit(&sorted, IN_MOVELEFT);
    let d_segments = segments_from_bit(&sorted, IN_MOVERIGHT);
    let mut window_shots: Vec<ShotSpeedMarker> = shots
        .iter()
        .filter(|s| s.tick >= window_start_tick && s.tick <= window_end_tick)
        .cloned()
        .collect();
    window_shots.sort_by_key(|s| s.tick);
    AdStrip {
        window_start_tick,
        window_end_tick,
        current_tick,
        a_segments,
        d_segments,
        shots: window_shots,
        buttons_all_zero,
    }
}

/// Search for `A/D held -> release -> opposite press -> shot` counter-strafe candidates.
///
/// This is only an automated locator for human AC2 review; it is not human confirmation.
pub fn detect_counter_strafe_candidates(
    buttons: &[(i32, u64)],
    shots: &[ShotSpeedMarker],
    tick_rate: f32,
) -> Vec<CounterStrafeCandidate> {
    if !tick_rate.is_finite() || tick_rate <= 0.0 {
        return Vec::new();
    }
    let mut sorted: Vec<(i32, u64)> = buttons.to_vec();
    sorted.sort_by_key(|(t, _)| *t);
    sorted.dedup_by_key(|(t, _)| *t);
    let a_segments = segments_from_bit(&sorted, IN_MOVELEFT);
    let d_segments = segments_from_bit(&sorted, IN_MOVERIGHT);
    let max_gap = (tick_rate as f64).ceil().max(1.0) as i32;
    let mut candidates = Vec::new();
    for shot in shots {
        let a_intervals: Vec<TickInterval> = a_segments
            .iter()
            .copied()
            .filter(|iv| {
                iv.start_tick <= shot.tick && iv.start_tick >= shot.tick.saturating_sub(max_gap * 4)
            })
            .collect();
        let d_intervals: Vec<TickInterval> = d_segments
            .iter()
            .copied()
            .filter(|iv| {
                iv.start_tick <= shot.tick && iv.start_tick >= shot.tick.saturating_sub(max_gap * 4)
            })
            .collect();

        let mut release_tick = None;
        let mut opposite_press_tick = None;

        for iv in &a_intervals {
            if iv.end_tick < shot.tick {
                let release = iv.end_tick + 1;
                if let Some(d) = d_intervals
                    .iter()
                    .filter(|d| d.start_tick >= release && d.start_tick <= shot.tick)
                    .min_by_key(|d| d.start_tick)
                {
                    release_tick = Some(release);
                    opposite_press_tick = Some(d.start_tick);
                    break;
                }
            }
        }
        if opposite_press_tick.is_none() {
            for iv in &d_intervals {
                if iv.end_tick < shot.tick {
                    let release = iv.end_tick + 1;
                    if let Some(a) = a_intervals
                        .iter()
                        .filter(|a| a.start_tick >= release && a.start_tick <= shot.tick)
                        .min_by_key(|a| a.start_tick)
                    {
                        release_tick = Some(release);
                        opposite_press_tick = Some(a.start_tick);
                        break;
                    }
                }
            }
        }
        if release_tick.is_some() && opposite_press_tick.is_some() {
            candidates.push(CounterStrafeCandidate {
                shot: shot.clone(),
                a_intervals,
                d_intervals,
                release_tick,
                opposite_press_tick,
            });
        }
    }
    candidates
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cs2_bit_values_are_locked() {
        assert_eq!(IN_ATTACK, 1);
        assert_eq!(IN_JUMP, 2);
        assert_eq!(IN_DUCK, 4);
        assert_eq!(IN_FORWARD, 8);
        assert_eq!(IN_BACK, 16);
        assert_eq!(IN_USE, 32);
        assert_eq!(IN_MOVELEFT, 512);
        assert_eq!(IN_MOVERIGHT, 1024);
        assert_eq!(IN_ATTACK2, 2048);
        assert_eq!(IN_RELOAD, 8192);
        assert_eq!(IN_SPEED, 65536);
        assert_eq!(IN_LOOK_AT_WEAPON, 34_359_738_368);

        let bits: Vec<u64> = ButtonKind::ALL.iter().map(|k| k.bit()).collect();
        let mut sorted = bits.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(bits.len(), 12);
        assert_eq!(sorted.len(), 12, "all 12 buttons must use distinct bits");
        assert!(ButtonKind::ALL.iter().all(|k| !k.label().is_empty()));
    }

    #[test]
    fn every_button_decodes_independently() {
        for kind in ButtonKind::ALL {
            let state = ButtonState::from_mask(kind.bit());
            assert_eq!(state.raw_mask, kind.bit());
            for other in ButtonKind::ALL {
                assert_eq!(
                    state.pressed(other),
                    kind == other,
                    "mask {:?} decoded wrong for {:?}",
                    kind,
                    other
                );
            }
            assert!(!state.no_panel_buttons_pressed());
        }
        let empty = ButtonState::from_mask(0);
        assert!(empty.no_panel_buttons_pressed());
        assert_eq!(empty, ButtonState::default());
    }

    #[test]
    fn unknown_bits_are_preserved_but_do_not_light_panel_buttons() {
        let unknown = 1u64 << 63;
        let state = ButtonState::from_mask(IN_FORWARD | unknown);
        assert_eq!(state.raw_mask, IN_FORWARD | unknown);
        assert!(state.forward);
        assert!(!state.no_panel_buttons_pressed());
        assert!(ButtonState::from_mask(unknown).no_panel_buttons_pressed());
    }

    #[test]
    fn fifty_tick_masks_match_raw_bits_one_by_one() {
        // Deterministic 50-tick mask stream mixing all panel bits and unknown bits.
        let mut lcg = 0x1234_5678_9abc_def0u64;
        let mut masks = Vec::with_capacity(50);
        for _ in 0..50 {
            lcg = lcg
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let mut mask = 0u64;
            for (i, kind) in ButtonKind::ALL.iter().enumerate() {
                if (lcg >> (i % 60)) & 1 == 1 {
                    mask |= kind.bit();
                }
            }
            if lcg & (1u64 << 63) != 0 {
                mask |= 1u64 << 63;
            }
            masks.push(mask);
        }

        for (tick, mask) in masks.iter().enumerate() {
            let decoded = ButtonState::from_mask(*mask);
            assert_eq!(decoded.raw_mask, *mask, "tick {tick} raw mask mismatch");
            for kind in ButtonKind::ALL {
                assert_eq!(
                    decoded.pressed(kind),
                    (*mask & kind.bit()) != 0,
                    "tick {tick} button {kind:?} mismatch for mask {mask:#x}"
                );
            }
        }
        assert_eq!(masks.len(), 50);
    }
    #[test]
    fn mouse_trail_derives_recent_second_from_eye_samples() {
        let samples = vec![
            (0, ViewAngles::new(0.0, 0.0)),
            (32, ViewAngles::new(0.0, 90.0)),
            (63, ViewAngles::new(0.0, 180.0)),
            (64, ViewAngles::new(0.0, 270.0)),
        ];
        // At tick 64 with 64 Hz, window is [0, 64], so all adjacent pairs are included.
        let trail = build_mouse_trail(&samples, 64.0, 64.0, None);
        assert_eq!(trail.source, MouseTrailSource::ViewAnglesDerived);
        assert_eq!(trail.source_label, MOUSE_TRAIL_VIEW_LABEL);
        assert!(!trail.raw_available);
        assert_eq!(trail.window_start_tick, 0.0);
        assert_eq!(trail.window_end_tick, 64.0);
        assert_eq!(trail.points.len(), 3);
        assert!((trail.points[0].yaw_rate_deg_s.unwrap() - 180.0).abs() < 1e-3);
        assert!(trail.points[0].raw_dx_per_sec.is_none());
    }

    #[test]
    fn mouse_trail_filters_outside_window_and_handles_bad_rate() {
        let samples = vec![
            (1, ViewAngles::new(0.0, 0.0)),
            (2, ViewAngles::new(0.0, 10.0)),
            (50, ViewAngles::new(0.0, 20.0)),
        ];
        let trail = build_mouse_trail(&samples, 10.0, 50.0, None);
        // Window [40, 50] contains only tick 50, so no adjacent pair exists.
        assert!(trail.points.is_empty());
        let bad = build_mouse_trail(&samples, 0.0, 50.0, None);
        assert!(bad.points.is_empty());
        let nan = build_mouse_trail(&samples, 10.0, f64::NAN, None);
        assert!(nan.points.is_empty());
    }

    #[test]
    fn mouse_trail_uses_raw_usercmd_when_available_and_labels_source() {
        let samples = vec![
            (100, ViewAngles::new(0.0, 0.0)),
            (101, ViewAngles::new(0.0, 1.0)),
        ];
        let raw = vec![
            UserCmdMouseFrame {
                tick: 100,
                mouse_dx: 5,
                mouse_dy: -2,
                view_angles: Some(ViewAngles::new(0.0, 0.0)),
            },
            UserCmdMouseFrame {
                tick: 101,
                mouse_dx: 9,
                mouse_dy: -4,
                view_angles: Some(ViewAngles::new(0.0, 2.0)),
            },
        ];
        let trail = build_mouse_trail(&samples, 64.0, 101.0, Some(&raw));
        assert_eq!(trail.source, MouseTrailSource::UserCmdRaw);
        assert_eq!(trail.source_label, MOUSE_TRAIL_RAW_LABEL);
        assert!(trail.raw_available);
        assert_eq!(trail.points.len(), 1);
        let p = &trail.points[0];
        assert!((p.pitch_rate_deg_s.unwrap() - 0.0).abs() < 1e-4);
        assert!((p.yaw_rate_deg_s.unwrap() - 128.0).abs() < 1e-3);
        assert!((p.raw_dx_per_sec.unwrap() - 576.0).abs() < 1e-3);
        assert!((p.raw_dy_per_sec.unwrap() + 256.0).abs() < 1e-3);
    }

    #[test]
    fn mouse_trail_raw_counts_only_never_fabricates_degrees() {
        let raw = vec![
            UserCmdMouseFrame {
                tick: 10,
                mouse_dx: 1,
                mouse_dy: 2,
                view_angles: None,
            },
            UserCmdMouseFrame {
                tick: 11,
                mouse_dx: 3,
                mouse_dy: 4,
                view_angles: None,
            },
        ];
        let trail = build_mouse_trail(&[], 32.0, 11.0, Some(&raw));
        assert_eq!(trail.source, MouseTrailSource::UserCmdRaw);
        assert_eq!(trail.source_label, MOUSE_TRAIL_COUNTS_LABEL);
        let p = &trail.points[0];
        assert!(p.pitch_rate_deg_s.is_none());
        assert!(p.yaw_rate_deg_s.is_none());
        assert!((p.raw_dx_per_sec.unwrap() - 96.0).abs() < 1e-3);
        assert!((p.raw_dy_per_sec.unwrap() - 128.0).abs() < 1e-3);
    }

    #[test]
    fn mouse_trail_single_raw_frame_falls_back_to_eye() {
        let samples = vec![
            (10, ViewAngles::new(0.0, 0.0)),
            (11, ViewAngles::new(0.0, 1.0)),
        ];
        let raw = vec![UserCmdMouseFrame {
            tick: 11,
            mouse_dx: 100,
            mouse_dy: 100,
            view_angles: None,
        }];
        let trail = build_mouse_trail(&samples, 32.0, 11.0, Some(&raw));
        assert_eq!(trail.source, MouseTrailSource::ViewAnglesDerived);
        assert!(!trail.raw_available);
        assert_eq!(trail.points.len(), 1);
        assert!(trail.points[0].raw_dx_per_sec.is_none());
    }
    fn sample_table() -> WeaponSpeedTable {
        WeaponSpeedTable::from_specs(
            vec![
                WeaponSpeedSpec {
                    name: "weapon_ak47".into(),
                    max_speed: [215.0, 215.0],
                    inaccuracy_move: Some([0.1, 0.2]),
                    base: Some("weapon_rifle".into()),
                },
                WeaponSpeedSpec {
                    name: "m4a1_silencer".into(),
                    max_speed: [215.0, 180.0],
                    inaccuracy_move: None,
                    base: None,
                },
                WeaponSpeedSpec {
                    name: "bad_weapon".into(),
                    max_speed: [0.0, f32::NAN],
                    inaccuracy_move: None,
                    base: None,
                },
            ],
            "synthetic test source",
        )
    }

    #[test]
    fn weapon_speed_table_accurate_limit_scoped_and_invalid() {
        let table = sample_table();
        assert_eq!(table.len(), 3);
        assert_eq!(table.source(), "synthetic test source");
        assert!((table.accurate_limit("ak47", false).unwrap() - 73.1).abs() < 1e-4);
        assert!((table.accurate_limit("weapon_AK47", true).unwrap() - 73.1).abs() < 1e-4);
        assert!((table.accurate_limit("m4a1_silencer", false).unwrap() - 73.1).abs() < 1e-4);
        assert!((table.accurate_limit("m4a1_silencer", true).unwrap() - 61.2).abs() < 1e-4);
        assert!(table.accurate_limit("bad_weapon", false).is_none());
        assert!(table.accurate_limit("unknown_weapon", false).is_none());
        assert!(table.resolve("weapon_ak47").is_some());
        assert!(table.resolve("AK47").is_some());
    }

    #[test]
    fn speed_snapshot_uses_horizontal_speed_and_band_threshold() {
        let table = sample_table();
        let safe = build_speed_snapshot([30.0, 40.0, 999.0], Some("ak47"), false, &table);
        assert!((safe.horizontal_speed - 50.0).abs() < 1e-4);
        assert_eq!(safe.band, SpeedBand::Safe);
        assert!((safe.max_speed.unwrap() - 215.0).abs() < 1e-4);
        assert!((safe.accurate_limit.unwrap() - 73.1).abs() < 1e-4);

        let over = build_speed_snapshot([100.0, 0.0, 0.0], Some("ak47"), false, &table);
        assert_eq!(over.band, SpeedBand::OverLimit);
        assert!(over.horizontal_speed > over.accurate_limit.unwrap());

        let unknown = build_speed_snapshot([100.0, 0.0, 0.0], Some("unknown"), false, &table);
        assert_eq!(unknown.band, SpeedBand::Unknown);
        assert!(unknown.accurate_limit.is_none());

        let scoped = build_speed_snapshot([60.0, 0.0, 0.0], Some("m4a1_silencer"), true, &table);
        assert!((scoped.max_speed.unwrap() - 180.0).abs() < 1e-4);
        assert!((scoped.accurate_limit.unwrap() - 61.2).abs() < 1e-4);
    }

    #[test]
    fn shot_marker_marks_over_limit_and_unknown() {
        let table = sample_table();
        let over = build_shot_speed_marker(100, [100.0, 0.0, 0.0], Some("ak47"), false, &table);
        assert_eq!(over.tick, 100);
        assert_eq!(over.over_limit, Some(true));
        let safe = build_shot_speed_marker(101, [10.0, 0.0, 0.0], Some("ak47"), false, &table);
        assert_eq!(safe.over_limit, Some(false));
        let unknown =
            build_shot_speed_marker(102, [10.0, 0.0, 0.0], Some("unknown"), false, &table);
        assert_eq!(unknown.over_limit, None);
        assert!(unknown.limit.is_none());
    }

    #[test]
    fn ad_strip_windows_two_seconds_and_preserves_zero_mask_semantics() {
        let buttons = vec![
            (0, IN_MOVELEFT),
            (1, IN_MOVELEFT),
            (2, 0),
            (3, IN_MOVERIGHT),
            (4, IN_MOVERIGHT | IN_ATTACK),
            (5, 0),
            (100, IN_MOVELEFT),
            (101, IN_MOVELEFT),
            (102, 0),
            (103, IN_MOVERIGHT),
            (104, IN_MOVERIGHT),
            (105, 0),
            (106, IN_MOVELEFT | IN_MOVERIGHT),
        ];
        let shots = vec![
            ShotSpeedMarker {
                tick: 104,
                speed: 50.0,
                limit: Some(73.1),
                over_limit: Some(false),
                weapon: Some("ak47".into()),
                scoped: false,
            },
            ShotSpeedMarker {
                tick: 10,
                speed: 10.0,
                limit: None,
                over_limit: None,
                weapon: None,
                scoped: false,
            },
        ];
        let strip = build_ad_strip(&buttons, 64.0, 106, &shots);
        assert_eq!(strip.window_start_tick, 106 - 128);
        assert_eq!(strip.window_end_tick, 106);
        assert!(!strip.buttons_all_zero);
        assert_eq!(
            strip.a_segments,
            vec![
                TickInterval {
                    start_tick: 0,
                    end_tick: 1
                },
                TickInterval {
                    start_tick: 100,
                    end_tick: 101
                },
                TickInterval {
                    start_tick: 106,
                    end_tick: 106
                },
            ]
        );
        assert_eq!(
            strip.d_segments,
            vec![
                TickInterval {
                    start_tick: 3,
                    end_tick: 4
                },
                TickInterval {
                    start_tick: 103,
                    end_tick: 104
                },
                TickInterval {
                    start_tick: 106,
                    end_tick: 106
                },
            ]
        );
        assert_eq!(strip.shots.len(), 2);
        assert_eq!(strip.shots[0].tick, 10);
        assert_eq!(strip.shots[1].tick, 104);

        let zero = build_ad_strip(&[(0, 0), (1, 0)], 64.0, 1, &[]);
        assert!(zero.buttons_all_zero);
        assert!(zero.a_segments.is_empty());
        assert!(zero.d_segments.is_empty());
    }

    #[test]
    fn counter_strafe_candidate_detects_release_and_opposite_press_before_shot() {
        let buttons = vec![
            (10, IN_MOVELEFT),
            (11, IN_MOVELEFT),
            (12, 0),
            (13, IN_MOVERIGHT),
            (14, IN_MOVERIGHT),
            (15, 0),
        ];
        let shot = ShotSpeedMarker {
            tick: 15,
            speed: 20.0,
            limit: Some(73.1),
            over_limit: Some(false),
            weapon: Some("ak47".into()),
            scoped: false,
        };
        let candidates = detect_counter_strafe_candidates(&buttons, &[shot], 64.0);
        assert_eq!(candidates.len(), 1);
        let c = &candidates[0];
        assert_eq!(c.release_tick, Some(12));
        assert_eq!(c.opposite_press_tick, Some(13));
        assert_eq!(c.shot.tick, 15);
        assert!(!c.a_intervals.is_empty());
        assert!(!c.d_intervals.is_empty());
    }
}
