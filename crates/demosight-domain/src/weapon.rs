//! Stable weapon and utility classification used by HUD models and data layers.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WeaponCategory {
    Rifle,
    Sniper,
    Smg,
    Shotgun,
    Pistol,
    Melee,
    C4,
    GrenadeHe,
    Flashbang,
    Smoke,
    Molotov,
    Incendiary,
    Decoy,
    Other,
}

impl WeaponCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::Rifle => "步枪",
            Self::Sniper => "狙击枪",
            Self::Smg => "冲锋枪",
            Self::Shotgun => "霰弹枪",
            Self::Pistol => "手枪",
            Self::Melee => "近战",
            Self::C4 => "C4",
            Self::GrenadeHe => "高爆手雷",
            Self::Flashbang => "闪光弹",
            Self::Smoke => "烟雾弹",
            Self::Molotov => "燃烧瓶",
            Self::Incendiary => "燃烧弹",
            Self::Decoy => "诱饵弹",
            Self::Other => "其他",
        }
    }

    pub fn is_grenade(self) -> bool {
        matches!(
            self,
            Self::GrenadeHe
                | Self::Flashbang
                | Self::Smoke
                | Self::Molotov
                | Self::Incendiary
                | Self::Decoy
        )
    }
}

/// Classify a normalized weapon/entity name (for example `weapon_ak47`).
/// Unknown names never guess: they map to `Other`.
pub fn classify_weapon(name: &str) -> WeaponCategory {
    let core = core_name(name);
    let lower = |s: &str| core.eq_ignore_ascii_case(s);
    if lower("ak47")
        || lower("m4a1")
        || lower("m4a1_silencer")
        || lower("m4a4")
        || lower("famas")
        || lower("galilar")
        || lower("galil")
        || lower("aug")
        || lower("sg556")
        || lower("sg553")
        || lower("m249")
        || lower("negev")
    {
        return WeaponCategory::Rifle;
    }
    if lower("awp") || lower("ssg08") || lower("ssg") || lower("scar20") || lower("g3sg1") {
        return WeaponCategory::Sniper;
    }
    if lower("mp9")
        || lower("mac10")
        || lower("mp7")
        || lower("mp5sd")
        || lower("p90")
        || lower("bizon")
        || lower("ump45")
    {
        return WeaponCategory::Smg;
    }
    if lower("nova") || lower("xm1014") || lower("sawedoff") || lower("mag7") {
        return WeaponCategory::Shotgun;
    }
    if lower("deagle")
        || lower("elite")
        || lower("fiveseven")
        || lower("glock")
        || lower("hkp2000")
        || lower("p2000")
        || lower("p250")
        || lower("revolver")
        || lower("tec9")
        || lower("usp_silencer")
        || lower("usp")
        || lower("cz75a")
        || lower("dualberettas")
        || lower("taser")
    {
        return WeaponCategory::Pistol;
    }
    if lower("knife")
        || lower("knife_t")
        || lower("knife_ct")
        || lower("bayonet")
        || lower("karambit")
        || lower("m9bayonet")
        || lower("butterfly")
        || lower("flip")
        || lower("falchion")
        || lower("gut")
        || lower("huntsman")
        || lower("bowie")
        || lower("shadow")
        || lower("stiletto")
        || lower("ursus")
        || lower("navaja")
        || lower("talon")
        || lower("skeleton")
        || lower("nomad")
        || lower("paracord")
        || lower("survival")
        || lower("classic")
        || lower("kukri")
        || core
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("knife"))
    {
        return WeaponCategory::Melee;
    }
    if lower("c4") || lower("c4explosive") {
        return WeaponCategory::C4;
    }
    if lower("hegrenade") {
        return WeaponCategory::GrenadeHe;
    }
    if lower("flashbang") {
        return WeaponCategory::Flashbang;
    }
    if lower("smokegrenade") {
        return WeaponCategory::Smoke;
    }
    if lower("molotov") {
        return WeaponCategory::Molotov;
    }
    if lower("incgrenade") || lower("incendiary") {
        return WeaponCategory::Incendiary;
    }
    if lower("decoy") {
        return WeaponCategory::Decoy;
    }
    WeaponCategory::Other
}

/// Rifles that look through a magnifying sight with a dot instead of a sniper scope:
/// the AUG and the SG 553 (whose entity name in CS2 is `sg556`).
pub fn is_ironsight_weapon(name: &str) -> bool {
    let core = core_name(name);
    ["aug", "sg556", "sg553"]
        .iter()
        .any(|candidate| core.eq_ignore_ascii_case(candidate))
}

fn core_name(name: &str) -> &str {
    let trimmed = name.trim();
    let stripped = if trimmed
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("weapon_"))
    {
        &trimmed[7..]
    } else {
        trimmed
    };
    let mut core = stripped;
    while let Some(rest) = core
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case("item_"))
        .then(|| &core[5..])
    {
        core = rest;
    }
    core
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_known_weapon_families() {
        assert_eq!(classify_weapon("weapon_ak47"), WeaponCategory::Rifle);
        assert_eq!(classify_weapon("m4a1_silencer"), WeaponCategory::Rifle);
        assert_eq!(classify_weapon("weapon_awp"), WeaponCategory::Sniper);
        assert_eq!(classify_weapon("weapon_mp9"), WeaponCategory::Smg);
        assert_eq!(classify_weapon("weapon_xm1014"), WeaponCategory::Shotgun);
        assert_eq!(
            classify_weapon("weapon_usp_silencer"),
            WeaponCategory::Pistol
        );
        assert_eq!(
            classify_weapon("weapon_knife_karambit"),
            WeaponCategory::Melee
        );
        assert_eq!(classify_weapon("knife_butterfly"), WeaponCategory::Melee);
        assert_eq!(classify_weapon("knife_m9_bayonet"), WeaponCategory::Melee);
        assert_eq!(classify_weapon("knifegg"), WeaponCategory::Melee);
        assert_eq!(classify_weapon("weapon_knife"), WeaponCategory::Melee);
        assert_eq!(classify_weapon("weapon_c4"), WeaponCategory::C4);
    }

    #[test]
    fn classifies_utility_and_unknown_names() {
        assert_eq!(
            classify_weapon("weapon_hegrenade"),
            WeaponCategory::GrenadeHe
        );
        assert_eq!(
            classify_weapon("weapon_flashbang"),
            WeaponCategory::Flashbang
        );
        assert_eq!(
            classify_weapon("weapon_smokegrenade"),
            WeaponCategory::Smoke
        );
        assert_eq!(classify_weapon("weapon_molotov"), WeaponCategory::Molotov);
        assert_eq!(
            classify_weapon("weapon_incgrenade"),
            WeaponCategory::Incendiary
        );
        assert_eq!(classify_weapon("weapon_decoy"), WeaponCategory::Decoy);
        assert!(WeaponCategory::GrenadeHe.is_grenade());
        assert!(!WeaponCategory::Rifle.is_grenade());
        assert_eq!(
            classify_weapon("weapon_unknown_thing"),
            WeaponCategory::Other
        );
        assert_eq!(classify_weapon(""), WeaponCategory::Other);
    }

    #[test]
    fn knows_which_rifles_use_a_scope_dot() {
        for name in [
            "aug",
            "weapon_aug",
            "AUG",
            "weapon_sg556",
            "sg553",
            "item_aug",
        ] {
            assert!(is_ironsight_weapon(name), "{name}");
        }
        for name in [
            "awp",
            "ssg08",
            "m4a4",
            "ak47",
            "sg550",
            "knife_aug",
            "",
            "augment",
        ] {
            assert!(!is_ironsight_weapon(name), "{name}");
        }
        assert_eq!(classify_weapon("weapon_aug"), WeaponCategory::Rifle);
        assert_eq!(classify_weapon("weapon_sg556"), WeaponCategory::Rifle);
        assert_eq!(classify_weapon("weapon_ssg08"), WeaponCategory::Sniper);
    }
}
