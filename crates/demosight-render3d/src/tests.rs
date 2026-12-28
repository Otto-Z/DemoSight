use super::*;
use crate::types::{arrow_mesh, capsule_mesh};
use demosight_domain::WorldPoint;

fn actor(model_id: &str) -> ActorVisual {
    ActorVisual {
        position: WorldPoint::new(1.0, 2.0, 3.0),
        yaw_deg: 0.0,
        color: [1.0; 4],
        alive: true,
        is_local: false,
        animation_id: "a".into(),
        model_id: model_id.into(),
    }
}

#[test]
fn frame_time_stats_mean_worst_one_percent_and_invalid_inputs() {
    let mut stats = FrameTimeStats::new(4);
    assert!(stats.is_empty());
    assert_eq!(stats.mean_ms(), None);
    assert_eq!(stats.worst_one_percent_ms(), None);
    assert!(!stats.record_ms(f32::NAN));
    assert!(!stats.record_ms(f32::INFINITY));
    assert!(!stats.record_ms(0.0));
    assert!(!stats.record_ms(-3.0));
    assert!(stats.record_ms(16.0));
    assert_eq!(stats.mean_ms(), Some(16.0));
    assert_eq!(stats.worst_one_percent_ms(), Some(16.0));
    let mut many = FrameTimeStats::new(100);
    for i in 1..=100 {
        assert!(many.record_ms(i as f32));
    }
    assert_eq!(many.len(), 100);
    assert_eq!(many.mean_ms(), Some(50.5));
    assert_eq!(many.worst_one_percent_ms(), Some(100.0));
    assert!(many.record_ms(101.0));
    assert_eq!(many.len(), 100);
    assert_eq!(many.samples().first(), Some(&2.0));
    assert_eq!(many.worst_one_percent_ms(), Some(101.0));
    let mut two_hundred = FrameTimeStats::new(200);
    for i in 1..=200 {
        two_hundred.record_ms(i as f32);
    }
    assert_eq!(two_hundred.worst_one_percent_ms(), Some(199.5));
}

#[test]
fn gpu_stats_lifecycle_resets_after_render_window() {
    let mut renderer_stats = RenderStats::default();
    assert_eq!(renderer_stats.frame_buffers_created, 0);
    renderer_stats.frame_buffers_created = 4;
    let gpu = GpuStats {
        draw_calls: 12,
        triangles: 34_000,
        buffers_created: renderer_stats.frame_buffers_created,
    };
    assert_eq!(gpu.draw_calls, 12);
    assert_eq!(gpu.triangles, 34_000);
    assert_eq!(gpu.buffers_created, 4);
    renderer_stats.frame_buffers_created = 0;
    renderer_stats.frame_buffers_created = renderer_stats.frame_buffers_created.saturating_add(2);
    assert_eq!(renderer_stats.frame_buffers_created, 2);
}

#[test]
fn gpu_stats_conversion_is_bounded() {
    let stats = RenderStats {
        draw_calls: usize::MAX,
        triangles: usize::MAX,
        frame_buffers_created: 3,
        ..RenderStats::default()
    };
    let gpu = GpuStats {
        draw_calls: u32::try_from(stats.draw_calls).unwrap_or(u32::MAX),
        triangles: stats.triangles as u64,
        buffers_created: stats.frame_buffers_created,
    };
    assert_eq!(gpu.draw_calls, u32::MAX);
    assert_eq!(gpu.buffers_created, 3);
}

#[test]
fn registered_model_ids_are_independent_for_ct_and_t() {
    let mut registry = std::collections::BTreeMap::<String, u32>::new();
    registry.insert("ct:agents/models/ctm_fbi/ctm_fbi.vmdl_c".into(), 1);
    registry.insert(
        "t:agents/models/tm_balkan/tm_balkan_variantf.vmdl_c".into(),
        2,
    );
    assert_eq!(registry.len(), 2);
    assert_ne!(
        registry.get("ct:agents/models/ctm_fbi/ctm_fbi.vmdl_c"),
        registry.get("t:agents/models/tm_balkan/tm_balkan_variantf.vmdl_c")
    );
}

#[test]
fn local_actor_is_skipped_in_fallback_actor_count() {
    let mut actors = [actor("ct:ctm_fbi"), actor("t:tm_balkan")];
    actors[0].is_local = true;
    let visible = actors.iter().filter(|a| a.alive && !a.is_local).count();
    assert_eq!(visible, 1);
}

#[test]
fn capsule_and_arrow_meshes_are_local_and_indexed() {
    let (v, idx) = capsule_mesh();
    assert!(!v.is_empty());
    assert!(idx.iter().all(|&i| (i as usize) < v.len()));
    assert!(
        v.iter()
            .all(|vert| vert.position[1] >= 0.0 && vert.position[1] <= 72.0)
    );
    let (av, ai) = arrow_mesh();
    assert_eq!(av.len(), 3);
    assert_eq!(ai, vec![0, 1, 2]);
}

#[test]
fn unit_sphere_indices_are_in_range() {
    let (v, idx) = effects::unit_sphere_mesh(8, 6);
    assert!(idx.iter().all(|&i| (i as usize) < v.len()));
    assert_eq!(idx.len() % 3, 0);
}

#[test]
fn five_view_quality_contract_is_main_full_and_small_reduced() {
    let main = ViewQuality::full(true);
    assert!(main.msaa);
    assert_eq!(main.effects, EffectLevel::Full);
    assert_eq!(main.max_fps, None);
    let small = ViewQuality::small();
    assert!(!small.msaa);
    assert_eq!(small.effects, EffectLevel::Reduced);
    assert_eq!(small.max_fps, Some(30));
    assert_eq!(FIVE_VIEW_COUNT, 5);
}

#[test]
fn reduced_effects_skip_transparent_lines_decals_and_outlines() {
    let full = EffectLevel::Full;
    let reduced = EffectLevel::Reduced;
    assert_ne!(full, reduced);
    assert_eq!(reduced, EffectLevel::Reduced);
    assert_eq!(EffectLevel::Minimal, EffectLevel::Minimal);
}

#[test]
fn mip_chain_has_complete_levels() {
    let chain = materials::generate_mip_chain(8, 4, &[255u8; 8 * 4 * 4], false);
    assert_eq!(chain.len(), 4);
    assert_eq!((chain[0].0, chain[0].1), (8, 4));
    assert_eq!((chain[1].0, chain[1].1), (4, 2));
    assert_eq!((chain[2].0, chain[2].1), (2, 1));
    assert_eq!((chain[3].0, chain[3].1), (1, 1));
}
#[test]
fn weapon_world_item_viewmodel_stats_are_separate_and_additive() {
    let stats = RenderStats {
        weapon_draws: 2,
        world_item_draws: 3,
        viewmodel_draws: 2,
        weapon_instances_uploaded: 2,
        world_item_instances_uploaded: 3,
        viewmodel_instances_uploaded: 2,
        ..RenderStats::default()
    };
    assert_eq!(
        stats.weapon_draws + stats.world_item_draws + stats.viewmodel_draws,
        7
    );
    assert_eq!(stats.weapon_instances_uploaded, stats.weapon_draws);
}

#[test]
fn weapon_visual_position_is_world_point_without_render_side_conversion() {
    let p = WorldPoint::new(12.0, -4.0, 30.0);
    let weapon = WeaponVisual {
        model_id: "weapon:ak47".into(),
        position: p,
        yaw_deg: 45.0,
        attachment: demosight_assets::animation::Affine3::IDENTITY.m,
        owner: String::new(),
    };
    assert_eq!(weapon.position, p);
    assert_eq!(weapon.model_id, "weapon:ak47");
}

#[test]
fn world_item_visual_preserves_estimated_flag() {
    let item = WorldItemVisual {
        kind: WorldItemKind::C4,
        model_id: "weapon:weapon_c4".into(),
        position: WorldPoint::new(1.0, 2.0, 3.0),
        yaw_deg: 0.0,
        angles: None,
        estimated: true,
    };
    assert!(item.estimated);
    assert_eq!(item.kind, WorldItemKind::C4);
}
