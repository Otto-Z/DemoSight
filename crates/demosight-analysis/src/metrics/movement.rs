use crate::config::AnalysisConfig;
use crate::metrics::reaction::is_gun;
use crate::model::*;
use demosight_demo::tickstore::TickStore;
use demosight_domain::{DemoEvent, PlayerId, RoundInfo, Team, Tick, WorldPoint};
use std::collections::BTreeMap;

fn round_for(rounds: &[RoundInfo], tick: Tick) -> i32 {
    rounds
        .iter()
        .find(|r| r.contains(tick))
        .map(|r| r.number)
        .unwrap_or(0)
}

fn cell(pos: WorldPoint, grid: f32) -> (i32, i32) {
    ((pos.x / grid).floor() as i32, (pos.y / grid).floor() as i32)
}

fn finalize_distribution(distribution: &mut MovementDistribution, grid: f32) {
    let mut cells: BTreeMap<(i32, i32), (usize, f32, f32, f64)> = BTreeMap::new();
    let mut per_round: BTreeMap<i32, usize> = BTreeMap::new();
    for sample in &distribution.samples {
        let entry = cells.entry((sample.cell_x, sample.cell_y)).or_insert((
            0,
            f32::INFINITY,
            f32::NEG_INFINITY,
            0.0,
        ));
        entry.0 += 1;
        entry.1 = entry.1.min(sample.position.z);
        entry.2 = entry.2.max(sample.position.z);
        entry.3 += f64::from(sample.position.z);
        *per_round.entry(sample.round).or_default() += 1;
    }
    distribution.grid = cells
        .into_iter()
        .map(
            |((cell_x, cell_y), (count, min_z, max_z, sum_z))| GridCellSummary {
                cell_x,
                cell_y,
                count,
                min_z,
                max_z,
                mean_z: (sum_z / count.max(1) as f64) as f32,
            },
        )
        .collect();
    distribution.per_round_counts = per_round.into_iter().collect();
    let _ = grid;
}

pub fn compute_movement(
    store: &TickStore,
    player_order: &[PlayerId],
    rounds: &[RoundInfo],
    kills: &[DemoEvent],
    shots: &[DemoEvent],
    config: &AnalysisConfig,
    diagnostics: &mut Vec<AnalysisDiagnostic>,
) -> MovementAnalysis {
    let grid = config.movement_grid_hammer_units.max(1.0);
    let mut out = MovementAnalysis {
        grid_size: grid,
        standing: MovementDistribution::default(),
        deaths: MovementDistribution::default(),
        shots: MovementDistribution::default(),
        truncated: false,
    };
    // Too many samples to keep are thinned evenly over the match, so that later rounds count too.
    let candidates: usize = player_order
        .iter()
        .filter_map(|player| store.players.get(store.player_index(player)?))
        .map(|column| column.alive.iter().filter(|alive| **alive).count())
        .sum();
    let tick_step = candidates
        .div_ceil(config.max_movement_samples.max(1))
        .max(1);
    let mut total_standing = 0usize;
    for tick_index in 0..store.tick_count() {
        let tick = Tick(store.first_tick + tick_index as i32);
        for player in player_order {
            let Some(state) = store.player_row(player, tick.get()) else {
                continue;
            };
            if !state.alive || state.is_jumping {
                continue;
            }
            let Some(pos) = state
                .position
                .filter(|p| p.x.is_finite() && p.y.is_finite() && p.z.is_finite())
            else {
                continue;
            };
            total_standing += 1;
            if tick_index % tick_step != 0 {
                out.truncated = true;
                continue;
            }
            if out.standing.samples.len() >= config.max_movement_samples {
                out.truncated = true;
                continue;
            }
            let (cell_x, cell_y) = cell(pos, grid);
            out.standing.samples.push(PositionSample {
                tick,
                round: round_for(rounds, tick),
                player: player.clone(),
                team: state.team,
                position: pos,
                cell_x,
                cell_y,
                source_event_index: None,
            });
        }
    }
    for (i, kill) in kills.iter().enumerate() {
        let Some(victim) = kill.target.as_ref() else {
            continue;
        };
        let Some(state) = store.player_row(victim, kill.tick.get()) else {
            diagnostics.push(AnalysisDiagnostic::warning(
                "DEATH_POSITION_MISSING",
                Some(kill.tick),
                format!("kill #{i} victim has no TickStore row at kill tick"),
                "movement",
            ));
            continue;
        };
        let Some(pos) = state.position else { continue };
        if !pos.x.is_finite() || !pos.y.is_finite() || !pos.z.is_finite() {
            continue;
        }
        let (cell_x, cell_y) = cell(pos, grid);
        out.deaths.samples.push(PositionSample {
            tick: kill.tick,
            round: round_for(rounds, kill.tick),
            player: victim.clone(),
            team: state.team,
            position: pos,
            cell_x,
            cell_y,
            source_event_index: Some(i),
        });
    }
    for (i, shot) in shots.iter().enumerate() {
        let Some(player) = shot.actor.as_ref() else {
            continue;
        };
        // Knife swings and grenade throws raise `weapon_fire` too.
        if shot.weapon.as_deref().is_some_and(|weapon| !is_gun(weapon)) {
            continue;
        }
        let Some(state) = store.player_row(player, shot.tick.get()) else {
            continue;
        };
        let Some(pos) = state.position else { continue };
        if !pos.x.is_finite() || !pos.y.is_finite() || !pos.z.is_finite() {
            continue;
        }
        let (cell_x, cell_y) = cell(pos, grid);
        out.shots.samples.push(PositionSample {
            tick: shot.tick,
            round: round_for(rounds, shot.tick),
            player: player.clone(),
            team: state.team,
            position: pos,
            cell_x,
            cell_y,
            source_event_index: Some(i),
        });
    }
    finalize_distribution(&mut out.standing, grid);
    finalize_distribution(&mut out.deaths, grid);
    finalize_distribution(&mut out.shots, grid);
    if out.truncated {
        diagnostics.push(AnalysisDiagnostic::warning(
            "MOVEMENT_SAMPLE_LIMIT",
            None,
            format!(
                "standing samples thinned to every {tick_step} ticks: kept {} of {total_standing}",
                out.standing.samples.len()
            ),
            "movement",
        ));
    }
    let _ = Team::Unknown;
    out
}
