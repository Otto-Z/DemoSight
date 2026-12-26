//! The sky of a map: the cube map its `env_sky` names.
//!
//! The map's own entities have it, or those of its 3D skybox, a small map of its own that the
//! map refers to.

use heatel::kv3::Value;
use heatel::material::Material;
use heatel::world::EntityLump;
use heatel::{DirSource, Resource, Texture, Vpk};

/// Large enough for a window of 1920 pixels that shows 90 degrees.
const MAX_SIDE: u32 = 1024;

/// A cube map around the map, as it is to be shown.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MapSky {
    /// How far it is turned about the vertical.
    pub yaw_deg: f32,
    /// The side of a face in texels.
    pub side: u32,
    /// sRGB pixels of the six faces: east (+x), west, north (+y), south, up and down in the
    /// directions of the map.
    pub rgba: Vec<u8>,
}

/// An `env_sky` that is on.
#[derive(Debug, PartialEq)]
struct Entity {
    material: String,
    brightness: f32,
    tint: [f32; 3],
    yaw_deg: f32,
}

pub(crate) fn load(src: &DirSource, packages: &[&Vpk], map: &str) -> Option<MapSky> {
    let own = entities(src, packages, &format!("maps/{map}/"));
    let sky = own.iter().find_map(sky_of).or_else(|| {
        let skybox = own.iter().find_map(skybox_of)?;
        let vpk = Vpk::open(src, &format!("{skybox}.vpk")).ok()?;
        let inside = entities(src, &[&vpk], &format!("{skybox}/"));
        inside.iter().find_map(sky_of)
    })?;
    let read = |path: &str| heatel::read_from(src, packages, &format!("{path}_c")).ok();
    let bytes = read(&sky.material)?;
    let resource = Resource::parse(&bytes).ok()?;
    let data = heatel::kv3::decode(resource.block(b"DATA")?).ok()?;
    let material = Material::from_vmat(&sky.material, &data.root).ok()?;
    let (_, texture) = material
        .textures
        .iter()
        .find(|(name, _)| name == "g_tSkyTexture")?;
    let faces = Texture::parse_cube(&read(texture)?, MAX_SIDE).ok()?;
    let bias = |key: &str| material.float(key).unwrap_or(0.0);
    let exposure = bias("g_flBrightnessExposureBias") + bias("g_flRenderOnlyExposureBias");
    let light = sky.tint.map(|c| c * sky.brightness * exposure.exp2());
    let mut rgba = Vec::new();
    for face in &faces {
        rgba.extend(shown(&face.to_rgba8().ok()?, light));
    }
    Some(MapSky {
        yaw_deg: sky.yaw_deg,
        side: faces[0].width(),
        rgba,
    })
}

/// The entities of the map whose files are in `folder`.
pub(crate) fn entities(src: &DirSource, packages: &[&Vpk], folder: &str) -> Vec<Value> {
    packages
        .iter()
        .flat_map(|vpk| vpk.entries().map(move |entry| (*vpk, entry)))
        .filter(|(_, entry)| entry.ext() == "vents_c" && entry.path().starts_with(folder))
        .filter_map(|(vpk, entry)| {
            let bytes = vpk.read(src, entry).ok()?;
            let resource = Resource::parse(&bytes).ok()?;
            Some(EntityLump::read(&resource).ok()?.entities)
        })
        .flatten()
        .collect()
}

/// The value of an entity's key, whatever the case the map maker's tools wrote it in.
pub(crate) fn key<'a>(entity: &'a Value, name: &str) -> Option<&'a Value> {
    let members = entity.as_object()?;
    members
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

/// Numbers come as they are, in lists, or as text such as "0 47.3 0".
pub(crate) fn numbers(value: &Value) -> Vec<f32> {
    match (value.as_str(), value.as_array()) {
        (Some(text), _) => text
            .split_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect(),
        (None, Some(list)) => list
            .iter()
            .filter_map(|n| n.as_f64().map(|n| n as f32))
            .collect(),
        _ => value.as_f64().map(|n| n as f32).into_iter().collect(),
    }
}

pub(crate) fn is_class(entity: &Value, class: &str) -> bool {
    key(entity, "classname").and_then(|name| name.as_str()) == Some(class)
}

/// Maps have a second `env_sky` that only lights the baked shadows and is off in the game.
fn sky_of(entity: &Value) -> Option<Entity> {
    if !is_class(entity, "env_sky") {
        return None;
    }
    let off = key(entity, "startdisabled").is_some_and(|value| {
        value.as_bool() == Some(true)
            || value
                .as_str()
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            || numbers(value).first().is_some_and(|v| *v != 0.0)
    });
    if off {
        return None;
    }
    let list = |name: &str| key(entity, name).map(numbers).unwrap_or_default();
    let tint = list("tint_color");
    let tint = std::array::from_fn(|i| {
        crate::surface::srgb_to_linear(tint.get(i).map_or(1.0, |c| c / 255.0))
    });
    Some(Entity {
        material: path(key(entity, "skyname")?.as_str()?),
        brightness: list("brightnessscale").first().copied().unwrap_or(1.0),
        tint,
        yaw_deg: list("angles").get(1).copied().unwrap_or(0.0),
    })
}

/// The 3D skybox a map refers to, as the path of its files without an extension.
pub(crate) fn skybox_of(entity: &Value) -> Option<String> {
    if !is_class(entity, "skybox_reference") {
        return None;
    }
    let path = path(key(entity, "targetmapname")?.as_str()?);
    Some(path.strip_suffix(".vmap").unwrap_or(&path).to_string())
}

/// A resource name, which may be written `resource:"path"`.
fn path(name: &str) -> String {
    let inner = name.split('"').nth(1).unwrap_or(name);
    inner.replace('\\', "/")
}

/// Linear light as the sRGB pixels to draw, which keep their colour where they are too bright
/// for the screen, as the surfaces of the map do.
fn shown(linear: &[u8], light: [f32; 3]) -> Vec<u8> {
    let tables: [Vec<u8>; 3] = light.map(|by| {
        (0..=255u8)
            .map(|v| {
                let raw = f32::from(v) / 255.0 * by;
                let soft = if raw > 0.6 {
                    0.6 + 0.4 * (1.0 - ((0.6 - raw) / 0.4).exp())
                } else {
                    raw
                };
                crate::surface::srgb_byte(soft)
            })
            .collect()
    });
    let mut out = linear.to_vec();
    for px in out.as_chunks_mut::<4>().0 {
        for (c, table) in px.iter_mut().zip(&tables) {
            *c = table[usize::from(*c)];
        }
        px[3] = 255;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entity(members: &[(&str, Value)]) -> Value {
        Value::Object(
            members
                .iter()
                .map(|(key, value)| (key.to_string(), value.clone()))
                .collect(),
        )
    }

    fn text(value: &str) -> Value {
        Value::String(value.into())
    }

    #[test]
    fn the_sky_that_is_on_is_the_one_seen() {
        let sky = |off: Value| {
            entity(&[
                ("classname", text("env_sky")),
                ("StartDisabled", off),
                ("skyname", text("resource:\"materials/skybox/sky.vmat\"")),
                ("brightnessscale", text("1.2")),
                ("angles", text("0 47.349 0")),
            ])
        };
        for off in [Value::Bool(true), text("1"), text("true")] {
            assert_eq!(sky_of(&sky(off)), None);
        }
        for on in [Value::Bool(false), text("0"), text("false")] {
            let seen = sky_of(&sky(on)).unwrap();
            assert_eq!(seen.material, "materials/skybox/sky.vmat");
            assert_eq!((seen.brightness, seen.yaw_deg), (1.2, 47.349));
            assert_eq!(seen.tint, [1.0; 3]);
        }
    }

    #[test]
    fn a_map_names_its_skybox() {
        let reference = entity(&[
            ("classname", text("skybox_reference")),
            (
                "targetMapName",
                text("maps/prefabs/de_ancient/de_ancient_skybox.vmap"),
            ),
        ]);
        assert_eq!(
            skybox_of(&reference).as_deref(),
            Some("maps/prefabs/de_ancient/de_ancient_skybox")
        );
        assert_eq!(sky_of(&reference), None);
    }

    #[test]
    fn bright_skies_are_not_cut_off() {
        let px = shown(&[128, 128, 255, 0], [1.0, 2.0, 4.0]);
        assert_eq!(px[0], 188);
        assert!(px[1] > px[0] && px[1] < 250);
        assert!(px[2] >= 254);
        assert_eq!(px[3], 255);
    }
}
