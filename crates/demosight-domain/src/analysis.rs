//! Shared pure domain DTOs for round economy facts.
//!
//! These types contain no parser/renderer dependency so demo and analysis can
//! exchange normalized records without leaking awpy types.

use crate::Team;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuyType {
    Pistol,
    Eco,
    Force,
    Full,
    Unknown,
}

impl BuyType {
    pub fn from_awpy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pistol" => Self::Pistol,
            "eco" => Self::Eco,
            "force" => Self::Force,
            "full" => Self::Full,
            _ => Self::Unknown,
        }
    }

    /// Recompute economy class from equipment value with awpy 3.7.0 thresholds.
    /// `pistol_round` comes from awpy's first/first-after-switch rule.
    pub fn classify(equipment_value: i32, pistol_round: bool) -> Self {
        if pistol_round {
            Self::Pistol
        } else if equipment_value < 5_000 {
            Self::Eco
        } else if equipment_value < 20_000 {
            Self::Force
        } else {
            Self::Full
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pistol => "pistol",
            Self::Eco => "eco",
            Self::Force => "force",
            Self::Full => "full",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundEconomyRecord {
    pub round_num: i32,
    pub side: Team,
    pub equipment_value: i32,
    pub raw_buy_type: String,
    pub normalized_buy_type: BuyType,
    pub n_players: i32,
    pub source: String,
}

impl RoundEconomyRecord {
    pub fn matches_economy_rules(&self) -> bool {
        let recomputed = BuyType::classify(
            self.equipment_value,
            self.normalized_buy_type == BuyType::Pistol,
        );
        recomputed == self.normalized_buy_type
    }

    pub fn recomputed_buy_type(&self) -> BuyType {
        BuyType::classify(
            self.equipment_value,
            self.normalized_buy_type == BuyType::Pistol,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn awpy_buy_type_thresholds_are_exact() {
        assert_eq!(BuyType::classify(4_999, false), BuyType::Eco);
        assert_eq!(BuyType::classify(5_000, false), BuyType::Force);
        assert_eq!(BuyType::classify(19_999, false), BuyType::Force);
        assert_eq!(BuyType::classify(20_000, false), BuyType::Full);
        assert_eq!(BuyType::classify(0, true), BuyType::Pistol);
        assert_eq!(BuyType::from_awpy("eco"), BuyType::Eco);
        assert_eq!(BuyType::from_awpy("none"), BuyType::Unknown);
    }

    #[test]
    fn record_check_detects_mismatch_without_rewriting_raw() {
        let ok = RoundEconomyRecord {
            round_num: 1,
            side: Team::Terrorist,
            equipment_value: 3_000,
            raw_buy_type: "eco".into(),
            normalized_buy_type: BuyType::Eco,
            n_players: 5,
            source: "awpy".into(),
        };
        assert!(ok.matches_economy_rules());
        let bad = RoundEconomyRecord {
            normalized_buy_type: BuyType::Full,
            ..ok
        };
        assert!(!bad.matches_economy_rules());
        assert_eq!(bad.recomputed_buy_type(), BuyType::Eco);
    }
}
