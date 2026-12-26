//! B3 HUD verification: scoreboard reconciliation, random tick snapshots and
//! five real-player crosshair decode/geometry checks.

use demosight_app::hud_data::build_hud_model;
use demosight_app::hud_settings::HudSettings;
use demosight_demo::{DemoDocument, OpenOptions, cache::CacheOptions};
use demosight_domain::decode_crosshair_share_code;
use demosight_render3d::hud::{CrosshairPrimitive, crosshair_geometry};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Default)]
pub struct HudScoreboardRow {
    pub player: String,
    pub hud: [u32; 3],
    pub demo: [u32; 3],
    pub independent_awpy: [u32; 3],
    pub equal: bool,
    pub damage: u32,
    pub awpy_adr: f32,
    pub awpy_rounds_played: i32,
    pub awpy_raw_damage: f64,
    pub damage_delta_vs_raw: f64,
    pub mvps: Option<u32>,
    pub mvp_reason: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct HudScoreboardSample {
    pub sample: String,
    pub rows: Vec<HudScoreboardRow>,
    pub mismatches: usize,
    pub mvp_available: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct HudVerification {
    pub samples: Vec<HudScoreboardSample>,
    pub mismatches: usize,
    pub mvp_available: bool,
}

fn triples(row: &demosight_demo::hudstore::HudPlayerMatchStats) -> [u32; 3] {
    [row.kills, row.deaths, row.assists]
}

pub fn verify_scoreboard_sample(
    document: &DemoDocument,
    sample: &str,
) -> Result<HudScoreboardSample, String> {
    let settings = HudSettings::default();
    let tick = document.tick_store().first_tick;
    let model = build_hud_model(document, None, tick, &settings);
    let hud_rows = model
        .scoreboard
        .as_ref()
        .map(|scoreboard| scoreboard.rows.clone())
        .unwrap_or_default();
    let demo_rows = document.hud_scoreboard();
    let independent = document
        .independent_awpy_scoreboard()
        .map_err(|error| format!("{sample}: independent awpy stats failed: {error}"))?;
    let mut awpy_by_steam = BTreeMap::new();
    for row in &independent {
        if row.steamid != 0 {
            awpy_by_steam.insert(
                row.steamid,
                (
                    [
                        u32::try_from(row.kills).unwrap_or(0),
                        u32::try_from(row.deaths).unwrap_or(0),
                        u32::try_from(row.assists).unwrap_or(0),
                    ],
                    row.adr,
                    row.rounds_played,
                ),
            );
        }
    }
    let mut demo_by_id = BTreeMap::new();
    for row in demo_rows {
        demo_by_id.insert(row.player.display_key(), row.clone());
    }
    let mut rows = Vec::new();
    let mut mismatches = 0usize;
    let mut mvp_available = false;
    for hud in &hud_rows {
        let key = hud.player.display_key();
        let demo = demo_by_id.get(&key).cloned();
        let demo_triple = demo.as_ref().map(triples).unwrap_or([0, 0, 0]);
        let awpy_triple = hud
            .player
            .steam_id
            .and_then(|id| awpy_by_steam.get(&id))
            .map(|(triple, _, _)| *triple)
            .unwrap_or([0, 0, 0]);
        let equal =
            [hud.kills, hud.deaths, hud.assists] == demo_triple && demo_triple == awpy_triple;
        if !equal {
            mismatches += 1;
        }
        let awpy_row = hud.player.steam_id.and_then(|id| awpy_by_steam.get(&id));
        let (awpy_adr, awpy_rounds_played) =
            awpy_row.map(|(_, adr, r)| (*adr, *r)).unwrap_or((0.0, 0));
        let raw_damage = f64::from(awpy_adr) * f64::from(awpy_rounds_played);
        let mvps = demo.as_ref().and_then(|row| row.mvps);
        if mvps.is_some() {
            mvp_available = true;
        }
        rows.push(HudScoreboardRow {
            player: key,
            hud: [hud.kills, hud.deaths, hud.assists],
            demo: demo_triple,
            independent_awpy: awpy_triple,
            equal,
            damage: demo.as_ref().map(|row| row.damage).unwrap_or(hud.damage),
            awpy_adr,
            awpy_rounds_played,
            awpy_raw_damage: raw_damage,
            damage_delta_vs_raw: f64::from(
                demo.as_ref().map(|row| row.damage).unwrap_or(hud.damage),
            ) - raw_damage,
            mvps,
            mvp_reason: if mvps.is_some() {
                "official controller m_iMVPs value present".to_string()
            } else {
                "controller m_iMVPs field unavailable; shown as —".to_string()
            },
        });
    }
    for demo in demo_rows {
        let key = demo.player.display_key();
        if !rows.iter().any(|row| row.player == key) {
            mismatches += 1;
            rows.push(HudScoreboardRow {
                player: key,
                hud: [0, 0, 0],
                demo: triples(demo),
                independent_awpy: [0, 0, 0],
                equal: false,
                damage: demo.damage,
                awpy_adr: 0.0,
                awpy_rounds_played: 0,
                awpy_raw_damage: 0.0,
                damage_delta_vs_raw: f64::from(demo.damage),
                mvps: demo.mvps,
                mvp_reason: "missing HUD scoreboard row".into(),
            });
        }
    }
    Ok(HudScoreboardSample {
        sample: sample.to_string(),
        rows,
        mismatches,
        mvp_available,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct RandomTickPlayer {
    pub player: String,
    pub health: i32,
    pub armor: i32,
    pub clip_ammo: Option<u16>,
    pub reserve_ammo: Option<u16>,
    pub money: i32,
    pub weapon: Option<String>,
    pub utility: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RandomTickSnapshot {
    pub seed: u64,
    pub sample: String,
    pub tick: i32,
    pub round_time_remaining: Option<f32>,
    pub bomb_planted: bool,
    pub bomb_countdown: Option<f32>,
    pub score_t: u16,
    pub score_ct: u16,
    pub alive_t: u8,
    pub alive_ct: u8,
    pub selected_player: String,
    pub bottom: RandomTickPlayer,
    pub crosshair_code: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RandomTicksReport {
    pub seed: u64,
    pub requested: usize,
    pub snapshots: Vec<RandomTickSnapshot>,
}

struct SplitMix64 {
    state: u64,
}
impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }
    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

pub fn verify_random_ticks(
    samples: &[(String, DemoDocument)],
    requested: usize,
    seed: u64,
) -> Result<RandomTicksReport, String> {
    if samples.is_empty() {
        return Err("no samples available".into());
    }
    let mut rng = SplitMix64::new(seed);
    let settings = HudSettings::default();
    let mut snapshots = Vec::with_capacity(requested);
    for _ in 0..requested {
        let sample_index = (rng.next() as usize) % samples.len();
        let (sample, doc) = &samples[sample_index];
        let first = doc.tick_store().first_tick;
        let last = doc.tick_store().last_tick;
        let span = (last - first + 1).max(1) as u64;
        let tick = first + ((rng.next() % span) as i32);
        let states = doc.tick_store().players_at_exact(tick);
        let selected = states
            .iter()
            .find(|s| s.alive)
            .or_else(|| states.first())
            .ok_or_else(|| format!("{sample}: no player state at tick {tick}"))?;
        let model = build_hud_model(doc, Some(&selected.id), tick, &settings);
        let bottom = model
            .bottom
            .ok_or_else(|| format!("{sample}: no HUD bottom model"))?;
        let top = model
            .top
            .ok_or_else(|| format!("{sample}: no HUD top model"))?;
        snapshots.push(RandomTickSnapshot {
            seed,
            sample: sample.clone(),
            tick,
            round_time_remaining: top.round_time_remaining,
            bomb_planted: top.bomb.as_ref().is_some_and(|b| b.planted),
            bomb_countdown: top.bomb.as_ref().and_then(|b| b.countdown),
            score_t: top.score_t,
            score_ct: top.score_ct,
            alive_t: top.alive_t,
            alive_ct: top.alive_ct,
            selected_player: selected.id.display_key(),
            bottom: RandomTickPlayer {
                player: bottom.player.display_key(),
                health: bottom.health,
                armor: bottom.armor,
                clip_ammo: bottom.clip_ammo,
                reserve_ammo: bottom.reserve_ammo,
                money: bottom.money,
                weapon: bottom.weapon.clone(),
                utility: bottom
                    .utility
                    .iter()
                    .map(|u| format!("{}x{}", u.name, u.count))
                    .collect(),
            },
            crosshair_code: doc.crosshair_at(&selected.id, tick).map(str::to_string),
        });
    }
    Ok(RandomTicksReport {
        seed,
        requested,
        snapshots,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct CrosshairGeometrySummary {
    pub primitive_count: usize,
    pub rect_count: usize,
    pub ring_count: usize,
    pub arc_count: usize,
    pub dot_count: usize,
    pub bounds: [f32; 4],
}

#[derive(Debug, Clone, Serialize)]
pub struct CrosshairPlayerReport {
    pub sample: String,
    pub player: String,
    pub tick: i32,
    pub raw_code: String,
    pub valid: bool,
    pub error: Option<String>,
    pub spec: Option<demosight_domain::CrosshairSpec>,
    pub screen_height: Option<u16>,
    pub geometry: Option<CrosshairGeometrySummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CrosshairPlayersReport {
    pub requested: usize,
    pub players: Vec<CrosshairPlayerReport>,
}

pub fn verify_crosshair_players(
    samples: &[(String, DemoDocument)],
    requested: usize,
) -> Result<CrosshairPlayersReport, String> {
    let mut seen_players = std::collections::BTreeSet::new();
    let mut players = Vec::new();
    for (sample, doc) in samples {
        for info in doc.players() {
            if players.len() >= requested {
                break;
            }
            let key = info.id.display_key();
            if !seen_players.insert(key.clone()) {
                continue;
            }
            let tick = doc.tick_store().first_tick;
            let Some(code) = doc.crosshair_at(&info.id, tick).map(str::to_string) else {
                continue;
            };
            match decode_crosshair_share_code(&code) {
                Ok(spec) => {
                    let geometry = crosshair_geometry(&spec, [1920.0, 1080.0]);
                    let mut rect_count = 0;
                    let mut ring_count = 0;
                    let mut arc_count = 0;
                    let mut dot_count = 0;
                    for primitive in &geometry.primitives {
                        match primitive {
                            CrosshairPrimitive::Rect { .. } => rect_count += 1,
                            CrosshairPrimitive::Ring { .. } => ring_count += 1,
                            CrosshairPrimitive::Arc { .. } => arc_count += 1,
                            CrosshairPrimitive::Dot { .. } => dot_count += 1,
                        }
                    }
                    players.push(CrosshairPlayerReport {
                        sample: sample.clone(),
                        player: key,
                        tick,
                        raw_code: code,
                        valid: true,
                        error: None,
                        screen_height: Some(spec.screen_height),
                        spec: Some(spec),
                        geometry: Some(CrosshairGeometrySummary {
                            primitive_count: geometry.primitives.len(),
                            rect_count,
                            ring_count,
                            arc_count,
                            dot_count,
                            bounds: geometry.bounds,
                        }),
                    });
                }
                Err(error) => players.push(CrosshairPlayerReport {
                    sample: sample.clone(),
                    player: key,
                    tick,
                    raw_code: code,
                    valid: false,
                    error: Some(error.to_string()),
                    spec: None,
                    screen_height: None,
                    geometry: None,
                }),
            }
        }
        if players.len() >= requested {
            break;
        }
    }
    Ok(CrosshairPlayersReport { requested, players })
}

pub fn open_for_hud(path: &std::path::Path) -> Result<DemoDocument, String> {
    DemoDocument::open_with_options(path, OpenOptions::with_cache(CacheOptions::disabled()))
        .map_err(|error| error.to_string())
}

pub fn build_default_model_for_test(
    doc: &DemoDocument,
    tick: i32,
) -> demosight_app::hud_data::HudModel {
    build_hud_model(doc, None, tick, &HudSettings::default())
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct B3AcceptReport {
    pub run_id: String,
    pub hud_verification: HudVerification,
    pub random_ticks: Option<RandomTicksReport>,
    pub crosshair_players: Option<CrosshairPlayersReport>,
    pub field_availability: Option<FieldAvailabilityReport>,
    pub mvp_availability_markdown: String,
    pub acceptance_checks: B3AcceptanceChecks,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct B3AcceptanceChecks {
    pub samples: usize,
    pub random_ticks: usize,
    pub crosshair_players: usize,
    pub scoreboard_mismatches: usize,
    pub scoreboard_rows: usize,
    pub passed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FieldAvailabilitySample {
    pub sample: String,
    pub tick_count: usize,
    pub player_rows: usize,
    pub crosshair_values: usize,
    pub clip_ammo_present: usize,
    pub clip_ammo_nonzero: usize,
    pub reserve_ammo_present: usize,
    pub inventory_slots_nonempty: usize,
    pub match_clock_present: usize,
    pub bomb_ticks: usize,
    pub kill_events: usize,
    pub damage_events: usize,
    pub mvps: Option<u32>,
    pub mvp_status: String,
    pub attacker_blind_available: Option<bool>,
    pub thrusmoke_available: Option<bool>,
    pub noscope_available: Option<bool>,
    pub assist_flash_available: Option<bool>,
    pub bomb_event_count: usize,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct FieldAvailabilityReport {
    pub samples: Vec<FieldAvailabilitySample>,
    pub total_player_rows: usize,
    pub total_match_clock_ticks: usize,
    pub total_bomb_ticks: usize,
    pub total_mvp_events: usize,
    pub attacker_blind_available: bool,
    pub mvp_available: bool,
}

fn field_presence(events: &[demosight_domain::DemoEvent], key: &str) -> Option<bool> {
    let mut saw = false;
    for event in events {
        if let Some(value) = event.extra.get(key) {
            if !value.is_null() {
                return Some(true);
            }
            saw = true;
        }
    }
    if saw { Some(false) } else { None }
}

pub fn verify_field_availability(
    samples: &[(String, DemoDocument)],
) -> Result<FieldAvailabilityReport, String> {
    let mut report = FieldAvailabilityReport::default();
    for (name, doc) in samples {
        let store = doc.tick_store();
        let hud_store = doc.hud_store();
        let mut clip_present = 0usize;
        let mut clip_nonzero = 0usize;
        let mut reserve_present = 0usize;
        let mut inventory_slots = 0usize;
        let mut crosshair_values = 0usize;
        let mut rows = 0usize;
        for col in &hud_store.players {
            rows += col.clip_ammo.len();
            clip_present += col
                .clip_ammo
                .iter()
                .filter(|value| **value != u16::MAX)
                .count();
            clip_nonzero += col
                .clip_ammo
                .iter()
                .filter(|value| **value != u16::MAX && **value > 0)
                .count();
            reserve_present += col
                .reserve_ammo
                .iter()
                .filter(|value| **value != u16::MAX)
                .count();
            inventory_slots += col
                .inventory
                .iter()
                .flat_map(|slots| slots.iter())
                .filter(|value| **value != u16::MAX)
                .count();
            crosshair_values += col.crosshair_history.len();
        }
        let match_clock_present = hud_store
            .match_clock
            .round_time_remaining_ticks
            .iter()
            .filter(|value| **value != u16::MAX)
            .count();
        let bomb_ticks = hud_store
            .match_clock
            .bomb_planted
            .iter()
            .filter(|planted| **planted)
            .count();
        let attacker_blind = field_presence(doc.kills(), "attacker_blind");
        let thrusmoke = field_presence(doc.kills(), "thrusmoke");
        let noscope = field_presence(doc.kills(), "noscope");
        let assist_flash = field_presence(doc.kills(), "assist_flash");
        let mvps = doc.hud_scoreboard().iter().find_map(|row| row.mvps);
        let mvp_status = if mvps.is_some() {
            "available: official controller m_iMVPs field".to_string()
        } else {
            "unavailable: controller m_iMVPs field absent; displayed as —".to_string()
        };
        report.total_player_rows += rows;
        report.total_match_clock_ticks += match_clock_present;
        report.total_bomb_ticks += bomb_ticks;
        if attacker_blind == Some(true) {
            report.attacker_blind_available = true;
        }
        if mvps.is_some() {
            report.mvp_available = true;
        }
        report.samples.push(FieldAvailabilitySample {
            sample: name.clone(),
            tick_count: store.tick_count(),
            player_rows: rows,
            crosshair_values,
            clip_ammo_present: clip_present,
            clip_ammo_nonzero: clip_nonzero,
            reserve_ammo_present: reserve_present,
            inventory_slots_nonempty: inventory_slots,
            match_clock_present,
            bomb_ticks,
            kill_events: doc.kills().len(),
            damage_events: doc.damages().len(),
            mvps,
            mvp_status,
            attacker_blind_available: attacker_blind,
            thrusmoke_available: thrusmoke,
            noscope_available: noscope,
            assist_flash_available: assist_flash,
            bomb_event_count: doc.bombs().len(),
        });
    }
    Ok(report)
}

pub fn mvp_availability_markdown(report: &FieldAvailabilityReport) -> String {
    let mut out = String::new();
    out.push_str("# B3 MVP availability evidence\n\n");
    out.push_str(
        "Source: real GOTV demo samples opened through `demosight-demo` without a cache.\n\n",
    );
    out.push_str(&format!(
        "- samples: {}\n- total_mvp_events: {}\n- mvp_available: {}\n\n",
        report.samples.len(),
        report.total_mvp_events,
        report.mvp_available
    ));
    out.push_str(
        "| sample | kills | damages | mvps | status |\n| --- | ---: | ---: | ---: | --- |\n",
    );
    for sample in &report.samples {
        let mvps = sample
            .mvps
            .map(|v| v.to_string())
            .unwrap_or_else(|| "—".into());
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            sample.sample, sample.kill_events, sample.damage_events, mvps, sample.mvp_status
        ));
    }
    out.push_str("\n## Display rule\n\n");
    out.push_str("If `PlayerMatchStats.mvps` is `None`, the scoreboard renders `—`; no kill-count heuristic is used. When a real sample exposes the controller's official `m_iMVPs` field, `mvps` is `Some(n)` and the numeric value is rendered.\n");
    out.push_str("\n## Kill flags availability\n\n");
    out.push_str(&format!(
        "- attacker_blind (from raw player_death): {}\n- thrusmoke (typed kill extra): {}\n- noscope (typed kill extra): {}\n- assist_flash (typed kill extra): {}\n",
        report.attacker_blind_available,
        report.samples.iter().any(|s| s.thrusmoke_available == Some(true)),
        report.samples.iter().any(|s| s.noscope_available == Some(true)),
        report.samples.iter().any(|s| s.assist_flash_available == Some(true)),
    ));
    out
}

#[allow(clippy::too_many_arguments)]
pub fn run_b3_accept(
    samples: &[(String, DemoDocument)],
    run_id: &str,
    random_count: usize,
    seed: u64,
    crosshair_count: usize,
) -> Result<B3AcceptReport, String> {
    let mut hud_verification = HudVerification::default();
    for (sample, document) in samples {
        let sample_report = verify_scoreboard_sample(document, sample)?;
        hud_verification.mismatches += sample_report.mismatches;
        hud_verification.mvp_available |= sample_report.mvp_available;
        hud_verification.samples.push(sample_report);
    }
    let mut field_availability = verify_field_availability(samples)?;
    field_availability.total_mvp_events = field_availability
        .samples
        .iter()
        .filter(|sample| sample.mvps.is_some())
        .count();
    let random_ticks = if random_count > 0 {
        Some(verify_random_ticks(samples, random_count, seed)?)
    } else {
        None
    };
    let crosshair_players = if crosshair_count > 0 {
        Some(verify_crosshair_players(samples, crosshair_count)?)
    } else {
        None
    };
    let mvp_markdown = mvp_availability_markdown(&field_availability);
    let acceptance_checks = B3AcceptanceChecks {
        samples: samples.len(),
        random_ticks: random_ticks.as_ref().map_or(0, |r| r.snapshots.len()),
        crosshair_players: crosshair_players.as_ref().map_or(0, |r| r.players.len()),
        scoreboard_mismatches: hud_verification.mismatches,
        scoreboard_rows: hud_verification
            .samples
            .iter()
            .map(|sample| sample.rows.len())
            .sum(),
        passed: hud_verification.mismatches == 0
            && random_ticks
                .as_ref()
                .is_none_or(|r| r.snapshots.len() == random_count)
            && crosshair_players
                .as_ref()
                .is_none_or(|r| r.players.len() == crosshair_count),
    };
    Ok(B3AcceptReport {
        run_id: run_id.to_string(),
        hud_verification,
        random_ticks,
        crosshair_players,
        field_availability: Some(field_availability),
        mvp_availability_markdown: mvp_markdown,
        acceptance_checks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitmix_seed_is_deterministic_and_nonzero() {
        let mut a = SplitMix64::new(0xB3B3_B3B3);
        let mut b = SplitMix64::new(0xB3B3_B3B3);
        let first = a.next();
        assert_eq!(first, b.next());
        assert_ne!(first, 0);
        assert_ne!(first, a.next());
    }

    #[test]
    fn field_presence_distinguishes_missing_null_and_present() {
        let mut kill = demosight_domain::DemoEvent::default();
        assert_eq!(field_presence(&[kill.clone()], "attacker_blind"), None);
        kill.extra = serde_json::json!({"attacker_blind": null});
        assert_eq!(
            field_presence(&[kill.clone()], "attacker_blind"),
            Some(false)
        );
        kill.extra = serde_json::json!({"attacker_blind": true});
        assert_eq!(field_presence(&[kill], "attacker_blind"), Some(true));
    }

    #[test]
    fn mvp_markdown_is_explicit_when_unavailable() {
        let report = FieldAvailabilityReport {
            samples: vec![FieldAvailabilitySample {
                sample: "synthetic.dem".into(),
                tick_count: 1,
                player_rows: 1,
                crosshair_values: 0,
                clip_ammo_present: 0,
                clip_ammo_nonzero: 0,
                reserve_ammo_present: 0,
                inventory_slots_nonempty: 0,
                match_clock_present: 0,
                bomb_ticks: 0,
                kill_events: 0,
                damage_events: 0,
                mvps: None,
                mvp_status: "unavailable".into(),
                attacker_blind_available: None,
                thrusmoke_available: None,
                noscope_available: None,
                assist_flash_available: None,
                bomb_event_count: 0,
            }],
            total_player_rows: 1,
            total_match_clock_ticks: 0,
            total_bomb_ticks: 0,
            total_mvp_events: 0,
            attacker_blind_available: false,
            mvp_available: false,
        };
        let markdown = mvp_availability_markdown(&report);
        assert!(markdown.contains("mvp_available: false"));
        assert!(markdown.contains("—"));
        assert!(markdown.contains("Display rule"));
    }
}
