//! Sounds the server recorded in a demo, and CS2's own definitions of them.
//!
//! A CS2 demo carries networked sounds in two messages: `GE_SosStartSoundEvent` gives the sound
//! event's hash and its position, and `CS_UM_WeaponSound` gives the name of a sound made by a
//! weapon in hand (magazines, throws, knives). The game resolves both through `soundevents/*.vsndevts_c`,
//! which also states each sound's files, volume and audible distance. Gunshots are not among them:
//! clients play those from the `weapon_fire` event.

use demosight_domain::WorldPoint;
use heatel::kv3::Value;
use heatel::resource::Resource;
use pbdems2::PacketMessageIter;
use pbdems2::demo::{Demo, command};
use prost::Message;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::path::Path;
use std::sync::Arc;

/// `GE_SosStartSoundEvent`.
pub const GE_SOS_START_SOUND_EVENT: u32 = 208;
/// `CS_UM_WeaponSound`.
pub const CS_UM_WEAPON_SOUND: u32 = 369;

/// The definition files that name every sound seen in demos.
pub const SOUND_EVENT_FILES: [&str; 5] = [
    "soundevents/game_sounds_footsteps.vsndevts_c",
    "soundevents/game_sounds_physics.vsndevts_c",
    "soundevents/game_sounds_player.vsndevts_c",
    "soundevents/game_sounds_weapons.vsndevts_c",
    "soundevents/game_sounds_world.vsndevts_c",
];

const SOUND_EVENT_HASH_SEED: u32 = 0x5352_4332;
/// Packed parameter holding the world position (three little-endian `f32`).
const POSITION_PARAM: u32 = 0x5a7c_ce4d;
const MAX_INHERITANCE_DEPTH: usize = 8;

/// How loud a sound is at each distance: `(distance in Hammer units, gain)`, nearest first.
pub type DistanceCurve = Arc<[[f32; 2]]>;

/// One sound the demo says was played.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DemoSound {
    pub tick: i32,
    /// [`sound_event_hash`] of the sound event's name.
    pub event: u32,
    pub entity: i32,
    pub position: Option<WorldPoint>,
}

#[derive(Debug, Clone, Default)]
pub struct DemoSounds {
    pub sounds: Vec<DemoSound>,
    pub failed_messages: usize,
    pub diagnostics: Vec<String>,
}

/// One `vsndevts` definition with its `base` already applied.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundEventDef {
    pub name: String,
    pub files: Vec<String>,
    pub volume: f32,
    pub pitch: f32,
    pub mix_group: String,
    pub curve: Option<DistanceCurve>,
    /// Impact speed -> volume gain curve when `use_impact_speed_input_volume_mapping_curve` is true.
    pub speed_curve: Option<DistanceCurve>,
    /// Seconds during which the same entity cannot start this sound again.
    pub block_seconds: f32,
    /// Sound events started together with this one, by hash.
    pub children: Vec<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct SoundEventTable {
    events: BTreeMap<u32, SoundEventDef>,
}

/// The hash Source 2 networks in place of a sound event name: MurmurHash2 of the lowercase name.
pub fn sound_event_hash(name: &str) -> u32 {
    const M: u32 = 0x5bd1_e995;
    let bytes = name.to_ascii_lowercase().into_bytes();
    let mut hash = SOUND_EVENT_HASH_SEED ^ bytes.len() as u32;
    let (chunks, tail) = bytes.as_chunks::<4>();
    for chunk in chunks {
        let mut k = u32::from_le_bytes(*chunk).wrapping_mul(M);
        k ^= k >> 24;
        hash = hash.wrapping_mul(M) ^ k.wrapping_mul(M);
    }
    if !tail.is_empty() {
        for (shift, byte) in tail.iter().enumerate() {
            hash ^= u32::from(*byte) << (8 * shift);
        }
        hash = hash.wrapping_mul(M);
    }
    hash ^= hash >> 13;
    hash = hash.wrapping_mul(M);
    hash ^ (hash >> 15)
}

impl SoundEventTable {
    /// Read the definitions from the user's own CS2 files. Nothing is written or copied.
    pub fn from_vpk(vpk: &heatel::Vpk, src: &heatel::DirSource) -> (Self, Vec<String>) {
        let mut roots = Vec::new();
        let mut failures = Vec::new();
        for path in SOUND_EVENT_FILES {
            let root = vpk
                .read_file(src, path)
                .map_err(|err| err.to_string())
                .and_then(|bytes| parse_vsndevts(&bytes));
            match root {
                Ok(root) => roots.push(root),
                Err(err) => failures.push(format!("{path}：{err}")),
            }
        }
        (Self::from_roots(&roots), failures)
    }

    /// Build the table from text KV3, for tests.
    pub fn from_kv3_text(text: &str) -> Result<Self, String> {
        let document = heatel::kv3::parse_text(text.as_bytes()).map_err(|err| err.to_string())?;
        Ok(Self::from_roots(&[document.root]))
    }

    fn from_roots(roots: &[Value]) -> Self {
        let mut raw: BTreeMap<String, &Value> = BTreeMap::new();
        for root in roots {
            for (name, value) in root.as_object().into_iter().flat_map(|o| o.iter()) {
                if value.as_object().is_some() {
                    raw.insert(name.to_ascii_lowercase(), value);
                }
            }
        }
        let events = raw
            .iter()
            .map(|(name, value)| (sound_event_hash(name), definition(name, value, &raw)))
            .collect();
        Self { events }
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn get(&self, event: u32) -> Option<&SoundEventDef> {
        self.events.get(&event)
    }

    /// `events` plus every sound event they start.
    pub fn with_children(&self, events: impl IntoIterator<Item = u32>) -> BTreeSet<u32> {
        let mut pending: Vec<u32> = events.into_iter().collect();
        let mut out = BTreeSet::new();
        while let Some(event) = pending.pop() {
            if let Some(def) = self.events.get(&event)
                && out.insert(event)
            {
                pending.extend(&def.children);
            }
        }
        out
    }
}

fn parse_vsndevts(bytes: &[u8]) -> Result<Value, String> {
    let resource = Resource::parse(bytes).map_err(|err| err.to_string())?;
    match resource.kv3(b"DATA") {
        Some(document) => Ok(document.map_err(|err| err.to_string())?.root),
        None => Err("缺少 DATA 块".into()),
    }
}

fn definition(name: &str, value: &Value, raw: &BTreeMap<String, &Value>) -> SoundEventDef {
    let mut chain = vec![value];
    while chain.len() <= MAX_INHERITANCE_DEPTH {
        let base = chain[chain.len() - 1]
            .get("base")
            .and_then(Value::as_str)
            .and_then(|base| raw.get(&base.to_ascii_lowercase()));
        match base {
            Some(base) => chain.push(base),
            None => break,
        }
    }
    let field = |key: &str| chain.iter().find_map(|value| value.get(key));
    let number = |key: &str, default: f32| {
        field(key)
            .and_then(Value::as_f64)
            .map_or(default, |n| n as f32)
    };
    let on = |key: &str| field(key).and_then(Value::as_bool).unwrap_or(false);
    SoundEventDef {
        name: name.to_string(),
        files: field("vsnd_files_track_01").map(texts).unwrap_or_default(),
        volume: number("volume", 1.0),
        pitch: number("pitch", 1.0),
        mix_group: field("mixgroup")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase(),
        // In Source 2 soundevents, `weapon.*.impact` and `defuser.Impact` omit
        // `use_distance_volume_mapping_curve` while still defining the curve; treat omission as on
        // unless explicitly set to `false`.
        curve: (field("use_distance_volume_mapping_curve")
            .and_then(Value::as_bool)
            .unwrap_or(true))
        .then(|| field("distance_volume_mapping_curve").and_then(curve_points))
        .flatten(),
        speed_curve: on("use_impact_speed_input_volume_mapping_curve")
            .then(|| field("impact_speed_input_volume_mapping_curve").and_then(curve_points))
            .flatten(),
        block_seconds: number("block_duration", 0.0),
        children: if on("enable_child_events") {
            field("soundevent_01")
                .map(texts)
                .unwrap_or_default()
                .iter()
                .map(|name| sound_event_hash(name))
                .collect()
        } else {
            Vec::new()
        },
    }
}

/// A field that is one text or a list of texts; empty ones are left out.
fn texts(value: &Value) -> Vec<String> {
    let one = std::slice::from_ref(value);
    value
        .as_array()
        .unwrap_or(one)
        .iter()
        .filter_map(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .collect()
}

fn curve_points(value: &Value) -> Option<DistanceCurve> {
    let points: Vec<[f32; 2]> = value
        .as_array()?
        .iter()
        .filter_map(|point| {
            let point = point.as_array()?;
            let distance = point.first()?.as_f64()? as f32;
            let gain = point.get(1)?.as_f64()? as f32;
            (distance.is_finite() && gain.is_finite()).then_some([distance, gain.max(0.0)])
        })
        .collect();
    let ordered = points.windows(2).all(|pair| pair[0][0] <= pair[1][0]);
    (!points.is_empty() && ordered).then(|| points.into())
}

/// Collect the sounds a demo recorded, in file order. A damaged frame or message is counted and
/// skipped; what was read before it is kept.
pub fn extract_demo_sounds(path: &Path) -> DemoSounds {
    let mut out = DemoSounds::default();
    let mapping = File::open(path)
        .map_err(|err| err.to_string())
        // SAFETY: the mapping is read-only and lives for this call only, as for voice extraction.
        .and_then(|file| unsafe { memmap2::Mmap::map(&file) }.map_err(|err| err.to_string()));
    let mapping = match mapping {
        Ok(mapping) => mapping,
        Err(err) => {
            out.diagnostics.push(format!("无法读取 demo 声音：{err}"));
            return out;
        }
    };
    let Ok(demo) = Demo::new(&mapping) else {
        out.diagnostics.push("demo 不是有效 PBDEMS2 容器".into());
        return out;
    };
    let mut scratch = Vec::new();
    let mut body = Vec::new();
    for frame in demo.commands() {
        let Ok(frame) = frame else {
            out.failed_messages += 1;
            continue;
        };
        let header = frame.header();
        if header.cmd == command::STOP {
            break;
        }
        // Full packets repeat state for seeking; the sounds in them were already sent.
        if header.cmd != command::PACKET {
            continue;
        }
        let packet = frame
            .decode_body(&mut body)
            .ok()
            .and_then(|_| awpy_proto::proto::CDemoPacket::decode(body.as_slice()).ok());
        let Some(packet) = packet else {
            out.failed_messages += 1;
            continue;
        };
        for inner in PacketMessageIter::new(packet.data.as_deref().unwrap_or_default()) {
            let Ok(inner) = inner else {
                out.failed_messages += 1;
                continue;
            };
            let message = inner.message_type();
            if !matches!(message, GE_SOS_START_SOUND_EVENT | CS_UM_WEAPON_SOUND) {
                continue;
            }
            let sound = inner
                .payload_or_copy(&mut scratch)
                .ok()
                .and_then(|payload| decode_sound(message, payload, header.tick));
            match sound {
                Some(sound) => out.sounds.push(sound),
                None => out.failed_messages += 1,
            }
        }
    }
    if out.failed_messages > 0 {
        out.diagnostics.push(format!(
            "demo 声音有 {} 处无法读取，已跳过",
            out.failed_messages
        ));
    }
    // Many weapon sounds are written twice in the same tick with the same content; that is one sound.
    let mut seen = BTreeSet::new();
    out.sounds
        .retain(|sound| sound.position.is_none() || seen.insert(identity(sound)));
    out
}

fn identity(sound: &DemoSound) -> (i32, u32, i32, [u32; 3]) {
    let at = sound.position.unwrap_or(WorldPoint::ZERO);
    let at = [at.x.to_bits(), at.y.to_bits(), at.z.to_bits()];
    (sound.tick, sound.event, sound.entity, at)
}

fn decode_sound(message: u32, payload: &[u8], tick: i32) -> Option<DemoSound> {
    if message == GE_SOS_START_SOUND_EVENT {
        let event = awpy_proto::proto::CMsgSosStartSoundEvent::decode(payload).ok()?;
        return Some(DemoSound {
            tick,
            event: event.soundevent_hash?,
            entity: event.source_entity_index.unwrap_or(-1),
            position: event.packed_params.as_deref().and_then(packed_position),
        });
    }
    let sound = awpy_proto::proto::CcsUsrMsgWeaponSound::decode(payload).ok()?;
    let position = WorldPoint::new(sound.origin_x?, sound.origin_y?, sound.origin_z?);
    Some(DemoSound {
        tick,
        event: sound_event_hash(&sound.sound?),
        entity: sound.entidx.unwrap_or(-1),
        position: finite(position),
    })
}

/// Packed parameters are `[hash: u32][type: u8][size: u8][zero: u8][size bytes]`, repeated.
fn packed_position(mut data: &[u8]) -> Option<WorldPoint> {
    while data.len() >= 7 {
        let hash = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        let size = usize::from(data[5]);
        let value = data.get(7..7 + size)?;
        if hash == POSITION_PARAM && size == 12 {
            let axis = |at: usize| {
                f32::from_le_bytes([value[at], value[at + 1], value[at + 2], value[at + 3]])
            };
            return finite(WorldPoint::new(axis(0), axis(4), axis(8)));
        }
        data = &data[7 + size..];
    }
    None
}

fn finite(point: WorldPoint) -> Option<WorldPoint> {
    (point.x.is_finite() && point.y.is_finite() && point.z.is_finite()).then_some(point)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_match_the_ones_seen_in_a_demo() {
        // Networked for concrete footsteps in a 2026-12 FACEIT demo.
        assert_eq!(sound_event_hash("T_Concrete.StepLeft"), 4_163_677_892);
        assert_eq!(sound_event_hash("ct_tile.stepleft"), 2_061_955_732);
    }

    #[test]
    fn definitions_inherit_and_keep_children() {
        let table = SoundEventTable::from_kv3_text(
            r#"<!-- kv3 encoding:text:version{e21c7f3c-8a33-41c5-9977-a76d3a32aa0d} format:generic:version{7412167c-06e9-4698-aff2-e63eb59037e7} -->
{
    "Base.Step" =
    {
        type = "csgo_mega"
        volume = 0.5
        mixgroup = "Footsteps"
        use_distance_volume_mapping_curve = true
        distance_volume_mapping_curve = [ [ 0.0, 1.0, 0.0, 0.0, 2.0, 3.0, ], [ 1000.0, 0.0, 0.0, 0.0, 2.0, 3.0, ], ]
        block_duration = 0.15
    }
    "T_Sand.StepLeft" =
    {
        base = "Base.Step"
        volume = 0.9
        vsnd_files_track_01 = [ "sounds/a.vsnd", "sounds/b.vsnd", ]
        enable_child_events = true
        soundevent_01 = "Child.Sound"
    }
    "Child.Sound" = { vsnd_files_track_01 = "sounds/c.vsnd" soundevent_01 = "" }
}
"#,
        )
        .unwrap();
        let event = sound_event_hash("t_sand.stepleft");
        let def = table.get(event).unwrap();
        assert_eq!(def.files, ["sounds/a.vsnd", "sounds/b.vsnd"]);
        assert_eq!((def.volume, def.block_seconds), (0.9, 0.15));
        assert_eq!(def.mix_group, "footsteps");
        assert_eq!(def.curve.as_deref(), Some(&[[0.0, 1.0], [1000.0, 0.0]][..]));
        let all = table.with_children([event, 7]);
        assert_eq!(all.len(), 2);
        assert!(all.contains(&sound_event_hash("Child.Sound")));
    }

    #[test]
    fn packed_position_skips_other_params_and_rejects_short_data() {
        let mut data = Vec::new();
        data.extend_from_slice(&0xd91b_e141u32.to_le_bytes());
        data.extend_from_slice(&[8, 4, 0, 1, 2, 3, 4]);
        data.extend_from_slice(&POSITION_PARAM.to_le_bytes());
        data.extend_from_slice(&[9, 12, 0]);
        for axis in [1.5f32, -2.0, 64.0] {
            data.extend_from_slice(&axis.to_le_bytes());
        }
        let found = packed_position(&data).unwrap();
        assert_eq!((found.x, found.y, found.z), (1.5, -2.0, 64.0));
        for cut in 0..data.len() {
            assert_eq!(packed_position(&data[..cut]), None);
        }
    }

    #[test]
    fn physics_impact_keeps_distance_curve_when_toggle_is_omitted_and_parses_speed_curve() {
        let table = SoundEventTable::from_kv3_text(
            r#"<!-- kv3 encoding:text:version{e21c7f3c-8a33-41c5-9977-a76d3a32aa0d} format:generic:version{7412167c-06e9-4698-aff2-e63eb59037e7} -->
{
    "weapon.Rifle.Impact" =
    {
        type = "csgo_mega"
        volume = 1.5
        mixgroup = "Physics"
        block_duration = 0.2
        use_impact_speed_input_volume_mapping_curve = true
        distance_volume_mapping_curve = [ [ 0.0, 1.0 ], [ 1200.0, 0.0 ] ]
        impact_speed_input_volume_mapping_curve = [ [ 0.0, 0.114 ], [ 200.0, 0.3 ], [ 400.0, 1.0 ] ]
        vsnd_files_track_01 = "sounds/physics/weapons/weapon_rifle_impact_02.vsnd"
    }
    "No.Curve" =
    {
        type = "csgo_mega"
        use_distance_volume_mapping_curve = false
        distance_volume_mapping_curve = [ [ 0.0, 1.0 ], [ 100.0, 0.0 ] ]
        vsnd_files_track_01 = "sounds/a.vsnd"
    }
}
"#,
        )
        .unwrap();
        let rifle = table.get(sound_event_hash("weapon.rifle.impact")).unwrap();
        assert_eq!(
            rifle.curve.as_deref(),
            Some(&[[0.0, 1.0], [1200.0, 0.0]][..])
        );
        assert_eq!(
            rifle.speed_curve.as_deref(),
            Some(&[[0.0, 0.114], [200.0, 0.3], [400.0, 1.0]][..])
        );
        let disabled = table.get(sound_event_hash("no.curve")).unwrap();
        assert!(disabled.curve.is_none());
    }

    #[test]
    fn missing_or_foreign_files_are_reported_not_fatal() {
        let path = std::env::temp_dir().join(format!("otto-not-a-demo-{}", std::process::id()));
        assert!(extract_demo_sounds(&path).sounds.is_empty());
        std::fs::write(&path, b"not a demo").unwrap();
        let out = extract_demo_sounds(&path);
        assert!(out.sounds.is_empty() && !out.diagnostics.is_empty());
        std::fs::remove_file(&path).unwrap();
    }
}
