//! A map's world as one glTF (`.gltf` and its `.bin`), the images it refers to and the layer
//! textures of its terrain.

use std::collections::{HashSet, VecDeque};
use std::rc::Rc;

use super::ahead::in_order;
use super::crop::{Band, Cut, crop, kept};
use super::scene::Builder;
use crate::error::{Result, malformed};
use crate::export::{ExportedTexture, read_from};
use crate::model::Model;
use crate::resource::Resource;
use crate::source::Source;
use crate::vpk::Vpk;

/// Shaders whose materials blend several layers (terrain) or animate (water): their textures
/// are exported whole, beside the glTF that carries only one layer.
const LAYERED: [&str; 2] = ["multiblend.vfx", "water_dota.vfx"];
/// Decoded models kept while the band is written (its nodes come model by model).
const MODEL_CACHE: usize = 8;

/// What [`export_world`] keeps of the world and how it names its files.
#[derive(Clone, Copy)]
pub struct WorldOptions<'a> {
    /// Keeps only the nodes whose bounds touch this band; every node when none.
    pub band: Option<Band>,
    /// Nodes left out by name prefix (`tree_`, `radiant_tower`, ...). The lower-detail layers
    /// (`n0_lr1_...` and up) are always left out.
    pub exclude: &'a [&'a str],
    /// The name of the document's scene.
    pub scene: &'a str,
    /// The file name of the geometry, as the document's buffer names it.
    pub bin_uri: &'a str,
    /// The image file a texture (`.vtex` path) is written to, relative to the `.gltf`.
    pub texture_uri: &'a dyn Fn(&str) -> String,
    /// What the file says wrote it (glTF's `asset.generator`).
    pub generator: &'a str,
}

/// A model omitted from a world export because it could not be read.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct SkippedModel {
    /// The model path, without the compiled suffix.
    pub path: String,
    /// Why the model could not be exported.
    pub reason: String,
}

/// A world cut to a band, ready to write.
#[derive(Clone, Debug)]
pub struct ExportedWorld {
    /// The `.gltf` document.
    pub gltf: Vec<u8>,
    /// Its geometry, the file its buffer names.
    pub bin: Vec<u8>,
    /// The images its materials use, written next to it.
    pub textures: Vec<ExportedTexture>,
    /// The layer textures of its terrain and water materials (`.vtex` paths without `_c`),
    /// sorted by their compiled paths, each once: the materials blend or animate them, so the
    /// document carries one layer and these are the textures to write whole.
    pub layers: Vec<String>,
    /// Malformed models omitted from the world, each reported once.
    pub skipped_models: Vec<SkippedModel>,
}

/// Exports the world at `path` (`maps/.../world.vwrld_c`) from `packages` (the map's package
/// first, then `pak01_dir.vpk` for the models and materials it places).
pub fn export_world(
    src: &(impl Source + ?Sized),
    packages: &[&Vpk],
    path: &str,
    options: &WorldOptions<'_>,
) -> Result<ExportedWorld> {
    let scene = Builder::new(src, packages, options.texture_uri).build(path)?;
    let cut = Cut {
        band: options.band.as_ref(),
        exclude: options.exclude,
        scene: options.scene,
        bin_uri: options.bin_uri,
        generator: options.generator,
    };
    let mut written = HashSet::new();
    let meshes = kept(&scene, &cut).filter(|node| written.insert(node.mesh));
    let loads = loads(meshes.map(|node| scene.meshes[node.mesh].model));
    let read = |src: &dyn Source, &index: &usize| -> Result<Model> {
        let bytes = read_from(src, packages, &format!("{}_c", scene.models[index]))?;
        Model::read(&Resource::parse(&bytes)?)
    };
    let cropped = in_order(src, &loads, read, |next| {
        let mut order = loads.iter();
        let mut cache: VecDeque<(usize, Rc<Model>)> = VecDeque::new();
        let mut load = |index: usize| -> Result<Rc<Model>> {
            loop {
                if let Some((_, model)) = cache.iter().find(|(i, _)| *i == index) {
                    return Ok(Rc::clone(model));
                }
                let (Some(&read), Some(model)) = (order.next(), next()) else {
                    return Err(malformed("world", "a model asked for out of order"));
                };
                if cache.len() == MODEL_CACHE {
                    cache.pop_front();
                }
                cache.push_back((read, Rc::new(model?)));
            }
        };
        crop(&scene, &cut, &mut load)
    })?;
    let gltf =
        serde_json::to_vec(&cropped.doc).map_err(|e| malformed("world", format!("glTF: {e}")))?;
    let images: Vec<usize> = cropped.images;
    let mut layers: Vec<String> = cropped
        .materials
        .iter()
        .map(|&m| &scene.materials[m])
        .filter(|m| LAYERED.contains(&m.shader.as_str()))
        .flat_map(|m| m.textures.iter())
        .cloned()
        .collect();
    layers.sort_by_key(|t| format!("{t}_c"));
    layers.dedup();
    Ok(ExportedWorld {
        gltf,
        bin: cropped.bin,
        textures: images
            .iter()
            .map(|&i| scene.images.list[i].clone())
            .collect(),
        layers,
        skipped_models: scene.skipped_models,
    })
}

/// The models to read when they are asked for in this order and the last few are kept.
fn loads(order: impl Iterator<Item = usize>) -> Vec<usize> {
    let mut loads: Vec<usize> = Vec::new();
    for model in order {
        let held = loads.len().saturating_sub(MODEL_CACHE);
        if !loads[held..].contains(&model) {
            loads.push(model);
        }
    }
    loads
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_is_read_again_only_after_the_cache_let_it_go() {
        let few = (0..MODEL_CACHE).chain(0..MODEL_CACHE);
        assert_eq!(loads(few), (0..MODEL_CACHE).collect::<Vec<_>>());
        let many = (0..=MODEL_CACHE).chain([1, 0]);
        let read: Vec<_> = (0..=MODEL_CACHE).chain([0]).collect();
        assert_eq!(loads(many), read);
    }
}
