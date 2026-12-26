//! What stands around a map beyond where players go: the city below Vertigo, the hills of
//! Ancient. It is a small map of its own, the 3D skybox, that the game shows enlarged.

use crate::resource::MapSceneSummary;
use crate::sky::{entities, is_class, key, numbers, skybox_of};
use heatel::kv3::Value;
use heatel::{DirSource, Vpk};
use std::collections::HashSet;

/// The 3D skybox of a map and how its places become places around the map.
pub(crate) struct Skybox {
    pub vpk: Vpk,
    /// The path of its files, without an extension.
    path: String,
    placement: Placement,
}

/// `(place - camera) * scale + origin`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placement {
    camera: [f32; 3],
    scale: f32,
    origin: [f32; 3],
}

impl Skybox {
    /// The skybox `map` refers to. `Err` says why one that it names cannot be used.
    pub fn find(src: &DirSource, packages: &[&Vpk], map: &str) -> Option<Result<Self, String>> {
        let own = entities(src, packages, &format!("maps/{map}/"));
        let (path, reference) = own.iter().find_map(|e| Some((skybox_of(e)?, e)))?;
        let origin = origin_of(reference);
        let open = || {
            let file = format!("{path}.vpk");
            let vpk = Vpk::open(src, &file).map_err(|e| format!("{file}: {e}"))?;
            let inside = entities(src, &[&vpk], &format!("{path}/"));
            let camera = inside
                .iter()
                .find(|e| is_class(e, "sky_camera"))
                .ok_or_else(|| format!("{file}: no sky_camera"))?;
            let scale = key(camera, "scale")
                .and_then(|v| numbers(v).first().copied())
                .filter(|scale| scale.is_finite() && *scale > 0.0)
                .ok_or_else(|| format!("{file}: the sky_camera has no scale"))?;
            Ok((vpk, origin_of(camera), scale))
        };
        Some(open().map(|(vpk, camera, scale)| Self {
            vpk,
            placement: Placement {
                camera,
                scale,
                origin,
            },
            path: path.clone(),
        }))
    }

    pub fn world_path(&self) -> String {
        format!("{}/world.vwrld_c", self.path)
    }

    /// Adds the meshes of `skybox`, read from [`Self::world_path`], to `map` as its backdrop.
    pub fn place(&self, skybox: MapSceneSummary, map: &mut MapSceneSummary) {
        self.placement.merge(skybox, map);
    }
}

fn origin_of(entity: &Value) -> [f32; 3] {
    let list = key(entity, "origin").map(numbers).unwrap_or_default();
    std::array::from_fn(|i| list.get(i).copied().unwrap_or(0.0))
}

impl Placement {
    fn merge(&self, skybox: MapSceneSummary, map: &mut MapSceneSummary) {
        let first = map.material_base_textures.len();
        for mut mesh in skybox.static_meshes {
            mesh.transform = self.after(&mesh.transform);
            mesh.material_index = mesh.material_index.map(|i| i + first);
            map.backdrop.push(mesh);
        }
        map.material_names.extend(skybox.material_names);
        map.material_alpha.extend(skybox.material_alpha);
        map.material_base_textures
            .extend(skybox.material_base_textures);
        map.material_normal_textures
            .extend(skybox.material_normal_textures);
        map.material_orm_textures
            .extend(skybox.material_orm_textures);
        map.material_layers.extend(skybox.material_layers);
        map.material_clamps.extend(skybox.material_clamps);
        map.material_count += skybox.material_count;
        // Both may use a texture of the game.
        let known: HashSet<String> = map
            .material_textures
            .iter()
            .map(|texture| texture.name.clone())
            .collect();
        let textures = skybox.material_textures.into_iter();
        map.material_textures
            .extend(textures.filter(|texture| !known.contains(&texture.name)));
    }

    /// `transform` (column-major) followed by this placement.
    fn after(&self, transform: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
        let mut out = *transform;
        for column in out.iter_mut().take(3) {
            for v in &mut column[..3] {
                *v *= self.scale;
            }
        }
        for (v, (camera, origin)) in out[3].iter_mut().zip(self.camera.iter().zip(self.origin)) {
            *v = (*v - camera) * self.scale + origin;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::{MaterialAlpha, MaterialTexture, SceneMesh};

    fn scene(material: &str, textures: &[&str]) -> MapSceneSummary {
        MapSceneSummary {
            static_meshes: vec![SceneMesh {
                positions: vec![[1.0, 2.0, 3.0]],
                transform: [
                    [2.0, 0.0, 0.0, 0.0],
                    [0.0, 2.0, 0.0, 0.0],
                    [0.0, 0.0, 2.0, 0.0],
                    [10.0, 0.0, 0.0, 1.0],
                ],
                material_index: Some(0),
                ..SceneMesh::default()
            }],
            material_count: 1,
            material_names: vec![material.into()],
            material_alpha: vec![MaterialAlpha::Opaque],
            material_base_textures: vec![Some(textures[0].into())],
            material_normal_textures: vec![None],
            material_orm_textures: vec![None],
            material_layers: vec![None],
            material_textures: textures
                .iter()
                .map(|name| MaterialTexture {
                    name: (*name).into(),
                    width: 1,
                    height: 1,
                    rgba: vec![0; 4],
                    role: "Colour".into(),
                })
                .collect(),
            ..MapSceneSummary::default()
        }
    }

    #[test]
    fn a_skybox_is_enlarged_about_its_camera_and_keeps_its_materials() {
        let placement = Placement {
            camera: [12.0, 4.0, 5.0],
            scale: 16.0,
            origin: [0.0, 0.0, 4.0],
        };
        let mut map = scene("wall", &["wall.png", "shared.png"]);
        let bounds = map.bounds;
        placement.merge(scene("tower", &["tower.png", "shared.png"]), &mut map);
        assert_eq!((map.static_meshes.len(), map.backdrop.len()), (1, 1));
        let index = map.backdrop[0].material_index.unwrap();
        assert_eq!(map.material_names[index], "tower");
        assert_eq!(
            map.material_base_textures[index].as_deref(),
            Some("tower.png")
        );
        assert_eq!(map.material_textures.len(), 3);
        assert_eq!(map.bounds, bounds);
        // The vertex is at 12, 4, 6 of the skybox: one unit above its camera.
        let (p, m) = ([1.0, 2.0, 3.0], map.backdrop[0].transform);
        let at = [0, 1, 2].map(|i| (0..3).map(|k| m[k][i] * p[k]).sum::<f32>() + m[3][i]);
        assert_eq!(at, [0.0, 0.0, 20.0]);
    }
}
