//! Read-only loader for CS2 `scripts/weapons.vdata_c` speed data.

use demosight_assets::{Cs2Install, Vfs};
use demosight_playback::{WeaponSpeedSpec, WeaponSpeedTable};
use heatel::kv3::Value;
use heatel::resource::Resource;

pub const WEAPON_VDATA_ENTRY: &str = "scripts/weapons.vdata_c";
pub const WEAPON_VDATA_SOURCE: &str = "pak01_dir.vpk:scripts/weapons.vdata_c: m_flMaxSpeed";
const MAX_INHERITANCE_DEPTH: usize = 8;

/// Read-only load of the local CS2 compiled weapon data.
///
/// This only reads `game/csgo/pak01_dir.vpk` through `demosight_assets::Vfs`; it never writes
/// to the CS2 installation and never copies Valve resources into the repository.
pub fn load_weapon_speed_table(install: &Cs2Install) -> Result<WeaponSpeedTable, String> {
    let mut vfs = Vfs::new();
    vfs.mount_cs2(install, "")
        .map_err(|e| format!("挂载 CS2 资源包失败（{WEAPON_VDATA_ENTRY}）：{e}"))?;
    let bytes = vfs
        .read(WEAPON_VDATA_ENTRY)
        .map_err(|e| format!("读取 {WEAPON_VDATA_ENTRY} 失败：{e}"))?;
    parse_weapon_vdata_resource(&bytes)
}

/// Parse compiled `weapons.vdata_c` resource bytes into a pure speed table.
pub fn parse_weapon_vdata_resource(bytes: &[u8]) -> Result<WeaponSpeedTable, String> {
    let resource =
        Resource::parse(bytes).map_err(|e| format!("解析 {WEAPON_VDATA_ENTRY} 资源头失败：{e}"))?;
    let document = match resource.kv3(b"DATA") {
        Some(result) => {
            result.map_err(|e| format!("解析 {WEAPON_VDATA_ENTRY} DATA 块失败：{e}"))?
        }
        None => return Err(format!("{WEAPON_VDATA_ENTRY} 缺少 DATA 块")),
    };
    table_from_kv3_root(&document.root)
}

/// Parse synthetic text KV3 for unit tests and reproducible parser checks.
pub fn weapon_speed_table_from_kv3_text(text: &str) -> Result<WeaponSpeedTable, String> {
    let document = heatel::kv3::parse_text(text.as_bytes())
        .map_err(|e| format!("解析合成 KV3 文本失败：{e}"))?;
    table_from_kv3_root(&document.root)
}

fn table_from_kv3_root(root: &Value) -> Result<WeaponSpeedTable, String> {
    let object = root
        .as_object()
        .ok_or_else(|| "weapons.vdata_c 根节点不是对象".to_string())?;

    let mut raw_specs: Vec<WeaponSpeedSpec> = Vec::new();
    for (name, value) in object.iter() {
        let Some(spec_obj) = value.as_object() else {
            continue;
        };
        let is_weapon = name.starts_with("weapon_") || spec_obj.get("m_flMaxSpeed").is_some();
        if !is_weapon {
            continue;
        }
        let max_speed = read_float_pair(spec_obj.get("m_flMaxSpeed"));
        let inaccuracy_move = read_float_pair(spec_obj.get("m_flInaccuracyMove"));
        let base = spec_obj
            .get("_base")
            .and_then(Value::as_str)
            .map(str::to_string);
        if max_speed.is_none() && base.is_none() {
            continue;
        }
        raw_specs.push(WeaponSpeedSpec {
            name: name.to_string(),
            max_speed: max_speed.unwrap_or([f32::NAN, f32::NAN]),
            inaccuracy_move,
            base,
        });
    }

    let resolved = resolve_inheritance(&raw_specs);
    Ok(WeaponSpeedTable::from_specs(resolved, WEAPON_VDATA_SOURCE))
}

fn read_float_pair(value: Option<&Value>) -> Option<[f32; 2]> {
    let value = value?;
    if let Some(array) = value.as_array() {
        let first = array.first().and_then(Value::as_f64)? as f32;
        let second = array
            .get(1)
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .unwrap_or(first);
        Some([first, second])
    } else {
        let scalar = value.as_f64()? as f32;
        Some([scalar, scalar])
    }
}

fn resolve_inheritance(raw_specs: &[WeaponSpeedSpec]) -> Vec<WeaponSpeedSpec> {
    let mut out = Vec::with_capacity(raw_specs.len());
    for spec in raw_specs {
        let mut max_speed = spec.max_speed;
        let mut inaccuracy = spec.inaccuracy_move;
        let mut base_name = spec.base.clone();
        let mut visited = vec![spec.name.clone()];
        let mut depth = 0usize;
        while !valid_pair(max_speed) && depth < MAX_INHERITANCE_DEPTH {
            let Some(base) = base_name.as_deref() else {
                break;
            };
            let lookup = normalize_name(base);
            if visited.iter().any(|v| normalize_name(v) == lookup) {
                break;
            }
            visited.push(base.to_string());
            depth += 1;
            let Some(parent) = raw_specs.iter().find(|candidate| {
                normalize_name(&candidate.name) == lookup
                    || normalize_name(&candidate.name) == normalize_name(&format!("weapon_{base}"))
            }) else {
                break;
            };
            if !valid_pair(max_speed) {
                max_speed = parent.max_speed;
            }
            if inaccuracy.is_none() {
                inaccuracy = parent.inaccuracy_move;
            }
            base_name = parent.base.clone();
        }
        if !valid_pair(max_speed) {
            continue;
        }
        out.push(WeaponSpeedSpec {
            name: spec.name.clone(),
            max_speed,
            inaccuracy_move: inaccuracy,
            base: spec.base.clone(),
        });
    }
    out
}

fn valid_pair(pair: [f32; 2]) -> bool {
    pair.iter().any(|v| v.is_finite() && *v > 0.0)
}

fn normalize_name(name: &str) -> String {
    let mut key = name.trim().to_ascii_lowercase();
    if let Some(rest) = key.strip_prefix("weapon_") {
        key = rest.to_string();
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_kv3_reads_array_scalar_and_base_inheritance() {
        let text = r#"
        <!-- kv3 encoding:text -->
        {
            weapon_ak47 = { m_flMaxSpeed = [ 215.0, 215.0 ] m_flInaccuracyMove = [ 0.1, 0.2 ] _base = "weapon_rifle" }
            weapon_rifle = { m_flMaxSpeed = [ 200.0, 180.0 ] }
            weapon_pistol = { m_flMaxSpeed = 240.0 }
            weapon_inherited = { _base = "weapon_rifle" }
            not_a_weapon = { m_flInaccuracyMove = [ 999.0, 999.0 ] }
        }
        "#;
        let table = weapon_speed_table_from_kv3_text(text).expect("synthetic table");
        assert!(table.len() >= 3);
        assert!((table.accurate_limit("ak47", false).unwrap() - 73.1).abs() < 1e-4);
        assert!((table.accurate_limit("pistol", false).unwrap() - 81.6).abs() < 1e-4);
        assert!((table.accurate_limit("weapon_inherited", false).unwrap() - 68.0).abs() < 1e-4);
        assert!(table.accurate_limit("not_a_weapon", false).is_none());
    }

    #[test]
    fn synthetic_kv3_invalid_values_are_ignored_not_guessed() {
        let text = r#"
        <!-- kv3 encoding:text -->
        {
            weapon_bad = { m_flMaxSpeed = [ 0.0, -1.0 ] }
            weapon_missing = { m_flInaccuracyMove = [ 1.0, 2.0 ] }
        }
        "#;
        let table = weapon_speed_table_from_kv3_text(text).expect("synthetic table");
        assert_eq!(table.len(), 0);
        assert!(table.accurate_limit("bad", false).is_none());
    }
}
