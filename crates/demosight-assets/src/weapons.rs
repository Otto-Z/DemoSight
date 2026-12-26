//! The weapons of a demo and the first-person arms, from the installed game: models, and the
//! game's own first-person clips.

use crate::animation::{
    Affine3, ModelSkeleton, NmClip, NmSkeleton, decode_clip, decode_skeleton, decode_weapon_clip,
    parse_model_skeleton_from_glb, weapon_grip,
};
use crate::resource::{PreviewTextureSize, export_model_from};
use std::sync::Arc;

const PACKAGE: &str = "pak01_dir.vpk";
const FIRST_PERSON_SKELETON: &str = "animation/skeletons/characters/viewmodel.vnmskel_c";
const FIRST_PERSON_CLIPS: &str = "animation/anims/viewmodel/";

/// The model of one demo weapon.
pub struct WeaponModel {
    /// The demo's name for the weapon.
    pub name: String,
    pub path: String,
    pub glb: Vec<u8>,
    /// Takes the model to the frame of the bone it is held by; see `animation::weapon_grip`.
    pub grip: Affine3,
    /// The bones that its parts move with.
    pub skeleton: Option<ModelSkeleton>,
    pub clips: FirstPersonClips,
}

/// What the arms do with a weapon.
#[derive(Clone, Debug, Default)]
pub struct FirstPersonClips {
    pub idle: Option<FirstPersonClip>,
    pub draw: Option<FirstPersonClip>,
    pub reload: Option<FirstPersonClip>,
    pub shoot: Option<FirstPersonClip>,
}

#[derive(Clone, Debug)]
pub struct FirstPersonClip {
    /// On the first-person skeleton.
    pub arms: NmClip,
    /// What the parts of the weapon do meanwhile, on the weapon's own skeleton.
    pub weapon: Option<(Arc<NmSkeleton>, NmClip)>,
}

/// The arms of an agent, as seen by its player.
pub struct FirstPersonArms {
    pub glb: Vec<u8>,
    pub skeleton: ModelSkeleton,
}

/// The installed game's main package.
pub struct WeaponSource {
    src: heatel::DirSource,
    vpk: heatel::Vpk,
    models: Vec<String>,
    clips: Vec<String>,
    preview_size: PreviewTextureSize,
}

impl WeaponSource {
    pub fn open(install: &crate::Cs2Install, preview_size: PreviewTextureSize) -> Option<Self> {
        let src = heatel::DirSource::new(install.csgo_dir());
        let vpk = heatel::Vpk::open(&src, PACKAGE).ok()?;
        let list = |prefix: &str, ext: &str| -> Vec<String> {
            vpk.entries()
                .filter(|entry| entry.ext() == ext)
                .map(|entry| entry.path())
                .filter(|path| path.starts_with(prefix))
                .collect()
        };
        Some(Self {
            models: list("weapons/models/", "vmdl_c"),
            clips: list(FIRST_PERSON_CLIPS, "vnmclip_c"),
            src,
            vpk,
            preview_size,
        })
    }

    /// The model of a demo weapon, and its first-person clips. `None` without a model.
    pub fn weapon(&self, name: &str) -> Option<WeaponModel> {
        let path = crate::model::find_weapon_model(name, &self.models)?;
        let glb = self.export(path, None)?;
        let clips = first_person_clip_files(path, &self.clips).map_or_else(
            FirstPersonClips::default,
            |files| FirstPersonClips {
                idle: self.clip(Some(files.idle)),
                draw: self.clip(files.draw),
                reload: self.clip(files.reload),
                shoot: self.clip(files.shoot),
            },
        );
        Some(WeaponModel {
            name: name.to_string(),
            path: path.to_string(),
            grip: weapon_grip(&glb),
            skeleton: parse_model_skeleton_from_glb(&glb),
            glb,
            clips,
        })
    }

    /// The skeleton that first-person clips move.
    pub fn first_person_skeleton(&self) -> Option<NmSkeleton> {
        decode_skeleton(&self.data(FIRST_PERSON_SKELETON)?).ok()
    }

    /// The meshes of an agent that only its own player sees: bare or gloved arms, and sleeves.
    pub fn first_person_arms(&self, agent_path: &str) -> Option<FirstPersonArms> {
        let bytes = heatel::read_from(&self.src, &[&self.vpk], agent_path).ok()?;
        let resource = heatel::resource::Resource::parse(&bytes).ok()?;
        let model = heatel::Model::read_every_group(&resource).ok()?;
        let arms: Vec<&str> = model
            .meshes
            .iter()
            .map(|mesh| mesh.name.as_str())
            .filter(|name| name.contains("firstperson"))
            .collect();
        if arms.is_empty() {
            return None;
        }
        let glb = self.export(agent_path, Some(&arms))?;
        let skeleton = parse_model_skeleton_from_glb(&glb)?;
        Some(FirstPersonArms { glb, skeleton })
    }

    fn export(&self, path: &str, meshes: Option<&[&str]>) -> Option<Vec<u8>> {
        let (src, vpk) = (&self.src, &self.vpk);
        export_model_from(src, vpk, path, true, &[], meshes, self.preview_size).map(|(glb, _)| glb)
    }

    fn data(&self, path: &str) -> Option<heatel::kv3::Value> {
        let bytes = heatel::read_from(&self.src, &[&self.vpk], path).ok()?;
        heatel::resource::Resource::parse(&bytes).ok()?.data()?.ok()
    }

    fn clip(&self, path: Option<&str>) -> Option<FirstPersonClip> {
        let path = path?;
        let data = self.data(path)?;
        let arms = decode_clip(&data, path).ok()?;
        // A change to another pose is no pose by itself.
        if arms.additive {
            return None;
        }
        let weapon = decode_weapon_clip(&data, path).and_then(|clip| {
            let skeleton = self.data(&format!("{}_c", clip.skeleton))?;
            Some((Arc::new(decode_skeleton(&skeleton).ok()?), clip))
        });
        Some(FirstPersonClip { arms, weapon })
    }
}

#[derive(Debug, PartialEq)]
struct ClipFiles<'a> {
    idle: &'a str,
    draw: Option<&'a str>,
    reload: Option<&'a str>,
    shoot: Option<&'a str>,
}

/// The first-person clips of the weapon model at `model_path` among `files`.
///
/// Clips are in `<kind>/<kind>_<short name>/<action>_<short name>.vnmclip_c`, where the short
/// name is a weapon's name or how it begins, such as `rifle/rifle_ak/idle_ak.vnmclip_c`. The
/// weapon a kind was made for has the kind's own folder, as the game's animation graphs say.
fn first_person_clip_files<'a>(model_path: &str, files: &'a [String]) -> Option<ClipFiles<'a>> {
    let leaf = model_path.rsplit('/').next()?.strip_suffix(".vmdl_c")?;
    let words = leaf.strip_prefix("weapon_")?;
    let weapon = words.split_once('_').map_or(words, |(_, weapon)| weapon);
    let own_folder = match words {
        "rif_m4a1_silencer" => Some("_default_rifle"),
        "pist_usp_silencer" => Some("_default_pistol"),
        "decoy" => Some("_default_grenade"),
        "knife_default_ct" => Some("_default_knife"),
        _ => None,
    };
    // How much of the weapon's name a folder stands for.
    let named = |path: &str| {
        let folder = path.rsplit('/').nth(1)?;
        if let Some(own) = own_folder {
            return (folder == own).then_some(own.len());
        }
        let short = folder.split_once('_').map_or(folder, |(_, short)| short);
        [weapon, words]
            .iter()
            .any(|name| name.starts_with(short))
            .then_some(short.len())
    };
    let after_idle = |path: &'a str| {
        let (folder, file) = path.rsplit_once('/')?;
        let short = file
            .strip_prefix("idle_")
            .or_else(|| file.strip_prefix("idle1_"))?;
        Some((folder, short))
    };
    let idle = files
        .iter()
        .map(String::as_str)
        .filter(|path| after_idle(path).is_some())
        .filter_map(|path| Some((named(path)?, path)))
        // The best match, then the plain idle rather than, say, the one of an empty pistol.
        .max_by_key(|(matched, path)| (*matched, std::cmp::Reverse(path.len())))?
        .1;
    let (folder, short) = after_idle(idle)?;
    let find = |action: &str| {
        let wanted = format!("{folder}/{action}_{short}");
        files
            .iter()
            .map(String::as_str)
            .find(|path| *path == wanted)
    };
    Some(ClipFiles {
        idle,
        draw: find("draw"),
        reload: find("reload"),
        shoot: find("shoot1"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_weapon_finds_its_idle_clip() {
        let files = [
            "rifle/_default_rifle/idle_rifle",
            "rifle/rifle_m4a4/idle_m4a4",
            "rifle/rifle_m249/idle1_m249",
            "rifle/rifle_m249/idle_from_activity_m249",
            "rifle/rifle_ssg08/idle_ssg08",
            "rifle/rifle_ssg08/idle_ssg08_lgcy",
            "pistol/_default_pistol/idle_pistol",
            "pistol/_default_pistol/idle_slide_back_pistol",
            "pistol/pistol_hkp2000/idle_hkp",
            "grenade/_default_grenade/idle_grenade",
            "grenade/grenade_incendiary/idle_incendiary",
            "grenade/grenade_smokegrenade/idle_smoke",
            "equipment/c4/idle_c4",
            "knife/_default_knife/idle_knife",
            "knife/knife_default_t/idle_default_t",
        ]
        .map(|file| format!("animation/anims/viewmodel/{file}.vnmclip_c"));
        for (model, clip) in [
            ("weapon_rif_m4a1_silencer", "idle_rifle"),
            ("weapon_rif_m4a4", "idle_m4a4"),
            ("weapon_mach_m249", "idle1_m249"),
            ("weapon_snip_ssg08", "idle_ssg08"),
            ("weapon_pist_usp_silencer", "idle_pistol"),
            ("weapon_pist_hkp2000", "idle_hkp"),
            ("weapon_decoy", "idle_grenade"),
            ("weapon_incendiarygrenade", "idle_incendiary"),
            ("weapon_smokegrenade", "idle_smoke"),
            ("weapon_c4", "idle_c4"),
            ("weapon_knife_default_ct", "idle_knife"),
            ("weapon_knife_default_t", "idle_default_t"),
        ] {
            let path = format!("weapons/models/x/{model}.vmdl_c");
            let found = first_person_clip_files(&path, &files).map(|files| files.idle);
            let wanted = format!("/{clip}.vnmclip_c");
            assert!(
                found.is_some_and(|f| f.ends_with(&wanted)),
                "{model}: {found:?}"
            );
        }
    }

    #[test]
    fn first_person_clips_are_found_by_the_model_name() {
        let base = "animation/anims/viewmodel";
        let files = [
            "rifle/rifle_ak/idle_ak",
            "rifle/rifle_ak/draw_ak",
            "rifle/rifle_ak/reload_ak",
            "rifle/rifle_ak/shoot1_ak",
            "pistol/pistol_glock18/idle_slide_back_glock",
            "pistol/pistol_glock18/idle_glock",
            "pistol/pistol_glock18/draw_glock",
        ]
        .map(|file| format!("{base}/{file}.vnmclip_c"));
        let ak = first_person_clip_files("weapons/models/ak47/weapon_rif_ak47.vmdl_c", &files);
        assert_eq!(
            ak,
            Some(ClipFiles {
                idle: &files[0],
                draw: Some(&files[1]),
                reload: Some(&files[2]),
                shoot: Some(&files[3]),
            })
        );
        let glock =
            first_person_clip_files("weapons/models/glock18/weapon_pist_glock18.vmdl_c", &files);
        assert_eq!(
            glock,
            Some(ClipFiles {
                idle: &files[5],
                draw: Some(&files[6]),
                reload: None,
                shoot: None,
            })
        );
        let awp = first_person_clip_files("weapons/models/awp/weapon_snip_awp.vmdl_c", &files);
        assert_eq!(awp, None);
    }
}
