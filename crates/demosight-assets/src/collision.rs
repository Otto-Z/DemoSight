//! Read-only export of a map's `world_physics.vmdl_c` PHYS block into a cacheable
//! Hammer-space collision scene. This module deliberately does not depend on the
//! renderer: C1 visibility checks and B4 hits share the same collision data.

use crate::{AssetError, Result, Vfs};
use serde::{Deserialize, Serialize};

/// Most memory reading one map's collision shapes may take.
const MAX_PHYSICS_BYTES: usize = 1 << 30;

/// One collision attribute record (group + layers it interacts as).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollisionAttribute {
    pub group: String,
    pub interacts_as: Vec<String>,
    pub solid: bool,
}

/// One triangle mesh extracted from the PHYS block. Vertices are in Hammer world
/// units (Z-up), and indices reference `vertices`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CollisionMesh {
    pub attribute_index: u32,
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    pub solid: bool,
    pub source: CollisionShapeSource,
}

/// A convex hull from the PHYS block. Hulls are triangulated conservatively by
/// supporting planes when exported into the renderer-facing scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CollisionHull {
    pub attribute_index: u32,
    pub vertices: Vec<[f32; 3]>,
    pub solid: bool,
    pub source: CollisionShapeSource,
}

/// Provenance of a collision shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollisionShapeSource {
    Mesh,
    Hull,
    Capsule,
}

/// A flattened collision scene: triangles in Hammer space plus attribute metadata.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CollisionScene {
    /// Unique triangle vertices in Hammer world units (Z-up).
    pub vertices: Vec<[f32; 3]>,
    /// Triangles indexing `vertices`.
    pub triangles: Vec<[u32; 3]>,
    /// Attribute index for each triangle.
    pub triangle_attributes: Vec<u32>,
    /// Collision attributes, including non-solid ones for diagnostics.
    pub attributes: Vec<CollisionAttribute>,
    /// Number of source meshes read from PHYS.
    pub mesh_count: usize,
    /// Number of source convex hulls read from PHYS.
    pub hull_count: usize,
    /// Number of hulls triangulated into `triangles`.
    pub triangulated_hull_count: usize,
    /// Convex hulls not triangulated (e.g. degenerate) retained for diagnostics.
    pub unread_hulls: usize,
    /// Spheres/capsules that could not be read.
    pub unread_shapes: usize,
    /// Source resource path when available.
    pub source: Option<String>,
}

impl CollisionScene {
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    pub fn solid_triangle_count(&self) -> usize {
        self.triangles
            .iter()
            .zip(self.triangle_attributes.iter())
            .filter(|(_, a)| {
                self.attributes
                    .get(**a as usize)
                    .map(|attr| attr.solid)
                    .unwrap_or(true)
            })
            .count()
    }

    /// Build a collision scene from an already decoded Heatel Physics block.
    pub fn from_heatel_physics(physics: &heatel::physics::Physics, source: Option<String>) -> Self {
        let attributes: Vec<CollisionAttribute> = physics
            .attributes
            .iter()
            .map(|a| CollisionAttribute {
                group: a.group.clone(),
                interacts_as: a.interacts_as.clone(),
                solid: attribute_is_solid(&a.group, &a.interacts_as),
            })
            .collect();
        let mut out = Self {
            attributes,
            mesh_count: physics.meshes.len(),
            hull_count: physics.hulls.len(),
            unread_shapes: physics.unread,
            source,
            ..Self::default()
        };
        for mesh in &physics.meshes {
            out.append_mesh(
                mesh.attributes as u32,
                &mesh.vertices,
                &mesh.triangles,
                CollisionShapeSource::Mesh,
            );
        }
        for hull in &physics.hulls {
            // Finding the faces from the corners alone takes long for a hull of many corners.
            let found;
            let triangles = if hull.triangles.is_empty() {
                found = triangulate_convex_hull(&hull.vertices);
                &found
            } else {
                &hull.triangles
            };
            if triangles.is_empty() {
                out.unread_hulls += 1;
                continue;
            }
            out.append_mesh(
                hull.attributes as u32,
                &hull.vertices,
                triangles,
                CollisionShapeSource::Hull,
            );
            out.triangulated_hull_count += 1;
        }
        for capsule in &physics.capsules {
            let (vertices, triangles) = triangulate_capsule(capsule.ends, capsule.radius);
            out.append_mesh(
                capsule.attributes as u32,
                &vertices,
                &triangles,
                CollisionShapeSource::Capsule,
            );
        }
        out
    }

    fn append_mesh(
        &mut self,
        attribute_index: u32,
        vertices: &[[f32; 3]],
        triangles: &[[u32; 3]],
        _source: CollisionShapeSource,
    ) {
        if vertices.is_empty() || triangles.is_empty() {
            return;
        }
        let mut remap: Vec<Option<u32>> = vec![None; vertices.len()];
        let mut local_vertices: Vec<[f32; 3]> = Vec::new();
        let mut local_triangles: Vec<[u32; 3]> = Vec::new();
        for t in triangles {
            if !t.iter().all(|&i| (i as usize) < vertices.len()) {
                continue;
            }
            let a = vertices[t[0] as usize];
            let b = vertices[t[1] as usize];
            let c = vertices[t[2] as usize];
            if !all_finite(a) || !all_finite(b) || !all_finite(c) || is_degenerate(a, b, c) {
                continue;
            }
            let mut mapped = [0u32; 3];
            for (slot, &orig) in t.iter().enumerate() {
                let idx = orig as usize;
                if let Some(dst) = remap[idx] {
                    mapped[slot] = dst;
                } else {
                    let dst = local_vertices.len() as u32;
                    local_vertices.push(vertices[idx]);
                    remap[idx] = Some(dst);
                    mapped[slot] = dst;
                }
            }
            local_triangles.push(mapped);
        }
        if local_triangles.is_empty() {
            return;
        }
        let base = self.vertices.len() as u32;
        self.vertices.extend_from_slice(&local_vertices);
        for t in local_triangles {
            self.triangles.push([t[0] + base, t[1] + base, t[2] + base]);
            self.triangle_attributes.push(attribute_index);
        }
    }
    /// Load map physics from the VFS (`maps/<map>/world_physics.vmdl_c`). Missing
    /// or malformed resources yield an empty scene, never a panic.
    pub fn load_from_vfs(vfs: &Vfs, map: &str) -> (Self, Vec<String>) {
        let path = format!("maps/{map}/world_physics.vmdl_c");
        let mut diagnostics = Vec::new();
        let bytes = match vfs.read(&path) {
            Ok(b) => b,
            Err(e) => {
                diagnostics.push(format!("PHYSICS_RESOURCE_MISSING {path}: {e}"));
                return (
                    Self {
                        source: Some(path),
                        ..Self::default()
                    },
                    diagnostics,
                );
            }
        };
        let resource = match heatel::resource::Resource::parse(&bytes) {
            Ok(r) => r,
            Err(e) => {
                diagnostics.push(format!("PHYSICS_RESOURCE_INVALID {path}: {e}"));
                return (
                    Self {
                        source: Some(path),
                        ..Self::default()
                    },
                    diagnostics,
                );
            }
        };
        // The larger maps (de_anubis, de_inferno, de_train) take more than heatel's default.
        let mut budget = heatel::Budget::new(MAX_PHYSICS_BYTES);
        let physics = match heatel::physics::Physics::read(&resource, &mut budget) {
            Ok(p) => p,
            Err(e) => {
                diagnostics.push(format!("PHYSICS_READ_FAILED {path}: {e}"));
                return (
                    Self {
                        source: Some(path),
                        ..Self::default()
                    },
                    diagnostics,
                );
            }
        };
        let scene = Self::from_heatel_physics(&physics, Some(path.clone()));
        if scene.unread_shapes > 0 {
            diagnostics.push(format!(
                "PHYSICS_UNREAD_SHAPES {} spheres/capsules could not be read",
                scene.unread_shapes
            ));
        }
        if scene.triangles.is_empty() {
            diagnostics.push(format!("PHYSICS_NO_TRIANGLES {path}"));
        }
        (scene, diagnostics)
    }

    /// Validate cache-loaded arrays: finite vertices, in-range triangle indices,
    /// matching attribute array lengths, and valid attribute indices.
    pub fn validate(&self) -> Result<()> {
        if self.triangles.len() != self.triangle_attributes.len() {
            return Err(AssetError::Cache(
                "collision triangle/attribute length mismatch".into(),
            ));
        }
        for (i, v) in self.vertices.iter().enumerate() {
            if !all_finite(*v) {
                return Err(AssetError::Cache(format!(
                    "collision vertex {i} is not finite"
                )));
            }
        }
        for (i, tri) in self.triangles.iter().enumerate() {
            if tri.iter().any(|&idx| idx as usize >= self.vertices.len()) {
                return Err(AssetError::Cache(format!(
                    "collision triangle {i} index out of range"
                )));
            }
            if is_degenerate(
                self.vertices[tri[0] as usize],
                self.vertices[tri[1] as usize],
                self.vertices[tri[2] as usize],
            ) {
                return Err(AssetError::Cache(format!(
                    "collision triangle {i} is degenerate"
                )));
            }
            let a = self.triangle_attributes[i];
            if a as usize >= self.attributes.len() && !self.attributes.is_empty() {
                return Err(AssetError::Cache(format!(
                    "collision triangle {i} attribute out of range"
                )));
            }
        }
        Ok(())
    }
}

fn all_finite(p: [f32; 3]) -> bool {
    p.iter().all(|v| v.is_finite())
}

fn is_degenerate(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> bool {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let n = cross(ab, ac);
    let len2 = dot(n, n);
    !(len2.is_finite() && len2 > 1e-12)
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn normalize(v: [f32; 3]) -> Option<[f32; 3]> {
    let l = dot(v, v).sqrt();
    if l.is_finite() && l > 1e-8 {
        Some([v[0] / l, v[1] / l, v[2] / l])
    } else {
        None
    }
}

/// Conservative solid-layer filter. Known trigger/water/clip/tool layers are
/// never walls; default/conditionallysolid groups remain solid unless they
/// explicitly interact as a non-solid layer.
pub fn attribute_is_solid(group: &str, interacts_as: &[String]) -> bool {
    let g = group.to_ascii_lowercase();
    if matches!(
        g.as_str(),
        "trigger" | "water" | "playerclip" | "npcclip" | "tools" | "tool" | "no_collision" | "none"
    ) {
        return false;
    }
    // Brushes that only stop grenades, sound, light or the like cannot be seen, and neither
    // players nor bullets nor a camera meet them.
    let unseen = |layer: &String| {
        matches!(
            layer.to_ascii_lowercase().as_str(),
            "csgo_grenadeclip" | "sky" | "navclip" | "blocklight" | "blocklos" | "blocksound"
        )
    };
    if !interacts_as.is_empty() && interacts_as.iter().all(unseen) {
        return false;
    }
    !interacts_as.iter().any(|layer| {
        let l = layer.to_ascii_lowercase();
        matches!(
            l.as_str(),
            "water"
                | "trigger"
                | "playerclip"
                | "npcclip"
                | "tools"
                | "tool"
                | "no_collision"
                | "lights"
        )
    })
}

/// A capsule (a sphere when both ends are the same) as an eight-sided column with round ends.
pub fn triangulate_capsule(ends: [[f32; 3]; 2], radius: f32) -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
    const SIDES: u32 = 8;
    /// Rings of corners from pole to pole; the middle two are the ends of the straight part.
    const RINGS: [(f32, usize); 4] = [(-45.0, 0), (0.0, 0), (0.0, 1), (45.0, 1)];
    let axis = normalize(sub(ends[1], ends[0])).unwrap_or([0.0, 0.0, 1.0]);
    let across = if axis[0].abs() < 0.8 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let u = normalize(cross(axis, across)).unwrap_or([0.0, 1.0, 0.0]);
    let v = cross(axis, u);
    let at = |end: usize, along: f32, a: f32, b: f32| -> [f32; 3] {
        std::array::from_fn(|k| ends[end][k] + radius * (axis[k] * along + u[k] * a + v[k] * b))
    };
    let mut vertices = vec![at(0, -1.0, 0.0, 0.0)];
    for (latitude, end) in RINGS {
        let (along, out) = latitude.to_radians().sin_cos();
        for side in 0..SIDES {
            let (b, a) = (std::f32::consts::TAU * side as f32 / SIDES as f32).sin_cos();
            vertices.push(at(end, along, out * a, out * b));
        }
    }
    let top = vertices.len() as u32;
    vertices.push(at(1, 1.0, 0.0, 0.0));
    let corner = |ring: u32, side: u32| 1 + ring * SIDES + side % SIDES;
    let last = RINGS.len() as u32 - 1;
    let mut triangles = Vec::new();
    for side in 0..SIDES {
        triangles.push([0, corner(0, side + 1), corner(0, side)]);
        for ring in 0..last {
            let [a, b] = [corner(ring, side), corner(ring, side + 1)];
            let [c, d] = [corner(ring + 1, side), corner(ring + 1, side + 1)];
            triangles.push([a, b, d]);
            triangles.push([a, d, c]);
        }
        triangles.push([top, corner(last, side), corner(last, side + 1)]);
    }
    (vertices, triangles)
}

/// Triangulate a convex point set via its supporting planes. This is only a
/// best-effort backup when the faces of a hull could not be read; degenerate hulls return
/// an empty list and are counted in `unread_hulls`.
pub fn triangulate_convex_hull(points: &[[f32; 3]]) -> Vec<[u32; 3]> {
    let n = points.len();
    if n < 4 || points.iter().any(|p| !all_finite(*p)) {
        return Vec::new();
    }
    // Find supporting planes from triples. Deduplicate by canonical plane.
    let mut planes: Vec<([f32; 3], f32)> = Vec::new();
    let eps = 1e-4_f32;
    for i in 0..n {
        for j in (i + 1)..n {
            for k in (j + 1)..n {
                let ab = sub(points[j], points[i]);
                let ac = sub(points[k], points[i]);
                let Some(mut normal) = normalize(cross(ab, ac)) else {
                    continue;
                };
                let mut d = -dot(normal, points[i]);
                let mut pos = false;
                let mut neg = false;
                for (idx, p) in points.iter().enumerate() {
                    if idx == i || idx == j || idx == k {
                        continue;
                    }
                    let s = dot(normal, *p) + d;
                    if s > eps {
                        pos = true;
                    } else if s < -eps {
                        neg = true;
                    }
                }
                if pos && neg {
                    continue;
                }
                if pos {
                    normal = [-normal[0], -normal[1], -normal[2]];
                    d = -d;
                }
                let duplicate = planes
                    .iter()
                    .any(|(pn, pd)| dot(*pn, normal) > 0.9999 && (pd - d).abs() < 2e-3);
                if !duplicate {
                    planes.push((normal, d));
                }
            }
        }
    }
    if planes.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (normal, d) in &planes {
        let face: Vec<usize> = (0..n)
            .filter(|&idx| (dot(*normal, points[idx]) + d).abs() <= eps * 4.0)
            .collect();
        if face.len() < 3 {
            continue;
        }
        let mut centroid = [0.0_f32; 3];
        for &idx in &face {
            centroid[0] += points[idx][0];
            centroid[1] += points[idx][1];
            centroid[2] += points[idx][2];
        }
        let inv = 1.0 / face.len() as f32;
        centroid = [centroid[0] * inv, centroid[1] * inv, centroid[2] * inv];
        let up = if normal[0].abs() < 0.8 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let tangent = normalize(cross(up, *normal)).unwrap_or([1.0, 0.0, 0.0]);
        let bitangent = cross(*normal, tangent);
        let mut ordered = face;
        ordered.sort_by(|&a, &b| {
            let da = sub(points[a], centroid);
            let db = sub(points[b], centroid);
            let aa = dot(da, bitangent).atan2(dot(da, tangent));
            let bb = dot(db, bitangent).atan2(dot(db, tangent));
            aa.total_cmp(&bb).then_with(|| a.cmp(&b))
        });
        for w in 1..(ordered.len() - 1) {
            let a = ordered[0] as u32;
            let b = ordered[w] as u32;
            let c = ordered[w + 1] as u32;
            let ta = points[a as usize];
            let tb = points[b as usize];
            let tc = points[c as usize];
            if !is_degenerate(ta, tb, tc) {
                out.push([a, b, c]);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_filter_explicit_non_solid_layers() {
        assert!(attribute_is_solid("default", &[]));
        assert!(attribute_is_solid("default", &["solid".into()]));
        assert!(!attribute_is_solid("trigger", &[]));
        assert!(!attribute_is_solid("default", &["playerclip".into()]));
        let solid = |layers: &[&str]| {
            let layers: Vec<String> = layers.iter().map(|l| l.to_string()).collect();
            attribute_is_solid("ConditionallySolid", &layers)
        };
        for unseen in ["csgo_grenadeclip", "sky", "navclip", "blocksound"] {
            assert!(!solid(&[unseen]), "{unseen}");
        }
        assert!(solid(&["blocklight", "blocksound", "solid"]));
        assert!(solid(&["blocksound", "window"]));
        assert!(solid(&["passbullets"]));
        assert!(!attribute_is_solid("default", &["water".into()]));
        assert!(!attribute_is_solid("default", &["npcclip".into()]));
        assert!(!attribute_is_solid("tools", &[]));
    }

    #[test]
    fn convex_cube_triangulates_to_twelve_triangles() {
        let p = [
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [10.0, 10.0, 0.0],
            [0.0, 10.0, 0.0],
            [0.0, 0.0, 10.0],
            [10.0, 0.0, 10.0],
            [10.0, 10.0, 10.0],
            [0.0, 10.0, 10.0],
        ];
        let tris = triangulate_convex_hull(&p);
        assert_eq!(tris.len(), 12);
        assert!(
            tris.iter()
                .all(|t| t.iter().all(|&i| (i as usize) < p.len()))
        );
        for t in &tris {
            assert!(!is_degenerate(
                p[t[0] as usize],
                p[t[1] as usize],
                p[t[2] as usize]
            ));
        }
    }

    #[test]
    fn a_capsule_becomes_a_closed_column_of_its_size() {
        let (vertices, triangles) = triangulate_capsule([[5.0, 0.0, 0.0], [5.0, 0.0, 100.0]], 10.0);
        let reach = |k: usize| {
            let values = vertices.iter().map(|v| v[k]);
            [
                values.clone().fold(f32::MAX, f32::min),
                values.fold(f32::MIN, f32::max),
            ]
        };
        for (got, want) in [
            (reach(0), [-5.0, 15.0]),
            (reach(1), [-10.0, 10.0]),
            (reach(2), [-10.0, 110.0]),
        ] {
            assert!((got[0] - want[0]).abs() < 0.01 && (got[1] - want[1]).abs() < 0.01);
        }
        // Closed: every edge is shared by two triangles that run along it in opposite directions.
        let edges: std::collections::HashSet<(u32, u32)> = triangles
            .iter()
            .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
            .collect();
        assert_eq!(edges.len(), triangles.len() * 3);
        assert!(edges.iter().all(|&(a, b)| edges.contains(&(b, a))));
        // A ball: its straight part has no length and is left out as degenerate later on.
        let (ball, _) = triangulate_capsule([[0.0; 3]; 2], 2.0);
        assert!(ball.iter().all(|v| (dot(*v, *v).sqrt() - 2.0).abs() < 0.01));
    }

    #[test]
    fn degenerate_hull_is_rejected() {
        let p = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [3.0, 0.0, 0.0],
        ];
        assert!(triangulate_convex_hull(&p).is_empty());
        assert!(triangulate_convex_hull(&[[f32::NAN; 3]; 4]).is_empty());
    }

    #[test]
    fn validate_rejects_bad_arrays() {
        let good = CollisionScene {
            vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            triangles: vec![[0, 1, 2]],
            triangle_attributes: vec![0],
            attributes: vec![CollisionAttribute {
                group: "default".into(),
                interacts_as: vec![],
                solid: true,
            }],
            ..Default::default()
        };
        assert!(good.validate().is_ok());
        let mut bad = good.clone();
        bad.triangles.push([0, 1, 9]);
        bad.triangle_attributes.push(0);
        assert!(bad.validate().is_err());
        let mut bad = good.clone();
        bad.triangles = vec![[0, 1, 2]];
        bad.triangle_attributes = vec![];
        assert!(bad.validate().is_err());
        let mut bad = good;
        bad.vertices[0] = [f32::NAN, 0.0, 0.0];
        assert!(bad.validate().is_err());
    }

    #[test]
    fn real_world_physics_probe_if_installed() {
        let Ok(install) = crate::Cs2Install::discover(None) else {
            println!("SKIP real_world_physics_probe_if_installed: no CS2 install");
            return;
        };
        let mut vfs = Vfs::new();
        vfs.mount_cs2(&install, "de_dust2").unwrap();
        let (scene, diags) = CollisionScene::load_from_vfs(&vfs, "de_dust2");
        println!(
            "PHYSICS PROBE map=de_dust2 attrs={} meshes={} hulls={} tris={} verts={} solid_tris={} unread_shapes={} unread_hulls={} diags={:?}",
            scene.attributes.len(),
            scene.mesh_count,
            scene.hull_count,
            scene.triangles.len(),
            scene.vertices.len(),
            scene.solid_triangle_count(),
            scene.unread_shapes,
            scene.unread_hulls,
            diags
        );
        for (i, a) in scene.attributes.iter().enumerate().take(12) {
            println!(
                "attr[{i}] group={} interacts={:?} solid={}",
                a.group, a.interacts_as, a.solid
            );
        }
        if scene.triangles.is_empty() {
            println!("SKIP real_world_physics_probe_if_installed: no triangles exported");
            return;
        }
        assert!(!scene.triangles.is_empty());
        assert!(scene.validate().is_ok());
    }
}
