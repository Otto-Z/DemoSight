//! One-click `setpos ...;setang ...` command formatting from TickStore player state.
//!
//! All coordinates/angles come from `PlayerTickState` supplied by the TickStore projection.
//! The only angle adjustment uses `demosight_domain::ViewAngles::with_punch`, matching the
//! first-person camera path; no manual coordinate conversion is performed here.

use crate::practice_settings::PositionBasis;
use demosight_demo::tickstore::PlayerTickState;
use demosight_domain::ViewAngles;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionCommandOptions {
    pub z_basis: PositionBasis,
    pub apply_recoil: bool,
}

impl Default for PositionCommandOptions {
    fn default() -> Self {
        Self {
            z_basis: PositionBasis::Foot,
            apply_recoil: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PositionCommandError {
    PositionUnavailable,
    NonFiniteValue,
}

impl std::fmt::Display for PositionCommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PositionUnavailable => f.write_str("当前玩家在该 tick 没有可用位置"),
            Self::NonFiniteValue => f.write_str("玩家位置或视角包含非有限数值，已拒绝生成命令"),
        }
    }
}

impl std::error::Error for PositionCommandError {}

/// Format the exact console command used by `getpos`:
/// `setpos x y z;setang pitch yaw 0` with six decimal places and no spaces around `;`.
pub fn format_position_command(
    state: &PlayerTickState,
    options: PositionCommandOptions,
) -> Result<String, PositionCommandError> {
    let position = state
        .position
        .ok_or(PositionCommandError::PositionUnavailable)?;
    if !position.x.is_finite() || !position.y.is_finite() || !position.z.is_finite() {
        return Err(PositionCommandError::NonFiniteValue);
    }
    if !state.view.pitch.is_finite()
        || !state.view.yaw.is_finite()
        || !state.eye_height.is_finite()
        || !state.punch[0].is_finite()
        || !state.punch[1].is_finite()
    {
        return Err(PositionCommandError::NonFiniteValue);
    }
    let z = match options.z_basis {
        PositionBasis::Foot => position.z,
        PositionBasis::Eye => position.z + state.eye_height,
    };
    if !z.is_finite() {
        return Err(PositionCommandError::NonFiniteValue);
    }
    let view: ViewAngles = if options.apply_recoil {
        ViewAngles::with_punch(state.view, state.punch)
    } else {
        state.view
    };
    if !view.pitch.is_finite() || !view.yaw.is_finite() {
        return Err(PositionCommandError::NonFiniteValue);
    }
    Ok(format!(
        "setpos {:.6} {:.6} {:.6};setang {:.6} {:.6} 0.000000",
        position.x, position.y, z, view.pitch, view.yaw
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_domain::{PlayerId, Team, Tick, WorldPoint};

    fn state() -> PlayerTickState {
        PlayerTickState {
            id: PlayerId::new(Some(76561198000000001), None),
            tick: Tick(1234),
            alive: true,
            position: Some(WorldPoint::new(-123.456_79, 789.123_5, 64.0)),
            velocity: [0.0; 3],
            view: ViewAngles::new(12.5, -45.25),
            eye_height: 64.0,
            punch: [2.0, 4.0],
            buttons: 0,
            flags: 0,
            weapon_id: None,
            health: 100,
            armor: 100,
            money: 0,
            equipment_value: 0,
            flash: 0.0,
            fov: 90,
            team: Team::Terrorist,
            is_crouched: false,
            is_walking: false,
            is_jumping: false,
            is_scoped: false,
            is_defusing: false,
            has_bomb: false,
            has_defuser: false,
            has_helmet: true,
        }
    }

    #[test]
    fn foot_basis_format_matches_getpos_spacing_and_six_decimals() {
        let command = format_position_command(
            &state(),
            PositionCommandOptions {
                z_basis: PositionBasis::Foot,
                apply_recoil: false,
            },
        )
        .unwrap();
        assert_eq!(
            command,
            "setpos -123.456787 789.123474 64.000000;setang 12.500000 -45.250000 0.000000"
        );
        assert!(command.starts_with("setpos "));
        assert!(command.contains(";setang "));
        assert!(command.ends_with(" 0.000000"));
    }

    #[test]
    fn eye_basis_adds_tickstore_eye_height() {
        let command = format_position_command(
            &state(),
            PositionCommandOptions {
                z_basis: PositionBasis::Eye,
                apply_recoil: false,
            },
        )
        .unwrap();
        assert!(command.contains(" 128.000000;setang "));
    }

    #[test]
    fn recoil_uses_domain_with_punch() {
        let command = format_position_command(
            &state(),
            PositionCommandOptions {
                z_basis: PositionBasis::Foot,
                apply_recoil: true,
            },
        )
        .unwrap();
        assert!(command.contains(";setang 14.500000 -41.250000 0.000000"));
        assert_eq!(
            ViewAngles::with_punch(state().view, state().punch),
            ViewAngles::new(14.5, -41.25)
        );
    }

    #[test]
    fn missing_or_non_finite_state_is_rejected() {
        let mut missing = state();
        missing.position = None;
        assert_eq!(
            format_position_command(&missing, PositionCommandOptions::default()),
            Err(PositionCommandError::PositionUnavailable)
        );
        let mut bad = state();
        bad.position = Some(WorldPoint::new(f32::NAN, 0.0, 0.0));
        assert_eq!(
            format_position_command(&bad, PositionCommandOptions::default()),
            Err(PositionCommandError::NonFiniteValue)
        );
        let mut bad_eye = state();
        bad_eye.eye_height = f32::INFINITY;
        assert_eq!(
            format_position_command(
                &bad_eye,
                PositionCommandOptions {
                    z_basis: PositionBasis::Eye,
                    apply_recoil: false
                }
            ),
            Err(PositionCommandError::NonFiniteValue)
        );
        let mut bad_view = state();
        bad_view.view.yaw = f32::NAN;
        assert_eq!(
            format_position_command(&bad_view, PositionCommandOptions::default()),
            Err(PositionCommandError::NonFiniteValue)
        );
    }
}
