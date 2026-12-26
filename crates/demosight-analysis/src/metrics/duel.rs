use crate::model::WinReason;

/// Fixed deterministic reason priority from highest to lowest.
pub fn reason_priority() -> [WinReason; 7] {
    [
        WinReason::FirstDamage,
        WinReason::FirstSeen,
        WinReason::FirstShot,
        WinReason::FirstShotAccurate,
        WinReason::CrosshairAdvantage,
        WinReason::Other,
        WinReason::Unresolved,
    ]
}

pub fn priority_index(reason: WinReason) -> usize {
    reason_priority()
        .iter()
        .position(|r| *r == reason)
        .unwrap_or(6)
}
