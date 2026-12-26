//! A material as Source2Viewer 20 wrote it into glTF (`GenerateGLTFMaterialFromRenderMaterial`
//! with adapted textures): its colour factor from the tint, alpha mode, and which image of which
//! texture's channels feeds each slot.

use std::collections::HashMap;

use serde_json::{Map, Value as Json, json};

use super::inputs::{self, Channels, RGB, RGBA, Remap, Slot};
use super::pack::{Pack, orm_uri};
use super::vmat::{Alpha, Material};
use crate::error::{Result, malformed};
use crate::export::ExportedTexture;
use crate::texture::Role;

/// A glTF material; its textures are indices into the [`Images`] it was made with.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GltfMaterial {
    pub name: String,
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub alpha: Alpha,
    pub cutoff: Option<f32>,
    pub double_sided: bool,
    pub unlit: bool,
    /// `KHR_materials_specular`'s colour factor, when the material has the extension.
    pub specular: Option<[f32; 3]>,
    pub base_color_texture: Option<usize>,
    pub normal_texture: Option<usize>,
    pub metallic_roughness_texture: Option<usize>,
    pub occlusion_texture: Option<usize>,
    pub emissive_texture: Option<usize>,
    pub emissive: Option<[f32; 3]>,
    pub specular_texture: Option<usize>,
    pub extras: Json,
}

/// The images materials use, each made once: the first material that uses a texture decides
/// how its image is made, as Source2Viewer names images after their texture alone.
#[derive(Default)]
pub(crate) struct Images {
    pub list: Vec<ExportedTexture>,
    by_key: HashMap<String, usize>,
}

impl Images {
    fn get(&mut self, key: String, make: impl FnOnce() -> ExportedTexture) -> usize {
        *self.by_key.entry(key).or_insert_with(|| {
            self.list.push(make());
            self.list.len() - 1
        })
    }
}

/// `material` drawn with `tint`, its images named by `texture_uri`. The tint is linear, as the
/// draw calls of the models store it.
pub(crate) fn convert(
    material: &Material,
    tint: [f32; 4],
    images: &mut Images,
    texture_uri: &dyn Fn(&str) -> String,
) -> Result<GltfMaterial> {
    let mut color = tint;
    if let Some(amount) = material.float("g_flModelTintAmount") {
        color = color.map(|component| 1.0 + (component - 1.0) * amount);
    }
    if let Some([red, green, blue, _]) = material.vector("g_vColorTint") {
        let tint = srgb_to_linear([red, green, blue]);
        for (component, tint) in color.iter_mut().zip(tint) {
            *component *= tint;
        }
        color[3] = 1.0;
    }
    convert_with_color(material, clamp_color(color), images, texture_uri)
}

fn convert_with_color(
    material: &Material,
    base_color: [f32; 4],
    images: &mut Images,
    texture_uri: &dyn Fn(&str) -> String,
) -> Result<GltfMaterial> {
    let translucent = material.int("F_TRANSLUCENT") > 0
        || material.shader.ends_with("_glass.vfx")
        || (material.shader == "csgo_static_overlay.vfx" && material.int("F_BLEND_MODE") > 0);
    let alpha_test = material.int("F_ALPHA_TEST") > 0;
    let remaps: Vec<(&str, Vec<Remap>)> = material
        .textures
        .iter()
        .map(|(key, path)| (path.as_str(), inputs::remaps(material, key)))
        .collect();
    let specular = remaps
        .iter()
        .any(|(_, r)| r.iter().any(|r| r.slot == Slot::SpecularFactor));
    let mut out = GltfMaterial {
        name: material.name.clone(),
        base_color,
        metallic: material
            .float("g_flMetalness")
            .filter(|m| m.is_finite())
            .map_or(0.0, |m| m.clamp(0.0, 1.0)),
        alpha: if translucent {
            Alpha::Blend
        } else if alpha_test {
            Alpha::Mask
        } else {
            Alpha::Opaque
        },
        cutoff: material
            .float("g_flAlphaTestReference")
            .filter(|c| alpha_test && c.is_finite()),
        double_sided: material.int("F_RENDER_BACKFACES") > 0,
        unlit: material.int("F_UNLIT") > 0,
        specular: specular.then(|| {
            material
                .vector("g_vSpecularColor")
                .filter(|v| v.iter().all(|c| c.is_finite()))
                .map_or([1.0; 3], |v| [v[0], v[1], v[2]])
        }),
        base_color_texture: None,
        normal_texture: None,
        metallic_roughness_texture: None,
        occlusion_texture: None,
        emissive_texture: None,
        emissive: None,
        specular_texture: None,
        extras: material.extras.clone(),
    };
    let packed_normals = PACKED_NORMALS.contains(&material.shader.as_str());
    tie_textures(&mut out, remaps, packed_normals, images, texture_uri)?;
    if out.emissive_texture.is_some() && material.int("F_SELF_ILLUM") > 0 {
        let [r, g, b, _] = clamp_color(material.vector("g_vSelfIllumTint").unwrap_or([1.0; 4]));
        let scale = material
            .float("g_flSelfIllumScale")
            .filter(|scale| scale.is_finite())
            .unwrap_or(1.0)
            .max(0.0);
        out.emissive = Some(srgb_to_linear([r, g, b]).map(|channel| channel * scale));
    }
    Ok(out)
}

/// Decode an authored tint's RGB. Alpha is already a linear coverage factor.
pub(crate) fn linear_tint([red, green, blue, alpha]: [f32; 4]) -> [f32; 4] {
    let [red, green, blue] = srgb_to_linear([red, green, blue]);
    [red, green, blue, alpha]
}

fn clamp_color(color: [f32; 4]) -> [f32; 4] {
    // A number that is not finite (only a damaged file has one) leaves the colour white.
    color.map(|c| {
        if c.is_finite() {
            c.clamp(0.0, 1.0)
        } else {
            1.0
        }
    })
}

/// sRGB-encoded colour to linear, with Source2Viewer's rounding (derived from ValveResourceFormat's,
/// MIT: see THIRD-PARTY-NOTICES).
pub(crate) fn srgb_to_linear(c: [f32; 3]) -> [f32; 3] {
    c.map(|c| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            (2.4 * c.mul_add(1.0 / 1.055, 0.055 / 1.055).ln()).exp() - 0.000_000_1
        }
    })
}

/// The shaders of CS2 whose `g_tNormal` is packed into two channels, by their feature files
/// (`HemiOctIsoRoughness_RG_B`).
const PACKED_NORMALS: [&str; 10] = [
    "csgo_character.vfx",
    "csgo_complex.vfx",
    "csgo_customglove.vfx",
    "csgo_customweapon.vfx",
    "csgo_foliage.vfx",
    "csgo_glass.vfx",
    "csgo_simple.vfx",
    "csgo_static_overlay.vfx",
    "csgo_vertexlitgeneric.vfx",
    "csgo_weapon.vfx",
];

/// Puts each texture's image into the slots it feeds; the metalness goes into an
/// occlusion/roughness/metallic image of its own.
fn tie_textures(
    out: &mut GltfMaterial,
    remaps: Vec<(&str, Vec<Remap>)>,
    packed_normals: bool,
    images: &mut Images,
    texture_uri: &dyn Fn(&str) -> String,
) -> Result<()> {
    // One entry per texture, at its first parameter's place, with its last parameter's remaps.
    let mut by_texture: Vec<(&str, Vec<Remap>)> = Vec::new();
    for (path, list) in remaps.into_iter().filter(|(_, l)| !l.is_empty()) {
        match by_texture.iter_mut().find(|(p, _)| *p == path) {
            Some(slot) => slot.1 = list,
            None => by_texture.push((path, list)),
        }
    }
    let orm_occlusion = by_texture
        .iter()
        .any(|(_, l)| l.iter().any(|r| r.slot == Slot::MetallicRoughness));
    let mut orm: Vec<(&str, Vec<Remap>)> = Vec::new();
    for (path, list) in &mut by_texture {
        let (packed, rest) = list
            .iter()
            .partition(|r| matches!(r.slot, Slot::Occlusion | Slot::MetallicRoughness));
        if !Vec::is_empty(&packed) {
            orm.push((path, packed));
        }
        *list = rest;
    }
    for (path, list) in &by_texture {
        let Some(main) = list.first() else {
            continue;
        };
        let file = path.rsplit('/').next().unwrap_or(path);
        let pack = if packed_normals && main.slot == Slot::Normal {
            Some(Pack::HalfOctahedronNormal)
        } else {
            pack_of(main, path)?
        };
        let role = match main.slot {
            Slot::BaseColor | Slot::Emissive => Role::Colour,
            Slot::Normal => Role::Normal,
            _ => Role::Data,
        };
        let image = images.get(file.to_owned(), || ExportedTexture {
            vtex: (*path).to_owned(),
            uri: texture_uri(path),
            pack,
            role,
        });
        tie(out, main.slot, image, orm_occlusion);
    }
    if let Some(image) = orm_image(&orm, images, texture_uri) {
        tie(out, Slot::MetallicRoughness, image, orm_occlusion);
    }
    Ok(())
}

fn tie(out: &mut GltfMaterial, slot: Slot, image: usize, orm_occlusion: bool) {
    match slot {
        Slot::BaseColor => out.base_color_texture = Some(image),
        Slot::Normal => out.normal_texture = Some(image),
        Slot::MetallicRoughness => {
            out.metallic_roughness_texture = Some(image);
            out.metallic = 1.0;
            if orm_occlusion {
                out.occlusion_texture = Some(image);
            }
        }
        Slot::SpecularFactor => out.specular_texture = Some(image),
        Slot::Occlusion => out.occlusion_texture = Some(image),
        Slot::Emissive => out.emissive_texture = Some(image),
    }
}

/// How the image of a texture feeding a slot through `remap` is made from it.
fn pack_of(remap: &Remap, path: &str) -> Result<Option<Pack>> {
    let from = if remap.from == RGBA && remap.to == RGB {
        RGB
    } else {
        remap.from
    };
    match from.0 {
        [c] => Ok(Some(Pack::Channel(*c))),
        [0, 1] | [0, 1, 2] => Ok(Some(Pack::Rgb)),
        [0, 1, 2, 3] => Ok(None),
        other => Err(malformed(
            "material",
            format!("{path}: channels {other:?} for a glTF slot"),
        )),
    }
}

/// The occlusion/roughness/metallic image: the metalness in the blue channel of a Dota material's
/// masks, or CS2's texture of its own, which may hold the roughness as well. None without a metalness; an
/// occlusion texture must not be taken for one, as it would turn the surface to dark metal.
fn orm_image(
    orm: &[(&str, Vec<Remap>)],
    images: &mut Images,
    texture_uri: &dyn Fn(&str) -> String,
) -> Option<usize> {
    let (path, metalness, roughness) = orm.iter().find_map(|(path, list)| {
        let from = |to: u8| {
            list.iter()
                .find(|r| r.slot == Slot::MetallicRoughness && channel(r.to) == to)
                .map(|r| channel(r.from))
        };
        Some((*path, from(2)?, from(1)))
    })?;
    Some(images.get(format!("orm:{path}"), || ExportedTexture {
        vtex: path.to_owned(),
        uri: orm_uri(&texture_uri(path)),
        pack: Some(match (metalness, roughness) {
            (2, _) => Pack::Orm,
            (metalness, Some(roughness)) => Pack::RoughnessMetalness(roughness, metalness),
            (metalness, None) => Pack::Metalness(metalness),
        }),
        role: Role::Data,
    }))
}

/// The channel an ORM input reads or writes: a single one, else red.
fn channel(c: Channels) -> u8 {
    match c.0 {
        [one] => *one,
        _ => 0,
    }
}

impl GltfMaterial {
    /// The glTF material, its textures given by `texture` from their image's index; factors at
    /// glTF's defaults are left out.
    pub(crate) fn to_json(&self, texture: impl Fn(usize) -> usize) -> Json {
        let slot = |image: Option<usize>| image.map(|i| json!({ "index": texture(i) }));
        let mut pbr = Map::new();
        if self.base_color != [1.0; 4] {
            pbr.insert("baseColorFactor".into(), json!(self.base_color));
        }
        if let Some(t) = slot(self.base_color_texture) {
            pbr.insert("baseColorTexture".into(), t);
        }
        if self.metallic != 1.0 {
            pbr.insert("metallicFactor".into(), json!(self.metallic));
        }
        if let Some(t) = slot(self.metallic_roughness_texture) {
            pbr.insert("metallicRoughnessTexture".into(), t);
        }
        let mut out = json!({ "name": self.name, "pbrMetallicRoughness": pbr });
        for (key, image) in [
            ("normalTexture", self.normal_texture),
            ("occlusionTexture", self.occlusion_texture),
            ("emissiveTexture", self.emissive_texture),
        ] {
            if let Some(t) = slot(image) {
                out[key] = t;
            }
        }
        match self.alpha {
            Alpha::Opaque => {}
            Alpha::Mask => out["alphaMode"] = json!("MASK"),
            Alpha::Blend => out["alphaMode"] = json!("BLEND"),
        }
        if let Some(cutoff) = self.cutoff.filter(|&c| c != 0.5) {
            out["alphaCutoff"] = json!(cutoff);
        }
        if self.double_sided {
            out["doubleSided"] = json!(true);
        }
        let mut extensions = Map::new();
        if let Some(color) = self.emissive {
            let strength = color.into_iter().fold(1.0, f32::max);
            out["emissiveFactor"] = json!(color.map(|channel| channel / strength));
            if strength > 1.0 {
                extensions.insert(
                    "KHR_materials_emissive_strength".into(),
                    json!({ "emissiveStrength": strength }),
                );
            }
        }
        if let Some(color) = self.specular {
            let mut specular = Map::new();
            if color != [1.0; 3] {
                specular.insert("specularColorFactor".into(), json!(color));
            }
            if let Some(t) = slot(self.specular_texture) {
                specular.insert("specularTexture".into(), t);
            }
            extensions.insert("KHR_materials_specular".into(), Json::Object(specular));
        }
        if self.unlit {
            extensions.insert("KHR_materials_unlit".into(), json!({}));
        }
        if !extensions.is_empty() {
            out["extensions"] = Json::Object(extensions);
        }
        out["extras"] = json!({ "vmat": self.extras });
        out
    }
}

/// The extensions `materials` (glTF JSON) use, for `extensionsUsed`.
pub(crate) fn extensions_used(materials: &[Json]) -> Vec<String> {
    let mut used: Vec<String> = materials
        .iter()
        .filter_map(|m| m.get("extensions")?.as_object())
        .flat_map(|e| e.keys().cloned())
        .collect();
    used.sort();
    used.dedup();
    used
}

#[cfg(test)]
mod tint_tests {
    use super::*;
    use crate::kv3::{Object, Value};

    #[test]
    fn enabled_self_illumination_exports_its_authored_factor() {
        let mut material =
            Material::from_vmat("glow.vmat", &Value::Object(Object::default())).unwrap();
        material.shader = "hero.vfx".into();
        material
            .textures
            .push(("g_tMasks1".into(), "masks.vtex".into()));
        material.ints.push(("F_SELF_ILLUM".into(), 1));
        material
            .vectors
            .push(("g_vSelfIllumTint".into(), [0.5, 1.0, 0.0, 1.0]));
        material.floats.push(("g_flSelfIllumScale".into(), 0.5));
        let mut images = Images::default();
        let gltf = convert(&material, [1.0; 4], &mut images, &str::to_owned).unwrap();
        let json = gltf.to_json(|index| index);
        assert!(json.get("emissiveTexture").is_some());
        let factor = json["emissiveFactor"]
            .as_array()
            .expect("the authored factor");
        for (component, expected) in factor.iter().zip([0.107_020_5, 0.5, 0.0]) {
            assert!((component.as_f64().unwrap() - expected).abs() < 0.000_01);
        }
        material.ints.clear();
        let disabled = convert(&material, [1.0; 4], &mut images, &str::to_owned).unwrap();
        assert!(
            disabled
                .to_json(|index| index)
                .get("emissiveFactor")
                .is_none()
        );
    }

    #[test]
    fn cs2_colour_textures_keep_the_alpha_of_foliage_and_decals() {
        for (shader, flag, alpha) in [
            ("csgo_foliage.vfx", "F_ALPHA_TEST", Alpha::Mask),
            ("csgo_static_overlay.vfx", "F_BLEND_MODE", Alpha::Blend),
            ("csgo_lightmappedgeneric.vfx", "F_TRANSLUCENT", Alpha::Blend),
        ] {
            let mut material =
                Material::from_vmat("leaves.vmat", &Value::Object(Object::default())).unwrap();
            material.shader = shader.into();
            material
                .textures
                .push(("g_tColor".into(), "leaves.vtex".into()));
            material.ints.push((flag.into(), 1));
            let mut images = Images::default();
            let gltf = convert(&material, [1.0; 4], &mut images, &str::to_owned).unwrap();
            assert_eq!(gltf.base_color_texture, Some(0), "{shader}");
            assert_eq!(images.list[0].pack, None, "{shader}");
            assert_eq!(gltf.alpha, alpha, "{shader}");
        }
    }

    #[test]
    fn only_a_metalness_texture_makes_a_surface_metallic() {
        let mut material =
            Material::from_vmat("face.vmat", &Value::Object(Object::default())).unwrap();
        material.shader = "csgo_character.vfx".into();
        material
            .textures
            .push(("g_tAmbientOcclusion".into(), "ao.vtex".into()));
        let mut images = Images::default();
        let skin = convert(&material, [1.0; 4], &mut images, &str::to_owned).unwrap();
        assert_eq!(skin.metallic_roughness_texture, None);
        assert!(images.list.is_empty());
        material
            .textures
            .push(("g_tMetalness".into(), "metal.vtex".into()));
        let buckle = convert(&material, [1.0; 4], &mut images, &str::to_owned).unwrap();
        assert_eq!(buckle.metallic_roughness_texture, Some(0));
        assert_eq!(images.list[0].vtex, "metal.vtex");
        assert_eq!(images.list[0].pack, Some(Pack::Metalness(0)));
        material.shader = "csgo_weapon.vfx".into();
        let mut images = Images::default();
        convert(&material, [1.0; 4], &mut images, &str::to_owned).unwrap();
        let mut pixel = [70, 250, 0, 9];
        images.list[0].pack.unwrap().apply(&mut pixel);
        assert_eq!(pixel, [255, 70, 250, 255], "a weapon's metal shines");
    }

    #[test]
    fn the_normals_of_cs2_are_unpacked_and_those_of_dota_are_not() {
        for (shader, pack) in [
            ("csgo_weapon.vfx", Some(Pack::HalfOctahedronNormal)),
            ("hero.vfx", None),
        ] {
            let mut material =
                Material::from_vmat("m.vmat", &Value::Object(Object::default())).unwrap();
            material.shader = shader.into();
            material
                .textures
                .push(("g_tNormal".into(), "normal.vtex".into()));
            let mut images = Images::default();
            let gltf = convert(&material, [1.0; 4], &mut images, &str::to_owned).unwrap();
            assert_eq!(gltf.normal_texture, Some(0), "{shader}");
            assert_eq!(images.list[0].role, Role::Normal);
            assert!(pack.is_none() || images.list[0].pack == pack, "{shader}");
        }
        // Straight up, whatever the roughness beside it, and towards a side.
        let mut pixels = [128, 128, 7, 9, 255, 128, 7, 9];
        Pack::HalfOctahedronNormal.apply(&mut pixels);
        assert_eq!(pixels, [128, 128, 255, 255, 218, 218, 128, 255]);
    }

    #[test]
    fn model_tint_weight_blends_the_linear_color() {
        let mut material =
            Material::from_vmat("surface.vmat", &Value::Object(Object::default())).unwrap();
        material.floats.push(("g_flModelTintAmount".into(), 0.5));
        let linear = [0.214_041, 0.214_041, 0.214_041, 1.0];
        let mut images = Images::default();
        let model = convert(&material, linear, &mut images, &str::to_owned).unwrap();
        for channel in 0..3 {
            assert!((model.base_color[channel] - 0.607_021).abs() < 0.000_01);
        }
    }
}
