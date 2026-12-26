use bytemuck::{Pod, Zeroable};
use demosight_domain::WorldPoint;

/// Maximum bone palette size shared by every CS2 agent model (CT=94, T=86/91).
pub const MAX_BONES: usize = 94;
/// Maximum number of visible actors supported by the persistent palette buffer.
pub const MAX_ACTORS: usize = 64;
/// First palette slot of each kind of instance. All uploads of a frame land in the buffer
/// before it is drawn, so two kinds sharing a slot would draw with each other's transforms.
/// Actors start at slot 0 because the outline pass uses their slot as the instance index.
pub const WEAPON_SLOT_BASE: usize = MAX_ACTORS;
pub const WORLD_ITEM_SLOT_BASE: usize = WEAPON_SLOT_BASE + MAX_ACTORS;
pub const VIEWMODEL_SLOT_BASE: usize = WORLD_ITEM_SLOT_BASE + MAX_ACTORS;
/// First-person arms and weapon, in every view.
pub const VIEWMODEL_SLOTS: usize = 2 * crate::FIVE_VIEW_COUNT;
pub const PALETTE_SLOTS: usize = VIEWMODEL_SLOT_BASE + VIEWMODEL_SLOTS;
/// 94 bones x 3 rows x 4 columns x f32 = 4512 bytes.
pub const SKIN_MATRIX_BYTES: usize = MAX_BONES * 3 * 4 * 4;
/// Per-actor tint is stored after the 94 bone matrices inside the same persistent slot.
pub const ACTOR_TINT_OFFSET: usize = 4608; // aligned to min_storage_buffer_offset_alignment
pub const ACTOR_TINT_BYTES: usize = 16;
pub const ACTOR_SLOT_PAYLOAD_BYTES: usize = ACTOR_TINT_OFFSET + ACTOR_TINT_BYTES;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct GpuBoneMatrix {
    /// Three affine rows; WGSL reads them as `array<vec4<f32>, 3>`.
    pub rows: [[f32; 4]; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct ActorTint {
    pub color: [f32; 4],
}

/// Persistent storage-buffer slot stride. The GPU requires every dynamic offset to be a
/// multiple of `min_storage_buffer_offset_alignment`; the slot also has to hold the tint.
pub fn palette_stride(device: &wgpu::Device) -> u64 {
    let align = u64::from(device.limits().min_storage_buffer_offset_alignment.max(1));
    let required = ACTOR_SLOT_PAYLOAD_BYTES as u64;
    required.div_ceil(align) * align
}

/// Dynamic offsets for one actor slot. The bind group itself binds both storage buffers at
/// offset 0; wgpu/Vulkan add each dynamic offset to that binding offset, so the tint binding
/// must receive `slot_base + ACTOR_TINT_OFFSET` rather than a second base offset.
pub fn skin_dynamic_offsets(slot: usize, stride: u64) -> [u32; 2] {
    let base = slot as u64 * stride;
    [base as u32, (base + ACTOR_TINT_OFFSET as u64) as u32]
}

fn compose_affine(a: [[f32; 4]; 3], b: [[f32; 4]; 3]) -> [[f32; 4]; 3] {
    let mut out = [[0.0f32; 4]; 3];
    for r in 0..3 {
        for c in 0..4 {
            out[r][c] = a[r][0] * b[0][c]
                + a[r][1] * b[1][c]
                + a[r][2] * b[2][c]
                + if c == 3 { a[r][3] } else { 0.0 };
        }
    }
    out
}

fn affine_from_map<F: Fn([f32; 3]) -> [f32; 3]>(f: F) -> [[f32; 4]; 3] {
    let origin = f([0.0, 0.0, 0.0]);
    let e0 = f([1.0, 0.0, 0.0]);
    let e1 = f([0.0, 1.0, 0.0]);
    let e2 = f([0.0, 0.0, 1.0]);
    [
        [
            e0[0] - origin[0],
            e1[0] - origin[0],
            e2[0] - origin[0],
            origin[0],
        ],
        [
            e0[1] - origin[1],
            e1[1] - origin[1],
            e2[1] - origin[1],
            origin[1],
        ],
        [
            e0[2] - origin[2],
            e1[2] - origin[2],
            e2[2] - origin[2],
            origin[2],
        ],
    ]
}

/// Affine map from glTF metres/Y-up through Hammer units/yaw/position into render space.
/// Every axis/unit conversion is delegated to `demosight-domain`; no axis table is written here.
pub fn gltf_actor_transform(position: WorldPoint, yaw_deg: f32) -> [[f32; 4]; 3] {
    affine_from_map(|p| {
        let world = demosight_domain::gltf_to_world(p);
        let rotated = demosight_domain::rotate_world_z([world.x, world.y, world.z], yaw_deg);
        WorldPoint::new(
            rotated[0] + position.x,
            rotated[1] + position.y,
            rotated[2] + position.z,
        )
        .to_render()
    })
}

/// Affine map for already-render-space local meshes (fallback meshes and static parts).
pub fn actor_render_transform(position: WorldPoint, yaw_deg: f32) -> [[f32; 4]; 3] {
    affine_from_map(|p| {
        let world = WorldPoint::from_render(p);
        let rotated = demosight_domain::rotate_world_z([world.x, world.y, world.z], yaw_deg);
        WorldPoint::new(
            rotated[0] + position.x,
            rotated[1] + position.y,
            rotated[2] + position.z,
        )
        .to_render()
    })
}

/// Places a static model that `attachment` takes to the frame of the player holding it, both in
/// glTF metres like the palette of the player's bones; `player` takes that frame to render space.
pub fn attached_transform(player: [[f32; 4]; 3], attachment: [[f32; 4]; 3]) -> [[f32; 4]; 3] {
    let to_gltf = affine_from_map(demosight_domain::render_to_gltf);
    compose_affine(player, compose_affine(attachment, to_gltf))
}

/// Affine map from the glTF frame of first-person arms, which start at the eye, to render space.
pub fn first_person_transform(
    eye: WorldPoint,
    view: demosight_domain::ViewAngles,
) -> [[f32; 4]; 3] {
    let basis = view.basis();
    affine_from_map(|p| {
        // Ahead, left and up of the eye.
        let local = demosight_domain::gltf_to_world(p);
        let at = |axis: usize| {
            basis.forward[axis] * local.x - basis.right[axis] * local.y + basis.up[axis] * local.z
        };
        WorldPoint::new(eye.x + at(0), eye.y + at(1), eye.z + at(2)).to_render()
    })
}

/// Moves what `first_person_transform` places by `offset`, to the right, ahead and up, and swaps
/// the hands of a left-handed player.
pub fn hold_viewmodel(eye: [[f32; 4]; 3], offset: [f32; 3], is_left_handed: bool) -> [[f32; 4]; 3] {
    let side = if is_left_handed { -1.0 } else { 1.0 };
    let placed = affine_from_map(|p| {
        let local = demosight_domain::gltf_to_world(p);
        demosight_domain::world_to_gltf(WorldPoint::new(
            local.x + offset[1],
            (local.y - offset[0]) * side,
            local.z + offset[2],
        ))
    });
    compose_affine(eye, placed)
}

/// Places something that lies or flies as the game says, by its pitch, yaw and roll.
pub fn loose_transform(position: WorldPoint, angles: [f32; 3]) -> [[f32; 4]; 3] {
    affine_from_map(|p| {
        let model = WorldPoint::from_render(p);
        let [x, y, z] = demosight_domain::rotate_by_angles([model.x, model.y, model.z], angles);
        position.offset(x, y, z).to_render()
    })
}

/// Places a dropped gun on the ground, lying on its side.
pub fn dropped_weapon_transform(position: WorldPoint, yaw_deg: f32) -> [[f32; 4]; 3] {
    /// About half the thickness of a gun, so that it does not sink into the floor.
    const LIFT: f32 = 1.5;
    let on_side = affine_from_map(|p| {
        let model = WorldPoint::from_render(p);
        WorldPoint::new(model.x, -model.z, model.y + LIFT).to_render()
    });
    compose_affine(actor_render_transform(position, yaw_deg), on_side)
}

/// Pack one skinned actor slot: all 94 composed bone matrices followed by its tint.
/// Returns the number of meaningful payload bytes (4512 matrix bytes + 16 tint bytes).
pub fn pack_skin_slot(
    slot: &mut [u8],
    palette: &[[[f32; 4]; 3]],
    position: WorldPoint,
    yaw_deg: f32,
    tint: [f32; 4],
) -> usize {
    pack_palette_slot(slot, palette, gltf_actor_transform(position, yaw_deg), tint)
}

/// Pack a skinned model whose frame `actor` takes to render space.
pub fn pack_palette_slot(
    slot: &mut [u8],
    palette: &[[[f32; 4]; 3]],
    actor: [[f32; 4]; 3],
    tint: [f32; 4],
) -> usize {
    assert!(slot.len() >= ACTOR_SLOT_PAYLOAD_BYTES);
    slot.fill(0);
    for (i, matrix) in palette.iter().take(MAX_BONES).enumerate() {
        let composed = GpuBoneMatrix {
            rows: compose_affine(actor, *matrix),
        };
        let at = i * 48;
        slot[at..at + 48].copy_from_slice(bytemuck::bytes_of(&composed));
    }
    let tint_value = ActorTint { color: tint };
    let tint_bytes = bytemuck::bytes_of(&tint_value);
    slot[ACTOR_TINT_OFFSET..ACTOR_TINT_OFFSET + ACTOR_TINT_BYTES].copy_from_slice(tint_bytes);
    ACTOR_SLOT_PAYLOAD_BYTES
}

/// Pack a static/fallback actor: matrix slot 0 is the actor transform, the rest stay zero.
pub fn pack_static_actor_slot(
    slot: &mut [u8],
    position: WorldPoint,
    yaw_deg: f32,
    tint: [f32; 4],
) -> usize {
    pack_transform_slot(slot, actor_render_transform(position, yaw_deg), tint)
}

/// Pack a static model that `transform` takes from its own frame to render space.
pub fn pack_transform_slot(slot: &mut [u8], transform: [[f32; 4]; 3], tint: [f32; 4]) -> usize {
    assert!(slot.len() >= ACTOR_SLOT_PAYLOAD_BYTES);
    let transform = GpuBoneMatrix { rows: transform };
    slot[..48].copy_from_slice(bytemuck::bytes_of(&transform));
    let tint_value = ActorTint { color: tint };
    let tint_bytes = bytemuck::bytes_of(&tint_value);
    slot[ACTOR_TINT_OFFSET..ACTOR_TINT_OFFSET + ACTOR_TINT_BYTES].copy_from_slice(tint_bytes);
    ACTOR_SLOT_PAYLOAD_BYTES
}

/// CPU reference used only by parity tests. The production renderer never calls this path.
#[cfg(test)]
pub fn cpu_reference_point(
    palette: &[[[f32; 4]; 3]],
    position: WorldPoint,
    yaw_deg: f32,
    p: [f32; 3],
) -> [f32; 3] {
    let m = palette[0];
    let q = [
        m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2] + m[0][3],
        m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2] + m[1][3],
        m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2] + m[2][3],
    ];
    let world = demosight_domain::gltf_to_world(q);
    let rotated = demosight_domain::rotate_world_z([world.x, world.y, world.z], yaw_deg);
    WorldPoint::new(
        rotated[0] + position.x,
        rotated[1] + position.y,
        rotated[2] + position.z,
    )
    .to_render()
}

/// Follows `lighting::LIGHTING`, as does `STATIC_ACTOR_SHADER`.
pub const SKINNED_SHADER: &str = r#"
struct BoneMatrix { rows: array<vec4<f32>, 3> };
@group(2) @binding(0) var<storage, read> bones: array<BoneMatrix>;
@group(2) @binding(1) var<storage, read> actor_tints: array<vec4<f32>>;
struct VsIn {
  @location(0) pos: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) uv: vec2<f32>,
  @location(3) color: vec4<f32>,
  @location(4) joints: vec4<u32>,
  @location(5) weights: vec4<f32>,
};
struct VsOut { @builtin(position) clip: vec4<f32>, @location(0) world: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>, @location(3) color: vec4<f32> };
fn mul_bone(m: BoneMatrix, v: vec4<f32>) -> vec4<f32> {
  return vec4<f32>(dot(m.rows[0], v), dot(m.rows[1], v), dot(m.rows[2], v), v.w);
}
@vertex fn vs_main(in: VsIn) -> VsOut {
  var out: VsOut;
  let m0 = bones[in.joints.x];
  let m1 = bones[in.joints.y];
  let m2 = bones[in.joints.z];
  let m3 = bones[in.joints.w];
  let p = vec4<f32>(in.pos, 1.0);
  let sp = mul_bone(m0, p) * in.weights.x + mul_bone(m1, p) * in.weights.y + mul_bone(m2, p) * in.weights.z + mul_bone(m3, p) * in.weights.w;
  let n = vec4<f32>(in.normal, 0.0);
  let raw_sn = mul_bone(m0, n).xyz * in.weights.x + mul_bone(m1, n).xyz * in.weights.y + mul_bone(m2, n).xyz * in.weights.z + mul_bone(m3, n).xyz * in.weights.w;
  let sn_len = length(raw_sn);
  let sn = select(vec3<f32>(0.0, 1.0, 0.0), raw_sn / sn_len, sn_len > 1e-6);
  out.world = sp.xyz;
  out.normal = sn;
  out.clip = cam.view_proj * vec4<f32>(sp.xyz, 1.0);
  out.uv = in.uv;
  out.color = in.color * actor_tints[0];
  return out;
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let albedo = textureSample(albedo_tex, albedo_sampler, in.uv).rgb * in.color.rgb;
  return vec4<f32>(lit(in.world, in.normal, in.uv, albedo), in.color.a);
}
struct OutlineOut { @builtin(position) clip: vec4<f32>, @location(0) @interpolate(flat) color: vec4<f32> };
// One colour for a whole player: instance 0 is a terrorist, 1 a counter-terrorist.
@vertex fn vs_outline(in: VsIn, @builtin(instance_index) team: u32) -> OutlineOut {
  var out: OutlineOut;
  let p = vec4<f32>(in.pos, 1.0);
  let sp = mul_bone(bones[in.joints.x], p) * in.weights.x + mul_bone(bones[in.joints.y], p) * in.weights.y + mul_bone(bones[in.joints.z], p) * in.weights.z + mul_bone(bones[in.joints.w], p) * in.weights.w;
  out.clip = cam.view_proj * vec4<f32>(sp.xyz, 1.0);
  out.color = select(vec4<f32>(0.78, 0.46, 0.09, 1.0), vec4<f32>(0.10, 0.32, 0.85, 1.0), team == 1u);
  return out;
}
@fragment fn fs_outline(in: OutlineOut) -> @location(0) vec4<f32> {
  return in.color;
}
"#;

pub const STATIC_ACTOR_SHADER: &str = r#"
struct BoneMatrix { rows: array<vec4<f32>, 3> };
@group(2) @binding(0) var<storage, read> actor_mats: array<BoneMatrix>;
@group(2) @binding(1) var<storage, read> actor_tints: array<vec4<f32>>;
struct VsIn { @location(0) pos: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>, @location(3) color: vec4<f32> };
struct VsOut { @builtin(position) clip: vec4<f32>, @location(0) world: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) uv: vec2<f32>, @location(3) color: vec4<f32> };
fn mul_bone(m: BoneMatrix, v: vec4<f32>) -> vec4<f32> {
  return vec4<f32>(dot(m.rows[0], v), dot(m.rows[1], v), dot(m.rows[2], v), v.w);
}
@vertex fn vs_main(in: VsIn) -> VsOut {
  var out: VsOut;
  let m = actor_mats[0];
  let sp = mul_bone(m, vec4<f32>(in.pos, 1.0));
  let sn = normalize(mul_bone(m, vec4<f32>(in.normal, 0.0)).xyz);
  out.world = sp.xyz;
  out.normal = sn;
  out.clip = cam.view_proj * vec4<f32>(sp.xyz, 1.0);
  out.uv = in.uv;
  out.color = in.color * actor_tints[0];
  return out;
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let albedo = textureSample(albedo_tex, albedo_sampler, in.uv).rgb * in.color.rgb;
  return vec4<f32>(lit(in.world, in.normal, in.uv, albedo), in.color.a);
}
"#;

pub fn skin_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("a4 skin palette bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: true,
                    min_binding_size: std::num::NonZeroU64::new(SKIN_MATRIX_BYTES as u64),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: true,
                    min_binding_size: std::num::NonZeroU64::new(ACTOR_TINT_BYTES as u64),
                },
                count: None,
            },
        ],
    })
}

pub fn skin_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    palette_buffer: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("a4 skin palette bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: palette_buffer,
                    offset: 0,
                    size: std::num::NonZeroU64::new(SKIN_MATRIX_BYTES as u64),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: palette_buffer,
                    // The per-slot tint offset is supplied through the second dynamic offset.
                    offset: 0,
                    size: std::num::NonZeroU64::new(ACTOR_TINT_BYTES as u64),
                }),
            },
        ],
    })
}

pub const SKINNED_VERTEX_ATTRIBUTES: &[wgpu::VertexAttribute] = &[
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 0,
        shader_location: 0,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 12,
        shader_location: 1,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x2,
        offset: 24,
        shader_location: 2,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 32,
        shader_location: 3,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Uint32x4,
        offset: 48,
        shader_location: 4,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 64,
        shader_location: 5,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn world_point(transform: [[f32; 4]; 3], model: WorldPoint) -> [f32; 3] {
        let p = model.to_render();
        let at = transform.map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3]);
        let world = WorldPoint::from_render(at);
        [world.x, world.y, world.z]
    }

    fn assert_near(a: [f32; 3], b: [f32; 3]) {
        assert!(
            a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-2),
            "{a:?} {b:?}"
        );
    }

    #[test]
    fn hands_are_moved_and_swapped_in_the_view() {
        let view = demosight_domain::ViewAngles::new(0.0, 0.0);
        let eye = WorldPoint::new(100.0, 0.0, 64.0);
        // Ahead, left and up of the eye.
        let gun = demosight_domain::world_to_gltf(WorldPoint::new(20.0, -5.0, -4.0));
        let at = |offset, is_left| {
            let placed = hold_viewmodel(first_person_transform(eye, view), offset, is_left);
            let row = |r: &[f32; 4]| r[0] * gun[0] + r[1] * gun[1] + r[2] * gun[2] + r[3];
            let point = WorldPoint::from_render([0, 1, 2].map(|axis| row(&placed[axis])));
            [point.x, point.y, point.z].map(|along| (along * 100.0).round() / 100.0)
        };
        assert_eq!(at([0.0; 3], false), [120.0, -5.0, 60.0]);
        assert_eq!(at([2.0, 1.0, -1.0], false), [121.0, -7.0, 59.0]);
        assert_eq!(at([2.0, 1.0, -1.0], true), [121.0, 7.0, 59.0]);
    }

    #[test]
    fn a_weapon_points_where_its_player_looks() {
        use demosight_assets::animation::Affine3;
        let shift = |v: [f32; 3]| {
            let metres = v.map(demosight_domain::hammer_units_to_meters);
            Affine3::from_trs(metres, [0.0, 0.0, 0.0, 1.0], 1.0)
        };
        let to_gltf = Affine3::from_trs([0.0; 3], [-0.5, -0.5, -0.5, 0.5], 1.0);
        let from_gltf = Affine3::from_trs([0.0; 3], [0.5, 0.5, 0.5, 0.5], 1.0);
        // The hand holds the weapon 15 ahead, 4 to the right and 60 up; the weapon is held at
        // the point (3, 0, 3) of its model.
        let hand = Affine3::compose(to_gltf, shift([15.0, -4.0, 60.0]));
        let grip = Affine3::compose(shift([-3.0, 0.0, -3.0]), from_gltf);
        let attachment = Affine3::compose(hand, grip).m;
        let muzzle = WorldPoint::new(26.0, 0.0, 3.0);

        let player = gltf_actor_transform(WorldPoint::new(100.0, 200.0, 0.0), 90.0);
        let held = attached_transform(player, attachment);
        assert_near(world_point(held, muzzle), [104.0, 238.0, 60.0]);

        let view = demosight_domain::ViewAngles::new(0.0, 180.0);
        let eye = first_person_transform(WorldPoint::new(0.0, 0.0, 64.0), view);
        let held = attached_transform(eye, attachment);
        assert_near(world_point(held, muzzle), [-38.0, 4.0, 124.0]);
    }

    #[test]
    fn a_dropped_weapon_lies_on_its_side() {
        let lying = dropped_weapon_transform(WorldPoint::new(10.0, 0.0, 5.0), 0.0);
        let magazine = WorldPoint::new(4.0, 0.0, -9.0);
        assert_near(world_point(lying, magazine), [14.0, 9.0, 6.5]);
        // As the game says that it lies: on its side, or with the muzzle up.
        let muzzle = WorldPoint::new(20.0, 0.0, 0.0);
        let on_side = loose_transform(WorldPoint::new(10.0, 0.0, 5.0), [0.0, 90.0, 90.0]);
        assert_near(world_point(on_side, muzzle), [10.0, 20.0, 5.0]);
        assert_near(world_point(on_side, magazine), [1.0, 4.0, 5.0]);
        let upright = loose_transform(WorldPoint::ZERO, [-90.0, 0.0, 0.0]);
        assert_near(world_point(upright, muzzle), [0.0, 0.0, 20.0]);
    }

    #[test]
    fn palette_stride_covers_matrices_tint_and_alignment() {
        let align = 256u64;
        let required = ACTOR_SLOT_PAYLOAD_BYTES as u64;
        let stride = required.div_ceil(align) * align;
        assert!(stride >= SKIN_MATRIX_BYTES as u64);
        assert_eq!(stride % align, 0);
        assert!(ACTOR_TINT_OFFSET + ACTOR_TINT_BYTES <= stride as usize);
        assert_eq!(SKIN_MATRIX_BYTES, 94 * 48);
    }

    #[test]
    fn composed_skin_matrix_matches_domain_coordinate_reference() {
        let palette = [[
            [0.0, 1.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 2.0],
            [1.0, 0.0, 0.0, 3.0],
        ]];
        let position = WorldPoint::new(100.0, -200.0, 50.0);
        let yaw = 37.0;
        let p = [0.5, -0.25, 1.25];
        let expected = cpu_reference_point(&palette, position, yaw, p);
        let actor = gltf_actor_transform(position, yaw);
        let composed = compose_affine(actor, palette[0]);
        let got = [
            composed[0][0] * p[0] + composed[0][1] * p[1] + composed[0][2] * p[2] + composed[0][3],
            composed[1][0] * p[0] + composed[1][1] * p[1] + composed[1][2] * p[2] + composed[1][3],
            composed[2][0] * p[0] + composed[2][1] * p[1] + composed[2][2] * p[2] + composed[2][3],
        ];
        for i in 0..3 {
            assert!(
                (got[i] - expected[i]).abs() < 0.05,
                "axis {i}: {got:?} vs {expected:?}"
            );
        }
    }

    #[test]
    fn dynamic_offsets_target_slot_matrices_and_tint() {
        let stride = 4864u64;
        assert_eq!(
            skin_dynamic_offsets(0, stride),
            [0, ACTOR_TINT_OFFSET as u32]
        );
        assert_eq!(
            skin_dynamic_offsets(3, stride),
            [
                (3 * stride) as u32,
                (3 * stride + ACTOR_TINT_OFFSET as u64) as u32
            ]
        );
        assert_eq!(ACTOR_TINT_OFFSET % 256, 0);
        assert!(
            skin_dynamic_offsets(3, stride)
                .iter()
                .all(|offset| offset % 256 == 0)
        );
    }

    #[test]
    fn packed_slot_has_94_matrices_and_tint_at_fixed_offset() {
        let mut slot = vec![0xAAu8; ACTOR_SLOT_PAYLOAD_BYTES];
        let palette = vec![
            [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0]
            ];
            94
        ];
        let n = pack_skin_slot(
            &mut slot,
            &palette,
            WorldPoint::ZERO,
            0.0,
            [0.2, 0.3, 0.4, 0.5],
        );
        assert_eq!(n, ACTOR_SLOT_PAYLOAD_BYTES);
        let tint: ActorTint =
            *bytemuck::from_bytes(&slot[ACTOR_TINT_OFFSET..ACTOR_TINT_OFFSET + 16]);
        assert_eq!(tint.color, [0.2, 0.3, 0.4, 0.5]);
        // Last palette matrix is identity glTF; the actor transform maps it into render space.
        let last: GpuBoneMatrix = *bytemuck::from_bytes(&slot[93 * 48..94 * 48]);
        assert!(last.rows.iter().flatten().all(|v| v.is_finite()));
        let first: GpuBoneMatrix = *bytemuck::from_bytes(&slot[0..48]);
        assert!(first.rows.iter().flatten().any(|v| *v != 0.0));
    }
}
