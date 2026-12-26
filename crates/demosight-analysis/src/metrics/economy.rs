use crate::model::*;
use demosight_domain::analysis::RoundEconomyRecord;

pub fn compute_economy(
    records: Option<&[RoundEconomyRecord]>,
    diagnostics: &mut Vec<AnalysisDiagnostic>,
) -> EconomyAnalysis {
    let Some(records) = records else {
        let reason = "ROUND_ECONOMY_UNAVAILABLE".to_string();
        diagnostics.push(AnalysisDiagnostic::warning(
            "ROUND_ECONOMY_UNAVAILABLE",
            None,
            "round economy records were not supplied (cache miss reader failed or no freeze-end snapshot)",
            "economy",
        ));
        return EconomyAnalysis {
            available: false,
            reason: Some(reason),
            decisions: Vec::new(),
            mismatch_count: 0,
        };
    };
    let mut decisions = Vec::with_capacity(records.len());
    let mut mismatch_count = 0usize;
    for (i, record) in records.iter().enumerate() {
        let recomputed = record.recomputed_buy_type();
        let matches = record.matches_economy_rules();
        if !matches {
            mismatch_count += 1;
            diagnostics.push(AnalysisDiagnostic::warning(
                "ECONOMY_TYPE_MISMATCH",
                None,
                format!(
                    "round {} side {:?}: raw={} normalized={:?} recomputed={:?} (#{i})",
                    record.round_num,
                    record.side,
                    record.raw_buy_type,
                    record.normalized_buy_type,
                    recomputed
                ),
                "economy",
            ));
        }
        if record.normalized_buy_type == demosight_domain::analysis::BuyType::Unknown {
            diagnostics.push(AnalysisDiagnostic::warning(
                "ECONOMY_UNKNOWN_BUY_TYPE",
                None,
                format!(
                    "round {} raw buy type {:?}",
                    record.round_num, record.raw_buy_type
                ),
                "economy",
            ));
        }
        decisions.push(EconomyDecision {
            round_num: record.round_num,
            side: record.side,
            equipment_value: record.equipment_value,
            raw_buy_type: record.raw_buy_type.clone(),
            normalized_buy_type: record.normalized_buy_type,
            recomputed_buy_type: recomputed,
            matches_economy_rules: matches,
            n_players: record.n_players,
            source: record.source.clone(),
        });
    }
    EconomyAnalysis {
        available: true,
        reason: None,
        decisions,
        mismatch_count,
    }
}
