use demosight_domain::raycast::Bvh;

pub const HEAD_ANCHOR_FRACTION: f32 = 0.94;
pub const CHEST_ANCHOR_FRACTION: f32 = 0.72;
pub const EYE_HEIGHT_FALLBACK: f32 = 64.0;

#[derive(Debug, Clone, PartialEq)]
pub struct AnalysisConfig {
    pub idle_window_seconds: f32,
    pub spray_burst_gap_ticks: i32,
    pub smoke_radius_hammer_units: f32,
    pub head_anchor_fraction: f32,
    pub chest_anchor_fraction: f32,
    pub eye_height_fallback: f32,
    pub crosshair_advantage_edge_degrees: f32,
    pub movement_grid_hammer_units: f32,
    pub trade_window_seconds: f32,
    pub accurate_speed_fraction: f32,
    pub max_spray_points: usize,
    pub max_movement_samples: usize,
    pub max_ray_distance: f32,
}

impl Default for AnalysisConfig {
    fn default() -> Self {
        Self {
            idle_window_seconds: 3.0,
            spray_burst_gap_ticks: 16,
            smoke_radius_hammer_units: 140.0,
            head_anchor_fraction: HEAD_ANCHOR_FRACTION,
            chest_anchor_fraction: CHEST_ANCHOR_FRACTION,
            eye_height_fallback: EYE_HEIGHT_FALLBACK,
            crosshair_advantage_edge_degrees: 5.0,
            movement_grid_hammer_units: 256.0,
            trade_window_seconds: 5.25,
            accurate_speed_fraction: 0.34,
            max_spray_points: 65_536,
            max_movement_samples: 200_000,
            max_ray_distance: 16_384.0,
        }
    }
}

pub trait WeaponLimitProvider: Send + Sync {
    /// Maximum accurate speed (Hammer units/second) for `weapon`, scoped state known.
    fn lookup(&self, weapon: &str, scoped: bool) -> Option<f32>;
    fn source_label(&self) -> &str;
    fn fingerprint(&self) -> [u8; 32];
}

#[derive(Debug, Clone, Default)]
pub struct UnknownWeaponLimits;

impl WeaponLimitProvider for UnknownWeaponLimits {
    fn lookup(&self, _weapon: &str, _scoped: bool) -> Option<f32> {
        None
    }
    fn source_label(&self) -> &str {
        "unknown"
    }
    fn fingerprint(&self) -> [u8; 32] {
        [0u8; 32]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SprayReference {
    pub name: String,
    pub source: String,
    pub version: String,
    pub weapon: String,
    /// Per-shot offsets in Hammer units: `[right, up]`, first shot `[0, 0]`.
    pub points: Vec<[f32; 2]>,
}

impl SprayReference {
    pub fn fingerprint(&self) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        h.update(b"spray-reference-v1");
        h.update(self.name.as_bytes());
        h.update(self.source.as_bytes());
        h.update(self.version.as_bytes());
        h.update(self.weapon.as_bytes());
        for p in &self.points {
            h.update(&p[0].to_bits().to_le_bytes());
            h.update(&p[1].to_bits().to_le_bytes());
        }
        *h.finalize().as_bytes()
    }
}

/// Deterministic fingerprint for an optional collision mesh.
pub fn collision_digest(collision: Option<&Bvh>) -> [u8; 32] {
    match collision {
        Some(bvh) => bvh.digest(),
        None => [0u8; 32],
    }
}
