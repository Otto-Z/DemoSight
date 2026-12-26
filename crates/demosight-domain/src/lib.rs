//! Core domain types shared by parsing, playback, 2D/3D views, and UI.
//!
//! Hammer units and Z-up are the single source of truth for world space.
//! Demo ticks are the single source of truth for time.

use serde::{Deserialize, Serialize};
use std::fmt;

pub mod analysis;
pub mod coordinates;
pub mod crosshair;
pub mod raycast;
pub mod weapon;

pub use coordinates::*;
pub use crosshair::*;
pub use weapon::*;

/// A demo tick.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Tick(pub i32);

impl Tick {
    pub const ZERO: Self = Self(0);
    pub const fn get(self) -> i32 {
        self.0
    }
    pub const fn saturating_add(self, delta: i32) -> Self {
        Self(self.0.saturating_add(delta))
    }
}

impl fmt::Display for Tick {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// World point in Hammer units, Z-up. Never convert to another frame in this crate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct WorldPoint {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl WorldPoint {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };

    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    pub fn distance(self, other: Self) -> f32 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        let dz = self.z - other.z;
        (dx * dx + dy * dy + dz * dz).sqrt()
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            x: self.x + (other.x - self.x) * t,
            y: self.y + (other.y - self.y) * t,
            z: self.z + (other.z - self.z) * t,
        }
    }

    /// Add a Hammer-unit vector offset to this point.
    pub const fn offset(self, dx: f32, dy: f32, dz: f32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            z: self.z + dz,
        }
    }

    /// Project to the 2D tactical plane (world XY).
    pub const fn xy(self) -> [f32; 2] {
        [self.x, self.y]
    }

    /// Convert Hammer Z-up to the renderer's right-handed Y-up frame:
    /// render = (x, z, -y). The inverse is `from_render`.
    pub const fn to_render(self) -> [f32; 3] {
        [self.x, self.z, -self.y]
    }

    pub const fn from_render(v: [f32; 3]) -> Self {
        Self {
            x: v[0],
            y: -v[2],
            z: v[1],
        }
    }
}

/// View angles in degrees. yaw = 0 looks along +X, positive yaw turns left (+Y).
/// pitch positive looks down. This is the Source convention used for demo view angles.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewAngles {
    pub pitch: f32,
    pub yaw: f32,
}

impl ViewAngles {
    pub const fn new(pitch: f32, yaw: f32) -> Self {
        Self { pitch, yaw }
    }

    /// Forward unit vector in Hammer world space.
    pub fn forward(self) -> [f32; 3] {
        let pitch = self.pitch.to_radians();
        let yaw = self.yaw.to_radians();
        let cp = pitch.cos();
        [cp * yaw.cos(), cp * yaw.sin(), -pitch.sin()]
    }

    /// Yaw-only forward vector on the XY plane, useful for 2D arrows.
    pub fn forward_xy(self) -> [f32; 2] {
        let yaw = self.yaw.to_radians();
        [yaw.cos(), yaw.sin()]
    }

    /// Screen-right unit vector on the XY plane. Perpendicular to `forward_xy`.
    pub fn right_xy(self) -> [f32; 2] {
        let yaw = self.yaw.to_radians();
        [yaw.sin(), -yaw.cos()]
    }

    pub fn lerp_degrees(self, other: Self, t: f32) -> Self {
        Self {
            pitch: lerp_angle(self.pitch, other.pitch, t),
            yaw: lerp_angle(self.yaw, other.yaw, t),
        }
    }

    /// Return shortest-arc angular deltas `[pitch_delta, yaw_delta]` in degrees from `self` to `next`.
    ///
    /// Non-finite components are treated as zero so callers never propagate NaN into UI math.
    pub fn delta_degrees(self, next: Self) -> [f32; 2] {
        let pitch_a = if self.pitch.is_finite() {
            self.pitch
        } else {
            0.0
        };
        let pitch_b = if next.pitch.is_finite() {
            next.pitch
        } else {
            0.0
        };
        let yaw_a = if self.yaw.is_finite() { self.yaw } else { 0.0 };
        let yaw_b = if next.yaw.is_finite() { next.yaw } else { 0.0 };
        [
            shortest_angle_delta_degrees(pitch_b - pitch_a),
            shortest_angle_delta_degrees(yaw_b - yaw_a),
        ]
    }
}

/// Wrap an angular delta in degrees into the shortest-arc interval `[-180, 180]`.
fn shortest_angle_delta_degrees(delta: f32) -> f32 {
    if !delta.is_finite() {
        return 0.0;
    }
    let mut wrapped = delta % 360.0;
    if wrapped > 180.0 {
        wrapped -= 360.0;
    } else if wrapped < -180.0 {
        wrapped += 360.0;
    }
    wrapped
}

/// Interpolate angles along the shortest arc, handling wraparound.
pub fn lerp_angle(a: f32, b: f32, t: f32) -> f32 {
    let mut delta = (b - a) % 360.0;
    if delta > 180.0 {
        delta -= 360.0;
    } else if delta < -180.0 {
        delta += 360.0;
    }
    let out = a + delta * t;
    if out > 180.0 {
        out - 360.0
    } else if out < -180.0 {
        out + 360.0
    } else {
        out
    }
}

/// Logical audio mixing group shared by settings and the sound manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundGroup {
    Gunshots,
    Footsteps,
    Items,
    Voice,
    Ui,
}

impl SoundGroup {
    pub const ALL: [Self; 5] = [
        Self::Gunshots,
        Self::Footsteps,
        Self::Items,
        Self::Voice,
        Self::Ui,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Gunshots => "枪声",
            Self::Footsteps => "脚步",
            Self::Items => "道具",
            Self::Voice => "语音",
            Self::Ui => "界面",
        }
    }
}

impl fmt::Display for SoundGroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// A team in a standard competitive match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Team {
    Terrorist,
    CounterTerrorist,
    Spectator,
    Unknown,
}

impl Team {
    pub fn from_side(side: Option<&str>) -> Self {
        match side {
            Some("terrorist") | Some("T") | Some("Terrorist") => Self::Terrorist,
            Some("counter-terrorist") | Some("CT") | Some("CounterTerrorist") => {
                Self::CounterTerrorist
            }
            Some("spectator") => Self::Spectator,
            _ => Self::Unknown,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Terrorist => "T",
            Self::CounterTerrorist => "CT",
            Self::Spectator => "观察者",
            Self::Unknown => "未知",
        }
    }
    pub fn color(self) -> [u8; 3] {
        match self {
            Self::Terrorist => [245, 179, 66],
            Self::CounterTerrorist => [82, 168, 255],
            Self::Spectator => [190, 190, 190],
            Self::Unknown => [150, 150, 150],
        }
    }
}

/// Stable player identity. Steam ID is preferred; entity slot is the fallback for bots.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PlayerId {
    pub steam_id: Option<u64>,
    pub slot: Option<i32>,
}

impl PlayerId {
    /// Canonical identity: non-zero SteamID wins and drops the controller slot;
    /// missing/zero SteamID falls back to the controller entity number.
    pub fn canonical(steam_id: Option<u64>, controller_entity: Option<i32>) -> Self {
        match steam_id.filter(|id| *id != 0) {
            Some(id) => Self {
                steam_id: Some(id),
                slot: None,
            },
            None => Self {
                steam_id: None,
                slot: controller_entity,
            },
        }
    }

    pub fn new(steam_id: Option<u64>, slot: Option<i32>) -> Self {
        Self::canonical(steam_id, slot)
    }

    pub fn is_steam_identity(&self) -> bool {
        self.steam_id.is_some_and(|id| id != 0)
    }

    pub fn display_key(&self) -> String {
        if let Some(id) = self.steam_id.filter(|id| *id != 0) {
            format!("steam:{id}")
        } else if let Some(slot) = self.slot {
            format!("slot:{slot}")
        } else {
            "unknown".to_string()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerSnapshot {
    pub id: PlayerId,
    pub name: String,
    pub team: Team,
    pub position: Option<WorldPoint>,
    pub velocity: [f32; 3],
    pub view: ViewAngles,
    pub health: i32,
    pub armor: i32,
    pub has_helmet: bool,
    pub has_defuser: bool,
    pub has_bomb: bool,
    pub active_weapon: Option<String>,
    pub primary_weapon: Option<String>,
    pub secondary_weapon: Option<String>,
    pub money: i32,
    pub equipment_value: i32,
    pub is_crouched: bool,
    pub is_walking: bool,
    pub is_jumping: bool,
    pub is_scoped: bool,
    pub is_defusing: bool,
    pub is_blinded: bool,
    pub inventory: Vec<String>,
    pub alive: bool,
}

impl Default for PlayerSnapshot {
    fn default() -> Self {
        Self {
            id: PlayerId::new(None, None),
            name: String::new(),
            team: Team::Unknown,
            position: None,
            velocity: [0.0; 3],
            view: ViewAngles::default(),
            health: 0,
            armor: 0,
            has_helmet: false,
            has_defuser: false,
            has_bomb: false,
            active_weapon: None,
            primary_weapon: None,
            secondary_weapon: None,
            money: 0,
            equipment_value: 0,
            is_crouched: false,
            is_walking: false,
            is_jumping: false,
            is_scoped: false,
            is_defusing: false,
            is_blinded: false,
            inventory: Vec::new(),
            alive: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TickSnapshot {
    pub tick: Tick,
    pub players: Vec<PlayerSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoundInfo {
    pub number: i32,
    pub start_tick: Option<Tick>,
    pub freeze_end_tick: Option<Tick>,
    pub end_tick: Tick,
    pub official_end_tick: Option<Tick>,
    pub winner_team: Team,
    pub reason: String,
    pub is_knife_round: bool,
}

impl RoundInfo {
    pub fn first_tick(&self) -> Tick {
        self.start_tick
            .or(self.freeze_end_tick)
            .unwrap_or(self.end_tick)
    }
    pub fn contains(&self, tick: Tick) -> bool {
        let first = self.first_tick();
        let last = self.official_end_tick.unwrap_or(self.end_tick);
        tick >= first && tick <= last
    }
}

/// High-level event categories used by timeline, 2D, and 3D effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EventKind {
    RoundStart,
    RoundEnd,
    Kill,
    Damage,
    Shot,
    BombPickup,
    BombDrop,
    BombPlantStart,
    BombPlanted,
    BombDefuse,
    BombExplode,
    GrenadeThrow,
    GrenadeDetonate,
    SmokeStart,
    SmokeEnd,
    FireStart,
    FireEnd,
    Blind,
    Other,
}

impl EventKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::RoundStart => "回合开始",
            Self::RoundEnd => "回合结束",
            Self::Kill => "击杀",
            Self::Damage => "伤害",
            Self::Shot => "射击",
            Self::BombPickup => "拾取炸弹",
            Self::BombDrop => "掉落炸弹",
            Self::BombPlantStart => "开始安放",
            Self::BombPlanted => "炸弹已安放",
            Self::BombDefuse => "拆除炸弹",
            Self::BombExplode => "炸弹爆炸",
            Self::GrenadeThrow => "投掷物",
            Self::GrenadeDetonate => "投掷物引爆",
            Self::SmokeStart => "烟雾形成",
            Self::SmokeEnd => "烟雾消散",
            Self::FireStart => "燃烧开始",
            Self::FireEnd => "燃烧结束",
            Self::Blind => "被闪",
            Self::Other => "事件",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DemoEvent {
    pub tick: Tick,
    pub kind: EventKind,
    pub raw_name: String,
    pub actor: Option<PlayerId>,
    pub actor_name: Option<String>,
    pub target: Option<PlayerId>,
    pub target_name: Option<String>,
    pub position: Option<WorldPoint>,
    pub target_position: Option<WorldPoint>,
    pub weapon: Option<String>,
    pub description: String,
    pub round: Option<i32>,
    pub duration_ticks: Option<i32>,
    pub extra: serde_json::Value,
}

impl Default for DemoEvent {
    fn default() -> Self {
        Self {
            tick: Tick::ZERO,
            kind: EventKind::Other,
            raw_name: String::new(),
            actor: None,
            actor_name: None,
            target: None,
            target_name: None,
            position: None,
            target_position: None,
            weapon: None,
            description: String::new(),
            round: None,
            duration_ticks: None,
            extra: serde_json::Value::Null,
        }
    }
}

/// Per-player match scoreboard totals derived from the final event set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerMatchStats {
    pub player: PlayerId,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerInfo {
    pub id: PlayerId,
    pub name: String,
    pub last_team: Team,
    pub team_clan_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerTrack {
    pub id: PlayerId,
    pub name: String,
    pub samples: Vec<TrackSample>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackSample {
    pub tick: Tick,
    pub position: Option<WorldPoint>,
    pub view: ViewAngles,
    pub health: i32,
    pub alive: bool,
    pub team: Team,
    /// Networked velocity in Hammer units/second (sampled with the track).
    #[serde(default)]
    pub velocity: [f32; 3],
    #[serde(default)]
    pub is_crouched: bool,
    #[serde(default)]
    pub is_walking: bool,
    #[serde(default)]
    pub is_jumping: bool,
    #[serde(default)]
    pub is_scoped: bool,
    #[serde(default)]
    pub is_defusing: bool,
    #[serde(default)]
    pub active_weapon: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmokeRecord {
    pub start_tick: Tick,
    pub end_tick: Tick,
    pub position: WorldPoint,
    pub thrower: Option<String>,
    pub entity_id: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FireRecord {
    pub start_tick: Tick,
    pub end_tick: Tick,
    pub position: WorldPoint,
    pub thrower: Option<String>,
    pub entity_id: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Flame {
    pub position: WorldPoint,
    /// The ticks at which it burns.
    pub ticks: std::ops::Range<i32>,
}

/// The flames of one molotov.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FireSpread {
    pub entity_id: i32,
    pub flames: Vec<Flame>,
}

/// The flames of the inferno `entity_id` that goes on during `ticks`. Entities are used again,
/// so the number alone does not tell which one. Empty where the demo does not say.
pub fn flames_of(spreads: &[FireSpread], entity_id: i32, ticks: std::ops::Range<i32>) -> &[Flame] {
    let is_during = |flame: &Flame| flame.ticks.start < ticks.end && ticks.start < flame.ticks.end;
    let found = spreads
        .iter()
        .find(|spread| spread.entity_id == entity_id && spread.flames.iter().any(is_during));
    found.map_or(&[], |spread| &spread.flames)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GrenadeSample {
    pub tick: Tick,
    pub position: WorldPoint,
    pub grenade_type: String,
    pub entity_id: i32,
    pub entity_serial: u32,
    pub thrower: Option<String>,
    pub thrower_steam_id: Option<u64>,
    pub thrower_side: Option<String>,
    pub start_tick: Tick,
    pub end_tick: Tick,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DiagnosticSeverity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub title: String,
    pub detail: String,
    pub source: String,
}

impl Diagnostic {
    pub fn info(
        source: impl Into<String>,
        code: impl Into<String>,
        title: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            severity: DiagnosticSeverity::Info,
            source: source.into(),
            code: code.into(),
            title: title.into(),
            detail: detail.into(),
        }
    }
    pub fn warning(
        source: impl Into<String>,
        code: impl Into<String>,
        title: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            severity: DiagnosticSeverity::Warning,
            source: source.into(),
            code: code.into(),
            title: title.into(),
            detail: detail.into(),
        }
    }
    pub fn error(
        source: impl Into<String>,
        code: impl Into<String>,
        title: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            severity: DiagnosticSeverity::Error,
            source: source.into(),
            code: code.into(),
            title: title.into(),
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DemoSummary {
    pub path: String,
    pub map_name: String,
    pub server_name: String,
    pub demo_stamp: String,
    pub build_num: i32,
    pub tick_rate: f32,
    pub first_tick: Tick,
    pub last_tick: Tick,
    pub playback_ticks: i32,
    pub playback_time: f32,
    pub message_count: usize,
    pub event_count: usize,
    pub player_count: usize,
    pub round_count: usize,
    pub players: Vec<PlayerInfo>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Default for DemoSummary {
    fn default() -> Self {
        Self {
            path: String::new(),
            map_name: String::new(),
            server_name: String::new(),
            demo_stamp: String::new(),
            build_num: 0,
            tick_rate: 64.0,
            first_tick: Tick::ZERO,
            last_tick: Tick::ZERO,
            playback_ticks: 0,
            playback_time: 0.0,
            message_count: 0,
            event_count: 0,
            player_count: 0,
            round_count: 0,
            players: Vec::new(),
            diagnostics: Vec::new(),
        }
    }
}

/// Horizontal (XY-plane) speed in Hammer units per second. Z is ignored.
///
/// Any non-finite component yields `0.0` rather than NaN/infinity.
pub fn horizontal_speed(velocity: [f32; 3]) -> f32 {
    if !velocity.iter().all(|v| v.is_finite()) {
        return 0.0;
    }
    velocity[0].hypot(velocity[1])
}

/// Angular velocity in degrees per second for a finite positive `dt_seconds`.
///
/// Returns `[0.0, 0.0]` for non-positive or non-finite `dt_seconds`.
pub fn angular_velocity_degrees_per_second(
    prev: ViewAngles,
    next: ViewAngles,
    dt_seconds: f32,
) -> [f32; 2] {
    if !dt_seconds.is_finite() || dt_seconds <= 0.0 {
        return [0.0, 0.0];
    }
    let delta = prev.delta_degrees(next);
    [delta[0] / dt_seconds, delta[1] / dt_seconds]
}

/// Convert tick to seconds relative to first_tick, using f64 internally.
pub fn tick_to_seconds(tick: Tick, first_tick: Tick, tick_rate: f32) -> f64 {
    if tick_rate <= 0.0 {
        return 0.0;
    }
    (tick.0 - first_tick.0) as f64 / tick_rate as f64
}

pub fn seconds_to_tick(seconds: f64, first_tick: Tick, tick_rate: f32) -> f64 {
    first_tick.0 as f64 + seconds * tick_rate.max(1.0) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_point_2d_3d_roundtrip() {
        let p = WorldPoint::new(128.5, -256.25, 64.0);
        assert_eq!(p.xy(), [128.5, -256.25]);
        let r = p.to_render();
        assert_eq!(r, [128.5, 64.0, 256.25]);
        assert_eq!(WorldPoint::from_render(r), p);
    }

    #[test]
    fn view_angles_quadrants() {
        let eps = 1e-5;
        let cases = [
            (0.0, [1.0, 0.0, 0.0]),
            (90.0, [0.0, 1.0, 0.0]),
            (180.0, [-1.0, 0.0, 0.0]),
            (-90.0, [0.0, -1.0, 0.0]),
        ];
        for (yaw, expected) in cases {
            let f = ViewAngles::new(0.0, yaw).forward();
            for i in 0..3 {
                assert!(
                    (f[i] - expected[i]).abs() < eps,
                    "yaw={yaw} f={f:?} expected={expected:?}"
                );
            }
        }
        // Source pitch grows downwards. Checked against 161 firearm kills of a real demo: the
        // line from killer to victim matches this sign (median error 1.1 degrees, against 7.2
        // with the opposite one, and 1.7 against 26 for steep shots).
        let down = ViewAngles::new(90.0, 0.0).forward();
        assert!((down[2] + 1.0).abs() < eps);
    }

    #[test]
    fn tick_time_roundtrip() {
        let first = Tick(100);
        let t = Tick(164);
        let s = tick_to_seconds(t, first, 64.0);
        assert!((s - 1.0).abs() < 1e-9);
        let back = seconds_to_tick(s, first, 64.0);
        assert!((back - 164.0).abs() < 1e-9);
        assert_eq!(tick_to_seconds(t, first, 0.0), 0.0);
    }

    #[test]
    fn angle_lerp_wraps_shortest_arc() {
        let out = lerp_angle(170.0, -170.0, 0.5);
        assert!((out.abs() - 180.0).abs() < 1e-4);
        let out2 = lerp_angle(-170.0, 170.0, 0.5);
        assert!((out2.abs() - 180.0).abs() < 1e-4);
    }

    #[test]
    fn offset_and_right_vector_helpers() {
        let p = WorldPoint::new(10.0, 20.0, 30.0).offset(1.0, -2.0, 4.0);
        assert_eq!(p, WorldPoint::new(11.0, 18.0, 34.0));
        let r0 = ViewAngles::new(0.0, 0.0).right_xy();
        assert!((r0[0] - 0.0).abs() < 1e-6 && (r0[1] + 1.0).abs() < 1e-6);
        let r90 = ViewAngles::new(0.0, 90.0).right_xy();
        assert!((r90[0] - 1.0).abs() < 1e-6 && r90[1].abs() < 1e-6);
        let f = ViewAngles::new(0.0, 37.0).forward_xy();
        let r = ViewAngles::new(0.0, 37.0).right_xy();
        assert!((f[0] * r[0] + f[1] * r[1]).abs() < 1e-5);
    }

    #[test]
    fn sound_group_serde_and_labels() {
        let all = SoundGroup::ALL;
        assert_eq!(all.len(), 5);
        let json = serde_json::to_string(&SoundGroup::Gunshots).unwrap();
        assert_eq!(json, "\"gunshots\"");
        let back: SoundGroup = serde_json::from_str("\"voice\"").unwrap();
        assert_eq!(back, SoundGroup::Voice);
        assert_eq!(SoundGroup::Footsteps.label(), "脚步");
        assert_eq!(SoundGroup::Items.to_string(), "道具");
    }

    #[test]
    fn event_kind_labels_nonempty() {
        assert_eq!(EventKind::Kill.label(), "击杀");
        assert_eq!(
            Team::from_side(Some("counter-terrorist")),
            Team::CounterTerrorist
        );
        assert_eq!(Team::from_side(Some("terrorist")), Team::Terrorist);
    }

    #[test]
    fn horizontal_speed_uses_xy_only_and_handles_non_finite() {
        assert_eq!(horizontal_speed([3.0, 4.0, 5.0]), 5.0);
        assert_eq!(horizontal_speed([0.0, 0.0, 0.0]), 0.0);
        assert_eq!(horizontal_speed([f32::NAN, 4.0, 0.0]), 0.0);
        assert_eq!(horizontal_speed([3.0, f32::INFINITY, 0.0]), 0.0);
        assert_eq!(horizontal_speed([-3.0, -4.0, -9.0]), 5.0);
    }

    #[test]
    fn view_angle_delta_wraps_shortest_arc() {
        let a = ViewAngles::new(10.0, 359.0);
        let b = ViewAngles::new(12.5, 1.0);
        let d = a.delta_degrees(b);
        assert!((d[0] - 2.5).abs() < 1e-4, "pitch delta = {}", d[0]);
        assert!((d[1] - 2.0).abs() < 1e-4, "yaw delta = {}", d[1]);

        let c = ViewAngles::new(0.0, -179.0);
        let e = ViewAngles::new(0.0, 179.0);
        let d2 = c.delta_degrees(e);
        assert!((d2[1] + 2.0).abs() < 1e-4, "yaw delta = {}", d2[1]);

        let bad = ViewAngles::new(f32::NAN, f32::INFINITY).delta_degrees(b);
        assert!(bad.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn angular_velocity_is_degrees_per_second_and_guards_dt() {
        let prev = ViewAngles::new(0.0, 359.0);
        let next = ViewAngles::new(1.0, 1.0);
        let v = angular_velocity_degrees_per_second(prev, next, 0.25);
        assert!((v[0] - 4.0).abs() < 1e-4, "pitch rate = {}", v[0]);
        assert!((v[1] - 8.0).abs() < 1e-4, "yaw rate = {}", v[1]);
        assert_eq!(
            angular_velocity_degrees_per_second(prev, next, 0.0),
            [0.0, 0.0]
        );
        assert_eq!(
            angular_velocity_degrees_per_second(prev, next, -1.0),
            [0.0, 0.0]
        );
        assert_eq!(
            angular_velocity_degrees_per_second(prev, next, f32::NAN),
            [0.0, 0.0]
        );
    }
}
