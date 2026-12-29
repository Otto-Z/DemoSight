//! Real CS2 sound extraction (read-only VPK), PCM decoding, and local cache.

use crate::game_sounds::{DistanceCurve, SoundEventTable};
use crate::{AssetCache, Cs2Install};
use demosight_domain::SoundGroup;
use heatel::{Budget, DirSource, Sound, Vpk};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

pub const AUDIO_CACHE_VERSION: u32 = 1;
pub const AUDIO_CACHE_MAGIC: [u8; 8] = *b"OTTOAUD1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FootstepMaterial {
    Concrete,
    Dirt,
    Wood,
    Metal,
}

#[derive(Debug, Clone)]
pub struct SoundSpec {
    pub key: &'static str,
    pub group: SoundGroup,
    pub vpk_paths: &'static [&'static str],
    pub critical: bool,
    pub max_distance: f32,
}

#[derive(Debug, Clone)]
pub struct PcmClip {
    pub sample_rate: u32,
    pub samples: Arc<[f32]>,
}

impl PcmClip {
    pub fn frame_count(&self) -> usize {
        self.samples.len()
    }
}

#[derive(Debug, Clone, Default)]
pub struct SoundBankReport {
    pub cache_hits: usize,
    pub decoded: usize,
    pub missing: usize,
    pub failed: usize,
    pub total_keys: usize,
    pub available_keys: usize,
    pub paths: Vec<String>,
    pub failures: Vec<String>,
    pub diagnostics: Vec<String>,
}

#[derive(Debug, Clone)]
struct EntryState {
    clips: Vec<Arc<PcmClip>>,
    variant_crcs: Vec<u32>,
}

/// A sound event as CS2 defines it, ready to play.
#[derive(Debug, Clone)]
pub struct GameSound {
    pub name: String,
    pub clips: Vec<Arc<PcmClip>>,
    pub volume: f32,
    pub mix_group: String,
    pub curve: Option<DistanceCurve>,
    pub speed_curve: Option<DistanceCurve>,
    pub block_seconds: f32,
    pub children: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct SoundBank {
    entries: BTreeMap<String, EntryState>,
    game_sounds: BTreeMap<u32, GameSound>,
    report: SoundBankReport,
}

impl SoundBank {
    pub fn load(install: Option<&Cs2Install>, cache_root: &Path) -> (Arc<Self>, SoundBankReport) {
        Self::load_with_events(install, cache_root, &BTreeSet::new())
    }

    /// Load the static clips, and the CS2 definitions and clips of `events` (by
    /// [`crate::game_sounds::sound_event_hash`]).
    pub fn load_with_events(
        install: Option<&Cs2Install>,
        cache_root: &Path,
        events: &BTreeSet<u32>,
    ) -> (Arc<Self>, SoundBankReport) {
        let mut bank = SoundBank {
            entries: BTreeMap::new(),
            game_sounds: BTreeMap::new(),
            report: SoundBankReport {
                total_keys: sound_specs().len(),
                ..Default::default()
            },
        };
        let Some(install) = install else {
            bank.report
                .diagnostics
                .push("未找到 CS2 安装目录，真实音效不可用（静默降级）".into());
            let report = bank.report.clone();
            return (Arc::new(bank), report);
        };
        let csgo = install.csgo_dir();
        let src = DirSource::new(&csgo);
        let vpk = match Vpk::open(&src, "pak01_dir.vpk") {
            Ok(v) => v,
            Err(err) => {
                bank.report
                    .failures
                    .push(format!("pak01_dir.vpk 打开失败：{err}"));
                bank.report.missing = bank.report.total_keys;
                let report = bank.report.clone();
                return (Arc::new(bank), report);
            }
        };
        let cache = AssetCache::new(cache_root);
        for spec in sound_specs() {
            bank.load_spec(&vpk, &src, &cache, &spec);
        }
        if !events.is_empty() {
            let (table, failures) = SoundEventTable::from_vpk(&vpk, &src);
            bank.report.failures.extend(failures);
            bank.load_game_sounds(&table, events, |bank, path| {
                bank.load_clip(&vpk, &src, &cache, "game_sound", path)
                    .map(|(clip, _, _)| clip)
            });
        }
        let report = bank.report.clone();
        (Arc::new(bank), report)
    }

    /// Build a bank from already decoded clips. Used where no CS2 install is available,
    /// such as tests that check which sound an event resolves to.
    pub fn from_clips(clips: impl IntoIterator<Item = (String, Vec<PcmClip>)>) -> Arc<Self> {
        let mut entries = BTreeMap::new();
        for (key, clips) in clips {
            if clips.is_empty() {
                continue;
            }
            entries.insert(
                key,
                EntryState {
                    variant_crcs: vec![0; clips.len()],
                    clips: clips.into_iter().map(Arc::new).collect(),
                },
            );
        }
        let report = SoundBankReport {
            total_keys: entries.len(),
            available_keys: entries.len(),
            ..Default::default()
        };
        Arc::new(SoundBank {
            entries,
            game_sounds: BTreeMap::new(),
            report,
        })
    }

    /// Add the definitions of `events` and of the events they start, fetching clips by VPK path.
    pub fn load_game_sounds(
        &mut self,
        table: &SoundEventTable,
        events: &BTreeSet<u32>,
        mut clip: impl FnMut(&mut Self, &str) -> Option<Arc<PcmClip>>,
    ) {
        // Events share files, so each is fetched once.
        let mut fetched: BTreeMap<String, Option<Arc<PcmClip>>> = BTreeMap::new();
        for event in table.with_children(events.iter().copied()) {
            let Some(def) = table.get(event) else {
                continue;
            };
            let mut clips = Vec::with_capacity(def.files.len());
            for file in &def.files {
                let found = match fetched.get(file) {
                    Some(found) => found.clone(),
                    None => {
                        let found = clip(self, &format!("{file}_c"));
                        fetched.insert(file.clone(), found.clone());
                        found
                    }
                };
                clips.extend(found.map(|clip| pitched(clip, def.pitch)));
            }
            self.game_sounds.insert(
                event,
                GameSound {
                    name: def.name.clone(),
                    clips,
                    volume: def.volume,
                    mix_group: def.mix_group.clone(),
                    curve: def.curve.clone(),
                    speed_curve: def.speed_curve.clone(),
                    block_seconds: def.block_seconds,
                    children: def.children.clone(),
                },
            );
        }
    }

    pub fn game_sound(&self, event: u32) -> Option<&GameSound> {
        self.game_sounds.get(&event)
    }

    pub fn has_game_sounds(&self) -> bool {
        self.game_sounds
            .values()
            .any(|sound| !sound.clips.is_empty())
    }

    /// One clip from the cache or the VPK, with its CRC and whether it was decoded now.
    fn load_clip(
        &mut self,
        vpk: &Vpk,
        src: &DirSource,
        cache: &AssetCache,
        key: &str,
        path: &str,
    ) -> Option<(Arc<PcmClip>, u32, bool)> {
        let Some(entry) = vpk.get(path) else {
            self.report.missing += 1;
            self.report.failures.push(format!("{key}：VPK 缺失 {path}"));
            return None;
        };
        let crc = entry.crc();
        let cache_key = audio_cache_key(key, path, crc);
        if let Some(payload) = cache.get(&cache_key) {
            if let Some(clip) = decode_cached_pcm(&payload) {
                return Some((Arc::new(clip), crc, false));
            }
            self.report
                .diagnostics
                .push(format!("{key}：缓存损坏，重新解码 {path}"));
        }
        let failure = match vpk.read_file(src, path) {
            Ok(bytes) => match decode_vsnd(&bytes) {
                Ok(clip) => {
                    let payload = encode_cached_pcm(&clip);
                    if let Err(err) = cache.put(&cache_key, &payload) {
                        self.report
                            .diagnostics
                            .push(format!("{key}：缓存写入失败：{err}"));
                    }
                    return Some((Arc::new(clip), crc, true));
                }
                Err(err) => format!("{key}：解码失败 {path}：{err}"),
            },
            Err(err) => format!("{key}：VPK 读取失败 {path}：{err}"),
        };
        self.report.failed += 1;
        self.report.failures.push(failure);
        None
    }

    fn load_spec(&mut self, vpk: &Vpk, src: &DirSource, cache: &AssetCache, spec: &SoundSpec) {
        let mut clips = Vec::new();
        let mut crcs = Vec::new();
        let mut hit_any = false;
        let mut decoded_any = false;
        for path in spec.vpk_paths {
            if let Some((clip, crc, decoded)) = self.load_clip(vpk, src, cache, spec.key, path) {
                clips.push(clip);
                crcs.push(crc);
                hit_any |= !decoded;
                decoded_any |= decoded;
            }
        }
        if hit_any {
            self.report.cache_hits += 1;
        }
        if decoded_any {
            self.report.decoded += 1;
        }
        if clips.is_empty() {
            self.report
                .diagnostics
                .push(format!("{}：无可用真实音频（静音）", spec.key));
            return;
        }
        self.report.available_keys += 1;
        self.report
            .paths
            .push(format!("{}: {} variant(s)", spec.key, clips.len()));
        self.entries.insert(
            spec.key.to_string(),
            EntryState {
                clips,
                variant_crcs: crcs,
            },
        );
    }

    pub fn clip(&self, key: &str, variant_seed: u32) -> Option<Arc<PcmClip>> {
        let entry = self.entries.get(key)?;
        if entry.clips.is_empty() {
            return None;
        }
        Some(Arc::clone(
            &entry.clips[variant_index(variant_seed, entry.clips.len())],
        ))
    }

    pub fn clip_for_weapon(
        &self,
        weapon: &str,
        variant_seed: u32,
    ) -> Option<(String, Arc<PcmClip>)> {
        let key = resolve_shot_key(weapon)?;
        self.clip(key.as_str(), variant_seed)
            .map(|clip| (key.as_str().to_string(), clip))
    }

    pub fn stats(&self) -> SoundBankStats {
        SoundBankStats {
            total_keys: self.report.total_keys,
            available_keys: self.entries.len(),
            total_clips: self.entries.values().map(|e| e.clips.len()).sum(),
            cache_hits: self.report.cache_hits,
            decoded: self.report.decoded,
            missing: self.report.missing,
            failed: self.report.failed,
        }
    }

    pub fn report(&self) -> &SoundBankReport {
        &self.report
    }

    pub fn failures(&self) -> &[String] {
        &self.report.failures
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    pub fn variant_crcs(&self, key: &str) -> &[u32] {
        self.entries
            .get(key)
            .map(|e| e.variant_crcs.as_slice())
            .unwrap_or(&[])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoundBankStats {
    pub total_keys: usize,
    pub available_keys: usize,
    pub total_clips: usize,
    pub cache_hits: usize,
    pub decoded: usize,
    pub missing: usize,
    pub failed: usize,
}

/// Decode a vsnd_c resource via heatel, then its embedded WAV/MP3 via symphonia.
pub fn decode_vsnd(bytes: &[u8]) -> Result<PcmClip, String> {
    let mut budget = Budget::default();
    let sound =
        Sound::parse(bytes, &mut budget).map_err(|e| format!("heatel Sound::parse: {e}"))?;
    let file = sound.file();
    decode_embedded_audio(file.as_ref())
}

pub fn decode_embedded_audio(bytes: &[u8]) -> Result<PcmClip, String> {
    use symphonia::core::codecs::audio::AudioDecoderOptions;
    use symphonia::core::errors::Error as SymError;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
    use symphonia::core::meta::MetadataOptions;

    let mss = MediaSourceStream::new(
        Box::new(std::io::Cursor::new(bytes.to_vec())),
        MediaSourceStreamOptions::default(),
    );
    let hint = Hint::new();
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| format!("symphonia probe: {e}"))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| "symphonia: no audio track".to_string())?;
    let codec_params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| "symphonia: no audio codec params".to_string())?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(codec_params, &AudioDecoderOptions::default())
        .map_err(|e| format!("symphonia decoder: {e}"))?;
    let track_id = track.id;
    let mut interleaved: Vec<f32> = Vec::new();
    let mut decoded_rate = 0u32;
    let mut decoded_channels = 0usize;
    while let Some(packet) = format
        .next_packet()
        .map_err(|e| format!("symphonia next_packet: {e}"))?
    {
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(audio_buf) => {
                let spec = audio_buf.spec();
                decoded_rate = spec.rate();
                decoded_channels = spec.channels().count();
                let old_len = interleaved.len();
                let total = audio_buf.samples_interleaved();
                interleaved.resize(old_len + total, 0.0);
                audio_buf.copy_to_slice_interleaved(&mut interleaved[old_len..]);
            }
            Err(SymError::DecodeError(_)) => continue,
            Err(SymError::IoError(_)) => break,
            Err(err) => return Err(format!("symphonia decode: {err}")),
        }
    }
    if decoded_rate == 0 || decoded_channels == 0 || interleaved.is_empty() {
        return Err("symphonia: decoded no audio".into());
    }
    let samples: Vec<f32> = if decoded_channels == 1 {
        interleaved
    } else {
        interleaved
            .chunks_exact(decoded_channels)
            .map(|frame| frame.iter().copied().sum::<f32>() / decoded_channels as f32)
            .collect()
    };
    if !samples.iter().all(|s| s.is_finite()) {
        return Err("decoded PCM contains non-finite samples".into());
    }
    Ok(PcmClip {
        sample_rate: decoded_rate,
        samples: samples.into(),
    })
}

pub fn audio_cache_key(key: &str, vpk_path: &str, crc: u32) -> String {
    let path_hash = AssetCache::hash_bytes(vpk_path.as_bytes());
    format!("audio-{key}-{path_hash:016x}-{crc:08x}-v{AUDIO_CACHE_VERSION}")
}

pub fn encode_cached_pcm(clip: &PcmClip) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + clip.samples.len() * 4);
    out.extend_from_slice(&AUDIO_CACHE_MAGIC);
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&clip.sample_rate.to_le_bytes());
    out.extend_from_slice(&(clip.samples.len() as u32).to_le_bytes());
    for sample in clip.samples.iter() {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

pub fn decode_cached_pcm(bytes: &[u8]) -> Option<PcmClip> {
    if bytes.len() < 20 || bytes[..8] != AUDIO_CACHE_MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
    if version != 1 {
        return None;
    }
    let sample_rate = u32::from_le_bytes(bytes[12..16].try_into().ok()?);
    let frames = u32::from_le_bytes(bytes[16..20].try_into().ok()?) as usize;
    if !(8_000..=384_000).contains(&sample_rate) {
        return None;
    }
    if bytes.len() != 20 + frames.checked_mul(4)? {
        return None;
    }
    let mut samples = Vec::with_capacity(frames);
    for chunk in bytes[20..].as_chunks::<4>().0 {
        let value = f32::from_le_bytes(*chunk);
        if !value.is_finite() {
            return None;
        }
        samples.push(value);
    }
    Some(PcmClip {
        sample_rate,
        samples: samples.into(),
    })
}

pub fn variant_index(seed: u32, len: usize) -> usize {
    if len <= 1 { 0 } else { (seed as usize) % len }
}

/// Deterministic static manifest. All paths were verified read-only against local CS2 pak01_dir.vpk.
pub fn sound_specs() -> Vec<SoundSpec> {
    let mut out = Vec::new();
    macro_rules! spec {
        ($key:expr, $group:expr, $critical:expr, $max:expr, [$($p:expr),+ $(,)?]) => {
            out.push(SoundSpec {
                key: $key,
                group: $group,
                vpk_paths: &[$($p),+],
                critical: $critical,
                max_distance: $max,
            });
        };
    }
    let g = SoundGroup::Gunshots;
    spec!(
        "shot_ak47",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/ak47/ak47_01.vsnd_c",
            "sounds/weapons/ak47/ak47_02.vsnd_c",
            "sounds/weapons/ak47/ak47_03.vsnd_c",
            "sounds/weapons/ak47/ak47_04.vsnd_c"
        ]
    );
    spec!(
        "shot_m4a1",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/m4a1/m4a1_01.vsnd_c",
            "sounds/weapons/m4a1/m4a1_02.vsnd_c",
            "sounds/weapons/m4a1/m4a1_03.vsnd_c",
            "sounds/weapons/m4a1/m4a1_04.vsnd_c"
        ]
    );
    spec!(
        "shot_m4a1_silencer",
        g,
        true,
        4096.0,
        ["sounds/weapons/m4a1/m4a1_silencer_01.vsnd_c"]
    );
    spec!(
        "shot_awp",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/awp/awp_01.vsnd_c",
            "sounds/weapons/awp/awp_02.vsnd_c"
        ]
    );
    spec!(
        "shot_usp",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/usp/usp_01.vsnd_c",
            "sounds/weapons/usp/usp_02.vsnd_c",
            "sounds/weapons/usp/usp_03.vsnd_c"
        ]
    );
    spec!(
        "shot_glock18",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/glock18/glock_01.vsnd_c",
            "sounds/weapons/glock18/glock_02.vsnd_c"
        ]
    );
    spec!(
        "shot_deagle",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/deagle/deagle_01.vsnd_c",
            "sounds/weapons/deagle/deagle_02.vsnd_c"
        ]
    );
    spec!(
        "shot_famas",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/famas/famas_01.vsnd_c",
            "sounds/weapons/famas/famas_02.vsnd_c",
            "sounds/weapons/famas/famas_03.vsnd_c"
        ]
    );
    spec!(
        "shot_galilar",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/galilar/galil_01.vsnd_c",
            "sounds/weapons/galilar/galil_02.vsnd_c",
            "sounds/weapons/galilar/galil_03.vsnd_c",
            "sounds/weapons/galilar/galil_04.vsnd_c"
        ]
    );
    spec!(
        "shot_aug",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/aug/aug_01.vsnd_c",
            "sounds/weapons/aug/aug_02.vsnd_c",
            "sounds/weapons/aug/aug_03.vsnd_c",
            "sounds/weapons/aug/aug_04.vsnd_c"
        ]
    );
    spec!(
        "shot_sg556",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/sg556/sg556_01.vsnd_c",
            "sounds/weapons/sg556/sg556_02.vsnd_c",
            "sounds/weapons/sg556/sg556_03.vsnd_c",
            "sounds/weapons/sg556/sg556_04.vsnd_c"
        ]
    );
    spec!(
        "shot_mp9",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/mp9/mp9_01.vsnd_c",
            "sounds/weapons/mp9/mp9_02.vsnd_c",
            "sounds/weapons/mp9/mp9_03.vsnd_c",
            "sounds/weapons/mp9/mp9_04.vsnd_c"
        ]
    );
    spec!(
        "shot_mac10",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/mac10/mac10_01.vsnd_c",
            "sounds/weapons/mac10/mac10_02.vsnd_c"
        ]
    );
    spec!(
        "shot_mp7",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/mp7/mp7_01.vsnd_c",
            "sounds/weapons/mp7/mp7_02.vsnd_c",
            "sounds/weapons/mp7/mp7_03.vsnd_c",
            "sounds/weapons/mp7/mp7_04.vsnd_c"
        ]
    );
    spec!(
        "shot_ump45",
        g,
        true,
        4096.0,
        ["sounds/weapons/ump45/ump45_02.vsnd_c"]
    );
    spec!(
        "shot_p90",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/p90/p90_01.vsnd_c",
            "sounds/weapons/p90/p90_02.vsnd_c"
        ]
    );
    spec!(
        "shot_ssg08",
        g,
        true,
        4096.0,
        ["sounds/weapons/ssg08/ssg08_01.vsnd_c"]
    );
    spec!(
        "shot_scar20",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/scar20/scar20_01.vsnd_c",
            "sounds/weapons/scar20/scar20_02.vsnd_c",
            "sounds/weapons/scar20/scar20_03.vsnd_c"
        ]
    );
    spec!(
        "shot_g3sg1",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/g3sg1/g3sg1_01.vsnd_c",
            "sounds/weapons/g3sg1/g3sg1_02.vsnd_c",
            "sounds/weapons/g3sg1/g3sg1_03.vsnd_c"
        ]
    );
    spec!(
        "shot_nova",
        g,
        true,
        4096.0,
        ["sounds/weapons/nova/nova-1.vsnd_c"]
    );
    spec!(
        "shot_xm1014",
        g,
        true,
        4096.0,
        ["sounds/weapons/xm1014/xm1014-1.vsnd_c"]
    );
    spec!(
        "shot_sawedoff",
        g,
        true,
        4096.0,
        ["sounds/weapons/sawedoff/sawedoff-1.vsnd_c"]
    );
    spec!(
        "shot_mag7",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/mag7/mag7_01.vsnd_c",
            "sounds/weapons/mag7/mag7_02.vsnd_c"
        ]
    );
    spec!(
        "shot_p250",
        g,
        true,
        4096.0,
        ["sounds/weapons/p250/p250_01.vsnd_c"]
    );
    spec!(
        "shot_fiveseven",
        g,
        true,
        4096.0,
        ["sounds/weapons/fiveseven/fiveseven_01.vsnd_c"]
    );
    spec!(
        "shot_tec9",
        g,
        true,
        4096.0,
        ["sounds/weapons/tec9/tec9_02.vsnd_c"]
    );
    spec!(
        "shot_cz75a",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/cz75a/cz75_01.vsnd_c",
            "sounds/weapons/cz75a/cz75_02.vsnd_c",
            "sounds/weapons/cz75a/cz75_03.vsnd_c"
        ]
    );
    spec!(
        "shot_elite",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/elite/elites_01.vsnd_c",
            "sounds/weapons/elite/elites_02.vsnd_c",
            "sounds/weapons/elite/elites_03.vsnd_c",
            "sounds/weapons/elite/elites_04.vsnd_c"
        ]
    );
    spec!(
        "shot_revolver",
        g,
        true,
        4096.0,
        ["sounds/weapons/revolver/revolver-1_01.vsnd_c"]
    );
    spec!(
        "shot_negev",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/negev/negev_01.vsnd_c",
            "sounds/weapons/negev/negev_02.vsnd_c"
        ]
    );
    spec!(
        "shot_m249",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/m249/m249_01.vsnd_c",
            "sounds/weapons/m249/m249_02.vsnd_c",
            "sounds/weapons/m249/m249_03.vsnd_c"
        ]
    );
    spec!(
        "shot_bizon",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/bizon/bizon_01.vsnd_c",
            "sounds/weapons/bizon/bizon_02.vsnd_c"
        ]
    );
    spec!(
        "shot_mp5",
        g,
        true,
        4096.0,
        ["sounds/weapons/mp5/mp5_01.vsnd_c"]
    );
    spec!(
        "shot_hkp2000",
        g,
        true,
        4096.0,
        [
            "sounds/weapons/hkp2000/hkp2000_01.vsnd_c",
            "sounds/weapons/hkp2000/hkp2000_02.vsnd_c",
            "sounds/weapons/hkp2000/hkp2000_03.vsnd_c"
        ]
    );
    spec!(
        "shot_taser",
        g,
        true,
        4096.0,
        ["sounds/weapons/taser/taser_shoot.vsnd_c"]
    );

    let items = SoundGroup::Items;
    spec!(
        "reload_ak47",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/ak47/ak47_clipout_01.vsnd_c",
            "sounds/weapons/ak47/ak47_boltpull_01.vsnd_c"
        ]
    );
    spec!(
        "reload_m4a1",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/m4a1/m4a1_clipout.vsnd_c",
            "sounds/weapons/m4a1/m4a1_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_awp",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/awp/awp_clipout.vsnd_c",
            "sounds/weapons/awp/awp_boltback.vsnd_c",
            "sounds/weapons/awp/awp_boltforward.vsnd_c"
        ]
    );
    spec!(
        "reload_usp",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/usp/usp_clipout.vsnd_c",
            "sounds/weapons/usp/usp_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_glock18",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/glock18/glock_clipout.vsnd_c",
            "sounds/weapons/glock18/glock_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_deagle",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/deagle/de_clipout.vsnd_c",
            "sounds/weapons/deagle/de_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_famas",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/famas/famas_clipout.vsnd_c",
            "sounds/weapons/famas/famas_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_galilar",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/galilar/galil_clipout.vsnd_c",
            "sounds/weapons/galilar/galil_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_aug",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/aug/aug_clipout.vsnd_c",
            "sounds/weapons/aug/aug_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_sg556",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/sg556/sg556_clipout.vsnd_c",
            "sounds/weapons/sg556/sg556_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_mp9",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/mp9/mp9_clipout.vsnd_c",
            "sounds/weapons/mp9/mp9_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_mac10",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/mac10/mac10_clipout.vsnd_c",
            "sounds/weapons/mac10/mac10_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_mp7",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/mp7/mp7_clipout.vsnd_c",
            "sounds/weapons/mp7/mp7_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_ump45",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/ump45/ump45_clipout.vsnd_c",
            "sounds/weapons/ump45/ump45_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_p90",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/p90/p90_clipout.vsnd_c",
            "sounds/weapons/p90/p90_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_ssg08",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/ssg08/ssg08_clipout.vsnd_c",
            "sounds/weapons/ssg08/ssg08_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_scar20",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/scar20/scar20_clipout.vsnd_c",
            "sounds/weapons/scar20/scar20_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_g3sg1",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/g3sg1/g3sg1_clipout.vsnd_c",
            "sounds/weapons/g3sg1/g3sg1_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_mag7",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/mag7/mag7_clipout.vsnd_c",
            "sounds/weapons/mag7/mag7_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_p250",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/p250/p250_clipout.vsnd_c",
            "sounds/weapons/p250/p250_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_fiveseven",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/fiveseven/fiveseven_clipout.vsnd_c",
            "sounds/weapons/fiveseven/fiveseven_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_tec9",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/tec9/tec9_clipout.vsnd_c",
            "sounds/weapons/tec9/tec9_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_cz75a",
        items,
        false,
        2048.0,
        ["sounds/weapons/cz75a/cz75_clipin_01.vsnd_c"]
    );
    spec!(
        "reload_elite",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/elite/elite_clipout.vsnd_c",
            "sounds/weapons/elite/elite_leftclipin.vsnd_c"
        ]
    );
    spec!(
        "reload_revolver",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/revolver/revolver_clipout.vsnd_c",
            "sounds/weapons/revolver/revolver_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_nova",
        items,
        false,
        2048.0,
        ["sounds/weapons/nova/nova_insertshell_01.vsnd_c"]
    );
    spec!(
        "reload_xm1014",
        items,
        false,
        2048.0,
        ["sounds/weapons/xm1014/xm1014_insertshell_01.vsnd_c"]
    );
    spec!(
        "reload_sawedoff",
        items,
        false,
        2048.0,
        ["sounds/weapons/sawedoff/sawedoff_insertshell_01.vsnd_c"]
    );
    spec!(
        "reload_bizon",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/bizon/bizon_clipout.vsnd_c",
            "sounds/weapons/bizon/bizon_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_mp5",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/mp5/mp5_clipout.vsnd_c",
            "sounds/weapons/mp5/mp5_clipin.vsnd_c"
        ]
    );
    spec!(
        "reload_hkp2000",
        items,
        false,
        2048.0,
        [
            "sounds/weapons/hkp2000/hkp2000_clipout.vsnd_c",
            "sounds/weapons/hkp2000/hkp2000_clipin.vsnd_c"
        ]
    );

    let f = SoundGroup::Footsteps;
    spec!(
        "footstep_concrete",
        f,
        false,
        2048.0,
        [
            "sounds/player/footsteps/concrete_ct_01.vsnd_c",
            "sounds/player/footsteps/concrete_ct_02.vsnd_c",
            "sounds/player/footsteps/concrete_ct_03.vsnd_c",
            "sounds/player/footsteps/concrete_ct_04.vsnd_c",
            "sounds/player/footsteps/concrete_ct_05.vsnd_c",
            "sounds/player/footsteps/concrete_ct_06.vsnd_c",
            "sounds/player/footsteps/concrete_ct_07.vsnd_c",
            "sounds/player/footsteps/concrete_ct_08.vsnd_c",
            "sounds/player/footsteps/concrete_ct_09.vsnd_c",
            "sounds/player/footsteps/concrete_ct_10.vsnd_c",
            "sounds/player/footsteps/concrete_ct_11.vsnd_c",
            "sounds/player/footsteps/concrete_ct_12.vsnd_c",
            "sounds/player/footsteps/concrete_ct_13.vsnd_c",
            "sounds/player/footsteps/concrete_ct_14.vsnd_c",
            "sounds/player/footsteps/concrete_ct_15.vsnd_c",
            "sounds/player/footsteps/concrete_ct_16.vsnd_c",
            "sounds/player/footsteps/concrete_ct_17.vsnd_c"
        ]
    );
    spec!(
        "footstep_dirt",
        f,
        false,
        2048.0,
        [
            "sounds/player/footsteps/dirt_01.vsnd_c",
            "sounds/player/footsteps/dirt_02.vsnd_c",
            "sounds/player/footsteps/dirt_03.vsnd_c",
            "sounds/player/footsteps/dirt_04.vsnd_c",
            "sounds/player/footsteps/dirt_05.vsnd_c",
            "sounds/player/footsteps/dirt_06.vsnd_c",
            "sounds/player/footsteps/dirt_07.vsnd_c",
            "sounds/player/footsteps/dirt_08.vsnd_c",
            "sounds/player/footsteps/dirt_09.vsnd_c",
            "sounds/player/footsteps/dirt_10.vsnd_c",
            "sounds/player/footsteps/dirt_11.vsnd_c",
            "sounds/player/footsteps/dirt_12.vsnd_c",
            "sounds/player/footsteps/dirt_13.vsnd_c",
            "sounds/player/footsteps/dirt_14.vsnd_c"
        ]
    );
    spec!(
        "footstep_wood",
        f,
        false,
        2048.0,
        [
            "sounds/player/footsteps/wood_01.vsnd_c",
            "sounds/player/footsteps/wood_02.vsnd_c",
            "sounds/player/footsteps/wood_03.vsnd_c",
            "sounds/player/footsteps/wood_04.vsnd_c",
            "sounds/player/footsteps/wood_05.vsnd_c",
            "sounds/player/footsteps/wood_06.vsnd_c",
            "sounds/player/footsteps/wood_07.vsnd_c",
            "sounds/player/footsteps/wood_08.vsnd_c",
            "sounds/player/footsteps/wood_09.vsnd_c",
            "sounds/player/footsteps/wood_10.vsnd_c",
            "sounds/player/footsteps/wood_11.vsnd_c",
            "sounds/player/footsteps/wood_12.vsnd_c",
            "sounds/player/footsteps/wood_13.vsnd_c",
            "sounds/player/footsteps/wood_14.vsnd_c",
            "sounds/player/footsteps/wood_15.vsnd_c"
        ]
    );
    spec!(
        "footstep_metal",
        f,
        false,
        2048.0,
        [
            "sounds/player/footsteps/metal_auto_01.vsnd_c",
            "sounds/player/footsteps/metal_auto_02.vsnd_c",
            "sounds/player/footsteps/metal_auto_03.vsnd_c",
            "sounds/player/footsteps/metal_auto_04.vsnd_c",
            "sounds/player/footsteps/metal_auto_05.vsnd_c",
            "sounds/player/footsteps/metal_auto_06.vsnd_c"
        ]
    );

    spec!(
        "item_hegrenade_detonate",
        items,
        true,
        4096.0,
        [
            "sounds/weapons/hegrenade/hegrenade_detonate_02.vsnd_c",
            "sounds/weapons/hegrenade/hegrenade_detonate_03.vsnd_c"
        ]
    );
    spec!(
        "item_flashbang_explode",
        items,
        true,
        4096.0,
        [
            "sounds/weapons/flashbang/flashbang_explode1.vsnd_c",
            "sounds/weapons/flashbang/flashbang_explode2.vsnd_c"
        ]
    );
    spec!(
        "item_smoke_emit",
        items,
        false,
        4096.0,
        ["sounds/weapons/smokegrenade/smoke_emit.vsnd_c"]
    );
    spec!(
        "item_molotov_detonate",
        items,
        true,
        4096.0,
        [
            "sounds/weapons/molotov/molotov_detonate_1.vsnd_c",
            "sounds/weapons/molotov/molotov_detonate_2.vsnd_c"
        ]
    );
    spec!(
        "item_fire_ignite",
        items,
        false,
        4096.0,
        [
            "sounds/weapons/molotov/fire_ignite_1.vsnd_c",
            "sounds/weapons/molotov/fire_ignite_2.vsnd_c"
        ]
    );
    spec!(
        "item_incendiary_detonate",
        items,
        true,
        4096.0,
        [
            "sounds/weapons/incgrenade/inc_grenade_detonate_1.vsnd_c",
            "sounds/weapons/incgrenade/inc_grenade_detonate_2.vsnd_c"
        ]
    );
    spec!(
        "item_decoy_draw",
        items,
        false,
        2048.0,
        ["sounds/weapons/decoy/decoy_draw_01.vsnd_c"]
    );
    spec!(
        "item_c4_initiate",
        items,
        true,
        4096.0,
        ["sounds/weapons/c4/c4_initiate.vsnd_c"]
    );
    spec!(
        "item_c4_click",
        items,
        true,
        2048.0,
        ["sounds/weapons/c4/c4_click.vsnd_c"]
    );
    spec!(
        "item_c4_beep",
        items,
        true,
        4096.0,
        ["sounds/weapons/c4/c4_beep2.vsnd_c"]
    );
    spec!(
        "item_c4_beep_10sec",
        items,
        true,
        4096.0,
        ["sounds/weapons/c4/c4_beep2_10sec.vsnd_c"]
    );
    spec!(
        "item_c4_disarm_start",
        items,
        true,
        4096.0,
        ["sounds/weapons/c4/c4_disarmstart.vsnd_c"]
    );
    spec!(
        "item_c4_disarm_finish",
        items,
        true,
        4096.0,
        ["sounds/weapons/c4/c4_disarmfinish.vsnd_c"]
    );
    spec!(
        "item_c4_explode",
        items,
        true,
        8192.0,
        ["sounds/weapons/c4/c4_explode1.vsnd_c"]
    );

    let u = SoundGroup::Ui;
    spec!(
        "ui_round_start",
        u,
        false,
        0.0,
        ["sounds/ui/freeze_cam.vsnd_c"]
    );
    spec!(
        "ui_round_end",
        u,
        false,
        0.0,
        ["sounds/ui/lastroundhalf.vsnd_c"]
    );
    spec!("ui_kill", u, false, 0.0, ["sounds/ui/deathnotice.vsnd_c"]);
    out
}

/// CS2 changes pitch by playing the file faster or slower.
fn pitched(clip: Arc<PcmClip>, pitch: f32) -> Arc<PcmClip> {
    if !(0.25..=4.0).contains(&pitch) || (pitch - 1.0).abs() < 1e-3 {
        return clip;
    }
    Arc::new(PcmClip {
        sample_rate: (clip.sample_rate as f32 * pitch).round() as u32,
        samples: Arc::clone(&clip.samples),
    })
}

/// Pure mapping for bomb state events into the static item keys.
pub fn resolve_bomb_event_key(event_kind: &str) -> Option<&'static str> {
    match compact_key(event_kind).as_str() {
        "bombplantstart" | "plantstart" | "c4initiate" => Some("item_c4_initiate"),
        "bombplanted" | "planted" => Some("item_c4_click"),
        "bombdefusestart" | "defusestart" => Some("item_c4_disarm_start"),
        "bombdefuse" | "defused" | "defuse" => Some("item_c4_disarm_finish"),
        "bombexplode" | "explode" | "exploded" => Some("item_c4_explode"),
        "bombtick" | "c4beep" => Some("item_c4_beep"),
        "bombtick10sec" | "c4beep10sec" => Some("item_c4_beep_10sec"),
        _ => None,
    }
}

/// Pure mapping for interface event labels into the static UI keys.
pub fn resolve_ui_event_key(event_kind: &str) -> Option<&'static str> {
    match compact_key(event_kind).as_str() {
        "roundstart" | "freezeend" => Some("ui_round_start"),
        "roundend" | "matchend" | "lastroundhalf" => Some("ui_round_end"),
        "kill" | "deathnotice" => Some("ui_kill"),
        _ => None,
    }
}

fn compact_key(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Stable variant seed derived from a demo tick and optional actor key.
pub fn stable_variant_seed(tick: i32, actor: Option<&str>, salt: u32) -> u32 {
    let mut h = 0x811c_9dc5u32;
    for b in tick.to_le_bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    if let Some(actor) = actor {
        for b in actor.as_bytes() {
            h ^= u32::from(*b);
            h = h.wrapping_mul(0x0100_0193);
        }
    }
    h ^= salt;
    h = h.wrapping_mul(0x0100_0193);
    h
}

/// Manifest lookup by key, for mapping consistency tests and diagnostics.
pub fn find_sound_spec(key: &str) -> Option<SoundSpec> {
    sound_specs().into_iter().find(|s| s.key == key)
}

/// Pure manifest validation: keys are unique and every mapped key exists in the manifest.
pub fn validate_manifest() -> Vec<String> {
    let mut issues = Vec::new();
    let specs = sound_specs();
    let mut seen = std::collections::BTreeSet::new();
    for spec in &specs {
        if !seen.insert(spec.key) {
            issues.push(format!("duplicate sound key: {}", spec.key));
        }
        if spec.vpk_paths.is_empty() {
            issues.push(format!("sound key {} has no VPK path", spec.key));
        }
        for path in spec.vpk_paths {
            if !path.ends_with(".vsnd_c") || !path.starts_with("sounds/") {
                issues.push(format!(
                    "sound key {} has invalid VPK path {path}",
                    spec.key
                ));
            }
        }
    }
    let probes = [
        resolve_shot_key("weapon_ak47"),
        resolve_shot_key("weapon_m4a1_silencer"),
        resolve_shot_key("weapon_awp"),
        resolve_reload_key("weapon_ak47"),
        resolve_grenade_detonation_key("hegrenade"),
        resolve_grenade_detonation_key("flashbang"),
        resolve_grenade_detonation_key("smokegrenade"),
        resolve_grenade_detonation_key("molotov"),
        resolve_grenade_detonation_key("incendiary"),
        resolve_bomb_event_key("bomb_explode").map(str::to_string),
        resolve_bomb_event_key("bomb_defuse").map(str::to_string),
        resolve_ui_event_key("round_start").map(str::to_string),
        resolve_ui_event_key("round_end").map(str::to_string),
        resolve_ui_event_key("kill").map(str::to_string),
    ];
    for key in probes.into_iter().flatten() {
        if !seen.contains(key.as_str()) {
            issues.push(format!("mapped sound key missing from manifest: {key}"));
        }
    }
    for material in [
        FootstepMaterial::Concrete,
        FootstepMaterial::Dirt,
        FootstepMaterial::Wood,
        FootstepMaterial::Metal,
    ] {
        for key in footstep_keys(material, None) {
            if !seen.contains(key.as_str()) {
                issues.push(format!("footstep key missing from manifest: {key}"));
            }
        }
    }
    issues
}

/// The static gunshot clip for a `weapon_fire` weapon; `None` for anything that is not a gun.
pub fn resolve_shot_key(weapon: &str) -> Option<String> {
    let w = normalize_weapon(weapon);
    let key = match w.as_str() {
        "ak47" => "shot_ak47",
        "m4a1_silencer" | "m4a1_silenced" => "shot_m4a1_silencer",
        "m4a1" => "shot_m4a1",
        "awp" => "shot_awp",
        "usp" | "usp_silencer" => "shot_usp",
        "glock" | "glock18" => "shot_glock18",
        "deagle" => "shot_deagle",
        "famas" => "shot_famas",
        "galil" | "galilar" => "shot_galilar",
        "aug" => "shot_aug",
        "sg556" | "sg553" => "shot_sg556",
        "mp9" => "shot_mp9",
        "mac10" => "shot_mac10",
        "mp7" => "shot_mp7",
        "ump45" => "shot_ump45",
        "p90" => "shot_p90",
        "ssg08" | "ssg" => "shot_ssg08",
        "scar20" => "shot_scar20",
        "g3sg1" => "shot_g3sg1",
        "nova" => "shot_nova",
        "xm1014" => "shot_xm1014",
        "sawedoff" => "shot_sawedoff",
        "mag7" => "shot_mag7",
        "p250" => "shot_p250",
        "fiveseven" => "shot_fiveseven",
        "tec9" => "shot_tec9",
        "cz75a" | "cz75" => "shot_cz75a",
        "elite" | "elites" | "dualberettas" => "shot_elite",
        "revolver" => "shot_revolver",
        "negev" => "shot_negev",
        "m249" => "shot_m249",
        "bizon" => "shot_bizon",
        "mp5" | "mp5sd" => "shot_mp5",
        "hkp2000" => "shot_hkp2000",
        "taser" => "shot_taser",
        _ => {
            if w.contains("sniper") || w.starts_with("awp") || w.starts_with("ssg") {
                "shot_awp"
            } else if w.contains("smg") || w.starts_with("mp") {
                "shot_mp9"
            } else if w.contains("shotgun") || w.contains("nova") || w.starts_with("xm") {
                "shot_nova"
            } else if w.contains("pistol") || w.starts_with("usp") || w.starts_with("glock") {
                "shot_usp"
            } else {
                // Knives, grenades and the C4 also raise `weapon_fire`; none of them is a gunshot.
                return None;
            }
        }
    };
    Some(key.to_string())
}

/// CS2's own gunshot sound event for a `weapon_fire` weapon; `None` for anything that is not a
/// gun. Silencers are taken as fitted, since the parsed shot does not say.
pub fn shot_sound_event(weapon: &str) -> Option<String> {
    let w = normalize_weapon(weapon);
    let name = match w.as_str() {
        "m4a1" => "weapon_m4a4.single",
        "m4a1_silencer" | "m4a1_silenced" => "weapon_m4a1.silenced",
        "usp" | "usp_silencer" => "weapon_usp.silencedshot",
        "mp5sd" => "weapon_mp5.single",
        _ => {
            resolve_shot_key(&w)?;
            return Some(format!("weapon_{w}.single"));
        }
    };
    Some(name.to_string())
}

pub fn resolve_reload_key(weapon: &str) -> Option<String> {
    let w = normalize_weapon(weapon);
    let base = if w.contains("ak47") {
        "ak47"
    } else if w.contains("m4a1") {
        "m4a1"
    } else if w.contains("awp") {
        "awp"
    } else if w.contains("usp") {
        "usp"
    } else if w.contains("glock") {
        "glock18"
    } else if w.contains("deagle") {
        "deagle"
    } else if w.contains("famas") {
        "famas"
    } else if w.contains("galil") {
        "galilar"
    } else if w.contains("aug") {
        "aug"
    } else if w.contains("sg556") || w.contains("sg553") {
        "sg556"
    } else if w.contains("mp9") {
        "mp9"
    } else if w.contains("mac10") {
        "mac10"
    } else if w.contains("mp7") {
        "mp7"
    } else if w.contains("ump45") {
        "ump45"
    } else if w.contains("p90") {
        "p90"
    } else if w.contains("ssg08") || w.contains("ssg") {
        "ssg08"
    } else if w.contains("scar20") {
        "scar20"
    } else if w.contains("g3sg1") {
        "g3sg1"
    } else if w.contains("mag7") {
        "mag7"
    } else if w.contains("p250") {
        "p250"
    } else if w.contains("fiveseven") {
        "fiveseven"
    } else if w.contains("tec9") {
        "tec9"
    } else if w.contains("cz75") {
        "cz75a"
    } else if w.contains("elite") {
        "elite"
    } else if w.contains("revolver") {
        "revolver"
    } else if w.contains("nova") {
        "nova"
    } else if w.contains("xm1014") {
        "xm1014"
    } else if w.contains("sawedoff") {
        "sawedoff"
    } else if w.contains("bizon") {
        "bizon"
    } else if w.contains("mp5") {
        "mp5"
    } else if w.contains("hkp2000") {
        "hkp2000"
    } else {
        "ak47"
    };
    Some(format!("reload_{base}"))
}

pub fn resolve_grenade_detonation_key(grenade_type: &str) -> Option<String> {
    let t = grenade_type.to_ascii_lowercase();
    let key = if t.contains("hegrenade") || t == "he" || t.contains("high_explosive") {
        "item_hegrenade_detonate"
    } else if t.contains("flash") {
        "item_flashbang_explode"
    } else if t.contains("smoke") {
        "item_smoke_emit"
    } else if t.contains("molotov") {
        "item_molotov_detonate"
    } else if t.contains("incendiary") || t.contains("incgrenade") {
        "item_incendiary_detonate"
    } else if t.contains("decoy") {
        "item_decoy_draw"
    } else {
        return None;
    };
    Some(key.to_string())
}

pub fn footstep_keys(
    material: FootstepMaterial,
    _team: Option<demosight_domain::Team>,
) -> Vec<String> {
    let key = match material {
        FootstepMaterial::Concrete => "footstep_concrete",
        FootstepMaterial::Dirt => "footstep_dirt",
        FootstepMaterial::Wood => "footstep_wood",
        FootstepMaterial::Metal => "footstep_metal",
    };
    vec![key.to_string()]
}

fn normalize_weapon(weapon: &str) -> String {
    let mut w = weapon.trim().to_ascii_lowercase();
    if let Some(rest) = w.strip_prefix("weapon_") {
        w = rest.to_string();
    }
    w.replace('-', "_")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("otto-sound-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn cached_pcm_roundtrip_and_corruption() {
        let clip = PcmClip {
            sample_rate: 24_000,
            samples: Arc::from([0.0f32, 0.25, -0.5, 1.0]),
        };
        let bytes = encode_cached_pcm(&clip);
        let back = decode_cached_pcm(&bytes).unwrap();
        assert_eq!(back.sample_rate, 24_000);
        assert_eq!(back.samples.as_ref(), clip.samples.as_ref());
        assert!(decode_cached_pcm(&bytes[..bytes.len() - 1]).is_none());
        let mut bad = bytes.clone();
        bad[0] = b'X';
        assert!(decode_cached_pcm(&bad).is_none());
        let mut nan = bytes.clone();
        nan[20..24].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(decode_cached_pcm(&nan).is_none());
    }

    #[test]
    fn cache_key_changes_with_crc_and_version() {
        let a = audio_cache_key("shot_ak47", "sounds/weapons/ak47/ak47_01.vsnd_c", 0x1234);
        let b = audio_cache_key("shot_ak47", "sounds/weapons/ak47/ak47_01.vsnd_c", 0x1235);
        assert_ne!(a, b);
        assert!(a.contains("v1"));
    }

    #[test]
    fn weapon_aliases_and_unknown_fallback() {
        assert_eq!(
            resolve_shot_key("weapon_ak47").as_deref(),
            Some("shot_ak47")
        );
        assert_eq!(
            resolve_shot_key("weapon_m4a1_silencer").as_deref(),
            Some("shot_m4a1_silencer")
        );
        assert_eq!(
            resolve_shot_key("weapon_m4a1").as_deref(),
            Some("shot_m4a1")
        );
        assert_eq!(
            resolve_shot_key("weapon_unknown_sniper").as_deref(),
            Some("shot_awp")
        );
        assert_eq!(
            resolve_reload_key("weapon_ak47").as_deref(),
            Some("reload_ak47")
        );
        assert_eq!(
            resolve_grenade_detonation_key("hegrenade").as_deref(),
            Some("item_hegrenade_detonate")
        );
        assert_eq!(
            footstep_keys(FootstepMaterial::Concrete, None),
            vec!["footstep_concrete"]
        );
    }

    #[test]
    fn no_install_returns_empty_bank_without_panic() {
        let (bank, report) = SoundBank::load(None, &temp_dir("none"));
        assert_eq!(bank.stats().available_keys, 0);
        assert!(report.total_keys > 0);
        assert!(bank.clip("shot_ak47", 0).is_none());
    }

    #[test]
    fn variant_selection_is_stable() {
        assert_eq!(variant_index(0, 4), 0);
        assert_eq!(variant_index(5, 4), 1);
        assert_eq!(variant_index(9, 1), 0);
    }

    #[test]
    fn manifest_is_unique_and_all_mappings_resolve() {
        let issues = validate_manifest();
        assert!(issues.is_empty(), "manifest issues: {issues:?}");
        let specs = sound_specs();
        assert!(specs.len() >= 80);
        for key in [
            "shot_ak47",
            "shot_awp",
            "reload_ak47",
            "footstep_concrete",
            "item_hegrenade_detonate",
            "item_c4_beep",
            "item_c4_explode",
            "ui_kill",
        ] {
            assert!(find_sound_spec(key).is_some(), "missing {key}");
        }
    }

    #[test]
    fn bomb_ui_and_grenade_mappings_cover_aliases() {
        assert_eq!(
            resolve_bomb_event_key("BombPlantStart"),
            Some("item_c4_initiate")
        );
        assert_eq!(
            resolve_bomb_event_key("bomb_explode"),
            Some("item_c4_explode")
        );
        assert_eq!(
            resolve_bomb_event_key("bomb_defuse"),
            Some("item_c4_disarm_finish")
        );
        assert_eq!(resolve_ui_event_key("round_start"), Some("ui_round_start"));
        assert_eq!(resolve_ui_event_key("round_end"), Some("ui_round_end"));
        assert_eq!(resolve_ui_event_key("kill"), Some("ui_kill"));
        assert_eq!(
            resolve_grenade_detonation_key("flashbang").as_deref(),
            Some("item_flashbang_explode")
        );
        assert_eq!(
            resolve_grenade_detonation_key("smokegrenade").as_deref(),
            Some("item_smoke_emit")
        );
        assert_eq!(
            resolve_grenade_detonation_key("molotov").as_deref(),
            Some("item_molotov_detonate")
        );
        assert_eq!(
            resolve_grenade_detonation_key("incendiary").as_deref(),
            Some("item_incendiary_detonate")
        );
        assert_eq!(resolve_grenade_detonation_key("unknown").as_deref(), None);
    }

    #[test]
    fn stable_variant_seed_is_deterministic_and_varies() {
        let a = stable_variant_seed(1234, Some("steam:1"), 0);
        let b = stable_variant_seed(1234, Some("steam:1"), 0);
        let c = stable_variant_seed(1235, Some("steam:1"), 0);
        let d = stable_variant_seed(1234, Some("steam:2"), 0);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, d);
        assert_eq!(variant_index(a, 4), variant_index(b, 4));
    }

    #[test]
    fn only_guns_have_a_gunshot() {
        for weapon in [
            "knife",
            "weapon_knife_t",
            "knife_butterfly",
            "hegrenade",
            "c4",
            "smokegrenade",
        ] {
            assert_eq!(resolve_shot_key(weapon), None, "{weapon}");
            assert_eq!(shot_sound_event(weapon), None, "{weapon}");
        }
        assert_eq!(
            shot_sound_event("weapon_ak47").as_deref(),
            Some("weapon_ak47.single")
        );
        assert_eq!(
            shot_sound_event("weapon_m4a1").as_deref(),
            Some("weapon_m4a4.single")
        );
        assert_eq!(
            shot_sound_event("weapon_usp_silencer").as_deref(),
            Some("weapon_usp.silencedshot")
        );
    }

    #[test]
    #[ignore = "requires local CS2 install"]
    fn local_cs2_sound_bank_decodes_and_caches() {
        let install = Cs2Install::discover(None).expect("local CS2 install");
        let root = temp_dir("local-cache");
        let (bank, report) = SoundBank::load(Some(&install), &root);
        let stats = bank.stats();
        println!("audio stats: {stats:?}");
        if !report.failures.is_empty() {
            println!("audio failures: {:?}", report.failures);
        }
        assert!(stats.available_keys > 0, "no real sound decoded");
        assert!(stats.total_clips > 0);
        assert!(bank.clip("shot_ak47", 0).is_some());
        let (bank2, report2) = SoundBank::load(Some(&install), &root);
        assert!(bank2.stats().cache_hits > 0);
        assert!(report2.cache_hits > 0);
    }
}
