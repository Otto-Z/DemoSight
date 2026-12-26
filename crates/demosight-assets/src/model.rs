//! Agent model sets, per-player preference and deterministic fallback selection.
//!
//! All inputs are pure data so selection/fallback diagnostics can be unit tested without a
//! live CS2 installation. Loading a failed candidate never aborts the session.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Team-specific default model paths in CS2's read-only resource tree.
pub const CT_TEAM_MODELS: &[&str] = &[
    "agents/models/ctm_fbi/ctm_fbi.vmdl_c",
    "agents/models/ctm_st6/ctm_st6_variantg.vmdl_c",
];

pub const T_TEAM_MODELS: &[&str] = &[
    "agents/models/tm_balkan/tm_balkan_variantf.vmdl_c",
    "agents/models/tm_phoenix/tm_phoenix.vmdl_c",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AgentTeam {
    CounterTerrorist,
    Terrorist,
}

impl AgentTeam {
    pub fn opposing(self) -> Self {
        match self {
            Self::CounterTerrorist => Self::Terrorist,
            Self::Terrorist => Self::CounterTerrorist,
        }
    }

    pub fn team_models(self) -> &'static [&'static str] {
        match self {
            Self::CounterTerrorist => CT_TEAM_MODELS,
            Self::Terrorist => T_TEAM_MODELS,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::CounterTerrorist => "CT",
            Self::Terrorist => "T",
        }
    }
}

/// Where a selected model came from, so UI/tests can distinguish normal from fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelSource {
    /// Per-player model path read from the demo, if available and valid.
    Personal,
    /// The player's own team model set.
    Team,
    /// The opposing team's model set (fallback only when the own team set is unavailable).
    OpposingTeamFallback,
    /// No VPK model could be loaded; renderer uses a team-coloured procedural proxy.
    Procedural,
}

impl ModelSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Personal => "个人",
            Self::Team => "本方队伍",
            Self::OpposingTeamFallback => "对方队伍回退",
            Self::Procedural => "程序化代理",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelCandidate {
    pub source: ModelSource,
    pub team: AgentTeam,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSelection {
    pub selected: Option<ModelCandidate>,
    pub diagnostics: Vec<String>,
    pub used_fallback: bool,
}

/// One player's model request. `personal_path` is optional because public CS2 demos do not
/// expose a per-player model path; when absent the team default is used and diagnosed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerModelRequest {
    pub player_key: String,
    pub team: AgentTeam,
    pub personal_path: Option<String>,
}

/// A per-player model resolved against the mounted VPK. Multiple players with the same
/// selected path share one `model_id`/GPU resource; all fields are pure data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPlayerModel {
    pub player_key: String,
    pub team: AgentTeam,
    pub model_id: String,
    pub path: String,
    pub source: ModelSource,
    pub used_fallback: bool,
    pub diagnostics: Vec<String>,
}

/// The complete set of agent models needed by the current demo. `unique_paths` contains
/// only paths actually selected for at least one player, in deterministic first-use order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelPlan {
    pub per_player: Vec<ResolvedPlayerModel>,
    pub unique_paths: Vec<String>,
    pub diagnostics: Vec<String>,
}

impl ModelPlan {
    pub fn unique_path_set(&self) -> BTreeSet<String> {
        self.unique_paths.iter().cloned().collect()
    }

    pub fn requested_model_count(&self) -> usize {
        self.unique_paths.len()
    }

    pub fn player_model(&self, player_key: &str) -> Option<&ResolvedPlayerModel> {
        self.per_player
            .iter()
            .find(|model| model.player_key == player_key)
    }
}

/// Stable model resource id derived from a normalized VPK path. Identical paths always
/// produce the same id so one GLB/GPU upload can serve every player using that model.
pub fn model_id_for_path(path: &str) -> String {
    let normalized = path
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_ascii_lowercase();
    if normalized.is_empty() {
        return "procedural".to_string();
    }
    format!("agent:{normalized}")
}

/// Stable shared id for the team-coloured procedural placeholder.
pub fn procedural_model_id(team: AgentTeam) -> String {
    match team {
        AgentTeam::CounterTerrorist => "procedural:ct".to_string(),
        AgentTeam::Terrorist => "procedural:t".to_string(),
    }
}

/// Resolve all players' models using the existing preference order while deduplicating
/// paths. Empty player lists yield an empty plan (no unused team models are requested).
pub fn resolve_model_plan(
    requests: &[PlayerModelRequest],
    is_loadable: impl Fn(&str) -> bool + Copy,
) -> ModelPlan {
    let mut plan = ModelPlan::default();
    let mut seen_paths = BTreeSet::new();
    for request in requests {
        let selection = select_model(request.team, request.personal_path.as_deref(), is_loadable);
        for diagnostic in &selection.diagnostics {
            plan.diagnostics
                .push(format!("{}: {diagnostic}", request.player_key));
        }
        let resolved = if let Some(candidate) = selection.selected {
            let model_id = model_id_for_path(&candidate.path);
            if seen_paths.insert(candidate.path.clone()) {
                plan.unique_paths.push(candidate.path.clone());
            }
            ResolvedPlayerModel {
                player_key: request.player_key.clone(),
                team: candidate.team,
                model_id,
                path: candidate.path,
                source: candidate.source,
                used_fallback: selection.used_fallback,
                diagnostics: selection.diagnostics,
            }
        } else {
            let model_id = procedural_model_id(request.team);
            plan.diagnostics.push(format!(
                "{}: {}队伍使用程序化代理 {model_id}",
                request.player_key,
                request.team.label()
            ));
            ResolvedPlayerModel {
                player_key: request.player_key.clone(),
                team: request.team,
                model_id,
                path: String::new(),
                source: ModelSource::Procedural,
                used_fallback: true,
                diagnostics: selection.diagnostics,
            }
        };
        plan.per_player.push(resolved);
    }
    plan
}

/// Coarse weapon categories used for animation clip and viewmodel selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WeaponKind {
    Rifle,
    Pistol,
    Knife,
    Grenade,
    C4,
    Other,
}

impl WeaponKind {
    /// Classify a demo weapon / entity / VMDL basename into a usable category.
    pub fn from_name(name: &str) -> Self {
        let n = name.trim().to_ascii_lowercase();
        if n.is_empty() {
            return Self::Other;
        }
        if n.contains("c4") || n.contains("bomb") || n.contains("defuse_multimeter") {
            return Self::C4;
        }
        if n.contains("knife") || n.contains("bayonet") || n.contains("karambit") {
            return Self::Knife;
        }
        if n.contains("grenade")
            || n.contains("flashbang")
            || n.contains("smoke")
            || n.contains("molotov")
            || n.contains("incendiary")
            || n.contains("decoy")
        {
            return Self::Grenade;
        }
        if n.contains("pistol")
            || n.contains("deagle")
            || n.contains("revolver")
            || n.contains("glock")
            || n.contains("usp")
            || n.contains("p250")
            || n.contains("tec9")
            || n.contains("fiveseven")
            || n.contains("elite")
            || n.contains("cz75")
            || n.contains("hkp2000")
        {
            return Self::Pistol;
        }
        if n.contains("rifle")
            || n.contains("ak47")
            || n.contains("m4a")
            || n.contains("awp")
            || n.contains("aug")
            || n.contains("famas")
            || n.contains("galil")
            || n.contains("sg556")
            || n.contains("scar")
            || n.contains("g3sg1")
            || n.contains("ssg")
            || n.contains("smg")
            || n.contains("mp9")
            || n.contains("mp7")
            || n.contains("mp5")
            || n.contains("mac10")
            || n.contains("bizon")
            || n.contains("p90")
            || n.contains("ump45")
            || n.contains("shotgun")
            || n.contains("nova")
            || n.contains("mag7")
            || n.contains("sawedoff")
            || n.contains("m249")
            || n.contains("negev")
        {
            return Self::Rifle;
        }
        Self::Other
    }

    pub fn clip_prefix(self) -> &'static str {
        match self {
            Self::Rifle | Self::Other => "rifle",
            Self::Pistol => "pistol",
            Self::Knife => "knife",
            Self::Grenade => "grenade",
            Self::C4 => "c4",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rifle => "rifle",
            Self::Pistol => "pistol",
            Self::Knife => "knife",
            Self::Grenade => "grenade",
            Self::C4 => "c4",
            Self::Other => "other",
        }
    }
}

/// Resolved worldmodel/weapon VPK asset description used by the renderer and app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeaponCatalogEntry {
    pub kind: WeaponKind,
    pub model_id: String,
    pub path: String,
    pub estimated: bool,
}

impl WeaponCatalogEntry {
    pub fn weapon_model_id(path: &str, fallback_kind: WeaponKind) -> String {
        if path.is_empty() {
            format!("weapon:{}", fallback_kind.label())
        } else {
            let leaf = path
                .rsplit('/')
                .next()
                .unwrap_or(path)
                .trim_end_matches(".vmdl_c")
                .to_ascii_lowercase();
            format!("weapon:{leaf}")
        }
    }
}

/// Weapon path normalization and on-demand VPK candidate lookup. Candidate paths were
/// verified against the installed `pak01_dir.vpk`; missing entries fall back to a
/// category-level model and are marked `estimated` so callers never claim exact fidelity.
#[derive(Clone, Debug, Default)]
pub struct WeaponAssetCatalog {
    entries: BTreeMap<String, WeaponCatalogEntry>,
}

impl WeaponAssetCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn resolve(
        &mut self,
        weapon_name: &str,
        is_loadable: impl Fn(&str) -> bool,
    ) -> WeaponCatalogEntry {
        let key = normalize_weapon_name(weapon_name);
        if let Some(entry) = self.entries.get(&key) {
            return entry.clone();
        }
        let kind = WeaponKind::from_name(&key);
        let specific = weapon_candidate_paths(&key);
        let mut selected = specific
            .iter()
            .find(|path| is_loadable(path))
            .copied()
            .map(|path| WeaponCatalogEntry {
                kind,
                model_id: WeaponCatalogEntry::weapon_model_id(path, kind),
                path: path.to_string(),
                estimated: false,
            });
        if selected.is_none() {
            selected = default_weapon_candidates(kind)
                .iter()
                .find(|path| is_loadable(path))
                .copied()
                .map(|path| WeaponCatalogEntry {
                    kind,
                    model_id: WeaponCatalogEntry::weapon_model_id(path, kind),
                    path: path.to_string(),
                    estimated: true,
                });
        }
        let entry = selected.unwrap_or_else(|| WeaponCatalogEntry {
            kind,
            model_id: format!("weapon:procedural:{}", kind.label()),
            path: String::new(),
            estimated: true,
        });
        self.entries.insert(key, entry.clone());
        entry
    }

    pub fn entries(&self) -> impl Iterator<Item = &WeaponCatalogEntry> {
        self.entries.values()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

pub fn normalize_weapon_name(name: &str) -> String {
    name.trim()
        .to_ascii_lowercase()
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or("")
        .trim_end_matches(".vmdl_c")
        .trim_start_matches("weapon_")
        .to_string()
}

/// Verified specific weapon VMDL paths from the installed CS2 VPK. Unknown weapons get an
/// empty candidate list and use the category fallback in `WeaponAssetCatalog::resolve`.
pub fn weapon_candidate_paths(normalized_name: &str) -> &'static [&'static str] {
    match normalized_name {
        "ak47" | "rif_ak47" => &["weapons/models/ak47/weapon_rif_ak47.vmdl_c"],
        "m4a4" | "rif_m4a4" => &["weapons/models/m4a4/weapon_rif_m4a4.vmdl_c"],
        "m4a1_silencer" | "m4a1s" | "rif_m4a1_silencer" => {
            &["weapons/models/m4a1_silencer/weapon_rif_m4a1_silencer.vmdl_c"]
        }
        "awp" | "snip_awp" => &["weapons/models/awp/weapon_snip_awp.vmdl_c"],
        "deagle" | "pist_deagle" => &["weapons/models/deagle/weapon_pist_deagle.vmdl_c"],
        "glock" | "glock18" | "pist_glock18" => {
            &["weapons/models/glock18/weapon_pist_glock18.vmdl_c"]
        }
        "usp" | "usp_silencer" | "pist_usp_silencer" => {
            &["weapons/models/usp_silencer/weapon_pist_usp_silencer.vmdl_c"]
        }
        "knife" | "knife_default_ct" => {
            &["weapons/models/knife/knife_default_ct/weapon_knife_default_ct.vmdl_c"]
        }
        "knife_default_t" => {
            &["weapons/models/knife/knife_default_t/weapon_knife_default_t.vmdl_c"]
        }
        "c4" | "weapon_c4" => &["weapons/models/c4/weapon_c4.vmdl_c"],
        "hegrenade" | "weapon_hegrenade" => {
            &["weapons/models/grenade/hegrenade/weapon_hegrenade.vmdl_c"]
        }
        "flashbang" | "weapon_flashbang" => {
            &["weapons/models/grenade/flashbang/weapon_flashbang.vmdl_c"]
        }
        "smokegrenade" | "weapon_smokegrenade" => {
            &["weapons/models/grenade/smokegrenade/weapon_smokegrenade.vmdl_c"]
        }
        "molotov" | "weapon_molotov" => &["weapons/models/grenade/molotov/weapon_molotov.vmdl_c"],
        "incendiarygrenade" | "weapon_incendiarygrenade" => {
            &["weapons/models/grenade/incendiary/weapon_incendiarygrenade.vmdl_c"]
        }
        "decoy" | "weapon_decoy" => &["weapons/models/grenade/decoy/weapon_decoy.vmdl_c"],
        _ => &[],
    }
}

/// The world model of a demo weapon among `paths`, the models under `weapons/models/`.
///
/// Files are named `weapon_<class>_<weapon>.vmdl_c`, such as `weapon_rif_ak47.vmdl_c`; the
/// class is left out for knives, grenades and the C4. A weapon without a file of its own name
/// gets nothing rather than some other weapon.
pub fn find_weapon_model<'a>(name: &str, paths: &'a [String]) -> Option<&'a str> {
    let name = normalize_weapon_name(name);
    let file_name = match name.as_str() {
        "glock" => "glock18",
        "m4a1" => "m4a4",
        "usp" => "usp_silencer",
        "p2000" => "hkp2000",
        "galil" => "galilar",
        "sg553" => "sg556",
        "knife" | "knife_ct" => "knife_default_ct",
        "knife_t" => "knife_default_t",
        "incendiary" | "incgrenade" => "incendiarygrenade",
        "c4explosive" | "planted_c4" => "c4",
        other => other,
    };
    let find = |wanted: &str| {
        paths
            .iter()
            .map(String::as_str)
            .filter(|path| {
                let leaf = path.rsplit('/').next().unwrap_or(path);
                leaf.strip_suffix(".vmdl_c")
                    .and_then(|leaf| leaf.strip_prefix("weapon_"))
                    .is_some_and(|leaf| {
                        leaf == wanted
                            || leaf
                                .split_once('_')
                                .is_some_and(|(_, weapon)| weapon == wanted)
                    })
            })
            .min_by_key(|path| path.len())
    };
    find(file_name).or_else(|| {
        (name.starts_with("knife") || name == "bayonet")
            .then(|| find("knife_default_ct"))
            .flatten()
    })
}

fn default_weapon_candidates(kind: WeaponKind) -> &'static [&'static str] {
    match kind {
        WeaponKind::Rifle | WeaponKind::Other => &["weapons/models/ak47/weapon_rif_ak47.vmdl_c"],
        WeaponKind::Pistol => &["weapons/models/glock18/weapon_pist_glock18.vmdl_c"],
        WeaponKind::Knife => {
            &["weapons/models/knife/knife_default_ct/weapon_knife_default_ct.vmdl_c"]
        }
        WeaponKind::Grenade => &["weapons/models/grenade/hegrenade/weapon_hegrenade.vmdl_c"],
        WeaponKind::C4 => &["weapons/models/c4/weapon_c4.vmdl_c"],
    }
}

/// Select a model for one player in priority order:
/// 1. personal demo model path (if present and loadable),
/// 2. own team model set,
/// 3. opposing team's set as a last-resort fallback (with diagnostics).
///
/// `is_loadable` is injected so tests can simulate missing/undecodable VPK entries.
pub fn select_model(
    team: AgentTeam,
    personal_model: Option<&str>,
    is_loadable: impl Fn(&str) -> bool,
) -> ModelSelection {
    let mut diagnostics = Vec::new();
    if let Some(personal) = personal_model.map(str::trim).filter(|p| !p.is_empty()) {
        if is_loadable(personal) {
            return ModelSelection {
                selected: Some(ModelCandidate {
                    source: ModelSource::Personal,
                    team,
                    path: personal.to_string(),
                }),
                diagnostics,
                used_fallback: false,
            };
        }
        diagnostics.push(format!(
            "个人模型加载失败：{personal}（资源不可读/解码失败），回退到{}队伍模型",
            team.label()
        ));
    }
    for path in team.team_models() {
        if is_loadable(path) {
            let used_fallback = !diagnostics.is_empty();
            return ModelSelection {
                selected: Some(ModelCandidate {
                    source: ModelSource::Team,
                    team,
                    path: (*path).to_string(),
                }),
                diagnostics,
                used_fallback,
            };
        }
        diagnostics.push(format!("{}队伍模型不可用：{path}", team.label()));
    }
    let opposing = team.opposing();
    for path in opposing.team_models() {
        if is_loadable(path) {
            diagnostics.push(format!(
                "{}队伍模型全部不可用，使用{}队伍模型回退：{path}",
                team.label(),
                opposing.label()
            ));
            return ModelSelection {
                selected: Some(ModelCandidate {
                    source: ModelSource::OpposingTeamFallback,
                    team: opposing,
                    path: (*path).to_string(),
                }),
                diagnostics,
                used_fallback: true,
            };
        }
        diagnostics.push(format!("{}队伍回退模型不可用：{path}", opposing.label()));
    }
    diagnostics.push(format!(
        "{}队伍及对方队伍均无可用模型，保留队伍颜色代理",
        team.label()
    ));
    ModelSelection {
        selected: None,
        diagnostics,
        used_fallback: true,
    }
}

/// Read a per-player model path if the demo exposes one. CS2 public demos currently do not
/// carry per-player model paths in `PlayerInfo`; callers pass `None` in that case.
pub fn personal_model_from_demo(player: &demosight_domain::PlayerInfo) -> Option<String> {
    let _ = player;
    None
}

/// Convert the domain team to the asset model team; spectators/unknown return None.
pub fn agent_team_from_team(team: demosight_domain::Team) -> Option<AgentTeam> {
    match team {
        demosight_domain::Team::CounterTerrorist => Some(AgentTeam::CounterTerrorist),
        demosight_domain::Team::Terrorist => Some(AgentTeam::Terrorist),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weapon_models_are_found_by_the_name_in_the_demo() {
        let paths = [
            "weapons/models/ak47/weapon_rif_ak47.vmdl_c",
            "weapons/models/ak47/weapon_rif_ak47_mag.vmdl_c",
            "weapons/models/m4a4/weapon_rif_m4a4.vmdl_c",
            "weapons/models/m4a1_silencer/weapon_rif_m4a1_silencer.vmdl_c",
            "weapons/models/ssg08/weapon_snip_ssg08.vmdl_c",
            "weapons/models/knife/knife_default_ct/weapon_knife_default_ct.vmdl_c",
            "weapons/models/knife/knife_default_t/weapon_knife_default_t.vmdl_c",
            "weapons/models/c4/weapon_c4.vmdl_c",
        ]
        .map(String::from);
        let find = |name| find_weapon_model(name, &paths);
        assert_eq!(find("ak47"), Some(paths[0].as_str()));
        assert_eq!(find("m4a1"), Some(paths[2].as_str()));
        assert_eq!(find("m4a1_silencer"), Some(paths[3].as_str()));
        assert_eq!(find("weapon_ssg08"), Some(paths[4].as_str()));
        assert_eq!(find("knife"), Some(paths[5].as_str()));
        assert_eq!(find("knife_t"), Some(paths[6].as_str()));
        assert_eq!(find("c4"), Some(paths[7].as_str()));
        assert_eq!(find("negev"), None);
    }

    #[test]
    fn ct_and_t_have_disjoint_team_sets() {
        assert!(CT_TEAM_MODELS.iter().all(|p| p.contains("ctm_")));
        assert!(T_TEAM_MODELS.iter().all(|p| p.contains("tm_")));
        assert!(CT_TEAM_MODELS.iter().all(|p| !T_TEAM_MODELS.contains(p)));
        assert_eq!(AgentTeam::CounterTerrorist.team_models(), CT_TEAM_MODELS);
        assert_eq!(AgentTeam::Terrorist.team_models(), T_TEAM_MODELS);
    }

    #[test]
    fn personal_model_has_priority_over_team() {
        let selection = select_model(
            AgentTeam::CounterTerrorist,
            Some("characters/models/custom/player.vmdl_c"),
            |p| p.contains("custom") || CT_TEAM_MODELS.contains(&p),
        );
        assert_eq!(selection.selected.unwrap().source, ModelSource::Personal);
        assert!(!selection.used_fallback);
        assert!(selection.diagnostics.is_empty());
    }

    #[test]
    fn failed_personal_model_falls_back_to_own_team_with_diagnostic() {
        let selection = select_model(
            AgentTeam::Terrorist,
            Some("characters/models/custom/broken.vmdl_c"),
            |p| T_TEAM_MODELS.contains(&p),
        );
        let selected = selection.selected.unwrap();
        assert_eq!(selected.source, ModelSource::Team);
        assert_eq!(selected.team, AgentTeam::Terrorist);
        assert!(selection.used_fallback);
        assert!(
            selection
                .diagnostics
                .iter()
                .any(|d| d.contains("个人模型加载失败"))
        );
    }

    #[test]
    fn own_team_failure_falls_back_to_opposing_team_with_diagnostic() {
        let selection = select_model(AgentTeam::CounterTerrorist, None, |p| {
            T_TEAM_MODELS.contains(&p)
        });
        let selected = selection.selected.unwrap();
        assert_eq!(selected.source, ModelSource::OpposingTeamFallback);
        assert_eq!(selected.team, AgentTeam::Terrorist);
        assert!(selection.used_fallback);
        assert!(selection.diagnostics.iter().any(|d| d.contains("回退")));
    }

    #[test]
    fn all_models_missing_never_panics_and_reports_diagnostic() {
        let selection = select_model(AgentTeam::Terrorist, None, |_| false);
        assert!(selection.selected.is_none());
        assert!(selection.used_fallback);
        assert!(
            selection
                .diagnostics
                .iter()
                .any(|d| d.contains("无可用模型"))
        );
    }
    #[test]
    fn model_plan_deduplicates_shared_team_paths_and_skips_unused_teams() {
        let requests = vec![
            PlayerModelRequest {
                player_key: "p1".into(),
                team: AgentTeam::CounterTerrorist,
                personal_path: None,
            },
            PlayerModelRequest {
                player_key: "p2".into(),
                team: AgentTeam::CounterTerrorist,
                personal_path: None,
            },
        ];
        let plan = resolve_model_plan(&requests, |p| CT_TEAM_MODELS.contains(&p));
        assert_eq!(plan.per_player.len(), 2);
        assert_eq!(plan.unique_paths, vec![CT_TEAM_MODELS[0].to_string()]);
        assert_eq!(plan.per_player[0].model_id, plan.per_player[1].model_id);
        assert_eq!(plan.per_player[0].source, ModelSource::Team);
        assert!(plan.unique_paths.iter().all(|p| p.contains("ctm_")));
    }

    #[test]
    fn model_plan_personal_success_and_corrupt_fallback() {
        let requests = vec![
            PlayerModelRequest {
                player_key: "good".into(),
                team: AgentTeam::Terrorist,
                personal_path: Some("agents/models/custom/good.vmdl_c".into()),
            },
            PlayerModelRequest {
                player_key: "bad".into(),
                team: AgentTeam::Terrorist,
                personal_path: Some("agents/models/custom/bad.vmdl_c".into()),
            },
        ];
        let plan = resolve_model_plan(&requests, |p| {
            p.contains("custom/good") || T_TEAM_MODELS.contains(&p)
        });
        assert_eq!(plan.per_player[0].source, ModelSource::Personal);
        assert!(!plan.per_player[0].used_fallback);
        assert_eq!(plan.per_player[1].source, ModelSource::Team);
        assert!(plan.per_player[1].used_fallback);
        assert_eq!(plan.unique_paths.len(), 2);
        assert!(plan.diagnostics.iter().any(|d| d.contains("bad")));
    }

    #[test]
    fn model_plan_empty_requests_and_all_failed_procedural() {
        let empty = resolve_model_plan(&[], |_| true);
        assert!(empty.per_player.is_empty());
        assert!(empty.unique_paths.is_empty());

        let failed = resolve_model_plan(
            &[PlayerModelRequest {
                player_key: "p".into(),
                team: AgentTeam::CounterTerrorist,
                personal_path: None,
            }],
            |_| false,
        );
        assert_eq!(failed.per_player[0].source, ModelSource::Procedural);
        assert!(failed.per_player[0].path.is_empty());
        assert_eq!(failed.per_player[0].model_id, "procedural:ct");
        assert!(failed.unique_paths.is_empty());
    }

    #[test]
    fn weapon_kinds_and_catalog_fallbacks_are_deterministic() {
        assert_eq!(WeaponKind::from_name("weapon_rif_ak47"), WeaponKind::Rifle);
        assert_eq!(
            WeaponKind::from_name("weapon_pist_deagle"),
            WeaponKind::Pistol
        );
        assert_eq!(
            WeaponKind::from_name("weapon_knife_default_t"),
            WeaponKind::Knife
        );
        assert_eq!(
            WeaponKind::from_name("weapon_smokegrenade"),
            WeaponKind::Grenade
        );
        assert_eq!(WeaponKind::from_name("weapon_c4"), WeaponKind::C4);
        let mut catalog = WeaponAssetCatalog::new();
        let ak = catalog.resolve("weapon_rif_ak47", |p| p.contains("weapon_rif_ak47"));
        assert_eq!(ak.kind, WeaponKind::Rifle);
        assert!(!ak.estimated);
        assert_eq!(catalog.len(), 1);
        let again = catalog.resolve("weapon_rif_ak47", |_| false);
        assert_eq!(ak, again);
        let fallback = catalog.resolve("weapon_unknown_thing", |p| p.contains("ak47"));
        assert!(fallback.estimated);
        let missing = catalog.resolve("weapon_missing", |_| false);
        assert!(missing.estimated);
        assert!(missing.path.is_empty());
        assert_eq!(missing.model_id, "weapon:procedural:other");
    }
}
