//! Checks every demo for things that are obviously wrong, without opening a window.
//!
//! `cargo run --release -p demosight-app --example demo_check -- <demo>...`
//!
//! Demos are read without the player's caches (`CacheOptions::disabled()`). The map cache goes
//! to `.demosight-local/night/map-cache`, never to the player's own folder. Only reads and prints.
//! Player names and steam ids are never printed.

use demosight_assets::collision::CollisionScene;
use demosight_assets::resource::load_map_scene_with_stats;
use demosight_assets::{Cs2Install, Vfs};
use demosight_demo::DemoDocument;
use demosight_demo::cache::CacheOptions;
use demosight_domain::Team;
use demosight_domain::raycast::{Bvh, Ray, RaycastScratch, Triangle};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// One sample in every this many ticks.
const SAMPLE_EVERY: i32 = 64;
/// The ray starts this far above the feet, so that it does not start inside the floor.
const ABOVE_FEET: f32 = 20.0;
/// How far down the ray looks for the ground.
const LOOK_DOWN: f32 = 200.0;
/// A gap between the feet and the ground larger than this is worth reporting.
const TOO_FAR: f32 = 8.0;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let demos: Vec<String> = std::env::args().skip(1).collect();
    if demos.is_empty() {
        eprintln!("用法：demo_check <录像> [录像...]");
        std::process::exit(2);
    }
    let cache = PathBuf::from(".demosight-local/night/map-cache");
    std::fs::create_dir_all(&cache)?;
    let install = Cs2Install::discover(None).map_err(|error| format!("找不到 CS2：{error}"))?;
    let mut floors = Floors::new(&install, &cache);
    for demo in &demos {
        if let Err(error) = check(Path::new(demo), &mut floors) {
            println!("\n=== {demo} ===\n出错：{error}");
        }
    }
    Ok(())
}

/// Ground height under a point, from the map's collision triangles.
struct Floors<'a> {
    install: &'a Cs2Install,
    cache: &'a Path,
    trees: BTreeMap<String, Option<Ground>>,
}

struct Ground {
    bvh: Bvh,
    scratch: RaycastScratch,
}

impl<'a> Floors<'a> {
    fn new(install: &'a Cs2Install, cache: &'a Path) -> Self {
        Self {
            install,
            cache,
            trees: BTreeMap::new(),
        }
    }

    /// Height of the ground below `at`, looking down from `ABOVE_FEET` above it.
    fn ground_below(&mut self, map: &str, at: demosight_domain::WorldPoint) -> Option<f32> {
        let tree = self.trees.entry(map.to_string()).or_insert_with(|| {
            let mut vfs = Vfs::new();
            vfs.mount_cs2(self.install, map).ok()?;
            let (scene, _stats) =
                load_map_scene_with_stats(&vfs, map, Default::default(), Some(self.cache), true);
            let Ok(scene) = scene else {
                return None;
            };
            build_tree(&scene.collision)
        });
        let ground = tree.as_mut()?;
        let origin = [at.x, at.y, at.z + ABOVE_FEET];
        let ray = Ray::new(origin, [0.0, 0.0, -1.0], ABOVE_FEET + LOOK_DOWN);
        ground
            .bvh
            .raycast_with_scratch(&ray, &mut ground.scratch)
            .map(|hit| hit.point[2])
    }
}

/// Solid triangles plus the layers that stop a player, in Hammer world units (Z up).
fn build_tree(collision: &CollisionScene) -> Option<Ground> {
    let stops: Vec<bool> = collision
        .attributes
        .iter()
        .map(|attribute| {
            attribute.solid
                || attribute
                    .interacts_as
                    .iter()
                    .any(|layer| layer.eq_ignore_ascii_case("playerclip"))
        })
        .collect();
    let triangles = collision
        .triangles
        .iter()
        .zip(&collision.triangle_attributes)
        .filter_map(|(triangle, attribute)| {
            let [a, b, c] = triangle.map(|index| collision.vertices.get(index as usize).copied());
            Some(Triangle {
                vertices: [a?, b?, c?],
                attribute_index: *attribute,
                solid: stops.get(*attribute as usize).copied().unwrap_or(true),
            })
        });
    let bvh = Bvh::from_triangles(triangles);
    if bvh.is_empty() {
        return None;
    }
    Some(Ground {
        bvh,
        scratch: RaycastScratch::new(),
    })
}

/// Gaps between what should be on the ground and the ground found below it.
#[derive(Default)]
struct Gaps {
    /// Ground height minus the point's own height.
    values: Vec<f32>,
    /// Samples where no ground was found within reach.
    missed: usize,
    /// Where a gap was larger than `TOO_FAR`, for the record: (tick, x, y, z, gap).
    far: Vec<(i32, f32, f32, f32, f32)>,
}

impl Gaps {
    fn add(&mut self, tick: i32, at: demosight_domain::WorldPoint, ground: Option<f32>) {
        match ground {
            Some(height) => {
                let gap = height - at.z;
                self.values.push(gap);
                if gap.abs() > TOO_FAR && self.far.len() < 3 {
                    self.far.push((tick, at.x, at.y, at.z, gap));
                }
            }
            None => self.missed += 1,
        }
    }

    fn summary(&self) -> String {
        let mut sorted = self.values.clone();
        sorted.sort_by(f32::total_cmp);
        let count = sorted.len();
        if count == 0 {
            return format!("没有样本（落空 {})", self.missed);
        }
        let pick = |fraction: f32| {
            let index = ((count - 1) as f32 * fraction).round() as usize;
            sorted[index.min(count - 1)]
        };
        let median = if count % 2 == 1 {
            sorted[count / 2]
        } else {
            (sorted[count / 2 - 1] + sorted[count / 2]) / 2.0
        };
        let far = sorted.iter().filter(|gap| gap.abs() > TOO_FAR).count();
        format!(
            "{} 个样本，中位数 {:+.2}，95% 范围 [{:+.2}, {:+.2}]，差超过 {} 单位的 {:.2}%（{} 个），落空 {}",
            count,
            median,
            pick(0.025),
            pick(0.975),
            TOO_FAR,
            far as f32 * 100.0 / count as f32,
            far,
            self.missed
        )
    }
}

fn check(demo_path: &Path, floors: &mut Floors<'_>) -> Result<(), String> {
    let started = Instant::now();
    let doc = DemoDocument::open_with_options(
        demo_path,
        demosight_demo::OpenOptions::with_cache(CacheOptions::disabled()),
    )
    .map_err(|error| error.to_string())?;
    let load_seconds = started.elapsed().as_secs_f32();
    let summary = doc.summary();
    let store = doc.tick_store();
    let map = summary.map_name.as_str();
    let name = demo_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("?");
    println!("\n=== {name} ===");
    println!(
        "地图 {}，回合 {}，选手 {}，总 tick {}，载入 {:.1} 秒",
        map,
        doc.rounds().len(),
        doc.players().len(),
        store.tick_count(),
        load_seconds
    );

    // 2. Positions and view angles of living players.
    let mut sampled = 0usize;
    let mut bad_positions = 0usize;
    let mut bad_views = 0usize;
    let mut tick = store.first_tick;
    while tick <= store.last_tick {
        for state in store.players_at_exact(tick) {
            if !state.alive {
                continue;
            }
            sampled += 1;
            let position_ok = state
                .position
                .is_some_and(|p| p.x.is_finite() && p.y.is_finite() && p.z.is_finite());
            if !position_ok {
                bad_positions += 1;
            }
            if !(state.view.pitch.is_finite() && state.view.yaw.is_finite()) {
                bad_views += 1;
            }
        }
        tick += SAMPLE_EVERY;
    }
    println!(
        "位置：每 {SAMPLE_EVERY} tick 取一次，活着的选手样本 {sampled} 个，位置不是有限数 {bad_positions} 个，视角不是有限数 {bad_views} 个"
    );

    // 3. Standing on the ground.
    let mut feet = Gaps::default();
    let mut tick = store.first_tick;
    while tick <= store.last_tick {
        for state in store.players_at_exact(tick) {
            if !state.alive || state.is_jumping {
                continue;
            }
            let Some(at) = state.position else {
                continue;
            };
            let ground = floors.ground_below(map, at);
            feet.add(tick, at, ground);
        }
        tick += SAMPLE_EVERY;
    }
    println!("站在地上：{}", feet.summary());
    for (tick, x, y, z, gap) in &feet.far {
        println!(
            "    差得多的例子：tick {tick}，脚 ({x:.1}, {y:.1}, {z:.1})，地面高度差 {gap:+.1}"
        );
    }

    // 4. Dropped weapons at rest, at their last pose.
    let mut guns = Gaps::default();
    let loose = &doc.hud_store().loose;
    for item in loose {
        let Some((last_tick, pose)) = item.poses.last() else {
            continue;
        };
        let ground = floors.ground_below(map, pose.position);
        guns.add(*last_tick, pose.position, ground);
    }
    println!(
        "掉落的枪：共 {} 把停稳的（hud_store 里 {} 条），{}",
        guns.values.len() + guns.missed,
        loose.len(),
        guns.summary()
    );
    for (tick, x, y, z, gap) in &guns.far {
        println!(
            "    差得多的例子：tick {tick}，枪 ({x:.1}, {y:.1}, {z:.1})，地面高度差 {gap:+.1}"
        );
    }

    // 5. Scoreboard from round kills against the demo's own scoreboard.
    let computed = kda_from_rounds(&doc);
    let recorded = doc.scoreboard();
    let mut everyone: BTreeSet<String> = computed.keys().cloned().collect();
    everyone.extend(recorded.iter().map(|row| row.player.display_key()));
    let mut mismatches = Vec::new();
    for (index, player) in everyone.iter().enumerate() {
        let ours = computed.get(player).copied().unwrap_or_default();
        let theirs = recorded
            .iter()
            .find(|row| &row.player.display_key() == player)
            .map_or((0, 0, 0), |row| (row.kills, row.deaths, row.assists));
        if ours != theirs {
            mismatches.push((index + 1, ours, theirs));
        }
    }
    println!(
        "计分：录像自带 {} 人，按回合击杀算出 {} 人，不一致 {} 人",
        recorded.len(),
        computed.len(),
        mismatches.len()
    );
    for (index, ours, theirs) in &mismatches {
        println!(
            "    第 {index} 人：按回合击杀 K/D/A = {}/{}/{}，录像自带 = {}/{}/{}",
            ours.0, ours.1, ours.2, theirs.0, theirs.1, theirs.2
        );
    }

    // 6. Rounds: start before end, numbers consecutive, a winner.
    let rounds = doc.rounds();
    let mut start_after_end = Vec::new();
    let mut gaps = Vec::new();
    let mut no_winner = Vec::new();
    for (index, round) in rounds.iter().enumerate() {
        let start = round.start_tick.map(|tick| tick.get());
        let end = round.end_tick.get();
        if start.is_some_and(|start| start >= end) {
            start_after_end.push(round.number);
        }
        if round.number != index as i32 + 1 {
            gaps.push((index + 1, round.number));
        }
        if matches!(round.winner_team, Team::Unknown | Team::Spectator) {
            no_winner.push(round.number);
        }
    }
    println!(
        "回合：{} 个；开始不小于结束 {} 个；编号不连续 {} 处；胜方为空或认不出 {} 个",
        rounds.len(),
        start_after_end.len(),
        gaps.len(),
        no_winner.len()
    );
    if !start_after_end.is_empty() {
        println!("    开始不小于结束的回合号：{start_after_end:?}");
    }
    if !gaps.is_empty() {
        println!("    编号不连续（应为, 实为）：{gaps:?}");
    }
    if !no_winner.is_empty() {
        println!("    没有胜方的回合号：{no_winner:?}");
    }
    Ok(())
}

/// K/D/A per player from the round kills of the review data (`ReviewMatch`): each round's
/// kill list is what the player sees in the round summary. A kill of an opponent gives the
/// attacker a kill, the victim a death, and the recorded assister an assist. Knife rounds are
/// already left out by the review data.
fn kda_from_rounds(doc: &DemoDocument) -> BTreeMap<String, (u32, u32, u32)> {
    let game = demosight_review::data::ReviewMatch::build(doc);
    let mut totals: BTreeMap<String, (u32, u32, u32)> = BTreeMap::new();
    for round in &game.rounds {
        for kill in &round.kills {
            if kill.by_opponent
                && let Some(attacker) = kill.attacker
                && attacker != kill.victim
            {
                totals
                    .entry(game.players[attacker].id.display_key())
                    .or_default()
                    .0 += 1;
            }
            totals
                .entry(game.players[kill.victim].id.display_key())
                .or_default()
                .1 += 1;
            if let Some(assister) = kill.assister
                && Some(assister) != kill.attacker
                && assister != kill.victim
            {
                totals
                    .entry(game.players[assister].id.display_key())
                    .or_default()
                    .2 += 1;
            }
        }
    }
    totals
}
