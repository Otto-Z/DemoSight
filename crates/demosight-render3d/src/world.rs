//! Drawing the map: its own surfaces, and the backdrop that stands around it.

use crate::camera::{Camera, CameraUniform};
use crate::{Frustum, MaterialAlpha, MaterialBatchGpu, PipelineSet};
use glam::Mat4;

/// The side of the cells that the backdrop is culled by. It is enlarged up to sixteen times.
pub(crate) const BACKDROP_CHUNK_SIZE: f32 = 16384.0;
/// Nobody comes near the backdrop, and it reaches some hundred thousand units.
const BACKDROP_NEAR: f32 = 32.0;
const BACKDROP_FAR: f32 = 600_000.0;

/// What a view has drawn so far.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tally {
    pub draws: usize,
    pub triangles: usize,
    pub chunks_total: usize,
    pub chunks_drawn: usize,
    /// How many triangles may still be drawn.
    pub budget: usize,
}

impl Tally {
    pub fn new(budget: usize) -> Self {
        Self {
            draws: 0,
            triangles: 0,
            chunks_total: 0,
            chunks_drawn: 0,
            budget,
        }
    }
}

/// Which surfaces to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    /// Those that hide what is behind them.
    Solid,
    /// Those that go over the solid ones.
    Over,
}

/// Draws the surfaces of `stage` that `frustum` sees. The camera must be bound already.
pub(crate) fn draw(
    pass: &mut wgpu::RenderPass<'_>,
    pipelines: &PipelineSet,
    batches: &[MaterialBatchGpu],
    stage: Stage,
    frustum: &Frustum,
    tally: &mut Tally,
) {
    for batch in batches {
        if batch.alpha.goes_over() != (stage == Stage::Over) {
            continue;
        }
        if !frustum.intersects_aabb(&batch.aabb) {
            tally.chunks_total += batch.chunks.len();
            continue;
        }
        let mut bound = false;
        for chunk in &batch.chunks {
            tally.chunks_total += 1;
            if tally.budget == 0 || !frustum.intersects_aabb(&chunk.aabb) {
                continue;
            }
            if !bound {
                bound = true;
                if let Some(layer) = &batch.layer {
                    pass.set_bind_group(2, layer, &[]);
                }
                let has_over = matches!(batch.alpha, MaterialAlpha::Opaque)
                    && batch.layer.is_some()
                    && batch.over.is_some();
                if has_over && let Some(over) = &batch.over {
                    pass.set_vertex_buffer(1, over.slice(..));
                    pass.set_vertex_buffer(2, batch.lightmap_uv.slice(..));
                } else {
                    pass.set_vertex_buffer(1, batch.lightmap_uv.slice(..));
                }
                pass.set_pipeline(match (batch.alpha, &batch.layer) {
                    (MaterialAlpha::Opaque, Some(_)) if batch.over.is_some() => {
                        &pipelines.world_layers_over
                    }
                    (MaterialAlpha::Opaque, Some(_)) => &pipelines.world_layers,
                    (MaterialAlpha::Opaque, None) => &pipelines.world_opaque,
                    (MaterialAlpha::Mask, _) => &pipelines.world_mask,
                    (MaterialAlpha::Blend, _) => &pipelines.world_blend,
                    (MaterialAlpha::Modulate, _) => &pipelines.world_modulate,
                    (MaterialAlpha::Add, _) => &pipelines.world_add,
                });
                pass.set_bind_group(1, &batch.bind_group, &[]);
                pass.set_vertex_buffer(0, batch.vertex_buffer.slice(..));
                pass.set_index_buffer(batch.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            }
            let end = chunk.index_start + chunk.index_count;
            pass.draw_indexed(chunk.index_start..end, 0, 0..1);
            tally.draws += 1;
            tally.chunks_drawn += 1;
            tally.triangles += chunk.triangle_count;
            tally.budget = tally.budget.saturating_sub(chunk.triangle_count);
        }
    }
}

/// The view of `camera` over the backdrop.
pub(crate) fn backdrop_view(camera: &Camera, aspect: f32) -> Mat4 {
    let mut camera = camera.clone();
    camera.near = BACKDROP_NEAR;
    camera.far = BACKDROP_FAR;
    camera.view_proj(aspect)
}

/// The uniform of a view for its backdrop, on which the map casts no shadow.
pub(crate) fn backdrop_uniform(view: &CameraUniform, view_proj: Mat4) -> CameraUniform {
    // Every point lies behind the far side of this shadow, where there is none.
    let mut unshadowed = [[0.0; 4]; 4];
    unshadowed[3] = [0.0, 0.0, 2.0, 1.0];
    CameraUniform {
        view_proj: view_proj.to_cols_array_2d(),
        inv_view_proj: view_proj.inverse().to_cols_array_2d(),
        sun_view_proj: unshadowed,
        lightmap_params: [0.0; 4],
        sun_shadow_mask: [0.0; 4],
        lpv_params: [0.0; 4],
        ..*view
    }
}
