//! Read-only CS2 installation discovery, VPK virtual filesystem, and local cache.

use demosight_domain::Diagnostic;
use serde::{Deserialize, Serialize};
use source_vpk::Vpk;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use std::time::UNIX_EPOCH;
use thiserror::Error;

pub const PARSER_VERSION: u32 = 5;
mod backdrop;
pub mod collision;
pub use collision::{
    CollisionAttribute, CollisionHull, CollisionMesh, CollisionScene, CollisionShapeSource,
};
pub mod map_cache;
pub mod radar;
pub use map_cache::{MapCacheKey, cs2_version};
pub use radar::{RadarFloor, radar_floor_at};

#[derive(Debug, Error)]
pub enum AssetError {
    #[error("找不到 CS2 安装目录：{0}")]
    InstallNotFound(String),
    #[error("CS2 安装目录无效（缺少 game/csgo）：{0}")]
    InvalidInstall(String),
    #[error("读取资源包失败：{0}")]
    Vpk(String),
    #[error("资源不存在：{0}")]
    NotFound(String),
    #[error("I/O 错误：{0}")]
    Io(#[from] std::io::Error),
    #[error("缓存错误：{0}")]
    Cache(String),
}

pub type Result<T> = std::result::Result<T, AssetError>;

/// A validated local CS2 install. Holds only paths; never writes into it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cs2Install {
    pub root: PathBuf,
}
impl Cs2Install {
    /// Discover from an explicit path, settings, or common Steam library locations.
    pub fn discover(explicit: Option<&Path>) -> Result<Self> {
        if let Some(p) = explicit {
            return Self::validate(p);
        }
        if let Ok(envp) =
            std::env::var("DEMOSIGHT_CS2_DIR").or_else(|_| std::env::var("OTTO_CS2_DIR"))
            && let Ok(i) = Self::validate(Path::new(&envp))
        {
            return Ok(i);
        }
        for p in Self::candidate_roots() {
            if let Ok(i) = Self::validate(&p) {
                return Ok(i);
            }
        }
        Err(AssetError::InstallNotFound(
            "未在常见 Steam 库中找到 Counter-Strike Global Offensive".into(),
        ))
    }
    pub fn validate(path: &Path) -> Result<Self> {
        let root = if path.join("game").join("csgo").is_dir() {
            path.to_path_buf()
        } else if path.file_name().is_some_and(|n| n == "csgo")
            && path.join("pak01_dir.vpk").exists()
        {
            path.parent()
                .and_then(|g| g.parent())
                .unwrap_or(path)
                .to_path_buf()
        } else {
            return Err(AssetError::InvalidInstall(path.display().to_string()));
        };
        Ok(Self { root })
    }
    pub fn game_dir(&self) -> PathBuf {
        self.root.join("game")
    }
    pub fn csgo_dir(&self) -> PathBuf {
        self.game_dir().join("csgo")
    }
    pub fn core_dir(&self) -> PathBuf {
        self.game_dir().join("core")
    }
    pub fn maps_dir(&self) -> PathBuf {
        self.csgo_dir().join("maps")
    }
    pub fn map_vpk(&self, map: &str) -> PathBuf {
        self.maps_dir().join(format!("{map}.vpk"))
    }
    pub fn map_exists(&self, map: &str) -> bool {
        self.map_vpk(map).is_file()
    }
    pub fn map_names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.maps_dir())
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "vpk") {
                    p.file_stem().map(|s| s.to_string_lossy().to_string())
                } else {
                    None
                }
            })
            .filter(|n| !n.ends_with("_vanity") && !n.ends_with("_night"))
            .collect();
        names.sort();
        names.dedup();
        names
    }
    fn candidate_roots() -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut libs: Vec<PathBuf> = Vec::new();
        for steam in [
            PathBuf::from(r"C:\Program Files (x86)\Steam"),
            PathBuf::from(r"C:\Program Files\Steam"),
        ] {
            libs.push(steam.clone());
            let vdf = steam.join("steamapps").join("libraryfolders.vdf");
            if let Ok(text) = fs::read_to_string(vdf) {
                for line in text.lines() {
                    let t = line.trim();
                    if let Some(rest) = t.strip_prefix("\"path\"")
                        && let Some(start) = rest.find('"')
                    {
                        let tail = &rest[start + 1..];
                        if let Some(end) = tail.find('"') {
                            libs.push(PathBuf::from(tail[..end].replace("\\\\", "\\")));
                        }
                    }
                }
            }
        }
        for lib in libs {
            out.push(
                lib.join("steamapps")
                    .join("common")
                    .join("Counter-Strike Global Offensive"),
            );
        }
        out
    }
}

#[derive(Debug)]
pub struct MountedVpk {
    pub name: String,
    pub path: PathBuf,
    pub vpk: Vpk,
    pub file_count: usize,
    pub relative_to_csgo: String,
}

/// Read-only ordered virtual filesystem over CS2 packages. Case-insensitive, normalizes slashes.
pub struct Vfs {
    packages: Vec<MountedVpk>,
    install: Option<Cs2Install>,
    index: HashMap<String, (usize, String)>,
    diagnostics: Vec<Diagnostic>,
}

impl Vfs {
    pub fn new() -> Self {
        Self {
            packages: Vec::new(),
            install: None,
            index: HashMap::new(),
            diagnostics: Vec::new(),
        }
    }
    pub fn mount_file(&mut self, name: impl Into<String>, path: &Path) -> Result<usize> {
        let name = name.into();
        if !path.is_file() {
            return Err(AssetError::NotFound(path.display().to_string()));
        }
        let vpk =
            Vpk::open(path).map_err(|e| AssetError::Vpk(format!("{}: {e}", path.display())))?;
        let idx = self.packages.len();
        let mut added = 0;
        for (p, _entry) in vpk.entries() {
            let norm = normalize_path(p);
            // First mounted package wins for duplicate paths (later addons could override if mounted first).
            self.index
                .entry(norm)
                .or_insert_with(|| (idx, p.to_string()));
            added += 1;
        }
        let relative_to_csgo = self
            .install
            .as_ref()
            .and_then(|i| path.strip_prefix(i.csgo_dir()).ok())
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        self.packages.push(MountedVpk {
            name,
            path: path.to_path_buf(),
            vpk,
            file_count: added,
            relative_to_csgo,
        });
        Ok(idx)
    }
    /// Mount the game packages needed for a map: core, csgo pak01, and maps/<map>.vpk (if present).
    pub fn mount_cs2(&mut self, install: &Cs2Install, map: &str) -> Result<()> {
        self.install = Some(install.clone());
        let core = install.core_dir().join("pak01_dir.vpk");
        if core.is_file()
            && let Err(e) = self.mount_file("core", &core)
        {
            self.diagnostics.push(Diagnostic::warning(
                "assets",
                "CORE_VPK_FAILED",
                "核心资源包挂载失败",
                e.to_string(),
            ));
        }
        let csgo = install.csgo_dir().join("pak01_dir.vpk");
        if csgo.is_file() {
            self.mount_file("csgo", &csgo)?;
        }
        if !map.is_empty() {
            let map_vpk = install.map_vpk(map);
            if map_vpk.is_file() {
                self.mount_file(format!("map:{map}"), &map_vpk)?;
            } else {
                self.diagnostics.push(Diagnostic::warning(
                    "assets",
                    "MAP_VPK_MISSING",
                    "找不到地图资源包",
                    format!("{}", map_vpk.display()),
                ));
            }
        }
        Ok(())
    }
    pub fn packages(&self) -> &[MountedVpk] {
        &self.packages
    }
    pub fn install(&self) -> Option<&Cs2Install> {
        self.install.as_ref()
    }
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }
    pub fn entry_count(&self) -> usize {
        self.index.len()
    }
    pub fn exists(&self, path: &str) -> bool {
        self.index.contains_key(&normalize_path(path))
    }
    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        let norm = normalize_path(path);
        let (pkg, original) = self
            .index
            .get(&norm)
            .ok_or_else(|| AssetError::NotFound(path.to_string()))?;
        let reader = self.packages[*pkg]
            .vpk
            .open_entry(original)
            .map_err(|e| AssetError::Vpk(e.to_string()))?;
        let len = reader.len();
        if len > 512 * 1024 * 1024 {
            return Err(AssetError::Vpk(format!("资源过大（{} 字节）：{path}", len)));
        }
        let mut buf = Vec::with_capacity(len as usize);
        let mut reader = reader;
        reader.read_to_end(&mut buf)?;
        Ok(buf)
    }
    pub fn list_prefix(&self, prefix: &str) -> Vec<String> {
        let p = normalize_path(prefix);
        let mut out: Vec<String> = self
            .index
            .keys()
            .filter(|k| k.starts_with(&p))
            .cloned()
            .collect();
        out.sort();
        out
    }
    pub fn list_extension(&self, ext: &str) -> Vec<String> {
        let ext = ext.to_ascii_lowercase();
        let mut out: Vec<String> = self
            .index
            .keys()
            .filter(|k| k.ends_with(&ext))
            .cloned()
            .collect();
        out.sort();
        out
    }
}

impl Default for Vfs {
    fn default() -> Self {
        Self::new()
    }
}

pub fn normalize_path(path: &str) -> String {
    path.replace('\\', "/")
        .trim_start_matches('/')
        .to_ascii_lowercase()
}

/// Disk cache under the user's local app data. Keys are (kind, map_or_asset, content hash, parser version).
pub struct AssetCache {
    root: PathBuf,
}
#[derive(Debug, Serialize, Deserialize)]
struct CacheMeta {
    key: String,
    parser_version: u32,
    created_unix: u64,
    payload_len: usize,
}

impl AssetCache {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
    pub fn default_dir() -> PathBuf {
        demosight_platform::cache_dir().join("assets")
    }
    pub fn key(kind: &str, name: &str, content_hash: u64) -> String {
        format!("{kind}-{name}-{content_hash:016x}-v{PARSER_VERSION}")
    }
    pub fn hash_bytes(bytes: &[u8]) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        for b in bytes {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h
    }
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        let dir = self.root.join(key);
        let meta_bytes = fs::read(dir.join("meta.json")).ok()?;
        let meta: CacheMeta = serde_json::from_slice(&meta_bytes).ok()?;
        if meta.key != key || meta.parser_version != PARSER_VERSION {
            return None;
        }
        let payload = fs::read(dir.join("payload.bin")).ok()?;
        if payload.len() != meta.payload_len {
            return None;
        }
        Some(payload)
    }
    pub fn put(&self, key: &str, payload: &[u8]) -> Result<()> {
        let dir = self.root.join(key);
        fs::create_dir_all(&dir)?;
        let meta = CacheMeta {
            key: key.to_string(),
            parser_version: PARSER_VERSION,
            created_unix: std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            payload_len: payload.len(),
        };
        let meta_bytes = serde_json::to_vec(&meta).map_err(|e| AssetError::Cache(e.to_string()))?;
        demosight_platform::atomic_write(&dir.join("payload.bin"), payload)?;
        demosight_platform::atomic_write(&dir.join("meta.json"), &meta_bytes)?;
        Ok(())
    }
    pub fn invalidate(&self, key: &str) -> Result<()> {
        let dir = self.root.join(key);
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        Ok(())
    }
    /// Drop every entry whose key starts with `prefix`, except `keep`. Returns how many went.
    pub fn remove_others(&self, prefix: &str, keep: &str) -> usize {
        fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.starts_with(prefix) && name != keep && entry.path().is_dir()
            })
            .filter(|entry| fs::remove_dir_all(entry.path()).is_ok())
            .count()
    }
    pub fn clear(&self) -> Result<()> {
        if self.root.exists() {
            fs::remove_dir_all(&self.root)?;
        }
        Ok(())
    }
    pub fn entry_count(&self) -> usize {
        fs::read_dir(&self.root)
            .map(|r| r.flatten().filter(|e| e.path().is_dir()).count())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("demosight-assets-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }
    #[test]
    fn only_older_entries_of_the_same_map_are_dropped() {
        let root = temp_dir("older-entries");
        let cache = AssetCache::new(&root);
        let keys = [
            "mapbin-de_ancient-sz1-old",
            "mapbin-de_ancient-sz2-new",
            "mapbin-de_ancient_night-sz1-old",
        ];
        for key in keys {
            cache.put(key, b"map").unwrap();
        }
        fs::write(root.join("mapbin-de_ancient-note.txt"), "not an entry").unwrap();
        assert_eq!(cache.remove_others("mapbin-de_ancient-", keys[1]), 1);
        assert!(cache.get(keys[0]).is_none());
        assert!(cache.get(keys[1]).is_some());
        assert!(cache.get(keys[2]).is_some());
        assert!(root.join("mapbin-de_ancient-note.txt").exists());
        fs::remove_dir_all(root).unwrap();
    }
    fn local_install() -> Option<Cs2Install> {
        Cs2Install::discover(None).ok()
    }

    #[test]
    fn invalid_install_is_rejected() {
        let d = temp_dir("invalid-install");
        assert!(matches!(
            Cs2Install::validate(&d),
            Err(AssetError::InvalidInstall(_))
        ));
    }

    #[test]
    fn vfs_normalizes_and_rejects_missing() {
        let v = Vfs::new();
        assert!(
            v.read("Models\\Thing.VMDL_C")
                .unwrap_err()
                .to_string()
                .contains("不存在")
        );
        assert_eq!(
            normalize_path("\\Maps\\De_Dust2.VMAP_C"),
            "maps/de_dust2.vmap_c"
        );
    }

    #[test]
    fn cache_roundtrip_and_corruption_recovery() {
        let root = temp_dir("cache");
        let cache = AssetCache::new(&root);
        let key = AssetCache::key("test", "x", AssetCache::hash_bytes(b"abc"));
        assert!(cache.get(&key).is_none());
        cache.put(&key, b"payload").unwrap();
        assert_eq!(cache.get(&key).unwrap(), b"payload");
        fs::write(root.join(&key).join("payload.bin"), b"bad").unwrap();
        assert!(cache.get(&key).is_none());
        cache.put(&key, b"fixed").unwrap();
        assert_eq!(cache.get(&key).unwrap(), b"fixed");
        cache.clear().unwrap();
    }

    #[test]
    fn atomic_write_and_cache_key_changes_with_hash() {
        let k1 = AssetCache::key("map", "de_dust2", 1);
        let k2 = AssetCache::key("map", "de_dust2", 2);
        assert_ne!(k1, k2);
        assert!(k1.contains(&format!("v{PARSER_VERSION}")));
    }

    #[test]
    #[ignore = "requires local CS2 install"]
    fn local_team_models_export_real_agents() {
        let Some(install) = local_install() else {
            return;
        };
        for path in crate::model::CT_TEAM_MODELS
            .iter()
            .chain(crate::model::T_TEAM_MODELS.iter())
        {
            let glb = crate::resource::export_agent_glb(&install, path)
                .unwrap_or_else(|| panic!("agent GLB export failed for {path}"));
            assert!(
                glb.len() > 100_000,
                "model {path} GLB too small: {}",
                glb.len()
            );
            let skeleton = crate::animation::parse_model_skeleton_from_glb(&glb)
                .unwrap_or_else(|| panic!("model skeleton missing for {path}"));
            assert!(
                skeleton.bones.len() >= 75,
                "model {path} skeleton too small: {} bones",
                skeleton.bones.len()
            );
            println!(
                "TEAM_MODEL {path} glb_bytes={} bones={}",
                glb.len(),
                skeleton.bones.len()
            );
        }
    }

    #[test]
    #[ignore = "requires local CS2 install"]
    fn local_nm_animation_library_decodes_gameplay_clips() {
        let Some(install) = local_install() else {
            return;
        };
        let mut v = Vfs::new();
        v.mount_cs2(&install, "de_dust2").unwrap();
        let lib = crate::animation::AnimationLibrary::load(&v);
        let nm = lib.skeleton.as_ref().expect("worldmodel NM skeleton");
        assert_eq!(nm.names.len(), 75);
        assert!(
            lib.failures.is_empty(),
            "animation failures: {:?}",
            lib.failures
        );
        assert!(lib.clips.len() >= 20, "clips {}", lib.clips.len());
        for key in [
            "rifle_idle",
            "rifle_run",
            "rifle_crouch",
            "rifle_shoot",
            "c4_plant",
        ] {
            let clip = lib
                .clips
                .get(key)
                .unwrap_or_else(|| panic!("missing clip {key}"));
            assert!(clip.frame_count >= 1);
            let pose = crate::animation::sample_clip(clip, clip.duration * 0.5);
            assert_eq!(pose.rotations.len(), 75);
            assert!(
                pose.rotations
                    .iter()
                    .all(|q| q.iter().all(|v| v.is_finite()))
            );
        }
        let glb =
            crate::resource::export_agent_glb(&install, "agents/models/ctm_fbi/ctm_fbi.vmdl_c")
                .expect("agent GLB");
        let model =
            crate::animation::parse_model_skeleton_from_glb(&glb).expect("94-bone model skeleton");
        assert_eq!(model.bones.len(), 94);
        let err = crate::animation::bind_pose_error(nm, &model);
        assert!(err < 0.001, "bind-pose error {err}");
        // A real run clip must move the pelvis from its bind pose while keeping the skeleton finite.
        let run = lib.clips.get("rifle_run").unwrap();
        let pal = crate::animation::skin_palette(
            nm,
            &crate::animation::sample_clip(run, run.duration * 0.25),
            &model,
        );
        assert!(pal.iter().flatten().flatten().all(|v| v.is_finite()));
        let pelvis = pal[1];
        assert!(
            pelvis[0][3].abs() + pelvis[1][3].abs() + pelvis[2][3].abs() > 0.05,
            "run pose should move bones"
        );
    }

    #[test]
    #[ignore = "requires local CS2 install"]
    fn local_vfs_mounts_dust2_and_reads_map_resource() {
        let Some(install) = local_install() else {
            println!("no install, skipping");
            return;
        };
        println!("install: {}", install.root.display());
        let mut v = Vfs::new();
        v.mount_cs2(&install, "de_dust2").unwrap();
        println!(
            "packages={} entries={} diags={:?}",
            v.packages().len(),
            v.entry_count(),
            v.diagnostics()
        );
        assert!(v.exists("maps/de_dust2.vmap_c"));
        let map = v.read("maps/de_dust2.vmap_c").unwrap();
        println!(
            "map resource len={} first64={:02x?}",
            map.len(),
            &map[..map.len().min(64)]
        );
        assert!(map.len() > 16);
        let models = v.list_prefix("maps/de_dust2/entities/");
        println!("entity assets: {}", models.len());
        assert!(!models.is_empty());
        let _ = v.read("../evil");
        assert!(matches!(v.read("../evil"), Err(AssetError::NotFound(_))));
    }
}

pub mod animation;
pub mod game_sounds;
pub mod model;
pub mod resource;
pub mod sky;
pub mod sound;
pub mod surface;
pub mod voice;
pub mod weapons;
