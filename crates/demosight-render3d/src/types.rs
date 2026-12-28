//! Core scene, visual, configuration, statistics, and GPU resource types for `demosight-render3d`.

use crate::camera::{Camera, default_vertical_fov_rad};
use crate::glb::AgentModel;
use crate::materials::{Aabb, MapChunk};
use demosight_assets::resource::MaterialAlpha;
use demosight_domain::WorldPoint;

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

#[derive(Debug, Clone)]
pub struct ActorVisual {
    pub position: WorldPoint,
    pub yaw_deg: f32,
    pub color: [f32; 4],
    pub alive: bool,
    pub is_local: bool,
    pub animation_id: String,
    pub model_id: String,
}

/// A weapon in a player's hands.
#[derive(Debug, Clone)]
pub struct WeaponVisual {
    pub model_id: String,
    /// Where the player who holds it stands.
    pub position: WorldPoint,
    pub yaw_deg: f32,
    /// Takes the weapon model to the player model's frame, both in glTF metres.
    pub attachment: [[f32; 4]; 3],
    /// `ActorVisual::animation_id` of the player: views that hide the player hide the weapon.
    pub owner: String,
}

/// Ground item visual for dropped weapons and C4. `estimated` is preserved for diagnostics
/// and rendering tint/diagnostics; it never turns an approximation into an exact claim.
#[derive(Debug, Clone)]
pub struct WorldItemVisual {
    pub kind: WorldItemKind,
    pub model_id: String,
    pub position: WorldPoint,
    pub yaw_deg: f32,
    /// Pitch, yaw and roll, where the demo has them. Otherwise it lies flat, turned by `yaw_deg`.
    pub angles: Option<[f32; 3]>,
    pub estimated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorldItemKind {
    Weapon,
    C4,
}

/// The arms and weapon of the first-person player, both in glTF metres from the eye. Only the
/// main view draws them, in front of the world.
#[derive(Debug, Clone)]
pub struct ViewModelVisual {
    pub eye: WorldPoint,
    pub view: demosight_domain::ViewAngles,
    /// Horizontal, on a 4:3 screen, as the game counts it. The world is seen at 90.
    pub fov_deg: f32,
    /// To the right, ahead and up.
    pub offset: [f32; 3],
    pub is_left_handed: bool,
    pub weapon_model_id: String,
    /// Takes the weapon model to its place in front of the eye.
    pub attachment: [[f32; 4]; 3],
    /// The skinning palette of a weapon whose parts move, in place of `attachment`.
    pub weapon_palette: Option<Vec<[[f32; 4]; 3]>>,
    /// The model of the arms and its skinning palette.
    pub arms: Option<(String, Vec<[[f32; 4]; 3]>)>,
}

#[derive(Debug, Clone)]
pub struct EffectVisual {
    pub position: WorldPoint,
    pub radius: f32,
    pub color: [f32; 4],
    pub kind: EffectKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectKind {
    Smoke,
    Fire,
    Grenade,
    Bomb,
    Event,
    Outline,
}

/// Number of viewports in the five-view split-screen mode (main + four team views).
pub const FIVE_VIEW_COUNT: usize = 5;

/// Effect fidelity for one render viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectLevel {
    Full,
    Reduced,
    Minimal,
}

/// Per-viewport render quality contract. Small views default to half resolution,
/// no MSAA, reduced effects and an optional 30 fps cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewQuality {
    pub msaa: bool,
    pub effects: EffectLevel,
    pub max_fps: Option<u32>,
}

impl ViewQuality {
    pub const fn full(msaa: bool) -> Self {
        Self {
            msaa,
            effects: EffectLevel::Full,
            max_fps: None,
        }
    }

    pub const fn small() -> Self {
        Self {
            msaa: false,
            effects: EffectLevel::Reduced,
            max_fps: Some(30),
        }
    }
}

impl Default for ViewQuality {
    fn default() -> Self {
        Self::small()
    }
}

#[derive(Debug, Clone, Default)]
pub struct RenderStats {
    pub draw_calls: usize,
    pub triangles: usize,
    pub actors: usize,
    pub effects: usize,
    pub frame_time_ms: f32,
    pub frame_buffers_created: u32,
    pub chunks_total: usize,
    pub chunks_drawn: usize,
    pub palette_uploads: usize,
    pub palette_bytes_uploaded: u64,
    pub effect_instances_uploaded: usize,
    pub effect_instance_bytes_uploaded: u64,
    pub skinned_draws: usize,
    pub outline_draws: usize,
    pub outline_triangles: usize,
    pub effect_lines_uploaded: usize,
    pub effect_decals_uploaded: usize,
    pub viewport_index: usize,
    pub viewports_rendered: usize,
    pub weapon_draws: usize,
    pub world_item_draws: usize,
    pub viewmodel_draws: usize,
    pub weapon_instances_uploaded: usize,
    pub world_item_instances_uploaded: usize,
    pub viewmodel_instances_uploaded: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FrameTimeStats {
    samples: Vec<f32>,
    capacity: usize,
}

impl Default for FrameTimeStats {
    fn default() -> Self {
        Self::new(600)
    }
}

impl FrameTimeStats {
    pub fn new(capacity: usize) -> Self {
        Self {
            samples: Vec::new(),
            capacity: capacity.max(1),
        }
    }

    pub fn record_ms(&mut self, milliseconds: f32) -> bool {
        if !milliseconds.is_finite() || milliseconds <= 0.0 {
            return false;
        }
        if self.samples.len() == self.capacity {
            self.samples.remove(0);
        }
        self.samples.push(milliseconds);
        true
    }

    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn mean_ms(&self) -> Option<f32> {
        if self.samples.is_empty() {
            return None;
        }
        Some(self.samples.iter().sum::<f32>() / self.samples.len() as f32)
    }

    pub fn worst_one_percent_ms(&self) -> Option<f32> {
        if self.samples.is_empty() {
            return None;
        }
        let mut sorted = self.samples.clone();
        sorted.sort_by(|a, b| b.total_cmp(a));
        let count = ((sorted.len() as f32) * 0.01).ceil().max(1.0) as usize;
        let count = count.min(sorted.len());
        Some(sorted[..count].iter().sum::<f32>() / count as f32)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GpuStats {
    pub draw_calls: u32,
    pub triangles: u64,
    pub buffers_created: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PerfSnapshot {
    pub frame: FrameTimeStats,
    pub gpu: GpuStats,
    pub has_3d_view: bool,
}

pub struct GpuMesh {
    pub name: String,
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    /// `SceneGeometry::over`, unless it is empty.
    pub over: Option<wgpu::Buffer>,
    /// Lightmap UVs aligned with `vertex_buffer` (`[-1, -1]` when absent).
    pub lightmap_uv: wgpu::Buffer,
    pub index_count: u32,
    pub color: [f32; 4],
    pub triangle_count: usize,
    pub chunks: Vec<MapChunk>,
    pub bind_group: Option<wgpu::BindGroup>,
}

/// What the chunks of a `SceneGeometry` are drawn from.
pub(crate) struct GeometryBuffers {
    pub(crate) vertices: wgpu::Buffer,
    pub(crate) indices: wgpu::Buffer,
    pub(crate) over: Option<wgpu::Buffer>,
    pub(crate) lightmap_uv: wgpu::Buffer,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SkinnedVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub joints: [u32; 4],
    pub weights: [f32; 4],
}

pub struct SkinnedPartGpu {
    pub name: String,
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub index_count: u32,
    pub triangle_count: usize,
    pub bind_group: Option<wgpu::BindGroup>,
}

pub struct StaticPartGpu {
    pub name: String,
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub index_count: u32,
    pub triangle_count: usize,
    pub bind_group: Option<wgpu::BindGroup>,
}

pub struct AgentSkinModel {
    pub _name: String,
}

#[derive(Clone)]
pub struct SkinnedPartCpu {
    pub material: String,
    pub normal: Option<String>,
    pub orm: Option<String>,
    pub vertices: Vec<SkinnedVertex>,
    pub indices: Vec<u32>,
}

#[derive(Clone)]
pub struct AgentSkinData {
    pub parts: Vec<SkinnedPartCpu>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Render3dConfig {
    pub msaa_4x: bool,
}

impl Default for Render3dConfig {
    fn default() -> Self {
        Self { msaa_4x: true }
    }
}

/// Chunks that agree on all of this are drawn together. Of the upper layers it is their index.
pub(crate) type MaterialKey = (
    MaterialAlpha,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<usize>,
    [bool; 2],
    bool,
);

pub struct MaterialBatchGpu {
    pub alpha: MaterialAlpha,
    pub bind_group: wgpu::BindGroup,
    /// The second layer of an opaque material and the third.
    pub layer: Option<wgpu::BindGroup>,
    pub vertex_buffer: wgpu::Buffer,
    /// `SceneGeometry::over`, for chunks that have it.
    pub over: Option<wgpu::Buffer>,
    pub lightmap_uv: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub aabb: Aabb,
    pub chunks: Vec<MapChunk>,
}

pub struct AgentModelResource {
    pub agent_model: Option<AgentModel>,
    pub agent_bind_group: Option<wgpu::BindGroup>,
    pub agent_bind_groups: std::collections::HashMap<String, wgpu::BindGroup>,
    pub static_parts_gpu: Vec<StaticPartGpu>,
    pub skinned_parts_gpu: Vec<SkinnedPartGpu>,
    pub skin_model: Option<AgentSkinModel>,
}

pub(crate) struct RenderTargets {
    pub(crate) color_texture: wgpu::Texture,
    pub(crate) color_view: wgpu::TextureView,
    /// The same pixels without the sRGB conversion, which is what egui expects to sample.
    pub(crate) display_view: wgpu::TextureView,
    pub(crate) depth_view: wgpu::TextureView,
    pub(crate) smoke_view: wgpu::TextureView,
    pub(crate) _msaa_color_texture: Option<wgpu::Texture>,
    pub(crate) msaa_color_view: Option<wgpu::TextureView>,
}

/// One independent camera and render target. Scene geometry, materials, actors and
/// effects buffers stay on `Render3d` and are shared by every viewport.
pub struct RenderViewport {
    pub size: [u32; 2],
    pub camera: Camera,
    pub quality: ViewQuality,
    pub stats: RenderStats,
    pub(crate) hidden_actor: Option<String>,
    pub(crate) targets: RenderTargets,
    pub(crate) camera_buffer: wgpu::Buffer,
    pub(crate) camera_bind_group: wgpu::BindGroup,
    /// The same camera for what lies around the map.
    pub(crate) backdrop_buffer: wgpu::Buffer,
    pub(crate) backdrop_bind_group: wgpu::BindGroup,
    /// And for the hands of the player.
    pub(crate) hands_buffer: wgpu::Buffer,
    pub(crate) hands_bind_group: wgpu::BindGroup,
}

#[derive(Clone)]
pub(crate) struct SkinnedDraw {
    pub(crate) slot: usize,
    pub(crate) player: String,
    pub(crate) model_id: String,
}

#[derive(Clone)]
pub(crate) struct StaticActorDraw {
    pub(crate) slot: usize,
    pub(crate) model_id: Option<String>,
    pub(crate) fallback: bool,
}
#[derive(Clone)]
pub(crate) struct StaticModelDraw {
    pub(crate) slot: usize,
    pub(crate) model_id: String,
    /// The player it belongs to, whose views leave it out.
    pub(crate) owner: Option<String>,
}

/// The gun and the arms of the player a first-person view belongs to.
#[derive(Clone)]
pub(crate) struct Hands {
    /// The arms, and the weapon if it has moving parts.
    pub(crate) skinned: Vec<StaticModelDraw>,
    /// A weapon without them.
    pub(crate) rigid: Vec<StaticModelDraw>,
    pub(crate) fov_rad: f32,
}

impl Default for Hands {
    fn default() -> Self {
        Self {
            skinned: Vec::new(),
            rigid: Vec::new(),
            fov_rad: default_vertical_fov_rad(),
        }
    }
}

impl Hands {
    pub(crate) fn is_seen(&self) -> bool {
        !self.skinned.is_empty() || !self.rigid.is_empty()
    }
}

pub(crate) fn transform_point(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    let x = m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0];
    let y = m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1];
    let z = m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2];
    [x, y, z]
}

pub(crate) fn transform_dir(m: &[[f32; 4]; 4], n: [f32; 3]) -> [f32; 3] {
    let x = m[0][0] * n[0] + m[1][0] * n[1] + m[2][0] * n[2];
    let y = m[0][1] * n[0] + m[1][1] * n[1] + m[2][1] * n[2];
    let z = m[0][2] * n[0] + m[1][2] * n[1] + m[2][2] * n[2];
    let len = (x * x + y * y + z * z).sqrt().max(1e-6);
    [x / len, y / len, z / len]
}

pub(crate) fn capsule_mesh() -> (Vec<Vertex>, Vec<u32>) {
    let segs = 12usize;
    let rings = 4usize;
    let mut v = Vec::new();
    for ring in 0..rings {
        let t = ring as f32 / (rings - 1) as f32;
        let y = t * 72.0;
        let r = 1.0 * (1.0 - (t - 0.5).abs() * 0.6);
        for i in 0..segs {
            let a = i as f32 / segs as f32 * std::f32::consts::TAU;
            v.push(Vertex {
                position: [a.cos() * r, y, a.sin() * r],
                normal: [a.cos(), 0.4, a.sin()],
                uv: [i as f32 / segs as f32, t],
                color: [1.0, 1.0, 1.0, 1.0],
            });
        }
    }
    let mut idx = Vec::new();
    for ring in 0..(rings - 1) {
        for i in 0..segs {
            let a = (ring * segs + i) as u32;
            let b = (ring * segs + (i + 1) % segs) as u32;
            let c = a + segs as u32;
            let d = b + segs as u32;
            idx.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    (v, idx)
}

pub(crate) fn arrow_mesh() -> (Vec<Vertex>, Vec<u32>) {
    let v = vec![
        Vertex {
            position: [26.0, 42.0, 0.0],
            normal: [0.0, 1.0, 0.0],
            uv: [0.5, 0.5],
            color: [1.0; 4],
        },
        Vertex {
            position: [0.0, 42.0, 5.0],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
            color: [1.0; 4],
        },
        Vertex {
            position: [0.0, 42.0, -5.0],
            normal: [0.0, 1.0, 0.0],
            uv: [1.0, 0.0],
            color: [1.0; 4],
        },
    ];
    (v, vec![0, 1, 2])
}
