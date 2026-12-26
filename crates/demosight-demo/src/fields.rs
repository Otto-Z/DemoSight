//! Field-name probes and raw per-tick player field extraction.
//!
//! This module is deliberately the only place that knows entity field paths and
//! optional fallback parsers. It never produces game events, rounds, or a
//! second full-document representation.

use awpy::Parser as AwpyParser;
use awpy_proto::proto::{CBaseUserCmdPb, CDemoUserCmd, CUserCmdBasePb, CsgoUserCmdPb};
use demosight_domain::{PlayerId, Team, Tick, WorldPoint};
use pbdems2::demo::command::USER_CMD;
use pbdems2::entity::FieldValue;
use pbdems2::{MappedDemo, PropertyFilter};
use prost::Message;
use serde::Serialize;
use std::path::Path;

use crate::hudstore::Hands;
use crate::{DemoError, Result};

pub const PLAYER_PAWN_CLASS: &str = "CCSPlayerPawn";
pub const PLAYER_CONTROLLER_CLASS: &str = "CCSPlayerController";
pub const ORIGIN_PATH: &str = "CBodyComponent.m_skeletonInstance.m_vecOrigin";
pub const VELOCITY_PATHS: [&str; 3] = [
    "m_vecVelocity.m_vecX",
    "m_vecVelocity.m_vecY",
    "m_vecVelocity.m_vecZ",
];
pub const DEFAULT_TICK_INTERVAL: f32 = 1.0 / 64.0;

/// Bit flags stored in the unified flags column.
pub mod flags {
    pub const CROUCHED: u16 = 1 << 0;
    pub const WALKING: u16 = 1 << 1;
    pub const AIRBORNE: u16 = 1 << 2;
    pub const SCOPED: u16 = 1 << 3;
    pub const RELOADING: u16 = 1 << 4;
    pub const DEFUSING: u16 = 1 << 5;
    pub const HAS_BOMB: u16 = 1 << 6;
    pub const HAS_DEFUSER: u16 = 1 << 7;
    pub const HAS_HELMET: u16 = 1 << 8;

    pub fn has(bits: u16, flag: u16) -> bool {
        bits & flag != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum FieldOwner {
    Pawn,
    Controller,
    UserCommand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum FieldSource {
    Pbdems2,
    LaihoEDemoparser,
    NotRecorded,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum FieldState {
    Present,
    Absent,
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResolvedField {
    pub owner: FieldOwner,
    pub requested: String,
    pub resolved_path: Option<String>,
    pub packed_key: Option<u64>,
    pub state: FieldState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldAvailability {
    pub field: String,
    pub owner: FieldOwner,
    pub source: FieldSource,
    pub state: FieldState,
    pub resolved_path: Option<String>,
    pub observed_values: u64,
    pub nonzero_values: u64,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RawPlayerTick {
    pub tick: Tick,
    pub id: PlayerId,
    pub team: Team,
    pub alive: bool,
    pub position: Option<WorldPoint>,
    pub velocity: Option<[f32; 3]>,
    pub eye: [f32; 2],
    pub eye_height: Option<f32>,
    /// From 0, standing, to 1, crouched.
    pub duck: Option<f32>,
    pub punch: Option<[f32; 2]>,
    pub buttons: Option<u64>,
    pub flags: u16,
    pub weapon_id: Option<u16>,
    pub health: Option<i32>,
    pub armor: Option<i32>,
    pub money: Option<i32>,
    pub equipment_value: Option<i32>,
    pub flash_remaining: Option<f32>,
    pub fov: Option<u8>,
    pub reloading: bool,
    pub crosshair_code: Option<String>,
    pub usercmd_mouse: Option<[i32; 2]>,
    pub clip_ammo: Option<u16>,
    pub reserve_ammo: Option<u16>,
    pub inventory: Vec<u16>,
    pub grenade_counts: [u8; 5],
    /// Controller `m_iMVPs` (official per-player MVP count) when the field is
    /// present. `None` means the schema did not expose the field.
    pub mvp_count: Option<u32>,
}

/// Raw match-clock and bomb state sampled at one tick.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RawMatchClock {
    pub round_time_remaining_ticks: Option<u16>,
    pub bomb_planted: bool,
    pub bomb_countdown_ticks: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FieldProbeReport {
    pub sample: String,
    pub tick_rate: f32,
    pub first_tick: Option<i32>,
    pub last_tick: Option<i32>,
    pub tick_count: usize,
    pub player_row_count: usize,
    pub field_paths: Vec<ResolvedField>,
    pub availability: Vec<FieldAvailability>,
    pub first_rows: Vec<RawPlayerTick>,
    pub usercmd_frames: usize,
    pub usercmd_decoded_mouse_frames: usize,
    pub weapon_names: Vec<String>,
    pub diagnostics: Vec<String>,
}

#[derive(Default)]
struct ProbeStats {
    field_paths: Vec<ResolvedField>,
    availability: Vec<FieldAvailability>,
    first_rows: Vec<RawPlayerTick>,
    tick_count: usize,
    player_row_count: usize,
    first_tick: Option<i32>,
    last_tick: Option<i32>,
    weapon_names: Vec<String>,
    diagnostics: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct PawnKeys {
    team: Option<u64>,
    controller: Option<u64>,
    original_controller: Option<u64>,
    pos_cell: [Option<u64>; 3],
    pos_offset: [Option<u64>; 3],
    velocity: [Option<u64>; 3],
    eye: Option<u64>,
    view_offset: Option<u64>,
    view_offset_z: Option<u64>,
    punch: Option<u64>,
    buttons: Option<u64>,
    raw_flags: Option<u64>,
    health: Option<u64>,
    armor: Option<u64>,
    equipment_value: Option<u64>,
    flash: Option<u64>,
    fov: Option<u64>,
    crouched: Option<u64>,
    duck: Option<u64>,
    walking: Option<u64>,
    scoped: Option<u64>,
    defusing: Option<u64>,
    has_helmet: Option<u64>,
    has_defuser: Option<u64>,
    has_bomb: Option<u64>,
    active_weapon: Option<u64>,
    reloading_on_pawn: Option<u64>,
    my_weapons_count: Option<u64>,
    my_weapons: Vec<Option<u64>>,
    grenade_ammo: [Option<u64>; 5],
    left_handed: Option<u64>,
    hands_offset: [Option<u64>; 3],
    hands_fov: Option<u64>,
}

impl PawnKeys {
    pub(crate) fn resolve(ctx: &awpy::Context) -> Self {
        let ser = ctx.serializers().get(PLAYER_PAWN_CLASS);
        let key = |path: &str| ser.and_then(|s| s.resolve_field_key(path));
        let origin = |suffix: &str| key(&format!("{ORIGIN_PATH}.{suffix}"));
        let view_offset = resolve_first(
            ctx,
            PLAYER_PAWN_CLASS,
            &["m_vecViewOffset", "m_vecViewOffset.m_vecZ"],
        );
        let buttons = resolve_first(
            ctx,
            PLAYER_PAWN_CLASS,
            &[
                "m_pMovementServices.m_nButtonDownMaskPrev",
                "m_nButtonDownMaskPrev",
                "m_pMovementServices.m_nButtons",
                "m_nButtons",
                "m_pMovementServices.m_nToggleButtonDownMask",
            ],
        );
        let fov = resolve_first(
            ctx,
            PLAYER_PAWN_CLASS,
            &[
                "m_pCameraServices.m_iFOV",
                "m_iFOV",
                "m_pCameraServices.m_iFOVStart",
                "m_iFOVStart",
            ],
        );
        let view_offset_key = view_offset
            .as_ref()
            .map(|(_, key)| *key)
            .or_else(|| key("m_vecViewOffset"));
        Self {
            team: key("m_iTeamNum"),
            controller: key("m_hController"),
            original_controller: key("m_hOriginalController"),
            pos_cell: [origin("m_cellX"), origin("m_cellY"), origin("m_cellZ")],
            pos_offset: [origin("m_vecX"), origin("m_vecY"), origin("m_vecZ")],
            velocity: VELOCITY_PATHS.map(&key),
            eye: key("m_angEyeAngles"),
            view_offset: view_offset_key,
            view_offset_z: key("m_vecViewOffset.m_vecZ"),
            punch: resolve_first(
                ctx,
                PLAYER_PAWN_CLASS,
                &[
                    "m_aimPunchAngle",
                    "m_pAimPunchServices.m_predictableBaseAngle",
                    "m_pAimPunchServices.m_unpredictableBaseAngle",
                ],
            )
            .map(|(_, key)| key),
            buttons: buttons.as_ref().map(|(_, k)| *k),
            raw_flags: key("m_fFlags"),
            health: key("m_iHealth"),
            armor: key("m_ArmorValue"),
            equipment_value: key("m_unCurrentEquipmentValue"),
            flash: key("m_flFlashDuration"),
            fov: fov.as_ref().map(|(_, k)| *k),
            crouched: key("m_pMovementServices.m_bDucked"),
            duck: key("m_pMovementServices.m_flDuckAmount"),
            walking: key("m_bIsWalking"),
            scoped: key("m_bIsScoped"),
            defusing: key("m_bIsDefusing"),
            has_helmet: key("m_pItemServices.m_bHasHelmet"),
            has_defuser: key("m_pItemServices.m_bHasDefuser"),
            has_bomb: resolve_first(
                ctx,
                PLAYER_PAWN_CLASS,
                &["m_bHasBomb", "m_pItemServices.m_bHasBomb"],
            )
            .map(|(_, key)| key),
            active_weapon: key("m_pWeaponServices.m_hActiveWeapon"),
            reloading_on_pawn: key("m_bInReload"),
            my_weapons_count: key("m_pWeaponServices.m_hMyWeapons"),
            my_weapons: (0..64)
                .map(|i| key(&format!("m_pWeaponServices.m_hMyWeapons.{i}")))
                .collect(),
            grenade_ammo: [13usize, 14, 15, 16, 17]
                .map(|slot| key(&format!("m_pWeaponServices.m_iAmmo.{slot}"))),
            left_handed: key("m_bLeftHanded"),
            hands_offset: ["X", "Y", "Z"].map(|axis| key(&format!("m_flViewmodelOffset{axis}"))),
            hands_fov: key("m_flViewmodelFOV"),
        }
    }
}

#[derive(Clone)]
pub(crate) struct ControllerKeys {
    steamid: Option<u64>,
    money: Option<u64>,
    crosshair: Option<u64>,
    mvps: Option<u64>,
    player_pawn: Option<u64>,
}

impl ControllerKeys {
    pub(crate) fn resolve(ctx: &awpy::Context) -> Self {
        let ser = ctx.serializers().get(PLAYER_CONTROLLER_CLASS);
        let key = |path: &str| ser.and_then(|s| s.resolve_field_key(path));
        Self {
            steamid: key("m_steamID"),
            money: key("m_pInGameMoneyServices.m_iAccount"),
            crosshair: key("m_szCrosshairCodes"),
            mvps: key("m_iMVPs"),
            player_pawn: key("m_hPlayerPawn"),
        }
    }
}

fn resolve_first(ctx: &awpy::Context, class: &str, candidates: &[&str]) -> Option<(String, u64)> {
    let ser = ctx.serializers().get(class)?;
    for candidate in candidates {
        if let Some(key) = ser.resolve_field_key(candidate) {
            let path = ser
                .field_name_for_key(key)
                .unwrap_or_else(|| (*candidate).to_string());
            return Some((path, key));
        }
    }
    None
}

/// Discover any crosshair-related fields on the controller serializer by schema name.
pub fn discover_crosshair(ctx: &awpy::Context) -> Vec<(String, u64)> {
    let Some(ser) = ctx.serializers().get(PLAYER_CONTROLLER_CLASS) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for field in &ser.fields {
        let base = full_field_name(field.send_node.as_deref(), &field.var_name);
        if base.to_ascii_lowercase().contains("crosshair")
            && let Some(key) = ser.resolve_field_key(&base)
            && seen.insert(key)
        {
            paths.push((
                ser.field_name_for_key(key).unwrap_or_else(|| base.clone()),
                key,
            ));
        }
        if let Some(child) = &field.field_serializer {
            collect_nested_crosshair(ser, child, &base, 1, &mut seen, &mut paths);
        }
    }
    paths.sort_by(|a, b| a.0.cmp(&b.0));
    paths
}

fn collect_nested_crosshair(
    root: &pbdems2::entity::Serializer,
    ser: &pbdems2::entity::Serializer,
    prefix: &str,
    depth: usize,
    seen: &mut std::collections::BTreeSet<u64>,
    out: &mut Vec<(String, u64)>,
) {
    if depth > 7 {
        return;
    }
    for field in &ser.fields {
        let local = full_field_name(field.send_node.as_deref(), &field.var_name);
        let prefixed = format!("{prefix}.{local}");
        for candidate in [prefixed.as_str(), local.as_str()] {
            if candidate.to_ascii_lowercase().contains("crosshair")
                && let Some(key) = root.resolve_field_key(candidate)
                && seen.insert(key)
            {
                out.push((
                    root.field_name_for_key(key)
                        .unwrap_or_else(|| candidate.to_string()),
                    key,
                ));
            }
        }
        if let Some(child) = &field.field_serializer {
            let next = if root.resolve_field_key(&prefixed).is_some() {
                prefixed
            } else {
                local
            };
            collect_nested_crosshair(root, child, &next, depth + 1, seen, out);
        }
    }
}

fn full_field_name(send_node: Option<&str>, var_name: &str) -> String {
    match (send_node.filter(|s| !s.is_empty()), var_name.is_empty()) {
        (Some(node), false) => format!("{node}.{var_name}"),
        (Some(node), true) => node.to_string(),
        (None, false) => var_name.to_string(),
        (None, true) => String::new(),
    }
}

fn value_i64(value: &FieldValue) -> Option<i64> {
    match value {
        FieldValue::I32(v) => Some(i64::from(*v)),
        FieldValue::I64(v) => Some(*v),
        FieldValue::U32(v) => Some(i64::from(*v)),
        FieldValue::U64(v) => i64::try_from(*v).ok(),
        FieldValue::F32(v) => Some(*v as i64),
        _ => None,
    }
}

fn value_u64(value: &FieldValue) -> Option<u64> {
    match value {
        FieldValue::U32(v) => Some(u64::from(*v)),
        FieldValue::U64(v) => Some(*v),
        FieldValue::I32(v) => u64::try_from(*v).ok(),
        FieldValue::I64(v) => u64::try_from(*v).ok(),
        _ => None,
    }
}

fn value_f32(value: &FieldValue) -> Option<f32> {
    match value {
        FieldValue::F32(v) => Some(*v),
        FieldValue::I32(v) => Some(*v as f32),
        FieldValue::I64(v) => Some(*v as f32),
        FieldValue::U32(v) => Some(*v as f32),
        FieldValue::U64(v) => Some(*v as f32),
        _ => None,
    }
}

fn value_bool(value: &FieldValue) -> Option<bool> {
    match value {
        FieldValue::Bool(v) => Some(*v),
        FieldValue::I32(v) => Some(*v != 0),
        FieldValue::I64(v) => Some(*v != 0),
        FieldValue::U32(v) => Some(*v != 0),
        FieldValue::U64(v) => Some(*v != 0),
        _ => None,
    }
}

fn field_int(entity: &pbdems2::entity::Entity, key: Option<u64>) -> Option<i64> {
    entity.field_value(key).and_then(value_i64)
}

fn field_f32(entity: &pbdems2::entity::Entity, key: Option<u64>) -> Option<f32> {
    entity.field_value(key).and_then(value_f32)
}

fn field_bool(entity: &pbdems2::entity::Entity, key: Option<u64>) -> Option<bool> {
    entity.field_value(key).and_then(value_bool)
}

fn find_entity_by_class<'a>(
    entities: &'a pbdems2::entity::EntityContainer,
    class_name: &str,
) -> Option<&'a pbdems2::entity::Entity> {
    entities
        .iter()
        .map(|(_, entity)| entity)
        .find(|entity| entity.active && entity.class_name.as_ref() == class_name)
}

fn find_entity_containing<'a>(
    entities: &'a pbdems2::entity::EntityContainer,
    class_name: &str,
) -> Option<&'a pbdems2::entity::Entity> {
    entities
        .iter()
        .map(|(_, entity)| entity)
        .find(|entity| entity.class_name.as_ref().contains(class_name))
}

fn raw_value(entity: &pbdems2::entity::Entity, key: Option<u64>) -> Option<&FieldValue> {
    key.and_then(|key| entity.fields.get(&key))
}

fn read_i64(entity: &pbdems2::entity::Entity, key: Option<u64>) -> Option<i64> {
    raw_value(entity, key).and_then(value_i64)
}

fn read_u64(entity: &pbdems2::entity::Entity, key: Option<u64>) -> Option<u64> {
    raw_value(entity, key).and_then(value_u64)
}

pub(crate) fn read_f32(entity: &pbdems2::entity::Entity, key: Option<u64>) -> Option<f32> {
    raw_value(entity, key).and_then(value_f32)
}

pub(crate) fn read_bool(entity: &pbdems2::entity::Entity, key: Option<u64>) -> Option<bool> {
    raw_value(entity, key).and_then(value_bool)
}

pub(crate) fn read_vec3(entity: &pbdems2::entity::Entity, key: Option<u64>) -> Option<[f32; 3]> {
    match raw_value(entity, key)? {
        FieldValue::Vector3(v) | FieldValue::QAngle(v) => Some(*v),
        FieldValue::Vector2(v) => Some([v[0], v[1], 0.0]),
        FieldValue::FloatVector(v) if v.len() >= 3 => Some([v[0], v[1], v[2]]),
        _ => None,
    }
}

fn controller_for<'a>(
    pawn: &pbdems2::entity::Entity,
    entities: &'a pbdems2::entity::EntityContainer,
    keys: &PawnKeys,
    ctrl_keys: &ControllerKeys,
) -> Option<&'a pbdems2::entity::Entity> {
    let resolve = |key: Option<u64>| {
        pawn.get_handle(key)
            .and_then(|handle| entities.get_by_handle(handle))
            .filter(|entity| entity.class_name.as_ref() == PLAYER_CONTROLLER_CLASS)
    };
    resolve(keys.controller)
        .or_else(|| resolve(keys.original_controller))
        .or_else(|| {
            let pawn_key = ctrl_keys.player_pawn?;
            entities
                .iter()
                .filter(|(_, entity)| {
                    entity.active && entity.class_name.as_ref() == PLAYER_CONTROLLER_CLASS
                })
                .find(|(_, ctl)| {
                    ctl.get_handle(Some(pawn_key))
                        .and_then(|h| entities.get_by_handle(h))
                        .is_some_and(|owner| owner.id() == pawn.id())
                })
                .map(|(_, entity)| entity)
        })
}

const ITEM_DEFINITION_PATH: &str = "m_AttributeManager.m_Item.m_iItemDefinitionIndex";
const SUBCLASS_PATH: &str = "m_nSubclassID";

/// All CS2 knife variants that share `CKnife*` entity classes.
const KNIFE_VARIANTS: &[(u32, u32, &str)] = &[
    (41, 338_620_472, "knifegg"),
    (42, 294_910_436, "knife"),
    (59, 1_058_568_214, "knife_t"),
    (80, 839_540_137, "knife_ghost"),
    (500, 3_933_374_535, "bayonet"),
    (503, 3_787_235_507, "knife_css"),
    (505, 4_046_390_180, "knife_flip"),
    (506, 2_047_704_618, "knife_gut"),
    (507, 1_731_408_398, "knife_karambit"),
    (508, 1_638_561_588, "knife_m9_bayonet"),
    (509, 2_282_479_884, "knife_tactical"),
    (512, 3_412_259_219, "knife_falchion"),
    (514, 2_511_498_851, "knife_survival_bowie"),
    (515, 1_353_709_123, "knife_butterfly"),
    (516, 4_269_888_884, "knife_push"),
    (517, 1_105_782_941, "knife_cord"),
    (518, 275_962_944, "knife_canis"),
    (519, 1_338_637_359, "knife_ursus"),
    (520, 3_230_445_913, "knife_gypsy_jackknife"),
    (521, 3_206_681_373, "knife_outdoor"),
    (522, 2_595_277_776, "knife_stiletto"),
    (523, 4_029_975_521, "knife_widowmaker"),
    (525, 365_028_728, "knife_skeleton"),
    (526, 3_845_286_452, "knife_kukri"),
];

/// The weapons that share an entity class: item definition, subclass id and name of each.
fn weapon_variants(class: &str) -> Option<&'static [(u32, u32, &'static str)]> {
    Some(match class {
        "CDEagle" | "CWeaponRevolver" => {
            &[(1, 628_863_847, "deagle"), (64, 966_714_057, "revolver")]
        }
        "CWeaponM4A1" | "CWeaponM4A1Silencer" => &[
            (16, 2_746_029_779, "m4a1"),
            (60, 4_152_478_990, "m4a1_silencer"),
        ],
        "CWeaponHKP2000" | "CWeaponUSPSilencer" => &[
            (32, 1_721_431_921, "hkp2000"),
            (61, 2_343_690_088, "usp_silencer"),
        ],
        "CWeaponMP7" | "CWeaponMP5SD" => &[(33, 10_406_947, "mp7"), (23, 45_975_715, "mp5sd")],
        "CWeaponP250" => &[(36, 1_573_262_270, "p250"), (63, 3_464_182_751, "cz75a")],
        knife if knife.starts_with("CKnife") => KNIFE_VARIANTS,
        _ => return None,
    })
}

/// Resolve a shared weapon/knife class to its specific name using item definition first,
/// then subclass id as fallback.
pub fn resolve_weapon_variant_name(
    class: &str,
    definition: Option<u64>,
    subclass: Option<u64>,
) -> Option<&'static str> {
    let variants = weapon_variants(class)?;
    variants
        .iter()
        .find(|(def, _, _)| definition == Some(u64::from(*def)))
        .or_else(|| {
            variants
                .iter()
                .find(|(_, sub, _)| subclass == Some(u64::from(*sub)))
        })
        .map(|(_, _, name)| *name)
}

pub(crate) fn weapon_lookup_name(
    ctx: &awpy::Context,
    entity: &pbdems2::entity::Entity,
) -> Option<&'static str> {
    let class = entity.class_name.as_ref();
    let fallback = awpy::weapon_info(class)?.name;
    let ser = ctx.serializers().get(class);
    let definition = ser
        .and_then(|s| s.resolve_field_key(ITEM_DEFINITION_PATH))
        .and_then(|key| entity.get_u64(Some(key)));
    let subclass = ser
        .and_then(|s| s.resolve_field_key(SUBCLASS_PATH))
        .and_then(|key| entity.get_u64(Some(key)));
    Some(resolve_weapon_variant_name(class, definition, subclass).unwrap_or(fallback))
}

struct AvailabilityBuilder {
    entries: Vec<FieldAvailability>,
}

impl AvailabilityBuilder {
    fn from_context(ctx: &awpy::Context) -> Self {
        let pawn_ser = ctx.serializers().get(PLAYER_PAWN_CLASS);
        let ctrl_ser = ctx.serializers().get(PLAYER_CONTROLLER_CLASS);
        let resolve = |ser: Option<&pbdems2::entity::Serializer>, path: &str| {
            let key = ser.and_then(|s| s.resolve_field_key(path))?;
            Some((
                key,
                ser?.field_name_for_key(key)
                    .unwrap_or_else(|| path.to_string()),
            ))
        };
        let mut entries = Vec::new();
        fn add(
            entries: &mut Vec<FieldAvailability>,
            field: &str,
            owner: FieldOwner,
            resolved: Option<(u64, String)>,
            note: &str,
        ) {
            let state = if resolved.is_some() {
                FieldState::Present
            } else {
                FieldState::Absent
            };
            entries.push(FieldAvailability {
                field: field.to_string(),
                owner,
                source: FieldSource::Pbdems2,
                state,
                resolved_path: resolved.map(|(_, path)| path),
                observed_values: 0,
                nonzero_values: 0,
                note: note.to_string(),
            });
        }
        add(
            &mut entries,
            "buttons",
            FieldOwner::Pawn,
            resolve(pawn_ser, "m_pMovementServices.m_nButtonDownMaskPrev")
                .or_else(|| resolve(pawn_ser, "m_nButtonDownMaskPrev"))
                .or_else(|| resolve(pawn_ser, "m_pMovementServices.m_nButtons"))
                .or_else(|| resolve(pawn_ser, "m_nButtons"))
                .or_else(|| resolve(pawn_ser, "m_pMovementServices.m_nToggleButtonDownMask")),
            "held-button mask requested; schema may only expose m_nToggleButtonDownMask",
        );
        add(
            &mut entries,
            "punch",
            FieldOwner::Pawn,
            resolve(pawn_ser, "m_aimPunchAngle")
                .or_else(|| resolve(pawn_ser, "m_pAimPunchServices.m_predictableBaseAngle"))
                .or_else(|| resolve(pawn_ser, "m_pAimPunchServices.m_unpredictableBaseAngle")),
            "m_aimPunchAngle pitch/yaw degrees",
        );
        add(
            &mut entries,
            "view_offset",
            FieldOwner::Pawn,
            resolve(pawn_ser, "m_vecViewOffset")
                .or_else(|| resolve(pawn_ser, "m_vecViewOffset.m_vecZ")),
            "m_vecViewOffset Z component used as eye height",
        );
        add(
            &mut entries,
            "fov",
            FieldOwner::Pawn,
            resolve(pawn_ser, "m_pCameraServices.m_iFOV").or_else(|| resolve(pawn_ser, "m_iFOV")),
            "m_iFOV raw integer field (camera service path)",
        );
        add(
            &mut entries,
            "flash_duration",
            FieldOwner::Pawn,
            resolve(pawn_ser, "m_flFlashDuration"),
            "m_flFlashDuration replicated duration (not a computed remaining counter)",
        );
        let crosshairs = discover_crosshair(ctx);
        if crosshairs.is_empty() {
            entries.push(FieldAvailability {
                field: "crosshair_code".to_string(),
                owner: FieldOwner::Controller,
                source: FieldSource::Pbdems2,
                state: FieldState::Absent,
                resolved_path: None,
                observed_values: 0,
                nonzero_values: 0,
                note: "no crosshair-related field in CCSPlayerController schema".to_string(),
            });
        } else {
            for (path, _key) in crosshairs {
                entries.push(FieldAvailability {
                    field: "crosshair_code".to_string(),
                    owner: FieldOwner::Controller,
                    source: FieldSource::Pbdems2,
                    state: FieldState::Present,
                    resolved_path: Some(path),
                    observed_values: 0,
                    nonzero_values: 0,
                    note: "controller crosshair field discovered by schema".to_string(),
                });
            }
        }
        for (field, owner, path, note) in [
            (
                "eye_angles",
                FieldOwner::Pawn,
                "m_angEyeAngles",
                "pitch/yaw",
            ),
            (
                "position",
                FieldOwner::Pawn,
                ORIGIN_PATH,
                "cell + in-cell offset",
            ),
            (
                "velocity",
                FieldOwner::Pawn,
                "m_vecVelocity.m_vecX",
                "Hammer units/s",
            ),
            ("health", FieldOwner::Pawn, "m_iHealth", "health"),
            ("armor", FieldOwner::Pawn, "m_ArmorValue", "armor"),
            (
                "money",
                FieldOwner::Controller,
                "m_pInGameMoneyServices.m_iAccount",
                "controller account",
            ),
            ("flags", FieldOwner::Pawn, "m_fFlags", "movement flags"),
        ] {
            let ser = if owner == FieldOwner::Pawn {
                pawn_ser
            } else {
                ctrl_ser
            };
            add(&mut entries, field, owner, resolve(ser, path), note);
        }
        Self { entries }
    }
}

fn observe_availability(entries: &mut [FieldAvailability], row: &RawPlayerTick) {
    for entry in entries {
        let value_present = match entry.field.as_str() {
            "buttons" => row.buttons.is_some(),
            "punch" => row.punch.is_some(),
            "view_offset" => row.eye_height.is_some(),
            "fov" => row.fov.is_some(),
            "flash_duration" => row.flash_remaining.is_some(),
            "crosshair_code" => row.crosshair_code.as_ref().is_some_and(|s| !s.is_empty()),
            "eye_angles" => row.eye != [0.0, 0.0],
            "position" => row.position.is_some(),
            "velocity" => row.velocity.is_some(),
            "health" => row.health.is_some(),
            "armor" => row.armor.is_some(),
            "money" => row.money.is_some(),
            "flags" => row.flags != 0,
            _ => false,
        };
        if value_present {
            entry.observed_values += 1;
            let nonzero = match entry.field.as_str() {
                "buttons" => row.buttons.is_some_and(|v| v != 0),
                "punch" => row.punch.is_some_and(|v| v != [0.0, 0.0]),
                "view_offset" => row.eye_height.is_some_and(|v| v != 0.0),
                "fov" => row.fov.is_some_and(|v| v != 0),
                "flash_duration" => row.flash_remaining.is_some_and(|v| v != 0.0),
                "crosshair_code" => row.crosshair_code.as_ref().is_some_and(|s| !s.is_empty()),
                "eye_angles" => row.eye != [0.0, 0.0],
                "position" => row.position.is_some(),
                "velocity" => row.velocity.is_some_and(|v| v != [0.0; 3]),
                "health" => row.health.is_some_and(|v| v != 0),
                "armor" => row.armor.is_some_and(|v| v != 0),
                "money" => row.money.is_some_and(|v| v != 0),
                "flags" => row.flags != 0,
                _ => false,
            };
            if nonzero {
                entry.nonzero_values += 1;
            }
        }
    }
}

pub(crate) fn replay_player_rows(
    path: &Path,
    on_tick: impl FnMut(&awpy::Context, &PawnKeys, &ControllerKeys, &mut WeaponRegistry),
) -> Result<(f32, Option<i32>, Vec<String>)> {
    replay_player_rows_from_parser(path, on_tick, false)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TickRateInfo {
    pub tick_rate: f32,
    pub source: TickRateSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TickRateSource {
    DemoHeader,
    Fallback64,
}

/// Read the tick interval from the demo initialization stream without replaying
/// entities. A demo with no finite positive interval is reported explicitly as
/// `Fallback64` (and is never silently presented as header data).
pub fn read_tick_rate(path: &Path) -> Result<TickRateInfo> {
    let parser = AwpyParser::from_file(path).map_err(|e| DemoError::Parse(e.to_string()))?;
    parser
        .verify()
        .map_err(|e| DemoError::Invalid(e.to_string()))?;
    let init = parser
        .parse_init()
        .map_err(|e| DemoError::Parse(e.to_string()))?;
    Ok(tick_rate_from_context(&init))
}

pub(crate) fn tick_rate_from_context(ctx: &awpy::Context) -> TickRateInfo {
    let rate = 1.0_f32 / ctx.tick_interval();
    if rate.is_finite() && rate > 0.0 {
        TickRateInfo {
            tick_rate: rate,
            source: TickRateSource::DemoHeader,
        }
    } else {
        TickRateInfo {
            tick_rate: 64.0,
            source: TickRateSource::Fallback64,
        }
    }
}

fn replay_player_rows_from_parser(
    path: &Path,
    mut on_tick: impl FnMut(&awpy::Context, &PawnKeys, &ControllerKeys, &mut WeaponRegistry),
    _keep_parser: bool,
) -> Result<(f32, Option<i32>, Vec<String>)> {
    let parser = AwpyParser::from_file(path).map_err(|e| DemoError::Parse(e.to_string()))?;
    let _ = &parser;
    let init = parser
        .parse_init()
        .map_err(|e| DemoError::Parse(e.to_string()))?;
    let tick_rate = tick_rate_from_context(&init).tick_rate;
    let keys = PawnKeys::resolve(&init);
    let ctrl_keys = ControllerKeys::resolve(&init);
    let filter = build_player_filter(&init);
    let mut last_tick: Option<i32> = None;
    let mut weapons = WeaponRegistry::default();
    parser
        .run_to_end_with_properties(Some(&filter), |ctx| {
            last_tick = Some(last_tick.map_or(ctx.tick(), |v| v.max(ctx.tick())));
            on_tick(ctx, &keys, &ctrl_keys, &mut weapons);
        })
        .map_err(|e| DemoError::Parse(e.to_string()))?;
    Ok((tick_rate, last_tick, weapons.names))
}

pub(crate) fn build_player_filter(ctx: &awpy::Context) -> PropertyFilter {
    let pawn_ser = ctx.serializers().get(PLAYER_PAWN_CLASS);
    let find = |path: &str| {
        pawn_ser
            .and_then(|ser| ser.resolve_field_key(path))
            .is_some()
    };
    let mut pawn_paths: Vec<String> = vec![
        "m_iTeamNum".into(),
        "m_hController".into(),
        "m_hOriginalController".into(),
        "m_flFlashDuration".into(),
        "m_angEyeAngles".into(),
        "m_pMovementServices.m_nButtonDownMaskPrev".into(),
        "m_pMovementServices.m_nButtons".into(),
        "m_pMovementServices.m_nToggleButtonDownMask".into(),
        "m_nButtonDownMaskPrev".into(),
        "m_nButtons".into(),
        "m_aimPunchAngle".into(),
        "m_pAimPunchServices.m_predictableBaseAngle".into(),
        "m_pAimPunchServices.m_unpredictableBaseAngle".into(),
        "m_vecViewOffset".into(),
        "m_vecViewOffset.m_vecZ".into(),
        "m_pCameraServices.m_iFOV".into(),
        "m_iFOV".into(),
        "m_fFlags".into(),
        "m_iHealth".into(),
        "m_ArmorValue".into(),
        "m_unCurrentEquipmentValue".into(),
        "m_bIsWalking".into(),
        "m_bIsScoped".into(),
        "m_bIsDefusing".into(),
        "m_bInReload".into(),
        "m_bHasBomb".into(),
        "m_pMovementServices.m_bDucked".into(),
        "m_pMovementServices.m_flDuckAmount".into(),
        "m_pItemServices.m_bHasHelmet".into(),
        "m_pItemServices.m_bHasDefuser".into(),
        "m_pWeaponServices.m_hActiveWeapon".into(),
        "m_pWeaponServices.m_hMyWeapons".into(),
        "m_pWeaponServices.m_iAmmo".into(),
        "CBodyComponent.m_skeletonInstance.m_vecOrigin.m_cellX".into(),
        "CBodyComponent.m_skeletonInstance.m_vecOrigin.m_cellY".into(),
        "CBodyComponent.m_skeletonInstance.m_vecOrigin.m_cellZ".into(),
        "CBodyComponent.m_skeletonInstance.m_vecOrigin.m_vecX".into(),
        "CBodyComponent.m_skeletonInstance.m_vecOrigin.m_vecY".into(),
        "CBodyComponent.m_skeletonInstance.m_vecOrigin.m_vecZ".into(),
        ORIGIN_PATH.into(),
        "m_vecVelocity".into(),
        "m_bLeftHanded".into(),
        "m_flViewmodelOffsetX".into(),
        "m_flViewmodelOffsetY".into(),
        "m_flViewmodelOffsetZ".into(),
        "m_flViewmodelFOV".into(),
    ];
    for prefix in ["m_vecViewOffset", "m_vecVelocity"] {
        for suffix in ["", ".m_vecX", ".m_vecY", ".m_vecZ"] {
            let path = format!("{prefix}{suffix}");
            if find(&path) {
                pawn_paths.push(path);
            }
        }
    }
    for index in 0..64 {
        let path = format!("m_pWeaponServices.m_hMyWeapons.{index}");
        if find(&path) {
            pawn_paths.push(path);
        }
    }
    for slot in [13usize, 14, 15, 16, 17] {
        let path = format!("m_pWeaponServices.m_iAmmo.{slot}");
        if find(&path) {
            pawn_paths.push(path);
        }
    }
    pawn_paths.retain(|path| !path.is_empty());
    pawn_paths.sort();
    pawn_paths.dedup();
    let mut controller_paths: Vec<String> = vec![
        "m_steamID".into(),
        "m_iszPlayerName".into(),
        "m_pInGameMoneyServices.m_iAccount".into(),
        "m_hPlayerPawn".into(),
        "m_iTeamNum".into(),
        "m_szCrosshairCodes".into(),
        "m_iMVPs".into(),
    ];
    controller_paths.extend(discover_crosshair(ctx).into_iter().map(|(p, _)| p));
    controller_paths.sort();
    controller_paths.dedup();
    let mut classes: Vec<(String, Vec<String>)> = vec![
        (PLAYER_PAWN_CLASS.to_string(), pawn_paths),
        (PLAYER_CONTROLLER_CLASS.to_string(), controller_paths),
        (
            "CCSGameRulesProxy".to_string(),
            vec![
                "m_pGameRules".into(),
                "m_pGameRules.m_iRoundTime".into(),
                "m_pGameRules.m_bBombPlanted".into(),
                "m_pGameRules.m_fRoundStartTime".into(),
                "m_pGameRules.m_flGameStartTime".into(),
                "m_pGameRules.m_bFreezePeriod".into(),
                "m_pGameRules.m_bWarmupPeriod".into(),
                "m_pGameRules.m_totalRoundsPlayed".into(),
                "m_pGameRules.m_iRoundWinStatus".into(),
            ],
        ),
        (
            "CCSGameRules".to_string(),
            vec![
                "m_iRoundTime".into(),
                "m_bBombPlanted".into(),
                "m_fRoundStartTime".into(),
                "m_flGameStartTime".into(),
                "m_bFreezePeriod".into(),
                "m_bWarmupPeriod".into(),
                "m_totalRoundsPlayed".into(),
                "m_iRoundWinStatus".into(),
            ],
        ),
        (
            "CPlantedC4".to_string(),
            vec![
                "m_bBombTicking".into(),
                "m_flC4Blow".into(),
                "m_flTimerLength".into(),
            ],
        ),
        (
            crate::fires::INFERNO_CLASS.to_string(),
            crate::fires::paths(ctx),
        ),
    ];
    for (class, ser) in ctx.serializers().iter() {
        if class.contains("Weapon")
            || weapon_variants(class).is_some()
            || class == "CCSPlayer_WeaponServices"
            || class.contains("GameRules")
            || class.contains("PlantedC4")
        {
            let mut paths = Vec::new();
            for field in &ser.fields {
                let name = full_field_name(field.send_node.as_deref(), &field.var_name);
                if name == "m_iClip1"
                    || name == "m_iClip2"
                    || name == "m_bInReload"
                    || name == "m_pReserveAmmo"
                    || name == "m_pWeaponServices"
                    || name == "m_hMyWeapons"
                    || name == "m_hActiveWeapon"
                    || name == "m_iAmmo"
                    || name == "m_iRoundTime"
                    || name == "m_bBombPlanted"
                    || name == "m_flC4Blow"
                    || name == "m_flTimerLength"
                    || name == "m_flGameStartTime"
                    || name == "m_fRoundStartTime"
                    || name == "m_bFreezePeriod"
                    || name == "m_bWarmupPeriod"
                    || name == "m_bBombTicking"
                    || name == "m_pGameRules"
                {
                    paths.push(name);
                }
            }
            if class.contains("Weapon") {
                for path in ["m_pReserveAmmo.0", "m_pReserveAmmo.1"] {
                    if ser.resolve_field_key(path).is_some() {
                        paths.push(path.to_string());
                    }
                }
            }
            // Without these a weapon that shares its class with another, such as the M4A1-S,
            // goes by the other one's name.
            if weapon_variants(class).is_some() {
                for path in [ITEM_DEFINITION_PATH, SUBCLASS_PATH] {
                    if ser.resolve_field_key(path).is_some() {
                        paths.push(path.to_string());
                    }
                }
            }
            if awpy::weapon_info(class).is_some() {
                paths.extend(crate::loose::paths(ser));
            }
            paths.sort();
            paths.dedup();
            if !paths.is_empty() {
                classes.push((class.to_string(), paths));
            }
        }
    }
    PropertyFilter::new(ctx.serializers(), classes)
}

#[derive(Default)]
struct WeaponClassKeys {
    definition: Option<u64>,
    subclass: Option<u64>,
    clip1: Option<u64>,
    reserve_primary: Option<u64>,
    reserve_secondary: Option<u64>,
    reserve_legacy: Option<u64>,
    reloading: Option<u64>,
}

/// Per-parse weapon name table and serializer key cache. Eliminates both the
/// cross-parse global mutex race and millions of per-tick schema lookups.
#[derive(Default)]
pub(crate) struct WeaponRegistry {
    pub(crate) names: Vec<String>,
    ids: std::collections::HashMap<&'static str, u16>,
    class_keys: std::collections::HashMap<String, WeaponClassKeys>,
}

impl WeaponRegistry {
    pub(crate) fn register(&mut self, name: &'static str) -> u16 {
        if let Some(&id) = self.ids.get(name) {
            return id;
        }
        let id = u16::try_from(self.names.len()).unwrap_or(u16::MAX);
        self.names.push(name.to_string());
        self.ids.insert(name, id);
        id
    }

    fn keys_for(&mut self, ctx: &awpy::Context, class: &str) -> &WeaponClassKeys {
        if !self.class_keys.contains_key(class) {
            let ser = ctx.serializers().get(class);
            let k = |path: &str| ser.and_then(|s| s.resolve_field_key(path));
            self.class_keys.insert(
                class.to_string(),
                WeaponClassKeys {
                    definition: k(ITEM_DEFINITION_PATH),
                    subclass: k(SUBCLASS_PATH),
                    clip1: k("m_iClip1"),
                    reserve_primary: k("m_pReserveAmmo.0"),
                    reserve_secondary: k("m_pReserveAmmo.1"),
                    reserve_legacy: k("m_iPrimaryReserveAmmo")
                        .or_else(|| k("m_iSecondaryReserveAmmo")),
                    reloading: k("m_bInReload"),
                },
            );
        }
        &self.class_keys[class]
    }

    fn lookup_name(
        &mut self,
        ctx: &awpy::Context,
        entity: &pbdems2::entity::Entity,
    ) -> Option<&'static str> {
        let class = entity.class_name.as_ref();
        let fallback = awpy::weapon_info(class)?.name;
        let keys = self.keys_for(ctx, class);
        let definition = keys.definition.and_then(|key| entity.get_u64(Some(key)));
        let subclass = keys.subclass.and_then(|key| entity.get_u64(Some(key)));
        Some(resolve_weapon_variant_name(class, definition, subclass).unwrap_or(fallback))
    }
}

fn active_weapon_name(
    ctx: &awpy::Context,
    keys: &PawnKeys,
    _row: &RawPlayerTick,
) -> Option<String> {
    for (_, pawn) in ctx.entities().iter() {
        if !pawn.active || pawn.class_name.as_ref() != PLAYER_PAWN_CLASS {
            continue;
        }
        let weapon = pawn
            .get_handle(keys.active_weapon)
            .and_then(|handle| ctx.entities().get_by_handle(handle))?;
        return weapon_lookup_name(ctx, weapon).map(str::to_string);
    }
    None
}

fn identity(
    pawn: &pbdems2::entity::Entity,
    controller: Option<&pbdems2::entity::Entity>,
    keys: &ControllerKeys,
) -> PlayerId {
    let steam_id = controller
        .and_then(|controller| read_u64(controller, keys.steamid))
        .filter(|id| *id != 0);
    let entity = controller.map_or(pawn.index, |controller| controller.index);
    PlayerId::new(steam_id, Some(entity))
}

/// The hands of every player who has them set up.
pub(crate) fn read_hands(
    ctx: &awpy::Context,
    keys: &PawnKeys,
    ctrl_keys: &ControllerKeys,
    mut on_hands: impl FnMut(PlayerId, Hands),
) {
    let entities = ctx.entities();
    for (_, pawn) in entities.iter() {
        if !pawn.active || pawn.class_name.as_ref() != PLAYER_PAWN_CLASS {
            continue;
        }
        // Without an angle the rest has not been sent either.
        let Some(fov) = read_f32(pawn, keys.hands_fov).filter(|fov| (30.0..=120.0).contains(fov))
        else {
            continue;
        };
        let offset = keys
            .hands_offset
            .map(|key| read_f32(pawn, key).unwrap_or(0.0).clamp(-10.0, 10.0));
        let hands = Hands {
            is_left: read_bool(pawn, keys.left_handed).unwrap_or(false),
            offset,
            fov,
        };
        let controller = controller_for(pawn, entities, keys, ctrl_keys);
        on_hands(identity(pawn, controller, ctrl_keys), hands);
    }
}

pub(crate) fn read_player_rows(
    ctx: &awpy::Context,
    keys: &PawnKeys,
    ctrl_keys: &ControllerKeys,
    weapons: &mut WeaponRegistry,
    mut on_row: impl FnMut(&RawPlayerTick),
) {
    let tick = ctx.tick();
    let entities = ctx.entities();
    for (_, pawn) in entities.iter() {
        if !pawn.active || pawn.class_name.as_ref() != PLAYER_PAWN_CLASS {
            continue;
        }
        let team_number = read_i64(pawn, keys.team).unwrap_or(0);
        if team_number <= 0 {
            continue;
        }
        let controller = controller_for(pawn, entities, keys, ctrl_keys);
        let id = identity(pawn, controller, ctrl_keys);
        let team = Team::from_side(Some(awpy::team_name(team_number)));

        let position = if keys.pos_offset[0].is_some_and(|k| pawn.fields.contains_key(&k)) {
            let coord = |axis: usize| {
                let cell = read_i64(pawn, keys.pos_cell[axis]).unwrap_or(0) as i32;
                let offset = read_f32(pawn, keys.pos_offset[axis]).unwrap_or(0.0);
                awpy::cell_to_world(cell, offset)
            };
            Some(WorldPoint::new(coord(0), coord(1), coord(2)))
        } else {
            None
        };
        let velocity = if keys
            .velocity
            .iter()
            .all(|k| k.is_some_and(|k| pawn.fields.contains_key(&k)))
        {
            Some([
                read_f32(pawn, keys.velocity[0]).unwrap_or(0.0),
                read_f32(pawn, keys.velocity[1]).unwrap_or(0.0),
                read_f32(pawn, keys.velocity[2]).unwrap_or(0.0),
            ])
        } else {
            None
        };
        let eye = read_vec3(pawn, keys.eye)
            .map(|v| [v[0], v[1]])
            .unwrap_or([0.0, 0.0]);
        let eye_height = if let Some(v) = read_vec3(pawn, keys.view_offset) {
            Some(v[2])
        } else {
            read_f32(pawn, keys.view_offset_z)
        };
        let punch = read_vec3(pawn, keys.punch).map(|v| [v[0], v[1]]);
        let buttons = read_u64(pawn, keys.buttons);
        let raw_flags = read_u64(pawn, keys.raw_flags);
        let health = read_i64(pawn, keys.health).and_then(|v| i32::try_from(v).ok());
        let armor = read_i64(pawn, keys.armor).and_then(|v| i32::try_from(v).ok());
        let equipment_value =
            read_i64(pawn, keys.equipment_value).and_then(|v| i32::try_from(v).ok());
        let flash_remaining = read_f32(pawn, keys.flash);
        let fov = read_i64(pawn, keys.fov).and_then(|v| u8::try_from(v.clamp(0, 255)).ok());
        let crouched = read_bool(pawn, keys.crouched).unwrap_or(false);
        let walking = read_bool(pawn, keys.walking).unwrap_or(false);
        let scoped = read_bool(pawn, keys.scoped).unwrap_or(false);
        let defusing = read_bool(pawn, keys.defusing).unwrap_or(false);
        let has_helmet = read_bool(pawn, keys.has_helmet).unwrap_or(false);
        let has_defuser = read_bool(pawn, keys.has_defuser).unwrap_or(false);
        let active = pawn
            .get_handle(keys.active_weapon)
            .and_then(|h| entities.get_by_handle(h));
        let mut grenade_counts = [0u8; 5];
        let mut fallback_grenades = [0u8; 5];
        let mut slot_inventory = [u16::MAX; 8];
        let my_weapons_count = read_i64(pawn, keys.my_weapons_count)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0)
            .min(keys.my_weapons.len());
        for weapon_key in keys.my_weapons.iter().take(my_weapons_count) {
            if let Some(weapon) = pawn
                .get_handle(*weapon_key)
                .and_then(|handle| entities.get_by_handle(handle))
                .filter(|weapon| weapon.active)
                && let Some(name) = weapons.lookup_name(ctx, weapon)
            {
                let id = weapons.register(name);
                let category = demosight_domain::classify_weapon(name);
                match category {
                    demosight_domain::WeaponCategory::GrenadeHe => {
                        fallback_grenades[0] = fallback_grenades[0].saturating_add(1);
                    }
                    demosight_domain::WeaponCategory::Flashbang => {
                        fallback_grenades[1] = fallback_grenades[1].saturating_add(1);
                    }
                    demosight_domain::WeaponCategory::Smoke => {
                        fallback_grenades[2] = fallback_grenades[2].saturating_add(1);
                    }
                    demosight_domain::WeaponCategory::Molotov
                    | demosight_domain::WeaponCategory::Incendiary => {
                        fallback_grenades[3] = fallback_grenades[3].saturating_add(1);
                    }
                    demosight_domain::WeaponCategory::Decoy => {
                        fallback_grenades[4] = fallback_grenades[4].saturating_add(1);
                    }
                    _ => {}
                }
                let slot = match category {
                    demosight_domain::WeaponCategory::Rifle
                    | demosight_domain::WeaponCategory::Sniper
                    | demosight_domain::WeaponCategory::Smg
                    | demosight_domain::WeaponCategory::Shotgun => Some(0),
                    demosight_domain::WeaponCategory::Pistol => Some(1),
                    demosight_domain::WeaponCategory::Melee => Some(2),
                    demosight_domain::WeaponCategory::C4 => Some(3),
                    demosight_domain::WeaponCategory::GrenadeHe => Some(4),
                    demosight_domain::WeaponCategory::Flashbang => Some(5),
                    demosight_domain::WeaponCategory::Smoke => Some(6),
                    demosight_domain::WeaponCategory::Molotov
                    | demosight_domain::WeaponCategory::Incendiary
                    | demosight_domain::WeaponCategory::Decoy => Some(7),
                    demosight_domain::WeaponCategory::Other => None,
                };
                if let Some(slot) = slot
                    && slot_inventory[slot] == u16::MAX
                {
                    slot_inventory[slot] = id;
                }
            }
        }
        let mut grenade_ammo_present = false;
        for (target, key) in keys.grenade_ammo.iter().enumerate() {
            if let Some(value) = read_i64(pawn, *key) {
                grenade_ammo_present = true;
                grenade_counts[target] = value.clamp(0, i64::from(u8::MAX)) as u8;
            }
        }
        if !grenade_ammo_present {
            grenade_counts = fallback_grenades;
        }
        let (active_clip, active_name, reserve_ammo, weapon_reloading) = match active {
            Some(weapon) => {
                let wkeys = weapons.keys_for(ctx, weapon.class_name.as_ref());
                let clip = field_int(weapon, wkeys.clip1)
                    .and_then(|v| u16::try_from(v.clamp(-1, i64::from(u16::MAX))).ok());
                let reserve = field_int(weapon, wkeys.reserve_primary)
                    .or_else(|| field_int(weapon, wkeys.reserve_secondary))
                    .or_else(|| field_int(weapon, wkeys.reserve_legacy))
                    .and_then(|v| u16::try_from(v.clamp(0, i64::from(u16::MAX))).ok());
                let reloading = read_bool(weapon, wkeys.reloading);
                let name = weapons.lookup_name(ctx, weapon);
                (clip, name, reserve, reloading)
            }
            None => (None, None, None, None),
        };
        let active_weapon_id = active_name.map(|n| weapons.register(n));
        let reloading = weapon_reloading
            .or_else(|| read_bool(pawn, keys.reloading_on_pawn))
            .unwrap_or(false);
        let mut has_bomb = read_bool(pawn, keys.has_bomb).unwrap_or(false);
        if !has_bomb {
            let count = read_i64(pawn, keys.my_weapons_count)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(0)
                .min(keys.my_weapons.len());
            has_bomb = keys.my_weapons[..count].iter().any(|key| {
                pawn.get_handle(*key)
                    .and_then(|h| entities.get_by_handle(h))
                    .is_some_and(|w| w.class_name.as_ref() == "CC4")
            });
        }
        let mut flags = 0u16;
        if crouched {
            flags |= flags::CROUCHED;
        }
        if walking {
            flags |= flags::WALKING;
        }
        if raw_flags.is_some_and(|v| v & 1 == 0) {
            flags |= flags::AIRBORNE;
        }
        if scoped {
            flags |= flags::SCOPED;
        }
        if reloading {
            flags |= flags::RELOADING;
        }
        if defusing {
            flags |= flags::DEFUSING;
        }
        if has_bomb {
            flags |= flags::HAS_BOMB;
        }
        if has_defuser {
            flags |= flags::HAS_DEFUSER;
        }
        if has_helmet {
            flags |= flags::HAS_HELMET;
        }
        let money = controller
            .and_then(|c| read_i64(c, ctrl_keys.money))
            .and_then(|v| i32::try_from(v).ok());
        let mvp_count = controller
            .and_then(|c| read_i64(c, ctrl_keys.mvps))
            .and_then(|v| u32::try_from(v.max(0)).ok());
        let crosshair_code = controller.and_then(|c| {
            let key = ctrl_keys.crosshair?;
            let value = c.field_value(Some(key))?;
            match value {
                FieldValue::String(bytes) if !bytes.is_empty() => {
                    Some(String::from_utf8_lossy(bytes).into_owned())
                }
                FieldValue::String(_) => None,
                FieldValue::U64(v) if *v != 0 => Some(v.to_string()),
                FieldValue::U32(v) if *v != 0 => Some(v.to_string()),
                FieldValue::I64(v) if *v != 0 => Some(v.to_string()),
                FieldValue::I32(v) if *v != 0 => Some(v.to_string()),
                _ => None,
            }
        });
        let row = RawPlayerTick {
            tick: Tick(tick),
            id,
            team,
            alive: health.unwrap_or(0) > 0,
            position,
            velocity,
            eye,
            eye_height,
            duck: read_f32(pawn, keys.duck),
            punch,
            buttons,
            flags,
            weapon_id: active_weapon_id,
            health,
            armor,
            money,
            equipment_value,
            flash_remaining,
            fov,
            reloading,
            crosshair_code,
            usercmd_mouse: None,
            clip_ammo: active_clip,
            reserve_ammo,
            inventory: slot_inventory.to_vec(),
            grenade_counts,
            mvp_count,
        };
        on_row(&row);
    }
}

/// Pure conversion of a remaining game-time interval into HUD ticks.
fn remaining_ticks(seconds: f32, tick_rate: f32) -> Option<u16> {
    if !seconds.is_finite() || seconds < 0.0 || !tick_rate.is_finite() || tick_rate <= 0.0 {
        return None;
    }
    let ticks = (seconds * tick_rate)
        .round()
        .clamp(0.0, f32::from(u16::MAX));
    Some(ticks as u16)
}

/// Pure round-clock calculation used by the HUD.
///
/// `CCSGameRules.m_iRoundTime` is the round's configured total duration in
/// seconds, not a remaining-time counter. The authoritative elapsed clock is
/// `m_flGameStartTime + tick / tick_rate`; `m_fRoundStartTime` is the game
/// time at which the current round starts. During freeze time the full round
/// duration remains. Warmup has no meaningful round timer and is reported as
/// unknown rather than showing the warmup sentinel (`999`).
fn round_clock_ticks(
    round_seconds: Option<i64>,
    round_start: Option<f32>,
    game_start: Option<f32>,
    tick: i32,
    tick_rate: f32,
    freeze: Option<bool>,
    warmup: Option<bool>,
) -> Option<u16> {
    if warmup == Some(true) {
        return None;
    }
    let round_seconds = round_seconds.filter(|seconds| *seconds >= 0)?;
    let round_start = round_start?;
    let game_start = game_start?;
    let now = game_start + tick as f32 / tick_rate;
    let elapsed = now - round_start;
    let remaining = if freeze == Some(true) {
        // During freeze time `m_fRoundStartTime` is the future live start;
        // the HUD shows the full configured round time until live play begins.
        round_seconds as f32
    } else {
        round_seconds as f32 - elapsed
    };
    remaining_ticks(remaining.max(0.0), tick_rate)
}

/// Stateful match-clock tracker. `CCSGameRulesProxy` updates
/// `m_flGameStartTime` during warmup/restarts, so the first value is retained
/// as the absolute game-time anchor while `m_fRoundStartTime` tracks the
/// current round. `CPlantedC4.m_flC4Blow` is an absolute game time and is
/// converted with the same anchor.
#[derive(Debug, Default)]
struct GameRulesKeys {
    round_seconds: Option<u64>,
    round_start: Option<u64>,
    game_start: Option<u64>,
    freeze: Option<u64>,
    warmup: Option<u64>,
    bomb_planted: Option<u64>,
}

#[derive(Debug, Default)]
struct PlantedC4Keys {
    ticking: Option<u64>,
    blow: Option<u64>,
}

#[derive(Debug, Default)]
pub(crate) struct MatchClockTracker {
    game_start_anchor: Option<f32>,
    last_c4_ticking: bool,
    rules_keys: Option<(String, GameRulesKeys)>,
    c4_keys: Option<(String, PlantedC4Keys)>,
}

impl MatchClockTracker {
    pub(crate) fn read(&mut self, ctx: &awpy::Context) -> RawMatchClock {
        let interval = if ctx.tick_interval().is_finite() && ctx.tick_interval() > 0.0 {
            ctx.tick_interval()
        } else {
            DEFAULT_TICK_INTERVAL
        };
        let tick_rate = 1.0_f32 / interval;
        let tick = ctx.tick();
        let mut round_time_remaining_ticks = None;
        let mut bomb_planted = false;
        let mut bomb_countdown_ticks = None;

        let rules = find_entity_by_class(ctx.entities(), "CCSGameRulesProxy")
            .or_else(|| find_entity_containing(ctx.entities(), "GameRules"));
        if let Some(rules) = rules {
            let class = rules.class_name.as_ref();
            if self
                .rules_keys
                .as_ref()
                .is_none_or(|(cached, _)| cached != class)
            {
                let ser = ctx.serializers().get(class);
                let key = |path: &str| ser.and_then(|s| s.resolve_field_key(path));
                self.rules_keys = Some((
                    class.to_string(),
                    GameRulesKeys {
                        round_seconds: key("m_pGameRules.m_iRoundTime")
                            .or_else(|| key("m_iRoundTime")),
                        round_start: key("m_pGameRules.m_fRoundStartTime")
                            .or_else(|| key("m_fRoundStartTime")),
                        game_start: key("m_pGameRules.m_flGameStartTime")
                            .or_else(|| key("m_flGameStartTime")),
                        freeze: key("m_pGameRules.m_bFreezePeriod")
                            .or_else(|| key("m_bFreezePeriod")),
                        warmup: key("m_pGameRules.m_bWarmupPeriod")
                            .or_else(|| key("m_bWarmupPeriod")),
                        bomb_planted: key("m_pGameRules.m_bBombPlanted")
                            .or_else(|| key("m_bBombPlanted")),
                    },
                ));
            }
            let rkeys = &self.rules_keys.as_ref().unwrap().1;
            let round_seconds = field_int(rules, rkeys.round_seconds);
            let round_start = field_f32(rules, rkeys.round_start);
            let game_start = field_f32(rules, rkeys.game_start);
            if let Some(game_start) = game_start {
                self.game_start_anchor.get_or_insert(game_start);
            }
            let freeze = field_bool(rules, rkeys.freeze);
            let warmup = field_bool(rules, rkeys.warmup);
            round_time_remaining_ticks = round_clock_ticks(
                round_seconds,
                round_start,
                self.game_start_anchor.or(game_start),
                tick,
                tick_rate,
                freeze,
                warmup,
            );
            bomb_planted = field_bool(rules, rkeys.bomb_planted).unwrap_or(false);
        }

        let planted_c4 = find_entity_by_class(ctx.entities(), "CPlantedC4")
            .or_else(|| find_entity_containing(ctx.entities(), "PlantedC4"));
        if let Some(c4) = planted_c4 {
            let class = c4.class_name.as_ref();
            if self
                .c4_keys
                .as_ref()
                .is_none_or(|(cached, _)| cached != class)
            {
                let ser = ctx.serializers().get(class);
                let key = |path: &str| ser.and_then(|s| s.resolve_field_key(path));
                self.c4_keys = Some((
                    class.to_string(),
                    PlantedC4Keys {
                        ticking: key("m_bBombTicking"),
                        blow: key("m_flC4Blow"),
                    },
                ));
            }
            let ckeys = &self.c4_keys.as_ref().unwrap().1;
            let c4_ticking = field_bool(c4, ckeys.ticking).unwrap_or(false);
            bomb_planted |= c4_ticking;
            self.last_c4_ticking = c4_ticking;
            if c4_ticking
                && let (Some(blow), Some(game_start)) =
                    (field_f32(c4, ckeys.blow), self.game_start_anchor)
            {
                let now = game_start + tick as f32 / tick_rate;
                let remaining = (blow - now).max(0.0);
                bomb_countdown_ticks = remaining_ticks(remaining, tick_rate);
            }
        } else {
            self.last_c4_ticking = false;
        }

        RawMatchClock {
            round_time_remaining_ticks,
            bomb_planted,
            bomb_countdown_ticks,
        }
    }
}

fn build_field_paths(ctx: &awpy::Context) -> Vec<ResolvedField> {
    let mut out = Vec::new();
    let mut add = |owner: FieldOwner, requested: &str, path: Option<(String, u64)>| {
        let state = if path.is_some() {
            FieldState::Present
        } else {
            FieldState::Absent
        };
        out.push(ResolvedField {
            owner,
            requested: requested.to_string(),
            resolved_path: path.as_ref().map(|(p, _)| p.clone()),
            packed_key: path.as_ref().map(|(_, k)| *k),
            state,
        });
    };
    let pawn_ser = ctx.serializers().get(PLAYER_PAWN_CLASS);
    let ctrl_ser = ctx.serializers().get(PLAYER_CONTROLLER_CLASS);
    let find = |ser: Option<&pbdems2::entity::Serializer>, path: &str| {
        let key = ser.and_then(|s| s.resolve_field_key(path))?;
        Some((
            ser?.field_name_for_key(key)
                .unwrap_or_else(|| path.to_string()),
            key,
        ))
    };
    for path in [
        "m_pMovementServices.m_nButtonDownMaskPrev",
        "m_nButtonDownMaskPrev",
        "m_pMovementServices.m_nButtons",
        "m_nButtons",
        "m_pMovementServices.m_nToggleButtonDownMask",
        "m_aimPunchAngle",
        "m_pAimPunchServices.m_predictableBaseAngle",
        "m_pAimPunchServices.m_unpredictableBaseAngle",
        "m_vecViewOffset",
        "m_vecViewOffset.m_vecZ",
        "m_pCameraServices.m_iFOV",
        "m_iFOV",
        "m_flFlashDuration",
        "m_angEyeAngles",
        ORIGIN_PATH,
        "m_vecVelocity.m_vecX",
        "m_iHealth",
        "m_ArmorValue",
        "m_fFlags",
        "m_hController",
        "m_hOriginalController",
        "m_iTeamNum",
    ] {
        add(FieldOwner::Pawn, path, find(pawn_ser, path));
    }
    for path in [
        "m_steamID",
        "m_iszPlayerName",
        "m_pInGameMoneyServices.m_iAccount",
        "m_hPlayerPawn",
        "m_iTeamNum",
        "m_szCrosshairCodes",
        "m_iMVPs",
    ] {
        add(FieldOwner::Controller, path, find(ctrl_ser, path));
    }
    for (path, key) in discover_crosshair(ctx) {
        out.push(ResolvedField {
            owner: FieldOwner::Controller,
            requested: "crosshair_code".to_string(),
            resolved_path: Some(path),
            packed_key: Some(key),
            state: FieldState::Present,
        });
    }
    out
}

fn scan_usercmd(path: &Path) -> (usize, usize, Vec<String>) {
    let mut diagnostics = Vec::new();
    let mapped = match unsafe { MappedDemo::open(path) } {
        Ok(m) => m,
        Err(e) => return (0, 0, vec![format!("usercmd mmap failed: {e}")]),
    };
    let demo = match mapped.demo() {
        Ok(d) => d,
        Err(e) => return (0, 0, vec![format!("usercmd demo view failed: {e}")]),
    };
    let mut frames = 0usize;
    let mut decoded = 0usize;
    let mut body = Vec::new();
    for frame in demo.commands() {
        let frame = match frame {
            Ok(f) => f,
            Err(e) => {
                diagnostics.push(format!("usercmd command stream stopped: {e}"));
                return (frames, decoded, diagnostics);
            }
        };
        if frame.header().cmd != USER_CMD {
            continue;
        }
        frames += 1;
        if frame.decode_body(&mut body).is_err() {
            continue;
        }
        let Ok(command) = CDemoUserCmd::decode(body.as_slice()) else {
            continue;
        };
        let Some(data) = command.data.as_deref() else {
            continue;
        };
        let mouse = CsgoUserCmdPb::decode(data)
            .ok()
            .and_then(|cmd| cmd.base)
            .and_then(|base| base.mousedx.zip(base.mousedy))
            .or_else(|| {
                CUserCmdBasePb::decode(data)
                    .ok()
                    .and_then(|cmd| cmd.base)
                    .and_then(|base| base.mousedx.zip(base.mousedy))
            })
            .or_else(|| {
                CBaseUserCmdPb::decode(data)
                    .ok()
                    .and_then(|base| base.mousedx.zip(base.mousedy))
            });
        if mouse.is_some() {
            decoded += 1;
        }
    }
    (frames, decoded, diagnostics)
}

/// B3 field probe summary for one real demo.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct B3ProbeReport {
    pub sample: String,
    pub tick_rate: f32,
    pub first_tick: Option<i32>,
    pub last_tick: Option<i32>,
    pub tick_count: usize,
    pub player_row_count: usize,
    pub crosshair_values: usize,
    pub ammo_present: usize,
    pub ammo_nonzero: usize,
    pub inventory_present: usize,
    pub inventory_nonzero: usize,
    pub clock_present: usize,
    pub bomb_ticks: usize,
    pub mvp_event_count: usize,
    pub player_death_keys: Vec<String>,
}

/// Probe the B3 HUD fields on real demo data.
pub fn probe_b3_fields(path: &Path) -> Result<B3ProbeReport> {
    let parser = AwpyParser::from_file(path).map_err(|e| DemoError::Parse(e.to_string()))?;
    parser
        .verify()
        .map_err(|e| DemoError::Invalid(e.to_string()))?;
    let init = parser
        .parse_init()
        .map_err(|e| DemoError::Parse(e.to_string()))?;
    let tick_rate = tick_rate_from_context(&init).tick_rate;
    let keys = PawnKeys::resolve(&init);
    let ctrl_keys = ControllerKeys::resolve(&init);
    let filter = build_player_filter(&init);
    let mut report = B3ProbeReport {
        sample: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string()),
        tick_rate,
        first_tick: None,
        last_tick: None,
        tick_count: 0,
        player_row_count: 0,
        crosshair_values: 0,
        ammo_present: 0,
        ammo_nonzero: 0,
        inventory_present: 0,
        inventory_nonzero: 0,
        clock_present: 0,
        bomb_ticks: 0,
        mvp_event_count: 0,
        player_death_keys: Vec::new(),
    };
    let mut seen_crosshair = std::collections::BTreeSet::new();
    let mut clock_tracker = MatchClockTracker::default();
    let mut weapons = WeaponRegistry::default();
    parser
        .run_to_end_with_properties(Some(&filter), |ctx| {
            let tick = ctx.tick();
            report.first_tick = Some(report.first_tick.map_or(tick, |v| v.min(tick)));
            report.last_tick = Some(report.last_tick.map_or(tick, |v| v.max(tick)));
            report.tick_count += 1;
            let clock = clock_tracker.read(ctx);
            if clock.round_time_remaining_ticks.is_some() {
                report.clock_present += 1;
            }
            if clock.bomb_planted {
                report.bomb_ticks += 1;
            }
            read_player_rows(ctx, &keys, &ctrl_keys, &mut weapons, |row| {
                report.player_row_count += 1;
                if let Some(code) = &row.crosshair_code
                    && !code.is_empty()
                    && seen_crosshair.insert(code.clone())
                {
                    report.crosshair_values += 1;
                }
                if let Some(clip) = row.clip_ammo {
                    report.ammo_present += 1;
                    if clip > 0 {
                        report.ammo_nonzero += 1;
                    }
                }
                if row.inventory.iter().any(|id| *id != u16::MAX) {
                    report.inventory_present += 1;
                    report.inventory_nonzero +=
                        row.grenade_counts.iter().filter(|v| **v > 0).count();
                }
            });
        })
        .map_err(|e| DemoError::Parse(e.to_string()))?;
    let raw_events = parser.events(None).unwrap_or_default();
    let mut death_keys = std::collections::BTreeSet::new();
    for event in &raw_events {
        if event.name == "player_death" {
            for (key, _) in &event.keys {
                death_keys.insert(key.clone());
            }
        }
        if event.name.to_ascii_lowercase().contains("mvp") {
            report.mvp_event_count += 1;
        }
    }
    report.player_death_keys = death_keys.into_iter().collect();
    Ok(report)
}
/// Dump matching serializer paths for all classes for HUD field probing.
pub fn dump_b3_schema(path: &Path, needles: &[&str]) -> Result<Vec<(String, String, String)>> {
    let parser = AwpyParser::from_file(path).map_err(|e| DemoError::Parse(e.to_string()))?;
    let init = parser
        .parse_init()
        .map_err(|e| DemoError::Parse(e.to_string()))?;
    let mut out = Vec::new();
    for (class, ser) in init.serializers().iter() {
        let mut seen = std::collections::BTreeSet::new();
        for field in &ser.fields {
            let name = full_field_name(field.send_node.as_deref(), &field.var_name);
            let lower = name.to_ascii_lowercase();
            if needles
                .iter()
                .any(|needle| lower.contains(&needle.to_ascii_lowercase()))
                && seen.insert(name.clone())
            {
                out.push((class.to_string(), name, field.var_type.clone()));
            }
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}
/// Dump every serializer field name containing a substring, for schema diagnosis.
pub fn dump_schema_fields(
    path: &Path,
    class: &str,
    contains: &str,
) -> Result<Vec<(String, String)>> {
    let parser = AwpyParser::from_file(path).map_err(|e| DemoError::Parse(e.to_string()))?;
    let init = parser
        .parse_init()
        .map_err(|e| DemoError::Parse(e.to_string()))?;
    let Some(ser) = init.serializers().get(class) else {
        return Ok(Vec::new());
    };
    let needle = contains.to_ascii_lowercase();
    let mut out = Vec::new();
    fn walk(
        ser: &pbdems2::entity::Serializer,
        prefix: &str,
        needle: &str,
        out: &mut Vec<(String, String)>,
        depth: usize,
    ) {
        if depth > 5 {
            return;
        }
        for field in &ser.fields {
            let local = full_field_name(field.send_node.as_deref(), &field.var_name);
            let name = format!("{prefix}.{local}");
            if name.to_ascii_lowercase().contains(needle) {
                out.push((name.clone(), field.var_type.clone()));
            }
            if let Some(child) = &field.field_serializer {
                walk(child, &name, needle, out, depth + 1);
            }
        }
    }
    walk(ser, class, &needle, &mut out, 0);
    out.sort();
    out.dedup();
    Ok(out)
}

/// Probe all required entity and usercmd fields in a real demo file.
pub fn probe_fields(path: &Path) -> Result<FieldProbeReport> {
    let parser = AwpyParser::from_file(path).map_err(|e| DemoError::Parse(e.to_string()))?;
    parser
        .verify()
        .map_err(|e| DemoError::Invalid(e.to_string()))?;
    let init = parser
        .parse_init()
        .map_err(|e| DemoError::Parse(e.to_string()))?;
    let resolved_paths = build_field_paths(&init);
    let mut stats = ProbeStats {
        field_paths: resolved_paths,
        availability: AvailabilityBuilder::from_context(&init).entries,
        ..ProbeStats::default()
    };
    let callback_error: Option<String> = None;
    let _replay = replay_player_rows(path, |ctx, keys, ctrl_keys, weapons| {
        if callback_error.is_some() {
            return;
        }
        let tick = ctx.tick();
        stats.first_tick = Some(stats.first_tick.map_or(tick, |v| v.min(tick)));
        stats.last_tick = Some(stats.last_tick.map_or(tick, |v| v.max(tick)));
        read_player_rows(ctx, keys, ctrl_keys, weapons, |row| {
            stats.player_row_count += 1;
            observe_availability(&mut stats.availability, row);
            if let Some(name) = row
                .weapon_id
                .and_then(|id| stats.weapon_names.get(id as usize))
                .cloned()
            {
                if !stats.weapon_names.iter().any(|existing| existing == &name) {
                    stats.weapon_names.push(name.clone());
                }
            } else if let Some(weapon) = active_weapon_name(ctx, keys, row)
                && !stats
                    .weapon_names
                    .iter()
                    .any(|existing| existing == &weapon)
            {
                stats.weapon_names.push(weapon);
            }
            if stats.first_rows.len() < 100 {
                stats.first_rows.push(row.clone());
            }
        });
        stats.tick_count += 1;
    });
    let (usercmd_frames, usercmd_decoded_mouse_frames, mut usercmd_diag) = scan_usercmd(path);
    stats.diagnostics.append(&mut usercmd_diag);
    let usercmd_state = if usercmd_frames == 0 {
        FieldState::Absent
    } else if usercmd_decoded_mouse_frames > 0 {
        FieldState::Present
    } else {
        FieldState::Unavailable("frames present but no mousedx/mousedy decoded".to_string())
    };
    stats.availability.push(FieldAvailability {
        field: "usercmd_mouse".to_string(),
        owner: FieldOwner::UserCommand,
        source: if usercmd_frames == 0 {
            FieldSource::NotRecorded
        } else {
            FieldSource::Pbdems2
        },
        state: usercmd_state,
        resolved_path: Some(
            "DEM_UserCmd/CDemoUserCmd.data -> CBaseUserCmdPB.mousedx/mousedy".to_string(),
        ),
        observed_values: usercmd_frames as u64,
        nonzero_values: usercmd_decoded_mouse_frames as u64,
        note: "attempted DEM_UserCmd frame decode; GOTV demos commonly omit usercmd frames"
            .to_string(),
    });
    let tick_rate = 1.0_f32 / init.tick_interval();
    Ok(FieldProbeReport {
        sample: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string()),
        tick_rate,
        first_tick: stats.first_tick,
        last_tick: stats.last_tick,
        tick_count: stats.tick_count,
        player_row_count: stats.player_row_count,
        field_paths: stats.field_paths,
        availability: stats.availability,
        first_rows: stats.first_rows,
        usercmd_frames,
        usercmd_decoded_mouse_frames,
        weapon_names: stats.weapon_names,
        diagnostics: stats.diagnostics,
    })
}

pub fn write_probe_json(path: &Path, reports: &[FieldProbeReport]) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(reports)
        .map_err(|e| DemoError::Invalid(format!("cannot serialize field probe: {e}")))?;
    std::fs::write(path, bytes).map_err(|source| DemoError::Io {
        path: path.display().to_string(),
        source,
    })
}

#[cfg(test)]
mod clock_tests {
    use super::*;

    #[test]
    fn round_clock_uses_game_start_anchor_and_freeze_time() {
        // Real demo09 values: m_iRoundTime=115 total seconds, live starts at
        // tick 4969 with m_fRoundStartTime=268.265625 and the first game clock
        // anchor 190.625; at tick 5000 the clock is 114.515625 seconds.
        let live = round_clock_ticks(
            Some(115),
            Some(268.265_63),
            Some(190.625),
            5000,
            64.0,
            Some(false),
            Some(false),
        );
        assert_eq!(live, Some(7329)); // 114.515625 * 64 = 7329
        // During freeze m_fRoundStartTime is in the future; the clock must not
        // add the remaining freeze period on top of the round time.
        let freeze = round_clock_ticks(
            Some(115),
            Some(268.265_63),
            Some(190.625),
            4968,
            64.0,
            Some(true),
            Some(false),
        );
        assert_eq!(freeze, Some(7360)); // 115 seconds
        // Warmup and missing fields are explicit unknowns.
        assert_eq!(
            round_clock_ticks(
                Some(999),
                Some(235.21875),
                Some(233.21875),
                2800,
                64.0,
                Some(false),
                Some(true),
            ),
            None
        );
        assert_eq!(
            round_clock_ticks(None, None, None, 1, 64.0, Some(false), Some(false)),
            None
        );
    }

    #[test]
    fn remaining_ticks_rounds_and_rejects_non_finite_values() {
        assert_eq!(remaining_ticks(1.0, 64.0), Some(64));
        assert_eq!(remaining_ticks(0.015625, 64.0), Some(1));
        assert_eq!(remaining_ticks(-0.1, 64.0), None);
        assert_eq!(remaining_ticks(f32::NAN, 64.0), None);
        assert_eq!(remaining_ticks(1.0, 0.0), None);
        assert_eq!(remaining_ticks(2000.0, 64.0), Some(u16::MAX));
    }
}
