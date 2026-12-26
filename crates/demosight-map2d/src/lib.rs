//! 2D tactical map projection, floor bands, and render layers.

use demosight_domain::*;

/// World XY bounding box for the map. Defaults cover typical CS2 map extents.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapBounds {
    pub min_x: f32,
    pub max_x: f32,
    pub min_y: f32,
    pub max_y: f32,
}
impl Default for MapBounds {
    fn default() -> Self {
        Self {
            min_x: -3000.0,
            max_x: 3000.0,
            min_y: -3000.0,
            max_y: 3000.0,
        }
    }
}
impl MapBounds {
    pub fn from_points(points: impl IntoIterator<Item = WorldPoint>) -> Self {
        let mut b = Self {
            min_x: f32::INFINITY,
            max_x: f32::NEG_INFINITY,
            min_y: f32::INFINITY,
            max_y: f32::NEG_INFINITY,
        };
        let mut any = false;
        for p in points {
            any = true;
            b.min_x = b.min_x.min(p.x);
            b.max_x = b.max_x.max(p.x);
            b.min_y = b.min_y.min(p.y);
            b.max_y = b.max_y.max(p.y);
        }
        if !any {
            return Self::default();
        }
        let pad = 128.0;
        Self {
            min_x: b.min_x - pad,
            max_x: b.max_x + pad,
            min_y: b.min_y - pad,
            max_y: b.max_y + pad,
        }
    }
    pub fn width(&self) -> f32 {
        (self.max_x - self.min_x).max(1.0)
    }
    pub fn height(&self) -> f32 {
        (self.max_y - self.min_y).max(1.0)
    }
    pub fn center(&self) -> WorldPoint {
        WorldPoint::new(
            (self.min_x + self.max_x) * 0.5,
            (self.min_y + self.max_y) * 0.5,
            0.0,
        )
    }
}

/// Screen projection: fit world XY bounds into a canvas with pan/zoom. World +Y is screen-up
/// (screen y decreases), so yaw 0 (+X) points right and yaw +90 (+Y) points up. No mirroring.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapProjection {
    pub bounds: MapBounds,
    pub canvas_w: f32,
    pub canvas_h: f32,
    pub zoom: f32,
    pub pan: [f32; 2],
    pub rotation_deg: f32,
}
impl MapProjection {
    pub fn new(bounds: MapBounds, canvas_w: f32, canvas_h: f32) -> Self {
        Self {
            bounds,
            canvas_w: canvas_w.max(1.0),
            canvas_h: canvas_h.max(1.0),
            zoom: 1.0,
            pan: [0.0, 0.0],
            rotation_deg: 0.0,
        }
    }
    pub fn base_scale(&self) -> f32 {
        let margin = 24.0;
        ((self.canvas_w - margin * 2.0) / self.bounds.width())
            .min((self.canvas_h - margin * 2.0) / self.bounds.height())
            .max(0.0001)
    }
    pub fn scale(&self) -> f32 {
        self.base_scale() * self.zoom
    }
    pub fn world_to_map(&self, p: WorldPoint) -> [f32; 2] {
        let s = self.scale();
        let cx = (self.bounds.min_x + self.bounds.max_x) * 0.5;
        let cy = (self.bounds.min_y + self.bounds.max_y) * 0.5;
        let mut x = (p.x - cx) * s;
        let mut y = -(p.y - cy) * s;
        if self.rotation_deg.abs() > 1e-6 {
            let a = (-self.rotation_deg).to_radians();
            let (sn, cs) = a.sin_cos();
            let rx = x * cs - y * sn;
            let ry = x * sn + y * cs;
            x = rx;
            y = ry;
        }
        [
            self.canvas_w * 0.5 + x + self.pan[0],
            self.canvas_h * 0.5 + y + self.pan[1],
        ]
    }
    pub fn map_to_world(&self, screen: [f32; 2], z: f32) -> WorldPoint {
        let s = self.scale();
        let cx = (self.bounds.min_x + self.bounds.max_x) * 0.5;
        let cy = (self.bounds.min_y + self.bounds.max_y) * 0.5;
        let mut x = (screen[0] - self.canvas_w * 0.5 - self.pan[0]) / s;
        let mut y = -(screen[1] - self.canvas_h * 0.5 - self.pan[1]) / s;
        if self.rotation_deg.abs() > 1e-6 {
            let a = (-self.rotation_deg).to_radians();
            let (sn, cs) = a.sin_cos();
            let rx = x * cs - y * sn;
            let ry = x * sn + y * cs;
            x = rx;
            y = ry;
        }
        WorldPoint::new(cx + x, cy + y, z)
    }
    pub fn screen_direction(&self, world_dir: [f32; 2]) -> [f32; 2] {
        let mut x = world_dir[0];
        let mut y = -world_dir[1];
        if self.rotation_deg.abs() > 1e-6 {
            let a = (-self.rotation_deg).to_radians();
            let (sn, cs) = a.sin_cos();
            let rx = x * cs - y * sn;
            let ry = x * sn + y * cs;
            x = rx;
            y = ry;
        }
        [x, y]
    }
    /// Configure bounds so a world square [pos_x - scale*1024, pos_x] x [pos_y, pos_y - scale*1024]
    /// maps onto a 1024px overview image. Used for official CS2 radar textures.
    pub fn set_official_radar(&mut self, pos_x: f32, pos_y: f32, scale: f32, image_size: f32) {
        let span = scale * image_size.max(1.0);
        self.bounds = MapBounds {
            min_x: pos_x,
            max_x: pos_x + span,
            min_y: pos_y - span,
            max_y: pos_y,
        };
        self.zoom = 1.0;
        self.pan = [0.0, 0.0];
    }
    pub fn fit_points(&mut self, points: impl IntoIterator<Item = WorldPoint>) {
        self.bounds = MapBounds::from_points(points);
        self.zoom = 1.0;
        self.pan = [0.0, 0.0];
    }
}

/// Height band grouping for multi-floor maps. A band is centered on `center_z` with half-thickness.
#[derive(Debug, Clone, PartialEq)]
pub struct FloorBand {
    pub index: usize,
    pub label: String,
    pub min_z: f32,
    pub max_z: f32,
    pub center_z: f32,
}
impl FloorBand {
    pub fn contains(&self, z: f32) -> bool {
        z >= self.min_z && z <= self.max_z
    }
}

/// Derive up to 4 floor bands from player positions by simple Z clustering. For a single-level
/// map returns one band. Centers are separated by at least `min_separation` Hammer units.
pub fn derive_floor_bands(points: &[WorldPoint], min_separation: f32) -> Vec<FloorBand> {
    if points.is_empty() {
        return vec![FloorBand {
            index: 0,
            label: "默认层".into(),
            min_z: f32::NEG_INFINITY,
            max_z: f32::INFINITY,
            center_z: 0.0,
        }];
    }
    let mut zs: Vec<f32> = points.iter().map(|p| p.z).collect();
    zs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut centers: Vec<f32> = Vec::new();
    for z in &zs {
        if centers
            .last()
            .is_none_or(|c| (z - *c).abs() >= min_separation)
        {
            centers.push(*z);
        }
    }
    if centers.len() > 4 {
        // Keep extreme low/high and two evenly spaced clusters in between by re-clustering sorted z.
        let lo = *zs.first().unwrap();
        let hi = *zs.last().unwrap();
        centers = vec![lo, lo + (hi - lo) / 3.0, lo + 2.0 * (hi - lo) / 3.0, hi];
    }
    let n = centers.len();
    if n == 1 {
        return vec![FloorBand {
            index: 0,
            label: "1 层".into(),
            min_z: f32::NEG_INFINITY,
            max_z: f32::INFINITY,
            center_z: centers[0],
        }];
    }
    let mut bands = Vec::new();
    for i in 0..n {
        let c = centers[i];
        let prev = if i == 0 {
            c - (centers[1] - c) * 0.5
        } else {
            (centers[i - 1] + c) * 0.5
        };
        let next = if i + 1 == n {
            c + (c - centers[i - 1]) * 0.5
        } else {
            (c + centers[i + 1]) * 0.5
        };
        bands.push(FloorBand {
            index: i,
            label: format!("{} 层", i + 1),
            min_z: prev,
            max_z: next,
            center_z: c,
        });
    }
    bands
}

pub fn floor_for_z(bands: &[FloorBand], z: f32) -> usize {
    if bands.is_empty() {
        return 0;
    }
    bands.iter().position(|b| b.contains(z)).unwrap_or_else(|| {
        bands
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (a.center_z - z)
                    .abs()
                    .partial_cmp(&(b.center_z - z).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i)
            .unwrap_or(0)
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct LayerVisibility {
    pub players: bool,
    pub directions: bool,
    pub trails: bool,
    pub events: bool,
    pub bomb: bool,
    pub grenades: bool,
    pub smokes: bool,
    pub fires: bool,
    pub labels: bool,
    pub heatmap: bool,
}
impl Default for LayerVisibility {
    fn default() -> Self {
        Self {
            players: true,
            directions: true,
            trails: true,
            events: true,
            bomb: true,
            grenades: true,
            smokes: true,
            fires: true,
            labels: true,
            heatmap: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerMarker {
    pub id: PlayerId,
    pub name: String,
    pub team: Team,
    pub position: WorldPoint,
    pub screen: [f32; 2],
    pub yaw: f32,
    pub health: i32,
    pub alive: bool,
    pub selected: bool,
    pub active_weapon: Option<String>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct EventMarker {
    pub tick: Tick,
    pub kind: EventKind,
    pub position: WorldPoint,
    pub screen: [f32; 2],
    pub label: String,
    pub actor: Option<String>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct AreaMarker {
    pub center: WorldPoint,
    pub screen: [f32; 2],
    pub radius_px: f32,
    pub kind: EventKind,
    pub label: String,
}
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectileMarker {
    pub position: WorldPoint,
    pub screen: [f32; 2],
    pub kind: String,
    pub progress: f32,
}
#[derive(Debug, Clone, PartialEq)]
pub struct TrailSegment {
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub team: Team,
    pub player: PlayerId,
}
#[derive(Debug, Clone, PartialEq)]
pub struct MapFrameLayers {
    pub players: Vec<PlayerMarker>,
    pub events: Vec<EventMarker>,
    pub smokes: Vec<AreaMarker>,
    pub fires: Vec<AreaMarker>,
    pub projectiles: Vec<ProjectileMarker>,
    pub trails: Vec<TrailSegment>,
    pub floor: usize,
    pub floor_count: usize,
}

/// Input to build 2D layers for one tick. Kept independent from UI so it can be unit-tested.
pub struct LayerInput<'a> {
    pub projection: &'a MapProjection,
    pub tick: Tick,
    pub players: &'a [PlayerSnapshot],
    pub tracks: &'a [PlayerTrack],
    pub events: &'a [DemoEvent],
    pub smokes: &'a [SmokeRecord],
    pub fires: &'a [FireRecord],
    /// Where they burn, as far as the demo tells.
    pub spreads: &'a [FireSpread],
    pub grenades: &'a [GrenadeSample],
    pub visibility: &'a LayerVisibility,
    pub selected: Option<&'a PlayerId>,
    pub floor: Option<usize>,
    pub bands: &'a [FloorBand],
    pub trail_ticks: i32,
}

/// How far around a flame it burns, in units of the map.
pub const FLAME_RADIUS: f32 = 40.0;

pub fn build_frame_layers(input: &LayerInput<'_>) -> MapFrameLayers {
    let tick = input.tick;
    let vis = input.visibility;
    let floor_sel = input.floor;
    let same_floor = |p: WorldPoint| floor_sel.is_none_or(|f| floor_for_z(input.bands, p.z) == f);
    let mut players = Vec::new();
    if vis.players {
        for p in input.players {
            let Some(pos) = p.position else {
                continue;
            };
            if !same_floor(pos) {
                continue;
            }
            players.push(PlayerMarker {
                id: p.id.clone(),
                name: p.name.clone(),
                team: p.team,
                position: pos,
                screen: input.projection.world_to_map(pos),
                yaw: p.view.yaw,
                health: p.health,
                alive: p.alive,
                selected: input.selected.is_some_and(|s| *s == p.id),
                active_weapon: p.active_weapon.clone(),
            });
        }
    }
    let mut events = Vec::new();
    if vis.events {
        for e in input
            .events
            .iter()
            .filter(|e| e.tick <= tick && tick.get() - e.tick.get() <= 24)
        {
            let Some(pos) = e.position else {
                continue;
            };
            if !same_floor(pos) {
                continue;
            }
            events.push(EventMarker {
                tick: e.tick,
                kind: e.kind,
                position: pos,
                screen: input.projection.world_to_map(pos),
                label: e.kind.label().to_string(),
                actor: e.actor_name.clone(),
            });
        }
    }
    let mut smokes = Vec::new();
    if vis.smokes {
        for s in input
            .smokes
            .iter()
            .filter(|s| s.start_tick <= tick && tick <= s.end_tick)
        {
            if !same_floor(s.position) {
                continue;
            }
            smokes.push(AreaMarker {
                center: s.position,
                screen: input.projection.world_to_map(s.position),
                radius_px: 144.0 * input.projection.scale(),
                kind: EventKind::SmokeStart,
                label: "烟雾".into(),
            });
        }
    }
    let mut fires = Vec::new();
    if vis.fires {
        for f in input
            .fires
            .iter()
            .filter(|f| f.start_tick <= tick && tick <= f.end_tick)
        {
            if !same_floor(f.position) {
                continue;
            }
            let marker = |center, radius| AreaMarker {
                center,
                screen: input.projection.world_to_map(center),
                radius_px: radius * input.projection.scale(),
                kind: EventKind::FireStart,
                label: "燃烧".into(),
            };
            let ticks = f.start_tick.get()..f.end_tick.get();
            let flames = flames_of(input.spreads, f.entity_id, ticks);
            if flames.is_empty() {
                fires.push(marker(f.position, 110.0));
            }
            let burning = flames
                .iter()
                .filter(|flame| flame.ticks.contains(&tick.get()));
            fires.extend(burning.map(|flame| marker(flame.position, FLAME_RADIUS)));
        }
    }
    let mut projectiles = Vec::new();
    if vis.grenades {
        for g in input.grenades.iter().filter(|g| g.tick == tick) {
            if !same_floor(g.position) {
                continue;
            }
            let progress = if g.end_tick > g.start_tick {
                ((g.tick.get() - g.start_tick.get()) as f32
                    / (g.end_tick.get() - g.start_tick.get()) as f32)
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };
            projectiles.push(ProjectileMarker {
                position: g.position,
                screen: input.projection.world_to_map(g.position),
                kind: g.grenade_type.clone(),
                progress,
            });
        }
    }
    let mut trails = Vec::new();
    if vis.trails {
        let lo = Tick(tick.get() - input.trail_ticks);
        for track in input.tracks {
            let pts: Vec<&TrackSample> = track
                .samples
                .iter()
                .filter(|s| s.tick >= lo && s.tick <= tick && s.position.is_some())
                .collect();
            for w in pts.windows(2) {
                let (a, b) = (w[0], w[1]);
                if floor_sel.is_some_and(|f| floor_for_z(input.bands, a.position.unwrap().z) != f) {
                    continue;
                }
                trails.push(TrailSegment {
                    from: input.projection.world_to_map(a.position.unwrap()),
                    to: input.projection.world_to_map(b.position.unwrap()),
                    team: a.team,
                    player: track.id.clone(),
                });
            }
        }
    }
    MapFrameLayers {
        players,
        events,
        smokes,
        fires,
        projectiles,
        trails,
        floor: floor_sel.unwrap_or(0),
        floor_count: input.bands.len().max(1),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeatmapKind {
    Standing,
    Death,
    Shot,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeatmapPoint {
    pub position: WorldPoint,
    pub weight: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeatmapCell {
    pub cell_x: i32,
    pub cell_y: i32,
    pub center: WorldPoint,
    pub screen: [f32; 2],
    pub count: usize,
    pub intensity: f32,
    pub radius_px: f32,
    pub half_size_world: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeatmapLayer {
    pub kind: HeatmapKind,
    pub cells: Vec<HeatmapCell>,
    pub total_points: usize,
    pub max_count: usize,
    pub truncated: bool,
}

pub struct HeatmapInput<'a> {
    pub projection: &'a MapProjection,
    pub points: &'a [HeatmapPoint],
    pub kind: HeatmapKind,
    pub cell_size: f32,
    pub floor: Option<usize>,
    pub bands: &'a [FloorBand],
    pub max_cells: usize,
}

pub fn build_heatmap_layer(input: &HeatmapInput<'_>) -> HeatmapLayer {
    #[derive(Clone)]
    struct Acc {
        count: usize,
        weight: f64,
        sum_z: f64,
        z_count: usize,
    }
    let cell_size = if input.cell_size.is_finite() && input.cell_size > 0.0 {
        input.cell_size
    } else {
        256.0
    };
    let mut total_points = 0usize;
    let mut cells: std::collections::BTreeMap<(i32, i32), Acc> = std::collections::BTreeMap::new();
    for point in input.points {
        let p = point.position;
        if !p.x.is_finite() || !p.y.is_finite() || !p.z.is_finite() {
            continue;
        }
        if let Some(floor) = input.floor
            && floor_for_z(input.bands, p.z) != floor
        {
            continue;
        }
        total_points += 1;
        let cx = (p.x / cell_size).floor() as i32;
        let cy = (p.y / cell_size).floor() as i32;
        let weight = if point.weight.is_finite() && point.weight >= 0.0 {
            f64::from(point.weight)
        } else {
            0.0
        };
        let entry = cells.entry((cx, cy)).or_insert(Acc {
            count: 0,
            weight: 0.0,
            sum_z: 0.0,
            z_count: 0,
        });
        entry.count += 1;
        entry.weight += weight;
        entry.sum_z += f64::from(p.z);
        entry.z_count += 1;
    }
    let max_count = cells.values().map(|a| a.count).max().unwrap_or(0);
    let mut ordered: Vec<((i32, i32), Acc)> = cells.into_iter().collect();
    ordered.sort_by(|a, b| b.1.count.cmp(&a.1.count).then_with(|| a.0.cmp(&b.0)));
    let truncated = input.max_cells > 0 && ordered.len() > input.max_cells;
    if input.max_cells > 0 {
        ordered.truncate(input.max_cells);
    }
    let max_cells = input.max_cells;
    let cells = ordered
        .into_iter()
        .map(|((cell_x, cell_y), acc)| {
            let mean_z = if acc.z_count > 0 {
                (acc.sum_z / acc.z_count as f64) as f32
            } else {
                0.0
            };
            let center = WorldPoint::new(
                (cell_x as f32 + 0.5) * cell_size,
                (cell_y as f32 + 0.5) * cell_size,
                mean_z,
            );
            let screen = input.projection.world_to_map(center);
            let intensity = if max_count > 0 {
                acc.count as f32 / max_count as f32
            } else {
                0.0
            };
            let base_radius = (cell_size * 0.5 * input.projection.scale()).max(4.0);
            let _ = max_cells;
            HeatmapCell {
                cell_x,
                cell_y,
                center,
                screen,
                count: acc.count,
                intensity,
                radius_px: base_radius * (0.55 + 0.45 * intensity),
                half_size_world: cell_size * 0.5,
            }
        })
        .collect();
    HeatmapLayer {
        kind: input.kind,
        cells,
        total_points,
        max_count,
        truncated,
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_roundtrip_and_orientation() {
        let b = MapBounds {
            min_x: -1000.0,
            max_x: 1000.0,
            min_y: -500.0,
            max_y: 500.0,
        };
        let p = MapProjection::new(b, 800.0, 600.0);
        for pt in [
            WorldPoint::new(0.0, 0.0, 0.0),
            WorldPoint::new(500.0, 250.0, 0.0),
            WorldPoint::new(-900.0, -450.0, 0.0),
        ] {
            let s = p.world_to_map(pt);
            let w = p.map_to_world(s, 0.0);
            assert!(
                (w.x - pt.x).abs() < 1e-2 && (w.y - pt.y).abs() < 1e-2,
                "{pt:?} -> {s:?} -> {w:?}"
            );
        }
        let center = p.world_to_map(WorldPoint::new(0.0, 0.0, 0.0));
        let east = p.world_to_map(WorldPoint::new(100.0, 0.0, 0.0));
        let north = p.world_to_map(WorldPoint::new(0.0, 100.0, 0.0));
        assert!(east[0] > center[0]);
        assert!(north[1] < center[1]);
        let dir = p.screen_direction(ViewAngles::new(0.0, 90.0).forward_xy());
        assert!(dir[1] < -0.9, "yaw +90 should point screen-up, got {dir:?}");
    }

    #[test]
    fn projection_rotation_still_roundtrips() {
        let mut p = MapProjection::new(MapBounds::default(), 1000.0, 800.0);
        p.rotation_deg = 33.0;
        p.zoom = 1.7;
        p.pan = [42.0, -17.0];
        let pt = WorldPoint::new(1234.5, -789.25, 0.0);
        let w = p.map_to_world(p.world_to_map(pt), 0.0);
        assert!((w.x - pt.x).abs() < 0.01 && (w.y - pt.y).abs() < 0.01);
    }

    #[test]
    fn floor_bands_separate_vertical_points() {
        let pts = vec![
            WorldPoint::new(0.0, 0.0, 0.0),
            WorldPoint::new(10.0, 10.0, 5.0),
            WorldPoint::new(20.0, 20.0, 300.0),
            WorldPoint::new(30.0, 30.0, 310.0),
        ];
        let bands = derive_floor_bands(&pts, 80.0);
        assert_eq!(bands.len(), 2);
        assert_ne!(floor_for_z(&bands, 0.0), floor_for_z(&bands, 300.0));
        assert_eq!(floor_for_z(&bands, 5.0), floor_for_z(&bands, 0.0));
        let empty = derive_floor_bands(&[], 80.0);
        assert_eq!(empty.len(), 1);
    }

    #[test]
    fn layers_respect_time_windows_and_visibility() {
        let proj = MapProjection::new(MapBounds::default(), 800.0, 600.0);
        let player = PlayerSnapshot {
            id: PlayerId::new(Some(1), None),
            name: "A".into(),
            team: Team::Terrorist,
            position: Some(WorldPoint::new(10.0, 10.0, 0.0)),
            view: ViewAngles::new(0.0, 45.0),
            health: 100,
            alive: true,
            ..PlayerSnapshot::default()
        };
        let _ev = DemoEvent {
            tick: Tick(100),
            kind: EventKind::Kill,
            position: Some(WorldPoint::new(10.0, 10.0, 0.0)),
            ..DemoEvent::default()
        };
        let smoke = SmokeRecord {
            start_tick: Tick(90),
            end_tick: Tick(200),
            position: WorldPoint::new(20.0, 20.0, 0.0),
            thrower: None,
            entity_id: 1,
        };
        let fire = FireRecord {
            start_tick: Tick(150),
            end_tick: Tick(180),
            position: WorldPoint::new(30.0, 30.0, 0.0),
            thrower: None,
            entity_id: 2,
        };
        let bands = vec![FloorBand {
            index: 0,
            label: "0".into(),
            min_z: -100.0,
            max_z: 100.0,
            center_z: 0.0,
        }];
        let vis = LayerVisibility::default();
        let input = LayerInput {
            projection: &proj,
            tick: Tick(160),
            players: std::slice::from_ref(&player),
            tracks: &[],
            events: &[DemoEvent {
                tick: Tick(160),
                kind: EventKind::Kill,
                position: Some(WorldPoint::new(10.0, 10.0, 0.0)),
                ..DemoEvent::default()
            }],
            smokes: &[smoke],
            fires: &[fire],
            spreads: &[],
            grenades: &[],
            visibility: &vis,
            selected: Some(&player.id),
            floor: None,
            bands: &bands,
            trail_ticks: 64,
        };
        let layers = build_frame_layers(&input);
        assert_eq!(layers.players.len(), 1);
        assert!(layers.players[0].selected);
        assert_eq!(layers.events.len(), 1);
        assert_eq!(layers.smokes.len(), 1);
        assert_eq!(layers.fires.len(), 1);
        let flame = |x, ticks| Flame {
            position: WorldPoint::new(x, 30.0, 0.0),
            ticks,
        };
        let spread = FireSpread {
            entity_id: 2,
            flames: vec![
                flame(30.0, 150..180),
                flame(60.0, 155..180),
                flame(90.0, 165..180),
            ],
        };
        let told = build_frame_layers(&LayerInput {
            spreads: &[spread],
            ..input
        });
        let burning: Vec<f32> = told.fires.iter().map(|fire| fire.center.x).collect();
        assert_eq!(burning, [30.0, 60.0]);
        let hidden = LayerVisibility {
            players: false,
            events: false,
            smokes: false,
            fires: false,
            trails: false,
            grenades: false,
            ..LayerVisibility::default()
        };
        let input2 = LayerInput {
            visibility: &hidden,
            ..input
        };
        let layers2 = build_frame_layers(&input2);
        assert!(
            layers2.players.is_empty()
                && layers2.events.is_empty()
                && layers2.smokes.is_empty()
                && layers2.fires.is_empty()
        );
    }

    #[cfg(test)]
    mod heatmap_tests {
        use super::*;

        fn band() -> Vec<FloorBand> {
            vec![FloorBand {
                index: 0,
                label: "0".into(),
                min_z: -10.0,
                max_z: 100.0,
                center_z: 0.0,
            }]
        }

        #[test]
        fn heatmap_aggregates_and_projects_using_map_projection() {
            let projection = MapProjection::new(MapBounds::default(), 800.0, 600.0);
            let bands = band();
            let points = vec![
                HeatmapPoint {
                    position: WorldPoint::new(10.0, 10.0, 0.0),
                    weight: 1.0,
                },
                HeatmapPoint {
                    position: WorldPoint::new(20.0, 30.0, 20.0),
                    weight: 2.0,
                },
                HeatmapPoint {
                    position: WorldPoint::new(300.0, 10.0, 0.0),
                    weight: 1.0,
                },
            ];
            let layer = build_heatmap_layer(&HeatmapInput {
                projection: &projection,
                points: &points,
                kind: HeatmapKind::Standing,
                cell_size: 256.0,
                floor: None,
                bands: &bands,
                max_cells: 2048,
            });
            assert_eq!(layer.kind, HeatmapKind::Standing);
            assert_eq!(layer.total_points, 3);
            assert_eq!(layer.cells.len(), 2);
            assert_eq!(layer.cells[0].count, 2);
            assert_eq!(layer.cells[0].cell_x, 0);
            assert_eq!(layer.cells[0].cell_y, 0);
            assert!((layer.cells[0].center.x - 128.0).abs() < 1e-3);
            assert!((layer.cells[0].center.y - 128.0).abs() < 1e-3);
            assert!((layer.cells[0].center.z - 10.0).abs() < 1e-3);
            assert_eq!(
                layer.cells[0].screen,
                projection.world_to_map(layer.cells[0].center)
            );
            assert_eq!(layer.cells[0].intensity, 1.0);
            assert_eq!(layer.cells[1].intensity, 0.5);
        }

        #[test]
        fn heatmap_filters_invalid_and_floor_and_sorts_deterministically() {
            let projection = MapProjection::new(MapBounds::default(), 800.0, 600.0);
            let bands = band();
            let points = vec![
                HeatmapPoint {
                    position: WorldPoint::new(f32::NAN, 0.0, 0.0),
                    weight: 1.0,
                },
                HeatmapPoint {
                    position: WorldPoint::new(0.0, 0.0, 500.0),
                    weight: 1.0,
                },
                HeatmapPoint {
                    position: WorldPoint::new(0.0, 0.0, 0.0),
                    weight: 1.0,
                },
                HeatmapPoint {
                    position: WorldPoint::new(300.0, 0.0, 0.0),
                    weight: 1.0,
                },
            ];
            let layer = build_heatmap_layer(&HeatmapInput {
                projection: &projection,
                points: &points,
                kind: HeatmapKind::Death,
                cell_size: 256.0,
                floor: Some(0),
                bands: &bands,
                max_cells: 2048,
            });
            assert_eq!(layer.total_points, 3);
            assert_eq!(layer.cells.len(), 2);
            assert_eq!((layer.cells[0].cell_x, layer.cells[1].cell_x), (0, 1));
            let layer2 = build_heatmap_layer(&HeatmapInput {
                projection: &projection,
                points: &points,
                kind: HeatmapKind::Death,
                cell_size: 256.0,
                floor: Some(0),
                bands: &bands,
                max_cells: 1,
            });
            assert!(layer2.truncated);
            assert_eq!(layer2.cells.len(), 1);
        }

        #[test]
        fn floor_bands_single_level_does_not_panic() {
            let pts = vec![
                WorldPoint::new(0.0, 0.0, 0.0),
                WorldPoint::new(100.0, 50.0, 40.0),
                WorldPoint::new(200.0, 100.0, 80.0),
            ];
            let bands = derive_floor_bands(&pts, 160.0);
            assert_eq!(bands.len(), 1);
            assert!(bands[0].contains(-500.0));
            assert!(bands[0].contains(500.0));
            assert_eq!(floor_for_z(&bands, 40.0), 0);
        }

        #[test]
        fn heatmap_empty_is_empty_and_layer_visibility_defaults_off() {
            let projection = MapProjection::new(MapBounds::default(), 800.0, 600.0);
            let bands = band();
            let layer = build_heatmap_layer(&HeatmapInput {
                projection: &projection,
                points: &[],
                kind: HeatmapKind::Shot,
                cell_size: 0.0,
                floor: None,
                bands: &bands,
                max_cells: 2048,
            });
            assert!(layer.cells.is_empty());
            assert_eq!(layer.total_points, 0);
            assert!(!LayerVisibility::default().heatmap);
        }
    }
}
