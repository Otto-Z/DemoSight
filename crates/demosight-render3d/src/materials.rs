//! Spatial map chunks, frustum culling and material batch helpers.

use crate::Vertex;
use demosight_assets::resource::{MapSceneSummary, SceneMesh};
use std::sync::OnceLock;

pub const CHUNK_SIZE: f32 = 1024.0;
/// Default per-buffer byte cap matching `wgpu::Limits::default().max_buffer_size` (256 MiB).
pub const DEFAULT_MAX_GEOMETRY_BUFFER_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Aabb {
    pub fn from_points(points: impl IntoIterator<Item = [f32; 3]>) -> Option<Self> {
        let mut iter = points.into_iter();
        let first = iter.next()?;
        let mut min = first;
        let mut max = first;
        for p in iter {
            for i in 0..3 {
                min[i] = min[i].min(p[i]);
                max[i] = max[i].max(p[i]);
            }
        }
        Some(Self { min, max })
    }

    pub fn center(&self) -> [f32; 3] {
        [
            (self.min[0] + self.max[0]) * 0.5,
            (self.min[1] + self.max[1]) * 0.5,
            (self.min[2] + self.max[2]) * 0.5,
        ]
    }

    pub fn half_extents(&self) -> [f32; 3] {
        [
            (self.max[0] - self.min[0]) * 0.5,
            (self.max[1] - self.min[1]) * 0.5,
            (self.max[2] - self.min[2]) * 0.5,
        ]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrustumPlane {
    pub normal: [f32; 3],
    pub d: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frustum {
    pub planes: [FrustumPlane; 6],
}

impl Frustum {
    /// Extract the six normalized clip planes from a column-major view-projection matrix.
    pub fn from_view_proj(vp: glam::Mat4) -> Self {
        let m = vp.to_cols_array_2d();
        // Row i of the column-major matrix.
        let row = |r: usize| [m[0][r], m[1][r], m[2][r], m[3][r]];
        let r0 = row(0);
        let r1 = row(1);
        let r2 = row(2);
        let r3 = row(3);
        let mut planes = [
            combine(r3, r0, 1.0),  // left:   w + x >= 0
            combine(r3, r0, -1.0), // right:  w - x >= 0
            combine(r3, r1, 1.0),  // bottom: w + y >= 0
            combine(r3, r1, -1.0), // top:    w - y >= 0
            FrustumPlane {
                normal: [r2[0], r2[1], r2[2]],
                d: r2[3],
            }, // near:   z >= 0 (wgpu [0, 1])
            combine(r3, r2, -1.0), // far:    w - z >= 0
        ];
        for plane in &mut planes {
            let len = (plane.normal[0] * plane.normal[0]
                + plane.normal[1] * plane.normal[1]
                + plane.normal[2] * plane.normal[2])
                .sqrt()
                .max(1e-8);
            plane.normal = [
                plane.normal[0] / len,
                plane.normal[1] / len,
                plane.normal[2] / len,
            ];
            plane.d /= len;
        }
        Self { planes }
    }

    /// Conservative positive-vertex test: only reject when the whole box lies outside one
    /// plane. Points exactly on the boundary are kept.
    pub fn intersects_aabb(&self, aabb: &Aabb) -> bool {
        let center = aabb.center();
        let half = aabb.half_extents();
        for plane in &self.planes {
            let n = plane.normal;
            let projected = n[0] * center[0] + n[1] * center[1] + n[2] * center[2] + plane.d;
            let radius = n[0].abs() * half[0] + n[1].abs() * half[1] + n[2].abs() * half[2];
            if projected + radius < 0.0 {
                return false;
            }
        }
        true
    }
}

fn combine(a: [f32; 4], b: [f32; 4], sign: f32) -> FrustumPlane {
    FrustumPlane {
        normal: [a[0] + sign * b[0], a[1] + sign * b[1], a[2] + sign * b[2]],
        d: a[3] + sign * b[3],
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MapChunk {
    pub cell: (i32, i32, i32),
    pub material_index: Option<usize>,
    /// Whether its vertices are among those of `SceneGeometry::over`.
    pub over: bool,
    pub aabb: Aabb,
    pub index_start: u32,
    pub index_count: u32,
    pub triangle_count: usize,
}

#[derive(Clone, Debug)]
pub struct SceneGeometry {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub chunks: Vec<MapChunk>,
    pub triangles: usize,
    /// `SceneMesh::over` of the vertices that have it, which come first.
    pub over: Vec<[f32; 4]>,
    /// Lightmap UVs aligned with `vertices`; `[-1.0, -1.0]` where a vertex has none.
    pub lightmap_uvs: Vec<[f32; 2]>,
}

fn cell_of(p: [f32; 3], size: f32) -> (i32, i32, i32) {
    (
        (p[0] / size).floor() as i32,
        (p[1] / size).floor() as i32,
        (p[2] / size).floor() as i32,
    )
}

/// Build a single shared vertex/index buffer for the world. Triangles are grouped into
/// 1024-unit spatial cells; each triangle belongs to exactly one cell (its centroid) and the
/// chunk AABB uses all three vertices, so no visible geometry is dropped by culling.
pub fn build_scene_geometry(scene_meshes: &[SceneMesh]) -> SceneGeometry {
    build_geometry(scene_meshes, CHUNK_SIZE)
}

/// Build one or more geometry pages so each page's vertex, index, `over`, and lightmap UV
/// buffers stay within `max_buffer_bytes`.
pub fn build_scene_geometry_pages(
    scene_meshes: &[SceneMesh],
    max_buffer_bytes: u64,
) -> Vec<SceneGeometry> {
    build_geometry_pages(scene_meshes, CHUNK_SIZE, max_buffer_bytes)
}

/// The same as [`build_scene_geometry_pages`] with cells of `chunk_size` units.
pub(crate) fn build_geometry_pages(
    scene_meshes: &[SceneMesh],
    chunk_size: f32,
    max_buffer_bytes: u64,
) -> Vec<SceneGeometry> {
    let max_verts = ((max_buffer_bytes as usize) / std::mem::size_of::<Vertex>())
        .min(u32::MAX as usize / 2)
        .max(3);
    let max_indices = ((max_buffer_bytes as usize) / std::mem::size_of::<u32>())
        .min(u32::MAX as usize)
        .max(3);
    // Keep `over` meshes first and same-material meshes adjacent so a page split breaks at most
    // one material batch and preserves each page's leading `over` prefix.
    let mut order: Vec<usize> = scene_meshes
        .iter()
        .enumerate()
        .filter(|(_, m)| !m.positions.is_empty() && m.indices.len() >= 3)
        .map(|(i, _)| i)
        .collect();
    order.sort_by_key(|&i| {
        (
            scene_meshes[i].over.is_empty(),
            scene_meshes[i].material_index,
        )
    });

    let mut pages = Vec::new();
    let mut page_meshes: Vec<&SceneMesh> = Vec::new();
    let mut page_verts = 0usize;
    let mut page_indices = 0usize;

    let flush = |pages: &mut Vec<SceneGeometry>,
                 page_meshes: &mut Vec<&SceneMesh>,
                 page_verts: &mut usize,
                 page_indices: &mut usize| {
        if page_meshes.is_empty() {
            return;
        }
        let geometry = build_geometry_refs(page_meshes, chunk_size);
        page_meshes.clear();
        *page_verts = 0;
        *page_indices = 0;
        if !geometry.vertices.is_empty() && !geometry.indices.is_empty() {
            pages.push(geometry);
        }
    };

    for idx in order {
        let mesh = &scene_meshes[idx];
        let valid_tri_count = mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|tri| {
                (tri[0] as usize) < mesh.positions.len()
                    && (tri[1] as usize) < mesh.positions.len()
                    && (tri[2] as usize) < mesh.positions.len()
            })
            .count();
        if valid_tri_count == 0 {
            continue;
        }
        let mesh_verts = mesh.positions.len();
        let mesh_indices = valid_tri_count * 3;
        if mesh_verts > max_verts || mesh_indices > max_indices {
            flush(
                &mut pages,
                &mut page_meshes,
                &mut page_verts,
                &mut page_indices,
            );
            for part in split_large_scene_mesh(mesh, max_verts, max_indices) {
                let geometry = build_geometry(&[part], chunk_size);
                if !geometry.vertices.is_empty() && !geometry.indices.is_empty() {
                    pages.push(geometry);
                }
            }
            continue;
        }
        if !page_meshes.is_empty()
            && (page_verts + mesh_verts > max_verts || page_indices + mesh_indices > max_indices)
        {
            flush(
                &mut pages,
                &mut page_meshes,
                &mut page_verts,
                &mut page_indices,
            );
        }
        page_verts += mesh_verts;
        page_indices += mesh_indices;
        page_meshes.push(mesh);
    }
    flush(
        &mut pages,
        &mut page_meshes,
        &mut page_verts,
        &mut page_indices,
    );
    pages
}

fn split_large_scene_mesh(
    mesh: &SceneMesh,
    max_verts: usize,
    max_indices: usize,
) -> Vec<SceneMesh> {
    let mut parts = Vec::new();
    let mut remap: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    let mut blend = Vec::new();
    let mut tints = Vec::new();
    let mut over = Vec::new();
    let mut lightmap_uvs = Vec::new();
    let mut indices = Vec::new();
    let has_normals = !mesh.normals.is_empty();
    let has_uvs = !mesh.uvs.is_empty();
    let has_blend = !mesh.blend.is_empty();
    let has_tints = !mesh.tints.is_empty();
    let has_over = !mesh.over.is_empty();
    let has_lm = !mesh.lightmap_uvs.is_empty();

    let finish = |parts: &mut Vec<SceneMesh>,
                  remap: &mut std::collections::HashMap<u32, u32>,
                  positions: &mut Vec<[f32; 3]>,
                  normals: &mut Vec<[f32; 3]>,
                  uvs: &mut Vec<[f32; 2]>,
                  blend: &mut Vec<f32>,
                  tints: &mut Vec<[f32; 4]>,
                  over: &mut Vec<[f32; 4]>,
                  lightmap_uvs: &mut Vec<[f32; 2]>,
                  indices: &mut Vec<u32>| {
        if indices.is_empty() {
            return;
        }
        parts.push(SceneMesh {
            name: mesh.name.clone(),
            material: mesh.material.clone(),
            material_index: mesh.material_index,
            positions: std::mem::take(positions),
            normals: std::mem::take(normals),
            uvs: std::mem::take(uvs),
            blend: std::mem::take(blend),
            tints: std::mem::take(tints),
            over: std::mem::take(over),
            lightmap_uvs: std::mem::take(lightmap_uvs),
            indices: std::mem::take(indices),
            transform: mesh.transform,
            color: mesh.color,
        });
        remap.clear();
    };

    for tri in mesh.indices.as_chunks::<3>().0 {
        if (tri[0] as usize) >= mesh.positions.len()
            || (tri[1] as usize) >= mesh.positions.len()
            || (tri[2] as usize) >= mesh.positions.len()
        {
            continue;
        }
        let mut new_verts = 0usize;
        for (slot, &orig) in tri.iter().enumerate() {
            if !remap.contains_key(&orig) && !tri[..slot].contains(&orig) {
                new_verts += 1;
            }
        }
        if !indices.is_empty()
            && (positions.len() + new_verts > max_verts || indices.len() + 3 > max_indices)
        {
            finish(
                &mut parts,
                &mut remap,
                &mut positions,
                &mut normals,
                &mut uvs,
                &mut blend,
                &mut tints,
                &mut over,
                &mut lightmap_uvs,
                &mut indices,
            );
        }
        for &orig in tri {
            let local = *remap.entry(orig).or_insert_with(|| {
                let i = orig as usize;
                let local = positions.len() as u32;
                positions.push(mesh.positions[i]);
                if has_normals {
                    normals.push(mesh.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]));
                }
                if has_uvs {
                    uvs.push(mesh.uvs.get(i).copied().unwrap_or([0.0, 0.0]));
                }
                if has_blend {
                    blend.push(mesh.blend.get(i).copied().unwrap_or(mesh.color[3]));
                }
                if has_tints {
                    tints.push(mesh.tints.get(i).copied().unwrap_or([1.0; 4]));
                }
                if has_over {
                    over.push(mesh.over.get(i).copied().unwrap_or([0.0; 4]));
                }
                if has_lm {
                    lightmap_uvs.push(mesh.lightmap_uvs.get(i).copied().unwrap_or([-1.0, -1.0]));
                }
                local
            });
            indices.push(local);
        }
    }
    finish(
        &mut parts,
        &mut remap,
        &mut positions,
        &mut normals,
        &mut uvs,
        &mut blend,
        &mut tints,
        &mut over,
        &mut lightmap_uvs,
        &mut indices,
    );
    parts
}

/// The same with cells of `chunk_size` units.
pub(crate) fn build_geometry(scene_meshes: &[SceneMesh], chunk_size: f32) -> SceneGeometry {
    let refs: Vec<&SceneMesh> = scene_meshes.iter().collect();
    build_geometry_refs(&refs, chunk_size)
}

pub(crate) fn build_geometry_refs(scene_meshes: &[&SceneMesh], chunk_size: f32) -> SceneGeometry {
    let mut vertices: Vec<Vertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut over: Vec<[f32; 4]> = Vec::new();
    let mut lightmap_uvs: Vec<[f32; 2]> = Vec::new();
    type BucketKey = ((i32, i32, i32), Option<usize>, bool);
    let mut buckets: std::collections::BTreeMap<BucketKey, Vec<[u32; 3]>> =
        std::collections::BTreeMap::new();

    let (first, rest): (Vec<&SceneMesh>, _) = scene_meshes
        .iter()
        .copied()
        .partition(|mesh| !mesh.over.is_empty());
    for m in first.into_iter().chain(rest) {
        if m.positions.is_empty() || m.indices.len() < 3 {
            continue;
        }
        if vertices.len() + m.positions.len() > u32::MAX as usize / 2 {
            continue;
        }
        let base = vertices.len() as u32;
        if !m.over.is_empty() {
            over.extend(m.over.iter().take(m.positions.len()));
            over.resize(vertices.len() + m.positions.len(), [0.0; 4]);
        }
        for i in 0..m.positions.len() {
            let p = m.positions[i];
            let n = m.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]);
            let uv = m.uvs.get(i).copied().unwrap_or([0.0, 0.0]);
            let mut color = m.color;
            // Opaque surfaces have no use for their alpha; the layered ones are painted by it.
            if let Some(painted) = m.blend.get(i) {
                color[3] = *painted;
            }
            if let Some(tint) = m.tints.get(i) {
                for (c, tint) in color.iter_mut().zip(tint) {
                    *c *= tint;
                }
            }
            let wp = crate::transform_point(&m.transform, p);
            let wn = crate::transform_dir(&m.transform, n);
            vertices.push(Vertex {
                position: demosight_domain::WorldPoint::new(wp[0], wp[1], wp[2]).to_render(),
                normal: demosight_domain::world_dir_to_render(wn),
                uv,
                color,
            });
            lightmap_uvs.push(m.lightmap_uvs.get(i).copied().unwrap_or([-1.0, -1.0]));
        }
        for tri in m.indices.as_chunks::<3>().0 {
            let (a, b, c) = (tri[0], tri[1], tri[2]);
            if a as usize >= m.positions.len()
                || b as usize >= m.positions.len()
                || c as usize >= m.positions.len()
            {
                continue;
            }
            let pa = vertices[(base + a) as usize].position;
            let pb = vertices[(base + b) as usize].position;
            let pc = vertices[(base + c) as usize].position;
            let centroid = [
                (pa[0] + pb[0] + pc[0]) / 3.0,
                (pa[1] + pb[1] + pc[1]) / 3.0,
                (pa[2] + pb[2] + pc[2]) / 3.0,
            ];
            let cell = cell_of(centroid, chunk_size);
            let bucket = (cell, m.material_index, !m.over.is_empty());
            buckets
                .entry(bucket)
                .or_default()
                .push([base + a, base + b, base + c]);
        }
    }

    let mut chunks = Vec::with_capacity(buckets.len());
    for ((cell, material_index, over), tris) in buckets {
        let index_start = indices.len() as u32;
        let mut points = Vec::with_capacity(tris.len() * 3);
        for tri in &tris {
            indices.extend_from_slice(tri);
            for &idx in tri {
                points.push(vertices[idx as usize].position);
            }
        }
        let Some(aabb) = Aabb::from_points(points) else {
            continue;
        };
        chunks.push(MapChunk {
            cell,
            material_index,
            over,
            aabb,
            index_start,
            index_count: (tris.len() * 3) as u32,
            triangle_count: tris.len(),
        });
    }
    let triangles = indices.len() / 3;
    SceneGeometry {
        vertices,
        indices,
        chunks,
        triangles,
        over,
        lightmap_uvs,
    }
}

/// Build a fallback list of chunks directly from a MapSceneSummary (useful for tests and
/// diagnostics without a GPU device).
pub fn scene_chunks(scene: &MapSceneSummary) -> Vec<MapChunk> {
    build_scene_geometry(&scene.static_meshes).chunks
}

const LINEAR_TO_SRGB_LEN: usize = 4096;

#[inline]
fn srgb_byte_to_linear_exact(value: u8) -> f32 {
    let c = f32::from(value) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_to_srgb_byte_exact(linear: f32) -> u8 {
    let linear = linear.clamp(0.0, 1.0);
    let c = if linear <= 0.0031308 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (c * 255.0).round().clamp(0.0, 255.0) as u8
}

#[inline]
fn srgb_to_linear_lut() -> &'static [f32; 256] {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| std::array::from_fn(|i| srgb_byte_to_linear_exact(i as u8)))
}

#[inline]
fn linear_to_srgb_lut() -> &'static [u8; LINEAR_TO_SRGB_LEN] {
    static LUT: OnceLock<[u8; LINEAR_TO_SRGB_LEN]> = OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            linear_to_srgb_byte_exact(i as f32 / (LINEAR_TO_SRGB_LEN - 1) as f32)
        })
    })
}

#[inline]
fn linear_to_srgb_fast(linear: f32, lut: &[u8; LINEAR_TO_SRGB_LEN]) -> u8 {
    // Handle the linear toe directly so dark shadows stay exact down to sub-texel values.
    if linear <= 0.0031308 {
        (linear.max(0.0) * (12.92 * 255.0)).round() as u8
    } else {
        let idx = (linear.clamp(0.0, 1.0) * (LINEAR_TO_SRGB_LEN - 1) as f32 + 0.5) as usize;
        lut[idx.min(LINEAR_TO_SRGB_LEN - 1)]
    }
}

fn downsample_level_srgb(w: u32, h: u32, src: &[u8], nw: u32, nh: u32, dst: &mut [u8]) {
    let to_linear = srgb_to_linear_lut();
    let to_srgb = linear_to_srgb_lut();
    let stride = (w as usize) * 4;
    let dst_stride = (nw as usize) * 4;
    let full_w = (w / 2) as usize;
    let full_h = (h / 2) as usize;

    for y in 0..full_h {
        let r0 = &src[(y * 2) * stride..(y * 2 + 1) * stride];
        let r1 = &src[(y * 2 + 1) * stride..(y * 2 + 2) * stride];
        let out_row = &mut dst[y * dst_stride..(y + 1) * dst_stride];

        for x in 0..full_w {
            let si = x * 8;
            let di = x * 4;
            let p00 = &r0[si..si + 4];
            let p01 = &r0[si + 4..si + 8];
            let p10 = &r1[si..si + 4];
            let p11 = &r1[si + 4..si + 8];
            for c in 0..3 {
                let sum = to_linear[p00[c] as usize]
                    + to_linear[p01[c] as usize]
                    + to_linear[p10[c] as usize]
                    + to_linear[p11[c] as usize];
                out_row[di + c] = linear_to_srgb_fast(sum * 0.25, to_srgb);
            }
            let alpha =
                u32::from(p00[3]) + u32::from(p01[3]) + u32::from(p10[3]) + u32::from(p11[3]);
            out_row[di + 3] = (alpha >> 2) as u8;
        }

        if full_w < nw as usize {
            let sx0 = (full_w as u32) * 2;
            let sx1 = (sx0 + 1).min(w - 1) as usize;
            let sx0 = sx0 as usize;
            let i0 = sx0 * 4;
            let i1 = sx1 * 4;
            let di = full_w * 4;
            for c in 0..3 {
                let sum = to_linear[r0[i0 + c] as usize]
                    + to_linear[r0[i1 + c] as usize]
                    + to_linear[r1[i0 + c] as usize]
                    + to_linear[r1[i1 + c] as usize];
                out_row[di + c] = linear_to_srgb_fast(sum * 0.25, to_srgb);
            }
            let alpha = u32::from(r0[i0 + 3])
                + u32::from(r0[i1 + 3])
                + u32::from(r1[i0 + 3])
                + u32::from(r1[i1 + 3]);
            out_row[di + 3] = (alpha >> 2) as u8;
        }
    }

    if full_h < nh as usize {
        let sy0 = (full_h as u32) * 2;
        let sy1 = (sy0 + 1).min(h - 1);
        let r0 = &src[(sy0 as usize) * stride..(sy0 as usize + 1) * stride];
        let r1 = &src[(sy1 as usize) * stride..(sy1 as usize + 1) * stride];
        let out_row = &mut dst[full_h * dst_stride..(full_h + 1) * dst_stride];
        for x in 0..nw {
            let sx0 = (x * 2).min(w - 1) as usize;
            let sx1 = (x * 2 + 1).min(w - 1) as usize;
            let i0 = sx0 * 4;
            let i1 = sx1 * 4;
            let di = (x as usize) * 4;
            for c in 0..3 {
                let sum = to_linear[r0[i0 + c] as usize]
                    + to_linear[r0[i1 + c] as usize]
                    + to_linear[r1[i0 + c] as usize]
                    + to_linear[r1[i1 + c] as usize];
                out_row[di + c] = linear_to_srgb_fast(sum * 0.25, to_srgb);
            }
            let alpha = u32::from(r0[i0 + 3])
                + u32::from(r0[i1 + 3])
                + u32::from(r1[i0 + 3])
                + u32::from(r1[i1 + 3]);
            out_row[di + 3] = (alpha >> 2) as u8;
        }
    }
}

fn downsample_level_linear(w: u32, h: u32, src: &[u8], nw: u32, nh: u32, dst: &mut [u8]) {
    let stride = (w as usize) * 4;
    let dst_stride = (nw as usize) * 4;
    let full_w = (w / 2) as usize;
    let full_h = (h / 2) as usize;

    for y in 0..full_h {
        let r0 = &src[(y * 2) * stride..(y * 2 + 1) * stride];
        let r1 = &src[(y * 2 + 1) * stride..(y * 2 + 2) * stride];
        let out_row = &mut dst[y * dst_stride..(y + 1) * dst_stride];

        for x in 0..full_w {
            let si = x * 8;
            let di = x * 4;
            let p00 = &r0[si..si + 4];
            let p01 = &r0[si + 4..si + 8];
            let p10 = &r1[si..si + 4];
            let p11 = &r1[si + 4..si + 8];
            for c in 0..4 {
                let sum =
                    u32::from(p00[c]) + u32::from(p01[c]) + u32::from(p10[c]) + u32::from(p11[c]);
                out_row[di + c] = (sum >> 2) as u8;
            }
        }

        if full_w < nw as usize {
            let sx0 = (full_w as u32) * 2;
            let sx1 = (sx0 + 1).min(w - 1) as usize;
            let sx0 = sx0 as usize;
            let i0 = sx0 * 4;
            let i1 = sx1 * 4;
            let di = full_w * 4;
            for c in 0..4 {
                let sum = u32::from(r0[i0 + c])
                    + u32::from(r0[i1 + c])
                    + u32::from(r1[i0 + c])
                    + u32::from(r1[i1 + c]);
                out_row[di + c] = (sum >> 2) as u8;
            }
        }
    }

    if full_h < nh as usize {
        let sy0 = (full_h as u32) * 2;
        let sy1 = (sy0 + 1).min(h - 1);
        let r0 = &src[(sy0 as usize) * stride..(sy0 as usize + 1) * stride];
        let r1 = &src[(sy1 as usize) * stride..(sy1 as usize + 1) * stride];
        let out_row = &mut dst[full_h * dst_stride..(full_h + 1) * dst_stride];
        for x in 0..nw {
            let sx0 = (x * 2).min(w - 1) as usize;
            let sx1 = (x * 2 + 1).min(w - 1) as usize;
            let i0 = sx0 * 4;
            let i1 = sx1 * 4;
            let di = (x as usize) * 4;
            for c in 0..4 {
                let sum = u32::from(r0[i0 + c])
                    + u32::from(r0[i1 + c])
                    + u32::from(r1[i0 + c])
                    + u32::from(r1[i1 + c]);
                out_row[di + c] = (sum >> 2) as u8;
            }
        }
    }
}

/// Generate a complete RGBA8 mip chain using a 2x2 box filter. Each level is
/// `(width, height, rgba)` with exact tightly-packed rows.
///
/// `srgb_colour` says the RGB channels hold sRGB-encoded colour. Averaging sRGB values directly
/// makes a mixed black-and-white patch too dark, so for colour the red, green and blue channels
/// are averaged in linear light and converted back; alpha is always averaged as it is. Normal,
/// roughness and mask textures are not colour and are averaged as they are.
pub fn generate_mip_chain(
    width: u32,
    height: u32,
    rgba: &[u8],
    srgb_colour: bool,
) -> Vec<(u32, u32, Vec<u8>)> {
    if width == 0 || height == 0 || rgba.len() != (width as usize) * (height as usize) * 4 {
        return Vec::new();
    }
    let levels = (u32::BITS - width.max(height).leading_zeros()) as usize;
    let mut out = Vec::with_capacity(levels);
    let mut w = width;
    let mut h = height;
    out.push((w, h, rgba.to_vec()));
    if srgb_colour {
        while w > 1 || h > 1 {
            let nw = (w / 2).max(1);
            let nh = (h / 2).max(1);
            let mut next = vec![0u8; (nw * nh * 4) as usize];
            downsample_level_srgb(w, h, &out[out.len() - 1].2, nw, nh, &mut next);
            w = nw;
            h = nh;
            out.push((w, h, next));
        }
    } else {
        while w > 1 || h > 1 {
            let nw = (w / 2).max(1);
            let nh = (h / 2).max(1);
            let mut next = vec![0u8; (nw * nh * 4) as usize];
            downsample_level_linear(w, h, &out[out.len() - 1].2, nw, nh, &mut next);
            w = nw;
            h = nh;
            out.push((w, h, next));
        }
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::Camera;
    use demosight_domain::WorldPoint;

    fn identity() -> [[f32; 4]; 4] {
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ]
    }

    fn tri_mesh(points: [[f32; 3]; 3]) -> SceneMesh {
        SceneMesh {
            name: "tri".into(),
            positions: points.to_vec(),
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0, 0.0]; 3],
            indices: vec![0, 1, 2],
            transform: identity(),
            color: [1.0; 4],
            ..SceneMesh::default()
        }
    }

    #[test]
    fn scene_builder_assigns_one_chunk_per_triangle_and_conservative_bounds() {
        // A triangle whose centroid is in cell (0,0,0), but which extends into (1,0,0).
        // World Z-up (x, y, z) -> render (x, z, -y), so y=0..100 maps to render z=-100..0
        // and the centroid z=-33.3 lies in cell (0,0,-1).
        let mesh = tri_mesh([[900.0, 0.0, 0.0], [1200.0, 0.0, 0.0], [1000.0, 100.0, 0.0]]);
        let geometry = build_scene_geometry(&[mesh]);
        assert_eq!(geometry.chunks.len(), 1);
        assert_eq!(geometry.chunks[0].triangle_count, 1);
        assert_eq!(geometry.chunks[0].cell, (1, 0, -1));
        assert!((geometry.chunks[0].aabb.max[0] - 1200.0).abs() < 1e-3);
        assert!((geometry.chunks[0].aabb.min[2] + 100.0).abs() < 1e-3);
        assert_eq!(geometry.indices.len(), 3);
    }

    #[test]
    fn frustum_rejects_behind_and_accepts_in_front_and_boundary() {
        let mut camera = Camera {
            mode: crate::CameraMode::Free,
            ..Default::default()
        };
        camera.free.position = WorldPoint::new(0.0, 0.0, 0.0);
        camera.free.yaw_deg = 0.0;
        camera.free.pitch_deg = 0.0;
        let vp = camera.view_proj(16.0 / 9.0);
        let frustum = Frustum::from_view_proj(vp);

        let in_front = Aabb {
            min: [400.0, -20.0, -20.0],
            max: [420.0, 20.0, 20.0],
        };
        assert!(frustum.intersects_aabb(&in_front));
        let behind = Aabb {
            min: [-420.0, -20.0, -20.0],
            max: [-400.0, 20.0, 20.0],
        };
        assert!(!frustum.intersects_aabb(&behind));
        let far_right = Aabb {
            min: [400.0, 5000.0, -20.0],
            max: [420.0, 5100.0, 20.0],
        };
        assert!(!frustum.intersects_aabb(&far_right));
    }

    #[test]
    fn boundary_touching_frustum_is_not_culled() {
        let mut camera = Camera {
            mode: crate::CameraMode::Free,
            ..Default::default()
        };
        camera.free.position = WorldPoint::new(0.0, 0.0, 0.0);
        camera.free.yaw_deg = 0.0;
        camera.free.pitch_deg = 0.0;
        let frustum = Frustum::from_view_proj(camera.view_proj(16.0 / 9.0));
        // Tiny box centered at the camera eye: straddles near plane and must be kept.
        let at_eye = Aabb {
            min: [-1.0, -1.0, -1.0],
            max: [1.0, 1.0, 1.0],
        };
        assert!(frustum.intersects_aabb(&at_eye));
        // Box entirely in front of near plane (distance 1.0) must be rejected; just past it kept.
        let before_near = Aabb {
            min: [0.1, -0.5, -0.5],
            max: [0.9, 0.5, 0.5],
        };
        assert!(!frustum.intersects_aabb(&before_near));
        let past_near = Aabb {
            min: [1.1, -0.5, -0.5],
            max: [2.0, 0.5, 0.5],
        };
        assert!(frustum.intersects_aabb(&past_near));
    }

    #[test]
    fn scene_geometry_pages_split_multiple_meshes_within_byte_cap() {
        let mut meshes = Vec::new();
        for i in 0..10 {
            let x = i as f32 * 100.0;
            let mut m = tri_mesh([[x, 0.0, 0.0], [x + 10.0, 0.0, 0.0], [x, 10.0, 0.0]]);
            m.material_index = Some(i % 2);
            if i < 3 {
                m.over = vec![[0.2, 0.3, 0.4, 1.0]; 3];
            }
            m.lightmap_uvs = vec![[0.1, 0.2]; 3];
            meshes.push(m);
        }
        // Small cap: 1024 bytes fits 21 vertices (48 B each).
        let cap = 1024u64;
        let pages = build_scene_geometry_pages(&meshes, cap);
        assert!(pages.len() > 1);
        let single = build_scene_geometry(&meshes);
        let mut total_tris = 0usize;
        let mut total_over_verts = 0usize;
        for page in &pages {
            assert!((page.vertices.len() * std::mem::size_of::<Vertex>()) as u64 <= cap);
            assert!((page.indices.len() * std::mem::size_of::<u32>()) as u64 <= cap);
            assert!((page.over.len() * std::mem::size_of::<[f32; 4]>()) as u64 <= cap);
            assert!((page.lightmap_uvs.len() * std::mem::size_of::<[f32; 2]>()) as u64 <= cap);
            total_tris += page.triangles;
            total_over_verts += page.over.len();
        }
        assert_eq!(total_tris, single.triangles);
        assert_eq!(total_over_verts, single.over.len());

        let one = build_scene_geometry_pages(&meshes, DEFAULT_MAX_GEOMETRY_BUFFER_BYTES);
        assert_eq!(one.len(), 1);
    }

    #[test]
    fn single_oversized_mesh_is_split_by_triangle_without_losing_data() {
        let mut positions = Vec::new();
        let mut normals = Vec::new();
        let mut uvs = Vec::new();
        let mut over = Vec::new();
        let mut lightmap_uvs = Vec::new();
        let mut indices = Vec::new();
        for t in 0..12u32 {
            let x = t as f32 * 20.0;
            let base = positions.len() as u32;
            positions.extend_from_slice(
                [[x, 0.0, 0.0], [x + 10.0, 0.0, 0.0], [x, 10.0, 0.0]].as_slice(),
            );
            normals.extend_from_slice([[0.0, 0.0, 1.0]; 3].as_slice());
            uvs.extend_from_slice([[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]].as_slice());
            over.extend_from_slice([[t as f32, 0.0, 0.0, 1.0]; 3].as_slice());
            lightmap_uvs.extend_from_slice([[0.25, 0.75]; 3].as_slice());
            indices.extend_from_slice([base, base + 1, base + 2].as_slice());
        }
        let mesh = SceneMesh {
            name: "big".into(),
            positions,
            normals,
            uvs,
            over,
            lightmap_uvs,
            indices,
            transform: identity(),
            color: [1.0; 4],
            ..SceneMesh::default()
        };
        let cap = 600u64; // fits 12 vertices = 4 triangles per page
        let pages = build_scene_geometry_pages(&[mesh], cap);
        assert_eq!(pages.len(), 3);
        let mut total_tris = 0usize;
        for page in &pages {
            assert!((page.vertices.len() * std::mem::size_of::<Vertex>()) as u64 <= cap);
            assert_eq!(page.over.len(), page.vertices.len());
            assert_eq!(page.lightmap_uvs.len(), page.vertices.len());
            assert!(page.lightmap_uvs.iter().all(|uv| *uv == [0.25, 0.75]));
            total_tris += page.triangles;
        }
        assert_eq!(total_tris, 12);
    }
    #[test]
    fn black_and_white_colour_averages_to_about_188_not_127() {
        // A 2x2 colour texture: two black pixels and two white pixels. In linear light the mean is
        // 0.5, which sRGB encodes as about 188. Averaging the stored values would give 127.
        let rgba = [
            0u8, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255,
        ];
        let chain = generate_mip_chain(2, 2, &rgba, true);
        assert_eq!(chain.len(), 2);
        let (w, h, level) = &chain[1];
        assert_eq!((*w, *h), (1, 1));
        let value = level[0];
        assert!(
            (187..=189).contains(&value),
            "colour average was {value}, expected about 188"
        );
        assert_eq!(level[1], value);
        assert_eq!(level[2], value);
        assert_eq!(level[3], 255, "alpha is averaged directly");
        // The same content as a normal map is not colour: it stays a plain average, 127.
        let normal = generate_mip_chain(2, 2, &rgba, false);
        assert_eq!(normal[1].2, vec![127, 127, 127, 255]);
    }

    #[test]
    fn a_patch_of_one_colour_keeps_that_colour_when_it_is_made_smaller() {
        for colour in [
            [200u8, 100, 50, 255],
            [0, 0, 0, 255],
            [255, 255, 255, 255],
            [17, 17, 17, 255],
        ] {
            let rgba: Vec<u8> = colour.iter().copied().cycle().take(4 * 4 * 4).collect();
            for srgb in [true, false] {
                let chain = generate_mip_chain(4, 4, &rgba, srgb);
                for (w, h, level) in chain.iter().skip(1) {
                    // Encoding the exact linear value of a stored byte may round to that same
                    // byte or its neighbour, never further.
                    for pixel in level.as_chunks::<4>().0 {
                        for c in 0..3 {
                            assert!(
                                pixel[c].abs_diff(colour[c]) <= 1,
                                "{w}x{h} channel {c} was {} not {}",
                                pixel[c],
                                colour[c]
                            );
                        }
                        assert_eq!(pixel[3], colour[3], "{w}x{h} alpha");
                    }
                }
            }
        }
    }

    #[test]
    fn alpha_is_averaged_as_it_is_and_never_converted() {
        let rgba = [
            255u8, 0, 0, 0, 255, 0, 0, 255, 0, 255, 0, 128, 0, 255, 0, 128,
        ];
        let chain = generate_mip_chain(2, 2, &rgba, true);
        let alpha = chain[1].2[3];
        assert!((127..=128).contains(&alpha), "alpha {alpha}");
        let opaque = generate_mip_chain(2, 2, &[10u8; 16], true);
        assert_eq!(
            opaque[1].2[3], 10,
            "even a transparent-looking alpha is just averaged"
        );
    }

    #[test]
    fn a_half_black_half_grey_colour_pair_matches_linear_light() {
        // Linear 0.0 and linear 0.214 (sRGB 127) average to linear 0.107, sRGB about 91.
        let rgba = [
            0u8, 0, 0, 255, 127, 127, 127, 255, 0, 0, 0, 255, 127, 127, 127, 255,
        ];
        let chain = generate_mip_chain(2, 2, &rgba, true);
        let value = chain[1].2[0];
        assert!((90..=92).contains(&value), "was {value}");
        assert!(value > 63, "plain averaging would give 63");
    }

    #[test]
    fn srgb_lut_round_trips_every_byte_with_zero_error() {
        let to_linear = srgb_to_linear_lut();
        let to_srgb = linear_to_srgb_lut();
        for b in 0u8..=255 {
            let lin = to_linear[b as usize];
            let exact = srgb_byte_to_linear_exact(b);
            assert_eq!(lin.to_bits(), exact.to_bits(), "byte {b} linear mismatch");
            let rt = linear_to_srgb_fast(lin, to_srgb);
            assert_eq!(rt, b, "byte {b} round-trip gave {rt} (lin={lin})");
        }
    }

    #[test]
    fn srgb_lut_matches_exact_powf_within_one_lsb_on_2x2_grid() {
        let to_linear = srgb_to_linear_lut();
        let to_srgb = linear_to_srgb_lut();
        let mut max_diff = 0u8;
        let mut diff_1 = 0usize;
        let mut total = 0usize;
        // Every pair (a, b) across 0..=255 (diagonal + checkerboard 2x2 averages).
        for a in 0u8..=255 {
            for b in 0u8..=255 {
                let avg = (srgb_byte_to_linear_exact(a) + srgb_byte_to_linear_exact(b)) * 0.5;
                let exact = linear_to_srgb_byte_exact(avg);
                let fast = linear_to_srgb_fast(
                    (to_linear[a as usize]
                        + to_linear[b as usize]
                        + to_linear[a as usize]
                        + to_linear[b as usize])
                        * 0.25,
                    to_srgb,
                );
                let diff = exact.abs_diff(fast);
                if diff > 0 {
                    diff_1 += 1;
                }
                max_diff = max_diff.max(diff);
                total += 1;
            }
        }
        // Exhaustive 4-way dark/toe region plus representative mid/high values.
        let sample = [
            0u8, 1, 2, 3, 5, 8, 10, 11, 12, 16, 32, 64, 96, 127, 128, 160, 192, 224, 254, 255,
        ];
        for &a in &sample {
            for &b in &sample {
                for &c in &sample {
                    for &d in &sample {
                        let avg = (srgb_byte_to_linear_exact(a)
                            + srgb_byte_to_linear_exact(b)
                            + srgb_byte_to_linear_exact(c)
                            + srgb_byte_to_linear_exact(d))
                            * 0.25;
                        let exact = linear_to_srgb_byte_exact(avg);
                        let fast = linear_to_srgb_fast(
                            (to_linear[a as usize]
                                + to_linear[b as usize]
                                + to_linear[c as usize]
                                + to_linear[d as usize])
                                * 0.25,
                            to_srgb,
                        );
                        let diff = exact.abs_diff(fast);
                        if diff > 0 {
                            diff_1 += 1;
                        }
                        max_diff = max_diff.max(diff);
                        total += 1;
                    }
                }
            }
        }
        println!(
            "SRGB_LUT_ACCURACY total={total} exact_0={total_0} diff_1={diff_1} max_diff={max_diff}",
            total_0 = total - diff_1
        );
        assert!(max_diff <= 1, "max LUT diff was {max_diff}");
    }

    #[test]
    fn non_colour_mip_chain_matches_reference_for_odd_and_1d_sizes() {
        for (w, h) in [(1u32, 1u32), (1, 5), (5, 1), (3, 5), (5, 3), (4, 4), (8, 4)] {
            let mut rgba = vec![0u8; (w * h * 4) as usize];
            for (i, byte) in rgba.iter_mut().enumerate() {
                *byte = (i.wrapping_mul(53).wrapping_add(17) & 255) as u8;
            }
            let got = generate_mip_chain(w, h, &rgba, false);
            // Reference implementation using original clamped 2x2 loop.
            let mut expected = vec![(w, h, rgba)];
            let (mut cw, mut ch) = (w, h);
            while cw > 1 || ch > 1 {
                let nw = (cw / 2).max(1);
                let nh = (ch / 2).max(1);
                let prev = &expected.last().unwrap().2;
                let mut next = vec![0u8; (nw * nh * 4) as usize];
                for y in 0..nh {
                    for x in 0..nw {
                        let mut sum = [0u32; 4];
                        for dy in 0..2u32 {
                            let sy = (y * 2 + dy).min(ch - 1);
                            for dx in 0..2u32 {
                                let sx = (x * 2 + dx).min(cw - 1);
                                let si = ((sy * cw + sx) * 4) as usize;
                                for c in 0..4 {
                                    sum[c] += u32::from(prev[si + c]);
                                }
                            }
                        }
                        let di = ((y * nw + x) * 4) as usize;
                        for c in 0..4 {
                            next[di + c] = (sum[c] / 4) as u8;
                        }
                    }
                }
                cw = nw;
                ch = nh;
                expected.push((cw, ch, next));
            }
            assert_eq!(got, expected, "mismatch for {w}x{h}");
        }
    }
}
