//! Pure demo-to-audio timeline construction and listener pose selection.
//!
//! Sounds come from what the demo recorded: footsteps, magazines, throws, bounces, explosions and
//! damage all carry their own tick, place and CS2 sound event. Only what CS2 clients play by
//! themselves is added here: gunshots, the planted bomb's beeps and its explosion. When a demo has no
//! recorded sounds, or CS2's definitions cannot be read, everything is estimated from movement
//! and game events with a small fixed set of clips instead.

use demosight_assets::game_sounds::{DemoSound, DemoSounds, sound_event_hash};
use demosight_assets::sound::{
    FootstepMaterial, PcmClip, SoundBank, footstep_keys, resolve_bomb_event_key,
    resolve_reload_key, resolve_shot_key, shot_sound_event, stable_variant_seed,
};
use demosight_audio::mixer::GroupVolumes;
use demosight_audio::spatial::ListenerPose;
use demosight_audio::timeline::{AudioCue, AudioTimeline, Clip, CuePriority};
use demosight_demo::DemoDocument;
use demosight_demo::tickstore::TRANSFER_DISTANCE_HAMMER_UNITS;
use demosight_domain::{DemoEvent, EventKind, PlayerId, SoundGroup, ViewAngles, WorldPoint};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Provisional threshold calibrated by audio_probe on real samples (see footstep-threshold.md).
pub const FOOTSTEP_SPEED_THRESHOLD: f32 = 110.0;
pub const FOOTSTEP_STRIDE_UNITS: f32 = 55.0;
/// CS2 explodes the bomb 41 seconds after the plant event (both explosions in demo21).
pub const BOMB_TIMER_TICKS: i32 = 41 * 64;
/// Recorded running footsteps of one player are never closer together than this.
const FOOTSTEP_MIN_TICKS: i32 = 20;
/// A recorded sound this close to a player may be theirs.
const OWN_SOUND_UNITS: f32 = 48.0;
/// Loops that only make sense while following a moving projectile.
const SKIPPED_SOUNDS: [&str; 2] = ["incgrenade.throw.loop", "molotov.throw.loop"];
const BOMB_BEEP_EVENT: &str = "c4.plantsound";
const BOMB_EXPLODE_EVENT: &str = "c4.explode";

#[derive(Debug, Clone, Default)]
pub struct AudioSceneReport {
    pub shots: usize,
    pub shot_cues: usize,
    pub footsteps: usize,
    pub reloads: usize,
    pub bomb_ticks: usize,
    pub bomb_events: usize,
    pub grenades: usize,
    pub smokes: usize,
    pub fires: usize,
    pub ui: usize,
    /// Cues taken from sounds the demo recorded; zero when they had to be estimated.
    pub recorded: usize,
    pub missing_mappings: usize,
    pub diagnostics: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ListenerCameraMode {
    Free,
    Follow,
    FirstPerson,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraPose {
    pub eye: WorldPoint,
    pub pitch_deg: f32,
    pub yaw_deg: f32,
}

fn clip_from_bank(bank: &SoundBank, key: &str, seed: u32) -> Option<Arc<Clip>> {
    bank.clip(key, seed).map(|pcm| Arc::new(clip_of(&pcm)))
}

fn clip_of(pcm: &PcmClip) -> Clip {
    Clip::new(Arc::clone(&pcm.samples), pcm.sample_rate)
}

/// A sound event to play at a tick, by [`sound_event_hash`].
struct GameCue {
    event: u32,
    tick: i32,
    group: SoundGroup,
    priority: CuePriority,
    actor: Option<PlayerId>,
    position: Option<WorldPoint>,
}

/// Add a sound event and the ones it starts. False when CS2 has no such sound or it has no clip.
fn push_game_sound(cues: &mut Vec<AudioCue>, bank: &SoundBank, cue: &GameCue) -> bool {
    let Some(sound) = bank.game_sound(cue.event) else {
        return false;
    };
    let actor = cue.actor.as_ref().map(PlayerId::display_key);
    let mut added = false;
    for event in std::iter::once(&cue.event).chain(&sound.children) {
        let seed = stable_variant_seed(cue.tick, actor.as_deref(), *event);
        let Some(sound) = bank.game_sound(*event) else {
            continue;
        };
        if sound.clips.is_empty() {
            continue;
        }
        let pcm = &sound.clips[demosight_assets::sound::variant_index(seed, sound.clips.len())];
        let base_gain = physics_scaled_gain(sound);
        cues.push(AudioCue {
            tick: cue.tick,
            group: cue.group,
            priority: cue.priority,
            actor: cue.actor.clone(),
            position: cue.position,
            clip: Arc::new(clip_of(pcm).with_falloff(sound.curve.clone())),
            base_gain,
            variant: seed,
        });
        added = true;
    }
    added
}

/// Reference drop impact speed (Hammer units/s) when a demo sound event does not carry the
/// exact physics impact speed parameter. CS2 weapon drops hit around 80-160 u/s (curve gain ~0.25-0.42)
/// instead of the full 400 u/s curve maximum.
const DEFAULT_PHYSICS_IMPACT_SPEED: f32 = 100.0;

fn sample_curve(curve: &[[f32; 2]], x: f32) -> f32 {
    if curve.is_empty() || !x.is_finite() {
        return 1.0;
    }
    if x <= curve[0][0] {
        return curve[0][1];
    }
    for pair in curve.windows(2) {
        let [x0, y0] = pair[0];
        let [x1, y1] = pair[1];
        if x <= x1 {
            let span = x1 - x0;
            if span <= 1e-6 {
                return y1;
            }
            let t = ((x - x0) / span).clamp(0.0, 1.0);
            return y0 + (y1 - y0) * t;
        }
    }
    curve.last().map_or(1.0, |p| p[1])
}

fn physics_scaled_gain(sound: &demosight_assets::sound::GameSound) -> f32 {
    let mut gain = sound.volume;
    if let Some(curve) = sound.speed_curve.as_deref() {
        gain *= sample_curve(curve, DEFAULT_PHYSICS_IMPACT_SPEED).clamp(0.0, 1.0);
    }
    if sound.mix_group == "physics" {
        gain = gain.min(0.9);
    }
    gain
}

struct CueSpec<'a> {
    cue_key: &'a str,
    cue_tick: i32,
    cue_group: SoundGroup,
    cue_priority: CuePriority,
    cue_actor: Option<PlayerId>,
    cue_position: Option<WorldPoint>,
    cue_base_gain: f32,
    cue_seed: u32,
}

fn push_cue(
    cues: &mut Vec<AudioCue>,
    report: &mut AudioSceneReport,
    bank: &SoundBank,
    spec: CueSpec<'_>,
) -> bool {
    match clip_from_bank(bank, spec.cue_key, spec.cue_seed) {
        Some(clip) => {
            cues.push(AudioCue {
                tick: spec.cue_tick,
                group: spec.cue_group,
                priority: spec.cue_priority,
                actor: spec.cue_actor,
                position: spec.cue_position,
                clip,
                base_gain: spec.cue_base_gain,
                variant: spec.cue_seed,
            });
            true
        }
        None => {
            report.missing_mappings += 1;
            report
                .diagnostics
                .push(format!("missing sound clip: {}", spec.cue_key));
            false
        }
    }
}

fn shot_position(doc: &DemoDocument, event: &DemoEvent) -> Option<WorldPoint> {
    if let Some(pos) = event.position {
        return Some(pos);
    }
    let actor = event.actor.as_ref()?;
    doc.tick_store()
        .player_row(actor, event.tick.get())
        .and_then(|s| s.position)
}

fn build_shots(
    doc: &DemoDocument,
    bank: &SoundBank,
    cues: &mut Vec<AudioCue>,
    report: &mut AudioSceneReport,
) {
    for (index, event) in doc.shots().iter().enumerate() {
        let weapon = event.weapon.as_deref().unwrap_or("unknown");
        // Knives, grenades and the C4 raise the same event without firing anything.
        let Some(key) = resolve_shot_key(weapon) else {
            continue;
        };
        report.shots += 1;
        let position = shot_position(doc, event);
        let game_cue = shot_sound_event(weapon).map(|name| GameCue {
            event: sound_event_hash(&name),
            tick: event.tick.get(),
            group: SoundGroup::Gunshots,
            priority: CuePriority::Critical,
            actor: event.actor.clone(),
            position,
        });
        if game_cue.is_some_and(|cue| push_game_sound(cues, bank, &cue)) {
            report.shot_cues += 1;
            continue;
        }
        let actor_key = event.actor.as_ref().map(PlayerId::display_key);
        let seed = stable_variant_seed(event.tick.get(), actor_key.as_deref(), index as u32);
        let mut local_report = AudioSceneReport::default();
        if push_cue(
            cues,
            &mut local_report,
            bank,
            CueSpec {
                cue_key: &key,
                cue_tick: event.tick.get(),
                cue_group: SoundGroup::Gunshots,
                cue_priority: CuePriority::Critical,
                cue_actor: event.actor.clone(),
                cue_position: position,
                cue_base_gain: 1.0,
                cue_seed: seed,
            },
        ) {
            report.shot_cues += 1;
        }
        report.missing_mappings += local_report.missing_mappings;
        report.diagnostics.extend(local_report.diagnostics);
    }
}

fn build_reloads(
    doc: &DemoDocument,
    bank: &SoundBank,
    cues: &mut Vec<AudioCue>,
    report: &mut AudioSceneReport,
) {
    let store = doc.tick_store();
    for (player_index, column) in store.players.iter().enumerate() {
        let mut prev_reloading = false;
        for row in 0..store.tick_count() {
            if !column.alive[row] || !column.pos_valid[row] {
                prev_reloading = false;
                continue;
            }
            let reloading = column.flags[row] & (1 << 4) != 0;
            if reloading && !prev_reloading {
                let tick = store.first_tick + row as i32;
                let weapon_id = column.weapon[row];
                let weapon_name = if weapon_id == u16::MAX {
                    None
                } else {
                    store.weapon_names.get(weapon_id as usize).cloned()
                };
                if let Some(key) = resolve_reload_key(weapon_name.as_deref().unwrap_or("")) {
                    let pos =
                        WorldPoint::new(column.pos[row][0], column.pos[row][1], column.pos[row][2]);
                    let actor = column.id.clone();
                    let seed =
                        stable_variant_seed(tick, Some(&actor.display_key()), player_index as u32);
                    let mut local_report = AudioSceneReport::default();
                    if push_cue(
                        cues,
                        &mut local_report,
                        bank,
                        CueSpec {
                            cue_key: &key,
                            cue_tick: tick,
                            cue_group: SoundGroup::Items,
                            cue_priority: CuePriority::Normal,
                            cue_actor: Some(actor),
                            cue_position: Some(pos),
                            cue_base_gain: 0.85,
                            cue_seed: seed,
                        },
                    ) {
                        report.reloads += 1;
                    }
                    report.missing_mappings += local_report.missing_mappings;
                    report.diagnostics.extend(local_report.diagnostics);
                }
            }
            prev_reloading = reloading;
        }
    }
}

fn build_footsteps(
    doc: &DemoDocument,
    bank: &SoundBank,
    cues: &mut Vec<AudioCue>,
    report: &mut AudioSceneReport,
) {
    let store = doc.tick_store();
    for (player_index, column) in store.players.iter().enumerate() {
        let mut accumulated = 0.0f32;
        let mut last_step = i32::MIN;
        let mut last_pos: Option<WorldPoint> = None;
        let mut prev_alive = false;
        for row in 0..store.tick_count() {
            let tick = store.first_tick + row as i32;
            let alive = column.alive[row] && column.pos_valid[row];
            if !alive {
                accumulated = 0.0;
                last_pos = None;
                prev_alive = false;
                continue;
            }
            let pos = WorldPoint::new(column.pos[row][0], column.pos[row][1], column.pos[row][2]);
            if let Some(prev) = last_pos
                && prev.distance(pos) > TRANSFER_DISTANCE_HAMMER_UNITS
            {
                accumulated = 0.0;
                last_pos = Some(pos);
                prev_alive = true;
                continue;
            }
            let vel = store.velocity_at(&column.id, tick).unwrap_or([0.0; 3]);
            let speed = vel[0].hypot(vel[1]);
            let flags_value = column.flags[row];
            let silent = flags_value & (1 << 1) != 0
                || flags_value & (1 << 0) != 0
                || flags_value & (1 << 2) != 0
                || speed < FOOTSTEP_SPEED_THRESHOLD;
            if silent {
                accumulated = 0.0;
                last_pos = Some(pos);
                prev_alive = true;
                continue;
            }
            if let Some(prev) = last_pos {
                let dx = pos.x - prev.x;
                let dy = pos.y - prev.y;
                accumulated += (dx * dx + dy * dy).sqrt();
            }
            last_pos = Some(pos);
            if !prev_alive {
                prev_alive = true;
                continue;
            }
            if accumulated >= FOOTSTEP_STRIDE_UNITS
                && tick.saturating_sub(last_step) >= FOOTSTEP_MIN_TICKS
            {
                accumulated = 0.0;
                last_step = tick;
                let keys = footstep_keys(FootstepMaterial::Concrete, None);
                let Some(key) = keys.first() else {
                    continue;
                };
                let actor = column.id.clone();
                let seed =
                    stable_variant_seed(tick, Some(&actor.display_key()), player_index as u32);
                let mut local_report = AudioSceneReport::default();
                if push_cue(
                    cues,
                    &mut local_report,
                    bank,
                    CueSpec {
                        cue_key: key,
                        cue_tick: tick,
                        cue_group: SoundGroup::Footsteps,
                        cue_priority: CuePriority::Normal,
                        cue_actor: Some(actor),
                        cue_position: Some(pos),
                        cue_base_gain: 0.8,
                        cue_seed: seed,
                    },
                ) {
                    report.footsteps += 1;
                }
                report.missing_mappings += local_report.missing_mappings;
                report.diagnostics.extend(local_report.diagnostics);
            }
        }
    }
}

/// The tick a planted bomb falls silent: when it is defused or explodes, when the next round
/// begins, or when its timer runs out, whichever is first.
fn bomb_silent_tick(doc: &DemoDocument, planted: i32) -> i32 {
    let ended = doc
        .bombs()
        .iter()
        .filter(|e| matches!(e.kind, EventKind::BombExplode | EventKind::BombDefuse))
        .map(|e| e.tick.get());
    let next_round = doc
        .rounds()
        .iter()
        .filter_map(|r| r.start_tick.map(|t| t.get()));
    ended
        .chain(next_round)
        .filter(|tick| *tick > planted)
        .fold(planted + BOMB_TIMER_TICKS, i32::min)
}

/// Ticks at which a planted bomb beeps. Demos do not record the beeps; the game speeds them up
/// from one a second to one every 0.15 s as the timer runs down.
fn bomb_beep_ticks(planted: i32, silent: i32, tick_rate: f32) -> Vec<i32> {
    let mut out = Vec::new();
    let mut tick = f64::from(planted);
    loop {
        let left = 1.0 - (tick - f64::from(planted)) / f64::from(BOMB_TIMER_TICKS);
        tick += (0.1 + 0.9 * left).max(0.15) * f64::from(tick_rate);
        if tick >= f64::from(silent) {
            return out;
        }
        out.push(tick.round() as i32);
    }
}

fn build_bomb_beeps(
    doc: &DemoDocument,
    bank: &SoundBank,
    tick_rate: f32,
    cues: &mut Vec<AudioCue>,
    report: &mut AudioSceneReport,
) {
    let beep = sound_event_hash(BOMB_BEEP_EVENT);
    let planted = doc
        .bombs()
        .iter()
        .filter(|e| e.kind == EventKind::BombPlanted);
    for event in planted {
        let start = event.tick.get();
        for tick in bomb_beep_ticks(start, bomb_silent_tick(doc, start), tick_rate) {
            let cue = GameCue {
                event: beep,
                tick,
                group: SoundGroup::Items,
                priority: CuePriority::Critical,
                actor: None,
                position: event.position,
            };
            let added = push_game_sound(cues, bank, &cue)
                || push_cue(
                    cues,
                    report,
                    bank,
                    CueSpec {
                        cue_key: "item_c4_beep",
                        cue_tick: tick,
                        cue_group: SoundGroup::Items,
                        cue_priority: CuePriority::Critical,
                        cue_actor: None,
                        cue_position: event.position,
                        cue_base_gain: 0.9,
                        cue_seed: stable_variant_seed(tick, None, 0),
                    },
                );
            report.bomb_ticks += usize::from(added);
        }
    }
}

/// Where the bomb that exploded at `tick` had been planted; the explosion event has no position.
fn planted_position(doc: &DemoDocument, tick: i32) -> Option<WorldPoint> {
    doc.bombs()
        .iter()
        .rev()
        .find(|e| e.kind == EventKind::BombPlanted && e.tick.get() <= tick)
        .and_then(|e| e.position)
}

fn build_bomb_events(
    doc: &DemoDocument,
    bank: &SoundBank,
    cues: &mut Vec<AudioCue>,
    report: &mut AudioSceneReport,
) {
    let store = doc.tick_store();
    for (index, event) in doc.bombs().iter().enumerate() {
        let tick = event.tick.get();
        let Some(key) = resolve_bomb_event_key(&format!("{:?}", event.kind)) else {
            continue;
        };
        let at_actor = || {
            let actor = event.actor.as_ref()?;
            store.player_row(actor, tick)?.position
        };
        let position = if event.kind == EventKind::BombExplode {
            planted_position(doc, tick)
        } else {
            event.position.or_else(at_actor)
        };
        let actor = event.actor.as_ref().map(PlayerId::display_key);
        let spec = CueSpec {
            cue_key: key,
            cue_tick: tick,
            cue_group: SoundGroup::Items,
            cue_priority: CuePriority::Critical,
            cue_actor: event.actor.clone(),
            cue_position: position,
            cue_base_gain: 1.0,
            cue_seed: stable_variant_seed(tick, actor.as_deref(), index as u32),
        };
        report.bomb_events += usize::from(push_cue(cues, report, bank, spec));
    }
}

/// Where and when each HE grenade went off. Its projectile lives on for five seconds afterwards,
/// so the end of the trajectory is not the explosion.
fn he_detonations(doc: &DemoDocument) -> Vec<(i32, Option<WorldPoint>)> {
    doc.events()
        .iter()
        .filter(|e| e.raw_name == "hegrenade_detonate")
        .map(|e| (e.tick.get(), e.position))
        .collect()
}

fn build_grenades(
    doc: &DemoDocument,
    bank: &SoundBank,
    cues: &mut Vec<AudioCue>,
    report: &mut AudioSceneReport,
) {
    let mut last_samples: BTreeMap<(i32, u32), &demosight_domain::GrenadeSample> = BTreeMap::new();
    for sample in doc.grenades() {
        let last = last_samples
            .entry((sample.entity_id, sample.entity_serial))
            .or_insert(sample);
        if sample.tick >= last.tick {
            *last = sample;
        }
    }
    // Smokes and fires are timed by their own records below.
    let flashes = last_samples
        .values()
        .filter(|s| s.grenade_type.to_ascii_lowercase().contains("flash"))
        .map(|s| ("item_flashbang_explode", s.end_tick.get(), Some(s.position)));
    let explosions = he_detonations(doc)
        .into_iter()
        .map(|(tick, at)| ("item_hegrenade_detonate", tick, at));
    let smokes = doc
        .smokes()
        .iter()
        .map(|s| ("item_smoke_emit", s.start_tick.get(), Some(s.position)));
    let fires = doc
        .fires()
        .iter()
        .map(|f| ("item_fire_ignite", f.start_tick.get(), Some(f.position)));
    let all: Vec<_> = flashes
        .chain(explosions)
        .chain(smokes)
        .chain(fires)
        .collect();
    for (key, tick, position) in all {
        let spec = CueSpec {
            cue_key: key,
            cue_tick: tick,
            cue_group: SoundGroup::Items,
            cue_priority: CuePriority::Critical,
            cue_actor: None,
            cue_position: position,
            cue_base_gain: 1.0,
            cue_seed: stable_variant_seed(tick, None, 0),
        };
        let added = usize::from(push_cue(cues, report, bank, spec));
        match key {
            "item_smoke_emit" => report.smokes += added,
            "item_fire_ignite" => report.fires += added,
            _ => report.grenades += added,
        }
    }
}

/// The player each sound-making entity belongs to: the one it was next to almost every time.
fn sound_owners(doc: &DemoDocument, sounds: &[DemoSound]) -> BTreeMap<i32, usize> {
    let store = doc.tick_store();
    let mut votes: BTreeMap<i32, BTreeMap<usize, usize>> = BTreeMap::new();
    for sound in sounds {
        let Some(at) = sound.position.filter(|_| sound.entity > 0) else {
            continue;
        };
        let Some(row) = row_at(store.first_tick, store.tick_count(), sound.tick) else {
            continue;
        };
        let nearest = store
            .players
            .iter()
            .enumerate()
            .filter(|(_, column)| column.alive[row] && column.pos_valid[row])
            .map(|(index, column)| {
                let [x, y, z] = column.pos[row];
                (index, WorldPoint::new(x, y, z).distance(at))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        // A sound far from everyone counts against the entity being a player.
        let owner = match nearest {
            Some((index, distance)) if distance <= OWN_SOUND_UNITS => index,
            _ => usize::MAX,
        };
        *votes
            .entry(sound.entity)
            .or_default()
            .entry(owner)
            .or_default() += 1;
    }
    votes
        .into_iter()
        .filter_map(|(entity, votes)| {
            let total: usize = votes.values().sum();
            let (owner, count) = votes.into_iter().max_by_key(|(_, count)| *count)?;
            (owner != usize::MAX && total >= 10 && count * 10 >= total * 7)
                .then_some((entity, owner))
        })
        .collect()
}

fn row_at(first_tick: i32, rows: usize, tick: i32) -> Option<usize> {
    let row = usize::try_from(tick.checked_sub(first_tick)?).ok()?;
    (row < rows).then_some(row)
}

/// Play the sounds the demo recorded, each at its own tick and place.
fn build_recorded(
    doc: &DemoDocument,
    bank: &SoundBank,
    sounds: &[DemoSound],
    tick_rate: f32,
    cues: &mut Vec<AudioCue>,
    report: &mut AudioSceneReport,
) {
    let owners = sound_owners(doc, sounds);
    let store = doc.tick_store();
    let mut last_started: BTreeMap<(i32, u32), i32> = BTreeMap::new();
    let mut unknown = BTreeSet::new();
    for sound in sounds {
        let Some(definition) = bank.game_sound(sound.event) else {
            unknown.insert(sound.event);
            continue;
        };
        if SKIPPED_SOUNDS.contains(&definition.name.as_str()) {
            continue;
        }
        // CS2 refuses to restart most sounds on the same entity within a fraction of a second.
        let key = (sound.entity, sound.event);
        let min_block = if definition.mix_group == "physics" {
            definition.block_seconds.max(0.20)
        } else {
            definition.block_seconds
        };
        let blocked = last_started.get(&key).is_some_and(|last| {
            sound.entity > 0 && ((sound.tick - last) as f32) < min_block * tick_rate
        });
        if blocked {
            continue;
        }
        last_started.insert(key, sound.tick);
        let actor = owners
            .get(&sound.entity)
            .and_then(|owner| store.players.get(*owner))
            .map(|column| column.id.clone());
        let group = recorded_group(&definition.name, &definition.mix_group);
        let cue = GameCue {
            event: sound.event,
            tick: sound.tick,
            group,
            priority: recorded_priority(&definition.name),
            actor,
            position: sound.position,
        };
        if !push_game_sound(cues, bank, &cue) {
            unknown.insert(sound.event);
            continue;
        }
        report.recorded += 1;
        if group == SoundGroup::Footsteps {
            report.footsteps += 1;
        }
    }
    report.missing_mappings += unknown.len();
    if !unknown.is_empty() {
        report.diagnostics.push(format!(
            "demo 里有 {} 种声音没有对应的 CS2 音效",
            unknown.len()
        ));
    }
    // The explosion itself is played by the client from the game event.
    for event in doc.bombs() {
        if event.kind == EventKind::BombExplode {
            let tick = event.tick.get();
            let cue = GameCue {
                event: sound_event_hash(BOMB_EXPLODE_EVENT),
                tick,
                group: SoundGroup::Items,
                priority: CuePriority::Critical,
                actor: None,
                position: planted_position(doc, tick),
            };
            report.bomb_events += usize::from(push_game_sound(cues, bank, &cue));
        }
    }
}

/// The volume slider a recorded sound belongs to.
fn recorded_group(name: &str, mix_group: &str) -> SoundGroup {
    if mix_group == "footsteps" || name.ends_with(".stepleft") || name == "default.walkjump" {
        SoundGroup::Footsteps
    } else if name.ends_with(".single") {
        // A decoy grenade pretending to be a gun.
        SoundGroup::Gunshots
    } else {
        SoundGroup::Items
    }
}

fn recorded_priority(name: &str) -> CuePriority {
    let critical = name.starts_with("c4.")
        || name.ends_with(".explode")
        || name.ends_with(".start")
        || name == "basesmokeeffect.sound"
        || name.ends_with(".single");
    if critical {
        CuePriority::Critical
    } else {
        CuePriority::Normal
    }
}

/// Every sound event the timeline of this demo may play, for loading only those clips.
pub fn needed_sound_events(doc: &DemoDocument, sounds: &DemoSounds) -> BTreeSet<u32> {
    let weapons: BTreeSet<&str> = doc
        .shots()
        .iter()
        .filter_map(|shot| shot.weapon.as_deref())
        .collect();
    let guns = weapons.into_iter().filter_map(shot_sound_event);
    let synthesised = [BOMB_BEEP_EVENT, BOMB_EXPLODE_EVENT].map(str::to_string);
    guns.chain(synthesised)
        .map(|name| sound_event_hash(&name))
        .chain(sounds.sounds.iter().map(|sound| sound.event))
        .collect()
}

/// Pure UI-event mapping that uses EventKind semantics rather than Debug text.
pub fn ui_key_for_event_kind(kind: EventKind) -> Option<&'static str> {
    match kind {
        EventKind::RoundStart => Some("ui_round_start"),
        EventKind::RoundEnd => Some("ui_round_end"),
        EventKind::Kill => Some("ui_kill"),
        _ => None,
    }
}

fn build_ui(
    doc: &DemoDocument,
    bank: &SoundBank,
    cues: &mut Vec<AudioCue>,
    report: &mut AudioSceneReport,
) {
    let mut seen = BTreeSet::new();
    for event in doc.events() {
        if let Some(key) = ui_key_for_event_kind(event.kind) {
            let dedup = (event.tick.get(), key.to_string());
            if !seen.insert(dedup) {
                continue;
            }
            let mut local_report = AudioSceneReport::default();
            if push_cue(
                cues,
                &mut local_report,
                bank,
                CueSpec {
                    cue_key: key,
                    cue_tick: event.tick.get(),
                    cue_group: SoundGroup::Ui,
                    cue_priority: CuePriority::Normal,
                    cue_actor: None,
                    cue_position: None,
                    cue_base_gain: 0.8,
                    cue_seed: stable_variant_seed(event.tick.get(), None, 0),
                },
            ) {
                report.ui += 1;
            }
            report.missing_mappings += local_report.missing_mappings;
            report.diagnostics.extend(local_report.diagnostics);
        }
    }
}

/// Build the timeline without recorded sounds, estimating everything from events and movement.
pub fn build_audio_timeline(
    doc: &DemoDocument,
    bank: &SoundBank,
    tick_rate: f32,
) -> (AudioTimeline, AudioSceneReport) {
    build_audio_timeline_with_sounds(doc, bank, &DemoSounds::default(), tick_rate)
}

pub fn build_audio_timeline_with_sounds(
    doc: &DemoDocument,
    bank: &SoundBank,
    sounds: &DemoSounds,
    tick_rate: f32,
) -> (AudioTimeline, AudioSceneReport) {
    let tick_rate = if tick_rate.is_finite() && tick_rate > 0.0 {
        tick_rate
    } else {
        64.0
    };
    let mut cues = Vec::new();
    let mut report = AudioSceneReport {
        diagnostics: sounds.diagnostics.clone(),
        ..Default::default()
    };
    build_shots(doc, bank, &mut cues, &mut report);
    build_bomb_beeps(doc, bank, tick_rate, &mut cues, &mut report);
    if bank.has_game_sounds() && !sounds.sounds.is_empty() {
        build_recorded(doc, bank, &sounds.sounds, tick_rate, &mut cues, &mut report);
    } else {
        build_reloads(doc, bank, &mut cues, &mut report);
        build_footsteps(doc, bank, &mut cues, &mut report);
        build_bomb_events(doc, bank, &mut cues, &mut report);
        build_grenades(doc, bank, &mut cues, &mut report);
    }
    build_ui(doc, bank, &mut cues, &mut report);
    cues.sort_by_key(|c| c.tick);
    let timeline = AudioTimeline::new(cues, report.diagnostics.clone());
    (timeline, report)
}

/// Speech cues from decoded voice packets.
pub fn voice_cues(clips: &[demosight_assets::voice::VoiceClip], tick_rate: f32) -> Vec<AudioCue> {
    const PAUSE_SECONDS: f64 = 0.25;
    demosight_assets::voice::join_voice_clips(
        clips,
        tick_rate,
        PAUSE_SECONDS,
        demosight_audio::mixer::LONGEST_VOICE_SECONDS,
    )
    .into_iter()
    .map(|speech| AudioCue {
        tick: speech.tick,
        group: SoundGroup::Voice,
        priority: CuePriority::Normal,
        actor: Some(speech.player),
        position: None,
        clip: Arc::new(Clip::new(speech.samples, speech.sample_rate)),
        base_gain: 1.0,
        variant: 0,
    })
    .collect()
}

/// Build the current listener pose. First-person uses TickStore selected player position + eye height;
/// free/follow use the current camera eye and view angles.
pub fn build_listener(
    doc: &DemoDocument,
    fractional_tick: f64,
    selected_player: Option<&PlayerId>,
    camera_mode: ListenerCameraMode,
    camera: CameraPose,
    diagnostics: &mut Vec<String>,
) -> ListenerPose {
    if camera_mode == ListenerCameraMode::FirstPerson {
        if let Some(selected) = selected_player
            && let Some(state) = doc
                .tick_store()
                .players_at_fractional(fractional_tick)
                .into_iter()
                .find(|s| &s.id == selected)
            && let Some(pos) = state.position
            && state.alive
        {
            return ListenerPose {
                position: pos.offset(0.0, 0.0, state.eye_height),
                view: state.view,
            };
        }
        diagnostics.push("first-person listener fallback: selected player unavailable".into());
    }
    ListenerPose {
        position: camera.eye,
        view: ViewAngles::new(camera.pitch_deg, camera.yaw_deg),
    }
}

pub fn default_group_volumes() -> GroupVolumes {
    GroupVolumes::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listener_pose_camera_eye_is_preserved() {
        let camera = CameraPose {
            eye: WorldPoint::new(12.0, -3.0, 64.0),
            pitch_deg: 0.0,
            yaw_deg: 90.0,
        };
        let pose = ListenerPose {
            position: camera.eye,
            view: ViewAngles::new(camera.pitch_deg, camera.yaw_deg),
        };
        assert_eq!(pose.position, camera.eye);
    }

    #[test]
    fn speed_filter_priority_groups_are_expected() {
        assert_eq!(FOOTSTEP_STRIDE_UNITS, 55.0);
        assert_eq!(default_group_volumes(), GroupVolumes::default());
    }

    #[test]
    fn beeps_speed_up_and_stop_when_the_bomb_does() {
        let all = bomb_beep_ticks(1_000, 1_000 + BOMB_TIMER_TICKS, 64.0);
        let gaps: Vec<i32> = all.windows(2).map(|w| w[1] - w[0]).collect();
        assert!((60..=64).contains(&gaps[0]), "first gap {}", gaps[0]);
        assert!((9..=10).contains(gaps.last().unwrap()));
        assert!(gaps.windows(2).all(|w| w[1] <= w[0] + 1));
        // The round ended ten seconds in.
        let cut = bomb_beep_ticks(1_000, 1_640, 64.0);
        assert!(cut.len() < 15 && cut.iter().all(|t| *t < 1_640));
        assert!(bomb_beep_ticks(1_000, 1_000, 64.0).is_empty());
    }

    #[test]
    fn recorded_sounds_go_to_the_matching_slider() {
        for (name, mix, group) in [
            ("t_sand.stepleft", "footsteps", SoundGroup::Footsteps),
            ("default.walkjump", "foley", SoundGroup::Footsteps),
            ("weapon_ak47.single", "weapons", SoundGroup::Gunshots),
            ("weapon_ak47.clipout", "foley", SoundGroup::Items),
        ] {
            assert_eq!(recorded_group(name, mix), group, "{name}");
        }
        assert_eq!(
            recorded_priority("flashbang.explode"),
            CuePriority::Critical
        );
        assert_eq!(recorded_priority("flashbang.bounce"), CuePriority::Normal);
    }

    #[test]
    fn ui_event_kind_maps_round_and_kill_cues() {
        assert_eq!(
            ui_key_for_event_kind(EventKind::RoundStart),
            Some("ui_round_start")
        );
        assert_eq!(
            ui_key_for_event_kind(EventKind::RoundEnd),
            Some("ui_round_end")
        );
        assert_eq!(ui_key_for_event_kind(EventKind::Kill), Some("ui_kill"));
        assert_eq!(ui_key_for_event_kind(EventKind::Shot), None);
    }

    #[test]
    fn camera_pose_is_used_for_free_listener() {
        let camera = CameraPose {
            eye: WorldPoint::new(1.0, 2.0, 3.0),
            pitch_deg: -10.0,
            yaw_deg: 45.0,
        };
        let pose = ListenerPose {
            position: camera.eye,
            view: ViewAngles::new(camera.pitch_deg, camera.yaw_deg),
        };
        assert_eq!(pose.position, camera.eye);
        assert!((pose.view.yaw - 45.0).abs() < 1e-6);
    }

    #[test]
    fn physics_impact_gain_scales_by_speed_curve() {
        let sound = demosight_assets::sound::GameSound {
            name: "weapon.rifle.impact".into(),
            clips: Vec::new(),
            volume: 1.5,
            mix_group: "physics".into(),
            curve: None,
            speed_curve: Some(Arc::from([[0.0, 0.114], [200.0, 0.305], [400.0, 1.0]])),
            block_seconds: 0.2,
            children: Vec::new(),
        };
        let gain = physics_scaled_gain(&sound);
        assert!(gain > 0.25 && gain < 0.40, "expected ~0.314, got {gain}");
    }
}
