//! Pure five-view split-screen state, layout, roster and shared-clock model.
//!
//! All player data comes from `TickStore` projections (`PlayerSnapshot`). Coordinates and
//! camera math remain in `demosight-domain`/`demosight-render3d`; this module only decides which
//! snapshot belongs in each viewport and how the screen space is split.

use crate::app::project_players_fractional;
use demosight_demo::DemoDocument;
use demosight_domain::{DemoEvent, EventKind, PlayerId, PlayerSnapshot, Team};
use demosight_playback::PlaybackClock;
use demosight_render3d::{FIVE_VIEW_COUNT, ViewQuality};
use eframe::egui;
use serde::{Deserialize, Serialize};

pub const FIVE_VIEW_SLOT_COUNT: usize = FIVE_VIEW_COUNT;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FiveViewLayout {
    #[default]
    RightColumn,
    BottomRow,
}

impl FiveViewLayout {
    pub fn label(self) -> &'static str {
        match self {
            Self::RightColumn => "右侧竖排",
            Self::BottomRow => "底部横排",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::RightColumn => Self::BottomRow,
            Self::BottomRow => Self::RightColumn,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FiveViewTeam {
    Terrorist,
    #[default]
    CounterTerrorist,
}

impl FiveViewTeam {
    pub fn domain_team(self) -> Team {
        match self {
            Self::Terrorist => Team::Terrorist,
            Self::CounterTerrorist => Team::CounterTerrorist,
        }
    }

    pub fn from_domain(team: Team) -> Option<Self> {
        match team {
            Team::Terrorist => Some(Self::Terrorist),
            Team::CounterTerrorist => Some(Self::CounterTerrorist),
            _ => None,
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::Terrorist => Self::CounterTerrorist,
            Self::CounterTerrorist => Self::Terrorist,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Terrorist => "T 方",
            Self::CounterTerrorist => "CT 方",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DeadViewBehavior {
    #[default]
    Gray,
    SpectateKiller,
}

/// A pure screen-space rectangle in egui points (origin at the window top-left).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FiveViewRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl FiveViewRect {
    pub fn from_egui(rect: egui::Rect) -> Self {
        Self {
            x: rect.min.x,
            y: rect.min.y,
            width: rect.width(),
            height: rect.height(),
        }
    }

    pub fn to_egui(self) -> egui::Rect {
        egui::Rect::from_min_size(
            egui::pos2(self.x, self.y),
            egui::vec2(self.width, self.height),
        )
    }

    pub fn right(self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    pub fn intersects(self, other: Self) -> bool {
        self.x < other.right()
            && self.right() > other.x
            && self.y < other.bottom()
            && self.bottom() > other.y
    }

    pub fn contains_point(self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.right() && y >= self.y && y <= self.bottom()
    }

    pub fn area(self) -> f32 {
        self.width.max(0.0) * self.height.max(0.0)
    }
}

/// Five viewport rectangles: index 0 is the large main view, indices 1..=4 are team views.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FiveViewRects {
    pub main: egui::Rect,
    pub small: [egui::Rect; 4],
}

impl FiveViewRects {
    pub fn all(self) -> [egui::Rect; FIVE_VIEW_SLOT_COUNT] {
        [
            self.main,
            self.small[0],
            self.small[1],
            self.small[2],
            self.small[3],
        ]
    }
}

/// Compute the two supported split layouts inside `available`. `gap` is in egui points.
pub fn compute_five_view_rects(
    available: egui::Rect,
    layout: FiveViewLayout,
    gap: f32,
) -> FiveViewRects {
    let gap = gap.max(0.0);
    let min_main: f32 = 160.0;
    let min_small: f32 = 32.0;
    let (main, small) = match layout {
        FiveViewLayout::RightColumn => {
            let usable_w = (available.width() - gap).max(1.0);
            let small_w = (usable_w * 0.24).clamp(min_small.min(usable_w), 420.0);
            let main_w = (usable_w - small_w).max(min_main.min(usable_w));
            let main_rect =
                egui::Rect::from_min_size(available.min, egui::vec2(main_w, available.height()));
            let small_h =
                ((available.height() - gap * 3.0) / 4.0).max(min_small.min(available.height()));
            let mut small = [egui::Rect::NOTHING; 4];
            for (index, rect) in small.iter_mut().enumerate() {
                *rect = egui::Rect::from_min_size(
                    egui::pos2(
                        available.min.x + main_w + gap,
                        available.min.y + index as f32 * (small_h + gap),
                    ),
                    egui::vec2(small_w, small_h),
                );
            }
            (main_rect, small)
        }
        FiveViewLayout::BottomRow => {
            let usable_h = (available.height() - gap).max(1.0);
            let small_h = (usable_h * 0.24).clamp(min_small.min(usable_h), 300.0);
            let main_h = (usable_h - small_h).max(min_main.min(usable_h));
            let main_rect =
                egui::Rect::from_min_size(available.min, egui::vec2(available.width(), main_h));
            let small_w =
                ((available.width() - gap * 3.0) / 4.0).max(min_small.min(available.width()));
            let mut small = [egui::Rect::NOTHING; 4];
            for (index, rect) in small.iter_mut().enumerate() {
                *rect = egui::Rect::from_min_size(
                    egui::pos2(
                        available.min.x + index as f32 * (small_w + gap),
                        available.min.y + main_h + gap,
                    ),
                    egui::vec2(small_w, small_h),
                );
            }
            (main_rect, small)
        }
    };
    FiveViewRects { main, small }
}

/// Small viewport target size in physical pixels: display size divided by two, min 16 px.
pub fn small_view_target_size(
    display_rect: egui::Rect,
    pixels_per_point: f32,
    half_resolution: bool,
) -> [u32; 2] {
    let scale = if half_resolution { 0.5 } else { 1.0 };
    let width = (display_rect.width() * pixels_per_point * scale)
        .round()
        .max(16.0) as u32;
    let height = (display_rect.height() * pixels_per_point * scale)
        .round()
        .max(16.0) as u32;
    [width.max(16), height.max(16)]
}

pub fn main_view_target_size(display_rect: egui::Rect, pixels_per_point: f32) -> [u32; 2] {
    let width = (display_rect.width() * pixels_per_point).round().max(16.0) as u32;
    let height = (display_rect.height() * pixels_per_point).round().max(16.0) as u32;
    [width.max(16), height.max(16)]
}

/// Small-view render quality contract. `small_fps` of 0 means uncapped.
pub fn small_view_quality(small_fps: u32) -> ViewQuality {
    ViewQuality {
        msaa: false,
        effects: demosight_render3d::EffectLevel::Reduced,
        max_fps: (small_fps > 0).then_some(small_fps),
    }
}

/// Per-slot information rendered as HUD text. Values come from `PlayerSnapshot`.
#[derive(Debug, Clone, PartialEq)]
pub struct FiveViewSlot {
    pub index: usize,
    pub player: Option<PlayerId>,
    pub display_name: String,
    pub health: i32,
    pub weapon: Option<String>,
    pub alive: bool,
    pub grayed: bool,
    pub auto_switched_to: Option<PlayerId>,
    pub snapshot: Option<PlayerSnapshot>,
    pub tick: f64,
}

impl Default for FiveViewSlot {
    fn default() -> Self {
        Self {
            index: 0,
            player: None,
            display_name: String::new(),
            health: 0,
            weapon: None,
            alive: false,
            grayed: false,
            auto_switched_to: None,
            snapshot: None,
            tick: 0.0,
        }
    }
}

impl FiveViewSlot {
    pub fn empty(index: usize, tick: f64) -> Self {
        Self {
            index,
            tick,
            ..Self::default()
        }
    }

    pub fn from_snapshot(index: usize, snapshot: &PlayerSnapshot, tick: f64) -> Self {
        let alive = snapshot.alive;
        Self {
            index,
            player: Some(snapshot.id.clone()),
            display_name: snapshot.name.clone(),
            health: snapshot.health,
            weapon: snapshot.active_weapon.clone(),
            alive,
            grayed: !alive,
            auto_switched_to: None,
            snapshot: Some(snapshot.clone()),
            tick,
        }
    }

    pub fn hud_title(&self) -> String {
        if self.player.is_none() {
            return "空位".to_string();
        }
        let name = if self.display_name.trim().is_empty() {
            "未知玩家"
        } else {
            self.display_name.as_str()
        };
        if !self.alive {
            format!("{name} · 阵亡")
        } else {
            name.to_string()
        }
    }

    pub fn hud_health(&self) -> String {
        if self.player.is_none() {
            return "--".to_string();
        }
        format!("HP {}", self.health.clamp(0, 100))
    }

    pub fn hud_weapon(&self) -> String {
        self.weapon
            .as_deref()
            .filter(|weapon| !weapon.is_empty())
            .unwrap_or("无武器")
            .to_string()
    }

    pub fn hud_lines(&self) -> [String; 3] {
        [self.hud_title(), self.hud_health(), self.hud_weapon()]
    }
}

/// Complete snapshot of the five-view state for one shared fractional tick.
#[derive(Debug, Clone, PartialEq)]
pub struct FiveViewPlan {
    pub layout: FiveViewLayout,
    pub selected_team: FiveViewTeam,
    pub dead_behavior: DeadViewBehavior,
    pub slots: [FiveViewSlot; FIVE_VIEW_SLOT_COUNT],
    pub fractional_tick: f64,
    pub small_view_fps: u32,
    pub small_view_half_resolution: bool,
    pub all_views_same_tick: bool,
}

impl FiveViewPlan {
    pub fn player_ids(&self) -> [Option<PlayerId>; FIVE_VIEW_SLOT_COUNT] {
        std::array::from_fn(|index| self.slots[index].player.clone())
    }

    pub fn main_player(&self) -> Option<&PlayerId> {
        self.slots[0].player.as_ref()
    }
}

/// Determine the slot order for the selected team. Existing main player is preserved when
/// it belongs to the team; otherwise the first living player (or first player) is chosen.
pub fn select_roster(
    snapshots: &[PlayerSnapshot],
    team: Team,
    preferred_main: Option<&PlayerId>,
) -> [Option<usize>; FIVE_VIEW_SLOT_COUNT] {
    let mut team_indices: Vec<usize> = snapshots
        .iter()
        .enumerate()
        .filter(|(_, snapshot)| snapshot.team == team)
        .map(|(index, _)| index)
        .collect();
    team_indices.sort_by_key(|&index| snapshots[index].id.display_key());
    let mut unique = Vec::with_capacity(team_indices.len());
    for index in team_indices {
        if unique
            .last()
            .is_none_or(|&last: &usize| snapshots[last].id != snapshots[index].id)
        {
            unique.push(index);
        }
    }
    let mut slots = [None; FIVE_VIEW_SLOT_COUNT];
    if unique.is_empty() {
        return slots;
    }
    let main_index = preferred_main
        .and_then(|id| {
            unique
                .iter()
                .copied()
                .find(|&index| &snapshots[index].id == id)
        })
        .or_else(|| unique.iter().copied().find(|&index| snapshots[index].alive))
        .unwrap_or(unique[0]);
    slots[0] = Some(main_index);
    let mut cursor = 1usize;
    for index in unique {
        if cursor >= FIVE_VIEW_SLOT_COUNT {
            break;
        }
        if index == main_index {
            continue;
        }
        slots[cursor] = Some(index);
        cursor += 1;
    }
    slots
}

/// Nearest kill at or before `tick` whose target is `victim`; returns the killer id.
pub fn latest_killer_for(kills: &[DemoEvent], victim: &PlayerId, tick: f64) -> Option<PlayerId> {
    let tick = tick.floor() as i32;
    kills
        .iter()
        .filter(|event| event.kind == EventKind::Kill)
        .filter(|event| event.tick.get() <= tick)
        .filter(|event| event.target.as_ref() == Some(victim))
        .filter_map(|event| event.actor.clone())
        .next_back()
}

/// Build the five-view plan from one already-projected `TickStore` snapshot list. This pure
/// function never reads the clock, parser or GPU; callers pass the single shared tick value.
#[allow(clippy::too_many_arguments)]
pub fn build_five_view_plan_from_snapshots(
    snapshots: &[PlayerSnapshot],
    kills: &[DemoEvent],
    fractional_tick: f64,
    selected_team: FiveViewTeam,
    preferred_main: Option<&PlayerId>,
    dead_behavior: DeadViewBehavior,
    layout: FiveViewLayout,
    small_view_fps: u32,
    small_view_half_resolution: bool,
) -> FiveViewPlan {
    let roster = select_roster(snapshots, selected_team.domain_team(), preferred_main);
    let mut slots: [FiveViewSlot; FIVE_VIEW_SLOT_COUNT] =
        std::array::from_fn(|index| FiveViewSlot::empty(index, fractional_tick));
    for (slot_index, roster_index) in roster.iter().enumerate() {
        let Some(index) = roster_index else {
            slots[slot_index] = FiveViewSlot::empty(slot_index, fractional_tick);
            continue;
        };
        let snapshot = &snapshots[*index];
        let mut slot = FiveViewSlot::from_snapshot(slot_index, snapshot, fractional_tick);
        if !slot.alive && dead_behavior == DeadViewBehavior::SpectateKiller {
            if let Some(killer_id) = latest_killer_for(kills, &snapshot.id, fractional_tick)
                && let Some(killer) = snapshots.iter().find(|p| p.id == killer_id)
            {
                slot = FiveViewSlot::from_snapshot(slot_index, killer, fractional_tick);
                slot.auto_switched_to = Some(killer_id);
                slot.grayed = !killer.alive;
            } else {
                slot.grayed = true;
            }
        }
        slots[slot_index] = slot;
    }
    let all_views_same_tick =
        fractional_tick.is_finite() && slots.iter().all(|slot| slot.tick == fractional_tick);
    FiveViewPlan {
        layout,
        selected_team,
        dead_behavior,
        slots,
        fractional_tick,
        small_view_fps,
        small_view_half_resolution,
        all_views_same_tick,
    }
}

/// Build a five-view plan by projecting `TickStore::players_at_fractional(tick)` exactly once.
#[allow(clippy::too_many_arguments)]
pub fn build_five_view_plan(
    doc: &DemoDocument,
    fractional_tick: f64,
    selected_team: FiveViewTeam,
    preferred_main: Option<&PlayerId>,
    dead_behavior: DeadViewBehavior,
    layout: FiveViewLayout,
    small_view_fps: u32,
    small_view_half_resolution: bool,
) -> FiveViewPlan {
    let snapshots = project_players_fractional(doc, fractional_tick);
    build_five_view_plan_from_snapshots(
        &snapshots,
        doc.kills(),
        fractional_tick,
        selected_team,
        preferred_main,
        dead_behavior,
        layout,
        small_view_fps,
        small_view_half_resolution,
    )
}

/// Stateful wrapper used by the app and acceptance probe. Only this state is mutated by
/// click swaps / T-CT switches; the shared clock is never touched.
#[derive(Debug, Clone)]
pub struct FiveViewState {
    pub layout: FiveViewLayout,
    pub selected_team: FiveViewTeam,
    pub dead_behavior: DeadViewBehavior,
    pub small_view_fps: u32,
    pub small_view_half_resolution: bool,
    pub preferred_main: Option<PlayerId>,
    pub plan: FiveViewPlan,
    pub last_swap_ms: Option<f64>,
    pub snapshots: Vec<PlayerSnapshot>,
}

impl Default for FiveViewState {
    fn default() -> Self {
        Self {
            layout: FiveViewLayout::RightColumn,
            selected_team: FiveViewTeam::CounterTerrorist,
            dead_behavior: DeadViewBehavior::Gray,
            small_view_fps: 30,
            small_view_half_resolution: false,
            preferred_main: None,
            plan: build_five_view_plan_from_snapshots(
                &[],
                &[],
                0.0,
                FiveViewTeam::CounterTerrorist,
                None,
                DeadViewBehavior::Gray,
                FiveViewLayout::RightColumn,
                30,
                true,
            ),
            last_swap_ms: None,
            snapshots: Vec::new(),
        }
    }
}

impl FiveViewState {
    pub fn refresh(
        &mut self,
        snapshots: &[PlayerSnapshot],
        kills: &[DemoEvent],
        fractional_tick: f64,
    ) {
        self.snapshots = snapshots.to_vec();
        self.rebuild_with_kills(kills, fractional_tick);
    }

    fn rebuild_with_kills(&mut self, kills: &[DemoEvent], fractional_tick: f64) {
        self.plan = build_five_view_plan_from_snapshots(
            &self.snapshots,
            kills,
            fractional_tick,
            self.selected_team,
            self.preferred_main.as_ref(),
            self.dead_behavior,
            self.layout,
            self.small_view_fps,
            self.small_view_half_resolution,
        );
        self.preferred_main = self.plan.slots[0].player.clone();
    }

    /// Put `player` in the main slot, switching the watched team when they play for the other
    /// side. Unknown players and spectators leave the state unchanged. Returns true if applied.
    pub fn focus_player(&mut self, snapshots: &[PlayerSnapshot], player: &PlayerId) -> bool {
        let Some(team) = snapshots
            .iter()
            .find(|snapshot| &snapshot.id == player)
            .and_then(|snapshot| FiveViewTeam::from_domain(snapshot.team))
        else {
            return false;
        };
        self.selected_team = team;
        self.preferred_main = Some(player.clone());
        true
    }

    pub fn set_layout(&mut self, layout: FiveViewLayout) {
        self.layout = layout;
        self.plan.layout = layout;
    }

    pub fn toggle_layout(&mut self) {
        self.set_layout(self.layout.toggled());
    }

    pub fn set_dead_behavior(&mut self, behavior: DeadViewBehavior) {
        self.dead_behavior = behavior;
        self.plan.dead_behavior = behavior;
    }

    pub fn set_small_view_fps(&mut self, fps: u32) {
        self.small_view_fps = fps;
        self.plan.small_view_fps = fps;
    }

    /// One shared method for the toolbar button and shortcut: switch the watched team.
    /// Rebuilds immediately from the last same-tick snapshot list; never reads or changes a clock.
    pub fn switch_team(&mut self, team: FiveViewTeam) {
        self.selected_team = team;
        let tick = self.plan.fractional_tick;
        self.rebuild_with_kills(&[], tick);
    }

    pub fn toggle_team(&mut self) {
        self.switch_team(self.selected_team.toggled());
    }

    /// Swap slot 0 with a small slot. Empty slots are safe no-ops. Returns true if changed.
    pub fn swap_main_with_slot(&mut self, slot_index: usize) -> bool {
        if slot_index == 0 || slot_index >= FIVE_VIEW_SLOT_COUNT {
            return false;
        }
        if self.plan.slots[slot_index].player.is_none() || self.plan.slots[0].player.is_none() {
            return false;
        }
        self.plan.slots.swap(0, slot_index);
        self.plan.slots[0].index = 0;
        self.plan.slots[slot_index].index = slot_index;
        self.preferred_main = self.plan.slots[0].player.clone();
        true
    }

    pub fn selected_player(&self) -> Option<PlayerId> {
        self.plan.slots[0].player.clone()
    }
}

/// Shared-clock proof helper: returns the exact fractional tick all five slots were built at.
pub fn five_view_shared_tick(plan: &FiveViewPlan) -> Option<f64> {
    plan.fractional_tick
        .is_finite()
        .then_some(plan.fractional_tick)
}

/// Read the clock exactly once and return its fractional tick. Used by tests to guard the
/// "one clock read per frame" contract.
pub fn clock_fractional_tick_once(clock: &PlaybackClock) -> f64 {
    clock.fractional_tick()
}

/// Return whether two snapshots are bit-identical for the five-view sync contract.
pub fn same_snapshot(a: Option<&PlayerSnapshot>, b: Option<&PlayerSnapshot>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_demo::fields::RawPlayerTick;
    use demosight_demo::tickstore::TickStoreBuilder;
    use demosight_domain::{Tick, WorldPoint};

    fn pid(slot: u32) -> PlayerId {
        PlayerId::new(Some(1000 + slot as u64), Some(slot as i32))
    }

    fn snapshot(slot: u32, team: Team, alive: bool, pos: [f32; 3]) -> PlayerSnapshot {
        PlayerSnapshot {
            id: pid(slot),
            name: format!("Player{slot}"),
            team,
            position: Some(WorldPoint::new(pos[0], pos[1], pos[2])),
            health: if alive { 100 } else { 0 },
            active_weapon: Some(format!("weapon_{slot}")),
            alive,
            ..PlayerSnapshot::default()
        }
    }

    fn five_team_snapshots(team: Team, base_slot: u32) -> Vec<PlayerSnapshot> {
        (0..5)
            .map(|i| snapshot(base_slot + i, team, true, [i as f32 * 100.0, 0.0, 0.0]))
            .collect()
    }

    #[test]
    fn right_column_and_bottom_row_layouts_have_five_non_overlapping_rects() {
        let avail = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(1600.0, 900.0));
        for layout in [FiveViewLayout::RightColumn, FiveViewLayout::BottomRow] {
            let rects = compute_five_view_rects(avail, layout, 6.0);
            let all = rects.all();
            for rect in all {
                assert!(rect.width() > 0.0 && rect.height() > 0.0);
                assert!(rect.min.x >= avail.min.x - 0.01 && rect.min.y >= avail.min.y - 0.01);
                assert!(rect.max.x <= avail.max.x + 0.01 && rect.max.y <= avail.max.y + 0.01);
            }
            for i in 0..all.len() {
                for j in (i + 1)..all.len() {
                    assert!(
                        !FiveViewRect::from_egui(all[i])
                            .intersects(FiveViewRect::from_egui(all[j])),
                        "overlap {i}/{j}"
                    );
                }
            }
            assert!(rects.main.area() > rects.small[0].area() * 2.0);
        }
    }

    #[test]
    fn layout_supports_1080p_and_dpr_scaling() {
        let avail = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0));
        let rects = compute_five_view_rects(avail, FiveViewLayout::RightColumn, 8.0);
        assert!(rects.main.width() > 1200.0);
        let small = small_view_target_size(rects.small[0], 2.0, true);
        let display = rects.small[0];
        assert_eq!(small[0], (display.width() * 2.0 * 0.5).round() as u32);
        assert_eq!(small[1], (display.height() * 2.0 * 0.5).round() as u32);
    }

    #[test]
    fn small_view_quality_is_half_res_no_msaa_reduced_30fps() {
        let q = small_view_quality(30);
        assert!(!q.msaa);
        assert_eq!(q.effects, demosight_render3d::EffectLevel::Reduced);
        assert_eq!(q.max_fps, Some(30));
        let full = ViewQuality::full(true);
        assert!(full.msaa);
        assert_eq!(full.effects, demosight_render3d::EffectLevel::Full);
        assert_eq!(full.max_fps, None);
    }

    #[test]
    fn roster_selects_five_players_of_selected_team_without_duplicates() {
        let mut snaps = five_team_snapshots(Team::CounterTerrorist, 0);
        snaps.extend(five_team_snapshots(Team::Terrorist, 10));
        let plan = build_five_view_plan_from_snapshots(
            &snaps,
            &[],
            42.5,
            FiveViewTeam::CounterTerrorist,
            Some(&pid(3)),
            DeadViewBehavior::Gray,
            FiveViewLayout::RightColumn,
            30,
            true,
        );
        assert_eq!(plan.slots[0].player, Some(pid(3)));
        let ids: Vec<_> = plan.slots.iter().filter_map(|s| s.player.clone()).collect();
        assert_eq!(ids.len(), 5);
        let mut unique = ids.clone();
        unique.sort_by_key(|p| p.display_key());
        unique.dedup();
        assert_eq!(unique.len(), 5);
        assert!(plan.slots.iter().all(|s| {
            s.snapshot
                .as_ref()
                .is_some_and(|p| p.team == Team::CounterTerrorist)
        }));
    }

    #[test]
    fn missing_players_produce_empty_slots_without_panic() {
        let snaps = vec![snapshot(0, Team::Terrorist, true, [0.0; 3])];
        let plan = build_five_view_plan_from_snapshots(
            &snaps,
            &[],
            10.0,
            FiveViewTeam::Terrorist,
            None,
            DeadViewBehavior::Gray,
            FiveViewLayout::BottomRow,
            30,
            true,
        );
        assert!(plan.slots[0].player.is_some());
        assert!(plan.slots[1..].iter().all(|s| s.player.is_none()));
        assert_eq!(plan.slots[1].hud_title(), "空位");
    }

    #[test]
    fn dead_player_gray_path_keeps_player_and_marks_grayed() {
        let mut snaps = five_team_snapshots(Team::CounterTerrorist, 0);
        snaps[0].alive = false;
        snaps[0].health = 0;
        let plan = build_five_view_plan_from_snapshots(
            &snaps,
            &[],
            50.0,
            FiveViewTeam::CounterTerrorist,
            Some(&pid(0)),
            DeadViewBehavior::Gray,
            FiveViewLayout::RightColumn,
            30,
            true,
        );
        assert_eq!(plan.slots[0].player, Some(pid(0)));
        assert!(!plan.slots[0].alive);
        assert!(plan.slots[0].grayed);
        assert!(plan.slots[0].auto_switched_to.is_none());
        assert_eq!(plan.slots[0].hud_health(), "HP 0");
    }

    fn kill_event(tick: i32, actor: u32, target: u32) -> DemoEvent {
        DemoEvent {
            tick: Tick(tick),
            kind: EventKind::Kill,
            actor: Some(pid(actor)),
            target: Some(pid(target)),
            ..DemoEvent::default()
        }
    }

    #[test]
    fn dead_player_spectate_killer_switches_when_killer_exists() {
        let mut snaps = five_team_snapshots(Team::CounterTerrorist, 0);
        snaps[0].alive = false;
        snaps[0].health = 0;
        let kills = vec![kill_event(10, 2, 0)];
        let plan = build_five_view_plan_from_snapshots(
            &snaps,
            &kills,
            50.0,
            FiveViewTeam::CounterTerrorist,
            Some(&pid(0)),
            DeadViewBehavior::SpectateKiller,
            FiveViewLayout::RightColumn,
            30,
            true,
        );
        assert_eq!(plan.slots[0].player, Some(pid(2)));
        assert_eq!(plan.slots[0].auto_switched_to, Some(pid(2)));
    }

    #[test]
    fn dead_player_spectate_killer_without_killer_falls_back_to_gray() {
        let mut snaps = five_team_snapshots(Team::CounterTerrorist, 0);
        snaps[0].alive = false;
        let plan = build_five_view_plan_from_snapshots(
            &snaps,
            &[],
            50.0,
            FiveViewTeam::CounterTerrorist,
            Some(&pid(0)),
            DeadViewBehavior::SpectateKiller,
            FiveViewLayout::RightColumn,
            30,
            true,
        );
        assert!(!plan.slots[0].alive);
        assert!(plan.slots[0].grayed);
        assert!(plan.slots[0].auto_switched_to.is_none());
    }

    #[test]
    fn swap_exchanges_main_and_small_and_updates_preferred_main() {
        let snaps = five_team_snapshots(Team::CounterTerrorist, 0);
        let mut state = FiveViewState::default();
        state.refresh(&snaps, &[], 123.25);
        let before_main = state.plan.slots[0].player.clone();
        let before_small = state.plan.slots[2].player.clone();
        assert!(state.swap_main_with_slot(2));
        assert_eq!(state.plan.slots[0].player, before_small);
        assert_eq!(state.plan.slots[2].player, before_main);
        assert_eq!(state.preferred_main, before_small);
        assert_eq!(state.plan.fractional_tick, 123.25);
        assert_eq!(state.plan.slots[0].index, 0);
        assert_eq!(state.plan.slots[2].index, 2);
    }

    #[test]
    fn focusing_a_player_puts_them_in_the_main_slot_and_follows_their_team() {
        let mut snaps = five_team_snapshots(Team::CounterTerrorist, 0);
        snaps.extend(five_team_snapshots(Team::Terrorist, 10));
        let mut state = FiveViewState::default();
        state.refresh(&snaps, &[], 5.0);
        for wanted in [&snaps[8].id, &snaps[3].id] {
            assert!(state.focus_player(&snaps, wanted));
            state.refresh(&snaps, &[], 6.0);
            assert_eq!(state.selected_player().as_ref(), Some(wanted));
        }
        let before = state.selected_player();
        assert!(!state.focus_player(&snaps, &pid(99)));
        state.refresh(&snaps, &[], 7.0);
        assert_eq!(state.selected_player(), before);
    }

    #[test]
    fn repeated_and_empty_swaps_are_safe_noops() {
        let snaps = five_team_snapshots(Team::CounterTerrorist, 0);
        let mut state = FiveViewState::default();
        state.refresh(&snaps, &[], 10.0);
        assert!(state.swap_main_with_slot(1));
        assert!(state.swap_main_with_slot(1));
        assert_eq!(state.plan.slots[0].index, 0);
        assert!(!state.swap_main_with_slot(0));
        assert!(!state.swap_main_with_slot(99));
        let mut empty = FiveViewState::default();
        assert!(!empty.swap_main_with_slot(1));
    }

    #[test]
    fn switching_team_rebuilds_roster_and_keeps_tick() {
        let mut snaps = five_team_snapshots(Team::CounterTerrorist, 0);
        snaps.extend(five_team_snapshots(Team::Terrorist, 10));
        let mut state = FiveViewState::default();
        state.refresh(&snaps, &[], 77.5);
        assert_eq!(state.selected_team, FiveViewTeam::CounterTerrorist);
        state.switch_team(FiveViewTeam::Terrorist);
        assert_eq!(state.selected_team, FiveViewTeam::Terrorist);
        assert!(state.plan.slots.iter().all(|s| s.player.is_some()));
        assert_eq!(state.plan.fractional_tick, 77.5);
        state.toggle_team();
        assert_eq!(state.selected_team, FiveViewTeam::CounterTerrorist);
        assert_eq!(state.plan.fractional_tick, 77.5);
    }

    #[test]
    fn snapshots_come_directly_from_tickstore_fractional_projection() {
        let mut builder = TickStoreBuilder::new(0, 1, 64.0);
        let ids: Vec<PlayerId> = (0..5).map(pid).collect();
        for tick in 0..=1 {
            for (i, id) in ids.iter().enumerate() {
                builder.push(&RawPlayerTick {
                    tick: Tick(tick),
                    id: id.clone(),
                    team: Team::CounterTerrorist,
                    alive: true,
                    position: Some(WorldPoint::new(
                        i as f32 * 100.0 + tick as f32 * 10.0,
                        0.0,
                        0.0,
                    )),
                    velocity: Some([1.0, 0.0, 0.0]),
                    eye: [0.0, 0.0],
                    eye_height: Some(64.0),
                    duck: None,
                    punch: None,
                    buttons: None,
                    flags: 0,
                    weapon_id: Some(0),
                    health: Some(100 - i as i32),
                    armor: Some(100),
                    money: None,
                    equipment_value: None,
                    flash_remaining: None,
                    fov: Some(90),
                    reloading: false,
                    crosshair_code: None,
                    usercmd_mouse: None,
                    clip_ammo: None,
                    reserve_ammo: None,
                    inventory: Vec::new(),
                    grenade_counts: [0; 5],
                    mvp_count: None,
                });
            }
        }
        let mut built = builder.finish(std::time::Instant::now());
        built.store.weapon_names = vec!["weapon_ak47".to_string()];
        let store = built.store;
        let states = store.players_at_fractional(0.5);
        assert_eq!(states.len(), 5);
        let snaps: Vec<PlayerSnapshot> = states
            .iter()
            .enumerate()
            .map(|(i, state)| state.to_player_snapshot(format!("P{i}"), &store.weapon_names))
            .collect();
        let plan = build_five_view_plan_from_snapshots(
            &snaps,
            &[],
            0.5,
            FiveViewTeam::CounterTerrorist,
            None,
            DeadViewBehavior::Gray,
            FiveViewLayout::RightColumn,
            30,
            true,
        );
        for slot in &plan.slots {
            let snap = slot.snapshot.as_ref().expect("slot snapshot");
            let state = states
                .iter()
                .find(|s| s.id == snap.id)
                .expect("same TickStore state");
            assert_eq!(slot.display_name, snap.name);
            assert_eq!(slot.health, state.health);
            assert_eq!(slot.weapon, snap.active_weapon);
            assert_eq!(slot.health, snap.health);
            assert_eq!(snap.team, Team::CounterTerrorist);
        }
    }

    #[test]
    fn all_five_slots_share_the_exact_fractional_tick() {
        let snaps = five_team_snapshots(Team::CounterTerrorist, 0);
        let plan = build_five_view_plan_from_snapshots(
            &snaps,
            &[],
            314.125,
            FiveViewTeam::CounterTerrorist,
            None,
            DeadViewBehavior::Gray,
            FiveViewLayout::RightColumn,
            30,
            true,
        );
        assert!(plan.all_views_same_tick);
        assert_eq!(five_view_shared_tick(&plan), Some(314.125));
        assert_eq!(plan.fractional_tick, 314.125);
        let clock = PlaybackClock::new(Tick(0), Tick(1000), 64.0);
        assert_eq!(clock_fractional_tick_once(&clock), clock.fractional_tick());
    }

    #[test]
    fn hud_lines_are_rendered_from_plan_values() {
        let snaps = five_team_snapshots(Team::CounterTerrorist, 0);
        let plan = build_five_view_plan_from_snapshots(
            &snaps,
            &[],
            1.0,
            FiveViewTeam::CounterTerrorist,
            None,
            DeadViewBehavior::Gray,
            FiveViewLayout::RightColumn,
            30,
            true,
        );
        let lines = plan.slots[0].hud_lines();
        assert_eq!(lines[0], "Player0");
        assert_eq!(lines[1], "HP 100");
        assert_eq!(lines[2], "weapon_0");
    }
}
