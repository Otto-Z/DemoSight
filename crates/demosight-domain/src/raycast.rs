//! Pure, deterministic Hammer-space ray intersection core shared by renderer and analysis.
//!
//! No coordinate conversion is performed here. Callers pass Hammer world units (Z-up).
//! Queries reuse caller-owned [`RaycastScratch`] and never allocate per ray.

use crate::WorldPoint;
use serde::{Deserialize, Serialize};

pub const BVH_LEAF_SIZE: usize = 16;
pub const RAY_EPS: f32 = 1e-4;
const PARALLEL_EPS: f32 = 1e-7;
const BARY_EPS: f32 = 1e-5;
const SLAB_EPS: f32 = 1e-6;
const STACK_CAPACITY: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Aabb {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Aabb {
    pub fn empty() -> Self {
        Self {
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
        }
    }

    pub fn is_valid(&self) -> bool {
        (0..3).all(|i| {
            self.min[i].is_finite() && self.max[i].is_finite() && self.min[i] <= self.max[i]
        })
    }

    pub fn union_point(&mut self, p: [f32; 3]) {
        for i in 0..3 {
            self.min[i] = self.min[i].min(p[i]);
            self.max[i] = self.max[i].max(p[i]);
        }
    }

    pub fn union(&mut self, other: &Self) {
        for i in 0..3 {
            self.min[i] = self.min[i].min(other.min[i]);
            self.max[i] = self.max[i].max(other.max[i]);
        }
    }

    pub fn center(&self) -> [f32; 3] {
        [
            (self.min[0] + self.max[0]) * 0.5,
            (self.min[1] + self.max[1]) * 0.5,
            (self.min[2] + self.max[2]) * 0.5,
        ]
    }

    pub fn surface_area(&self) -> f32 {
        if !self.is_valid() {
            return 0.0;
        }
        let dx = (self.max[0] - self.min[0]).max(0.0);
        let dy = (self.max[1] - self.min[1]).max(0.0);
        let dz = (self.max[2] - self.min[2]).max(0.0);
        2.0 * (dx * dy + dy * dz + dz * dx)
    }

    pub fn extents(&self) -> [f32; 3] {
        [
            (self.max[0] - self.min[0]).max(0.0),
            (self.max[1] - self.min[1]).max(0.0),
            (self.max[2] - self.min[2]).max(0.0),
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ray {
    pub origin: [f32; 3],
    pub dir: [f32; 3],
    pub max_distance: f32,
}

impl Ray {
    pub fn new(origin: [f32; 3], dir: [f32; 3], max_distance: f32) -> Self {
        Self {
            origin,
            dir,
            max_distance,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.origin.iter().all(|v| v.is_finite())
            && self.dir.iter().all(|v| v.is_finite())
            && self.max_distance.is_finite()
            && self.max_distance > 0.0
            && self.dir.iter().any(|v| v.abs() > 0.0)
    }

    pub fn point_at(&self, t: f32) -> [f32; 3] {
        [
            self.origin[0] + self.dir[0] * t,
            self.origin[1] + self.dir[1] * t,
            self.origin[2] + self.dir[2] * t,
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RayHit {
    pub distance: f32,
    pub point: [f32; 3],
    pub normal: [f32; 3],
    pub triangle_index: u32,
    pub attribute_index: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BvhNode {
    pub bounds: Aabb,
    pub left: u32,
    pub right: u32,
    pub start: u32,
    pub count: u32,
}

impl BvhNode {
    pub fn is_leaf(&self) -> bool {
        self.count > 0
    }
}

/// One input triangle. `solid=false` triangles are rejected at build time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Triangle {
    pub vertices: [[f32; 3]; 3],
    pub attribute_index: u32,
    pub solid: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct RaycastScratch {
    stack: [u32; STACK_CAPACITY],
    len: usize,
}

impl Default for RaycastScratch {
    fn default() -> Self {
        Self::new()
    }
}

impl RaycastScratch {
    pub fn new() -> Self {
        Self {
            stack: [0; STACK_CAPACITY],
            len: 0,
        }
    }

    fn push(&mut self, node: u32) {
        if self.len < STACK_CAPACITY {
            self.stack[self.len] = node;
            self.len += 1;
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Bvh {
    nodes: Vec<BvhNode>,
    triangle_order: Vec<u32>,
    triangles: Vec<[u32; 3]>,
    triangle_attributes: Vec<u32>,
    vertices: Vec<[f32; 3]>,
    pub rejected_triangles: usize,
}

impl Bvh {
    pub fn from_triangles(triangles: impl IntoIterator<Item = Triangle>) -> Self {
        let input: Vec<Triangle> = triangles.into_iter().collect();
        let mut bvh = Self::default();
        let mut filtered: Vec<Triangle> = Vec::with_capacity(input.len());
        let mut candidates: Vec<(u32, Aabb, [f32; 3])> = Vec::with_capacity(input.len());
        for tri in input {
            if !tri.solid {
                bvh.rejected_triangles += 1;
                continue;
            }
            let [a, b, c] = tri.vertices;
            let valid =
                [a, b, c].iter().all(|v| v.iter().all(|x| x.is_finite())) && !degenerate(a, b, c);
            if !valid {
                bvh.rejected_triangles += 1;
                continue;
            }
            let idx = filtered.len() as u32;
            filtered.push(tri);
            let mut bounds = Aabb::empty();
            bounds.union_point(a);
            bounds.union_point(b);
            bounds.union_point(c);
            let centroid = [
                (a[0] + b[0] + c[0]) / 3.0,
                (a[1] + b[1] + c[1]) / 3.0,
                (a[2] + b[2] + c[2]) / 3.0,
            ];
            candidates.push((idx, bounds, centroid));
        }
        if candidates.is_empty() {
            return bvh;
        }
        bvh.vertices = filtered.iter().flat_map(|tri| tri.vertices).collect();
        bvh.triangles = (0..filtered.len() as u32)
            .map(|i| [i * 3, i * 3 + 1, i * 3 + 2])
            .collect();
        bvh.triangle_attributes = filtered.iter().map(|tri| tri.attribute_index).collect();
        bvh.triangle_order = (0..candidates.len() as u32).collect();
        let _ = bvh.build_recursive(&mut candidates, 0);
        bvh
    }

    fn build_recursive(&mut self, candidates: &mut [(u32, Aabb, [f32; 3])], start: usize) -> u32 {
        let mut bounds = Aabb::empty();
        for c in candidates.iter() {
            bounds.union(&c.1);
        }
        let idx = self.nodes.len() as u32;
        if candidates.len() <= BVH_LEAF_SIZE {
            for (dst, c) in candidates.iter().enumerate() {
                self.triangle_order[start + dst] = c.0;
            }
            self.nodes.push(BvhNode {
                bounds,
                left: u32::MAX,
                right: u32::MAX,
                start: start as u32,
                count: candidates.len() as u32,
            });
            return idx;
        }
        let extents = bounds.extents();
        let axis = if extents[0] >= extents[1] && extents[0] >= extents[2] {
            0
        } else if extents[1] >= extents[2] {
            1
        } else {
            2
        };
        candidates.sort_by(|a, b| a.2[axis].total_cmp(&b.2[axis]).then_with(|| a.0.cmp(&b.0)));
        let mid = candidates.len() / 2;
        self.nodes.push(BvhNode {
            bounds,
            left: u32::MAX,
            right: u32::MAX,
            start: start as u32,
            count: 0,
        });
        let left = self.build_recursive(&mut candidates[..mid], start);
        let right = self.build_recursive(&mut candidates[mid..], start + mid);
        self.nodes[idx as usize].left = left;
        self.nodes[idx as usize].right = right;
        idx
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn triangle_count(&self) -> usize {
        self.triangle_order.len()
    }

    pub fn triangle_order(&self) -> &[u32] {
        &self.triangle_order
    }

    pub fn nodes(&self) -> &[BvhNode] {
        &self.nodes
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Deterministic geometry digest for cache keys and diagnostics.
    pub fn digest(&self) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"demosight-domain-raycast-v1");
        hasher.update(&(self.nodes.len() as u64).to_le_bytes());
        hasher.update(&(self.vertices.len() as u64).to_le_bytes());
        hasher.update(&(self.triangles.len() as u64).to_le_bytes());
        for node in &self.nodes {
            for v in node.bounds.min.iter().chain(node.bounds.max.iter()) {
                hasher.update(&v.to_bits().to_le_bytes());
            }
            hasher.update(&node.left.to_le_bytes());
            hasher.update(&node.right.to_le_bytes());
            hasher.update(&node.start.to_le_bytes());
            hasher.update(&node.count.to_le_bytes());
        }
        for tri in &self.triangles {
            for index in tri {
                hasher.update(&index.to_le_bytes());
            }
        }
        for attr in &self.triangle_attributes {
            hasher.update(&attr.to_le_bytes());
        }
        for v in &self.vertices {
            for x in v {
                hasher.update(&x.to_bits().to_le_bytes());
            }
        }
        for index in &self.triangle_order {
            hasher.update(&index.to_le_bytes());
        }
        *hasher.finalize().as_bytes()
    }

    /// Allocation-free nearest hit using caller-owned scratch storage.
    pub fn raycast_with_scratch(&self, ray: &Ray, scratch: &mut RaycastScratch) -> Option<RayHit> {
        if self.nodes.is_empty() || !ray.is_valid() {
            return None;
        }
        scratch.len = 0;
        scratch.push(0);
        let mut best: Option<RayHit> = None;
        while let Some(node_idx) = scratch.pop() {
            let Some(node) = self.nodes.get(node_idx as usize) else {
                continue;
            };
            let Some(t_min) = ray_aabb(ray, &node.bounds) else {
                continue;
            };
            if let Some(hit) = &best
                && t_min > hit.distance + SLAB_EPS
            {
                continue;
            }
            if node.is_leaf() {
                let start = node.start as usize;
                let end = (start + node.count as usize).min(self.triangle_order.len());
                for slot in start..end {
                    let tri_index = self.triangle_order[slot] as usize;
                    let Some(tri) = self.triangles.get(tri_index) else {
                        continue;
                    };
                    let Some((&a, &b, &c)) = self
                        .vertices
                        .get(tri[0] as usize)
                        .zip(self.vertices.get(tri[1] as usize))
                        .zip(self.vertices.get(tri[2] as usize))
                        .map(|((a, b), c)| (a, b, c))
                    else {
                        continue;
                    };
                    let Some(t) = ray_triangle(ray, a, b, c) else {
                        continue;
                    };
                    if t < 0.0 || t > ray.max_distance {
                        continue;
                    }
                    if best.as_ref().is_some_and(|h| t >= h.distance) {
                        continue;
                    }
                    let normal = normalize(cross(sub(b, a), sub(c, a)))
                        .map(|n| [-n[0], -n[1], -n[2]])
                        .unwrap_or([0.0, 0.0, 1.0]);
                    best = Some(RayHit {
                        distance: t,
                        point: ray.point_at(t),
                        normal,
                        triangle_index: tri_index as u32,
                        attribute_index: self
                            .triangle_attributes
                            .get(tri_index)
                            .copied()
                            .unwrap_or(0),
                    });
                }
            } else {
                let left = node.left;
                let right = node.right;
                let left_node = (left != u32::MAX)
                    .then(|| self.nodes.get(left as usize))
                    .flatten();
                let right_node = (right != u32::MAX)
                    .then(|| self.nodes.get(right as usize))
                    .flatten();
                match (left_node, right_node) {
                    (Some(l), Some(r)) => {
                        let tl = ray_aabb(ray, &l.bounds).unwrap_or(f32::INFINITY);
                        let tr = ray_aabb(ray, &r.bounds).unwrap_or(f32::INFINITY);
                        if tl <= tr {
                            scratch.push(right);
                            scratch.push(left);
                        } else {
                            scratch.push(left);
                            scratch.push(right);
                        }
                    }
                    (Some(_), None) => scratch.push(left),
                    (None, Some(_)) => scratch.push(right),
                    (None, None) => {}
                }
            }
        }
        best
    }
}

impl RaycastScratch {
    fn pop(&mut self) -> Option<u32> {
        if self.len == 0 {
            None
        } else {
            self.len -= 1;
            Some(self.stack[self.len])
        }
    }
}

/// Entry distance of a ray into a sphere, clamped to zero when the origin is inside.
pub fn ray_sphere_entry(ray: &Ray, center: [f32; 3], radius: f32) -> Option<f32> {
    if !ray.is_valid()
        || !center.iter().all(|v| v.is_finite())
        || !radius.is_finite()
        || radius <= 0.0
    {
        return None;
    }
    let oc = sub(ray.origin, center);
    let a = dot(ray.dir, ray.dir);
    let b = 2.0 * dot(oc, ray.dir);
    let c = dot(oc, oc) - radius * radius;
    let disc = b * b - 4.0 * a * c;
    if !disc.is_finite() || disc < 0.0 || a <= 0.0 {
        return None;
    }
    let sqrt_d = disc.sqrt();
    let t0 = (-b - sqrt_d) / (2.0 * a);
    let t1 = (-b + sqrt_d) / (2.0 * a);
    if t1 < 0.0 || t0 > ray.max_distance {
        return None;
    }
    Some(t0.max(0.0))
}

/// Smallest positive angular separation in degrees between two world points from `origin`.
pub fn point_angles_degrees(origin: WorldPoint, look: [f32; 3], target: WorldPoint) -> Option<f32> {
    let target_dir = sub(
        [target.x, target.y, target.z],
        [origin.x, origin.y, origin.z],
    );
    let a = normalize(look)?;
    let b = normalize(target_dir)?;
    let c = cross(a, b);
    Some(
        dot(c, c)
            .sqrt()
            .atan2(dot(a, b).clamp(-1.0, 1.0))
            .to_degrees(),
    )
}

pub fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn mul(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

pub fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn normalize(v: [f32; 3]) -> Option<[f32; 3]> {
    let len = dot(v, v).sqrt();
    if len.is_finite() && len > 1e-8 {
        Some([v[0] / len, v[1] / len, v[2] / len])
    } else {
        None
    }
}

fn degenerate(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> bool {
    let n = cross(sub(b, a), sub(c, a));
    let l2 = dot(n, n);
    !(l2.is_finite() && l2 > 1e-12)
}

fn ray_aabb(ray: &Ray, bounds: &Aabb) -> Option<f32> {
    let mut t_min = 0.0_f32;
    let mut t_max = ray.max_distance;
    for i in 0..3 {
        let d = ray.dir[i];
        let o = ray.origin[i];
        let lo = bounds.min[i];
        let hi = bounds.max[i];
        if d.abs() < PARALLEL_EPS {
            if o < lo - SLAB_EPS || o > hi + SLAB_EPS {
                return None;
            }
        } else {
            let inv = 1.0 / d;
            let mut t1 = (lo - o) * inv;
            let mut t2 = (hi - o) * inv;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            t_min = t_min.max(t1);
            t_max = t_max.min(t2);
            if t_min > t_max + SLAB_EPS {
                return None;
            }
        }
    }
    Some(t_min.max(0.0))
}

fn ray_triangle(ray: &Ray, a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> Option<f32> {
    let e1 = sub(b, a);
    let e2 = sub(c, a);
    let pvec = cross(ray.dir, e2);
    let det = dot(e1, pvec);
    if det.abs() < PARALLEL_EPS {
        return None;
    }
    let inv_det = 1.0 / det;
    let tvec = sub(ray.origin, a);
    let u = dot(tvec, pvec) * inv_det;
    if !(-BARY_EPS..=1.0 + BARY_EPS).contains(&u) {
        return None;
    }
    let qvec = cross(tvec, e1);
    let v = dot(ray.dir, qvec) * inv_det;
    if v < -BARY_EPS || u + v > 1.0 + BARY_EPS {
        return None;
    }
    let t = dot(e2, qvec) * inv_det;
    (t.is_finite() && t >= -BARY_EPS).then_some(t.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tri(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> Triangle {
        Triangle {
            vertices: [a, b, c],
            attribute_index: 0,
            solid: true,
        }
    }

    fn wall_at_y(y: f32) -> Bvh {
        Bvh::from_triangles([tri([0.0, y, 0.0], [20.0, y, 0.0], [0.0, y, 20.0])])
    }

    #[test]
    fn ray_hits_triangle_at_nearest_distance_and_normal() {
        let bvh = wall_at_y(10.0);
        let ray = Ray::new([1.0, 0.0, 1.0], [0.0, 2.0, 0.0], 100.0);
        let hit = bvh
            .raycast_with_scratch(&ray, &mut RaycastScratch::new())
            .expect("hit");
        assert!((hit.distance - 5.0).abs() < 1e-4, "hit={hit:?}");
        assert!((hit.point[1] - 10.0).abs() < 1e-4);
        assert!((hit.normal[1].abs() - 1.0).abs() < 1e-4);
    }

    #[test]
    fn nearest_of_two_walls_wins_not_first_leaf() {
        let bvh = Bvh::from_triangles([
            tri([0.0, 20.0, 0.0], [20.0, 20.0, 0.0], [0.0, 20.0, 20.0]),
            tri([0.0, 10.0, 0.0], [20.0, 10.0, 0.0], [0.0, 10.0, 20.0]),
        ]);
        let hit = bvh
            .raycast_with_scratch(
                &Ray::new([2.0, 0.0, 2.0], [0.0, 1.0, 0.0], 100.0),
                &mut RaycastScratch::new(),
            )
            .unwrap();
        assert!((hit.distance - 10.0).abs() < 1e-3, "hit={hit:?}");
    }

    #[test]
    fn max_distance_and_parallel_and_invalid_rays_are_rejected() {
        let bvh = wall_at_y(10.0);
        let mut s = RaycastScratch::new();
        assert!(
            bvh.raycast_with_scratch(&Ray::new([1.0, 0.0, 1.0], [0.0, 1.0, 0.0], 5.0), &mut s)
                .is_none()
        );
        assert!(
            bvh.raycast_with_scratch(&Ray::new([1.0, 0.0, 1.0], [1.0, 0.0, 0.0], 100.0), &mut s)
                .is_none()
        );
        assert!(
            bvh.raycast_with_scratch(&Ray::new([1.0, 0.0, 1.0], [0.0, 0.0, 0.0], 100.0), &mut s)
                .is_none()
        );
        assert!(
            bvh.raycast_with_scratch(
                &Ray::new([f32::NAN, 0.0, 0.0], [0.0, 1.0, 0.0], 100.0),
                &mut s
            )
            .is_none()
        );
        assert!(
            bvh.raycast_with_scratch(&Ray::new([1.0, 0.0, 1.0], [0.0, 1.0, 0.0], 0.0), &mut s)
                .is_none()
        );
    }

    #[test]
    fn coplanar_degenerate_and_empty_scenes_return_none() {
        let bvh = Bvh::from_triangles([
            tri([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]),
            tri([0.0, 5.0, 0.0], [0.0, 5.0, 10.0], [10.0, 5.0, 10.0]),
        ]);
        let mut s = RaycastScratch::new();
        assert!(
            bvh.raycast_with_scratch(&Ray::new([0.2, -1.0, 0.0], [0.0, 1.0, 0.0], 100.0), &mut s)
                .is_none()
        );
        let empty = Bvh::default();
        assert!(
            empty
                .raycast_with_scratch(&Ray::new([0.0; 3], [1.0, 0.0, 0.0], 10.0), &mut s)
                .is_none()
        );
    }

    #[test]
    fn nonsolid_and_degenerate_are_counted_and_not_hit() {
        let mut bad = tri([0.0, 10.0, 0.0], [20.0, 10.0, 0.0], [0.0, 10.0, 20.0]);
        bad.solid = false;
        let bvh = Bvh::from_triangles([bad, tri([0.0; 3], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0])]);
        assert_eq!(bvh.triangle_count(), 0);
        assert_eq!(bvh.rejected_triangles, 2);
    }

    #[test]
    fn deterministic_bvh_layout_and_digest() {
        let mut triangles = Vec::new();
        for i in 0..80 {
            let x = (i as f32 * 37.0) % 101.0;
            let y = (i as f32 * 53.0) % 97.0;
            triangles.push(tri([x, y, 0.0], [x + 3.0, y, 0.0], [x, y + 2.0, 1.0]));
        }
        let a = Bvh::from_triangles(triangles.clone());
        let b = Bvh::from_triangles(triangles);
        assert_eq!(a.nodes(), b.nodes());
        assert_eq!(a.triangle_order(), b.triangle_order());
        assert_eq!(a.digest(), b.digest());
        assert!(a.nodes().iter().all(|n| n.bounds.is_valid()));
    }

    #[test]
    fn sphere_entry_inside_outside_miss_and_invalid() {
        let center = [0.0, 0.0, 0.0];
        let ray = Ray::new([-10.0, 0.0, 0.0], [1.0, 0.0, 0.0], 100.0);
        assert!((ray_sphere_entry(&ray, center, 2.0).unwrap() - 8.0).abs() < 1e-5);
        let inside = Ray::new([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], 100.0);
        assert_eq!(ray_sphere_entry(&inside, center, 2.0), Some(0.0));
        let miss = Ray::new([-10.0, 3.0, 0.0], [1.0, 0.0, 0.0], 100.0);
        assert!(ray_sphere_entry(&miss, center, 2.0).is_none());
        let too_short = Ray::new([-10.0, 0.0, 0.0], [1.0, 0.0, 0.0], 7.0);
        assert!(ray_sphere_entry(&too_short, center, 2.0).is_none());
        let behind = Ray::new([10.0, 0.0, 0.0], [1.0, 0.0, 0.0], 100.0);
        assert!(ray_sphere_entry(&behind, center, 2.0).is_none());
        assert!(ray_sphere_entry(&ray, center, 0.0).is_none());
        assert!(ray_sphere_entry(&ray, [f32::NAN, 0.0, 0.0], 2.0).is_none());
    }

    #[test]
    fn scratch_is_reusable_and_holds_deep_bvh_without_allocation() {
        let mut triangles = Vec::new();
        for i in 0..2048 {
            let x = (i % 64) as f32 * 4.0;
            let y = (i / 64) as f32 * 4.0;
            triangles.push(tri([x, y, 0.0], [x + 2.0, y, 0.0], [x, y + 2.0, 1.0]));
        }
        let bvh = Bvh::from_triangles(triangles);
        let mut scratch = RaycastScratch::new();
        for _ in 0..3 {
            let hit = bvh.raycast_with_scratch(
                &Ray::new([1.0, 1.0, 10.0], [0.0, 0.0, -1.0], 100.0),
                &mut scratch,
            );
            assert!(hit.is_some());
        }
    }

    #[test]
    fn point_angle_is_zero_on_target_and_45_for_diagonal() {
        let origin = WorldPoint::new(0.0, 0.0, 0.0);
        let target = WorldPoint::new(10.0, 10.0, 0.0);
        let aligned = WorldPoint::new(10.0, 0.0, 0.0);
        assert!(point_angles_degrees(origin, [1.0, 0.0, 0.0], aligned).unwrap() < 1e-4);
        let angle = point_angles_degrees(origin, [1.0, 0.0, 0.0], target).unwrap();
        assert!((angle - 45.0).abs() < 1e-3, "angle={angle}");
        assert!(point_angles_degrees(origin, [0.0, 0.0, 0.0], target).is_none());
        assert!(point_angles_degrees(origin, [1.0, 0.0, 0.0], origin).is_none());
    }
}
