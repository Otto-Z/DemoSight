//! Three-stage render planning: opaque, far-to-near transparent effects, then outline.

use crate::effects::{EffectDraw, is_transparent_effect, kind_rank};
use crate::{EffectKind, EffectVisual};
use demosight_domain::WorldPoint;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PipelineState {
    pub label: &'static str,
    pub alpha_blend: bool,
    pub depth_write: bool,
    pub depth_compare: &'static str,
}

pub const OPAQUE_PIPELINE_STATE: PipelineState = PipelineState {
    label: "opaque",
    alpha_blend: false,
    depth_write: true,
    depth_compare: "Less",
};

pub const TRANSPARENT_PIPELINE_STATE: PipelineState = PipelineState {
    label: "transparent",
    alpha_blend: true,
    depth_write: false,
    depth_compare: "LessEqual",
};

pub fn pipeline_state_for_pass(transparent: bool) -> PipelineState {
    if transparent {
        TRANSPARENT_PIPELINE_STATE
    } else {
        OPAQUE_PIPELINE_STATE
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PassPlan {
    pub opaque_effects: Vec<EffectDraw>,
    pub transparent_effects: Vec<EffectDraw>,
}

/// Explicit pass ordering consumed by tests and diagnostics: opaque world/actors first,
/// then transparent effects. The GPU implementation executes these two passes in this order.
pub const RENDER_PASS_ORDER: [&str; 3] = ["opaque", "transparent", "outline"];

pub fn distance_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

/// Build the per-frame effect draw lists. Transparent effects are sorted far-to-near with
/// a NaN-safe comparator and deterministic `(kind, stable_index)` tie-break. No GPU
/// resource is touched here.
pub fn plan_frame(effects: &[EffectVisual], eye_world: WorldPoint) -> PassPlan {
    let eye = eye_world.to_render();
    let mut opaque = Vec::new();
    let mut transparent = Vec::new();
    for (index, visual) in effects.iter().enumerate() {
        let draw = EffectDraw::from_visual(visual, index);
        if is_transparent_effect(visual.kind, visual.color) {
            transparent.push(draw);
        } else {
            opaque.push(draw);
        }
    }
    transparent.sort_by(|a, b| {
        let da = distance_sq(a.instance.center_render, eye);
        let db = distance_sq(b.instance.center_render, eye);
        db.total_cmp(&da)
            .then_with(|| kind_rank(a.kind).cmp(&kind_rank(b.kind)))
            .then_with(|| a.stable_index.cmp(&b.stable_index))
    });
    PassPlan {
        opaque_effects: opaque,
        transparent_effects: transparent,
    }
}

pub fn effect_kind_is_transparent(kind: EffectKind) -> bool {
    is_transparent_effect(kind, [1.0; 4])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EffectVisual;

    fn effect(
        position: WorldPoint,
        radius: f32,
        color: [f32; 4],
        kind: EffectKind,
    ) -> EffectVisual {
        EffectVisual {
            position,
            radius,
            color,
            kind,
        }
    }

    #[test]
    fn opaque_effects_are_drawn_before_transparent_effects() {
        let effects = vec![
            effect(
                WorldPoint::new(0.0, 0.0, 0.0),
                10.0,
                [1.0, 1.0, 1.0, 0.25],
                EffectKind::Smoke,
            ),
            effect(
                WorldPoint::new(10.0, 0.0, 0.0),
                5.0,
                [1.0, 0.0, 0.0, 1.0],
                EffectKind::Grenade,
            ),
            effect(
                WorldPoint::new(20.0, 0.0, 0.0),
                8.0,
                [1.0, 0.5, 0.0, 1.0],
                EffectKind::Fire,
            ),
            effect(
                WorldPoint::new(30.0, 0.0, 0.0),
                2.0,
                [0.0, 1.0, 0.0, 1.0],
                EffectKind::Bomb,
            ),
        ];
        let plan = plan_frame(&effects, WorldPoint::ZERO);
        assert_eq!(plan.opaque_effects.len(), 2);
        assert_eq!(plan.transparent_effects.len(), 2);
        assert_eq!(plan.opaque_effects[0].kind, EffectKind::Grenade);
        assert_eq!(plan.opaque_effects[1].kind, EffectKind::Bomb);
    }

    #[test]
    fn transparent_effects_sort_far_to_near_with_deterministic_tie_break() {
        let effects = vec![
            effect(
                WorldPoint::new(10.0, 0.0, 0.0),
                1.0,
                [1.0; 4],
                EffectKind::Smoke,
            ),
            effect(
                WorldPoint::new(50.0, 0.0, 0.0),
                1.0,
                [1.0; 4],
                EffectKind::Smoke,
            ),
            effect(
                WorldPoint::new(30.0, 0.0, 0.0),
                1.0,
                [1.0; 4],
                EffectKind::Fire,
            ),
            effect(
                WorldPoint::new(30.0, 0.0, 0.0),
                1.0,
                [1.0; 4],
                EffectKind::Outline,
            ),
        ];
        let plan = plan_frame(&effects, WorldPoint::ZERO);
        let order: Vec<usize> = plan
            .transparent_effects
            .iter()
            .map(|d| d.stable_index)
            .collect();
        assert_eq!(order, vec![1, 2, 3, 0]);
        assert_eq!(plan.transparent_effects[0].kind, EffectKind::Smoke);
        assert_eq!(plan.transparent_effects[1].kind, EffectKind::Fire);
        assert_eq!(plan.transparent_effects[2].kind, EffectKind::Outline);
    }

    #[test]
    fn pass_order_is_opaque_then_transparent() {
        assert_eq!(RENDER_PASS_ORDER, ["opaque", "transparent", "outline"]);
    }

    #[test]
    fn opaque_and_transparent_pipeline_states_match_contract() {
        let opaque = pipeline_state_for_pass(false);
        assert!(!opaque.alpha_blend);
        assert!(opaque.depth_write);
        assert_eq!(opaque.depth_compare, "Less");
        let transparent = pipeline_state_for_pass(true);
        assert!(transparent.alpha_blend);
        assert!(!transparent.depth_write);
        assert_eq!(transparent.depth_compare, "LessEqual");
    }

    #[test]
    fn nan_position_sorts_without_panic() {
        let effects = vec![
            effect(
                WorldPoint::new(f32::NAN, 0.0, 0.0),
                1.0,
                [1.0; 4],
                EffectKind::Smoke,
            ),
            effect(
                WorldPoint::new(10.0, 0.0, 0.0),
                1.0,
                [1.0; 4],
                EffectKind::Smoke,
            ),
        ];
        let plan = plan_frame(&effects, WorldPoint::ZERO);
        assert_eq!(plan.transparent_effects.len(), 2);
    }
}
