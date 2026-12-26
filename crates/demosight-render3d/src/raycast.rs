//! Deterministic BVH + ray intersection for Hammer-space map collisions (B4 API).
//!
//! The pure geometry core lives in `demosight_domain::raycast`. This module owns
//! only the collision-scene adapater and preserves the B4 public surface.

use demosight_assets::collision::CollisionScene;
use demosight_domain::raycast as core;

pub use core::{Aabb, BvhNode, Ray, RayHit};
pub const BVH_LEAF_SIZE: usize = core::BVH_LEAF_SIZE;

#[derive(Clone, Debug, Default)]
pub struct Bvh {
    inner: core::Bvh,
}

impl Bvh {
    pub fn from_scene(scene: &CollisionScene) -> Self {
        let triangles = scene
            .triangles
            .iter()
            .enumerate()
            .map(|(i, tri)| {
                let attr = scene.triangle_attributes.get(i).copied().unwrap_or(0);
                let solid = scene
                    .attributes
                    .get(attr as usize)
                    .map(|a| a.solid)
                    .unwrap_or(true);
                let vertices = if let Some((&a, &b, &c)) = scene
                    .vertices
                    .get(tri[0] as usize)
                    .zip(scene.vertices.get(tri[1] as usize))
                    .zip(scene.vertices.get(tri[2] as usize))
                    .map(|((a, b), c)| (a, b, c))
                {
                    [a, b, c]
                } else {
                    [[f32::NAN; 3]; 3]
                };
                core::Triangle {
                    vertices,
                    attribute_index: attr,
                    solid,
                }
            })
            .collect::<Vec<_>>();
        Self {
            inner: core::Bvh::from_triangles(triangles),
        }
    }

    pub fn as_domain(&self) -> &core::Bvh {
        &self.inner
    }

    pub fn node_count(&self) -> usize {
        self.inner.node_count()
    }

    pub fn triangle_count(&self) -> usize {
        self.inner.triangle_count()
    }

    pub fn triangle_order(&self) -> &[u32] {
        self.inner.triangle_order()
    }

    pub fn nodes(&self) -> &[BvhNode] {
        self.inner.nodes()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn rejected_triangles(&self) -> usize {
        self.inner.rejected_triangles
    }

    pub fn raycast(&self, ray: &Ray) -> Option<RayHit> {
        self.inner
            .raycast_with_scratch(ray, &mut core::RaycastScratch::new())
    }

    pub fn raycast_with_scratch(
        &self,
        ray: &Ray,
        scratch: &mut core::RaycastScratch,
    ) -> Option<RayHit> {
        self.inner.raycast_with_scratch(ray, scratch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_assets::collision::{CollisionAttribute, CollisionScene};
    use demosight_domain::raycast::Triangle;

    fn scene_with_tris(tris: Vec<([f32; 3], [f32; 3], [f32; 3])>) -> CollisionScene {
        let mut scene = CollisionScene::default();
        scene.attributes.push(CollisionAttribute {
            group: "default".into(),
            interacts_as: vec![],
            solid: true,
        });
        for (a, b, c) in tris {
            let base = scene.vertices.len() as u32;
            scene.vertices.extend_from_slice(&[a, b, c]);
            scene.triangles.push([base, base + 1, base + 2]);
            scene.triangle_attributes.push(0);
        }
        scene
    }

    #[test]
    fn ray_hits_triangle_at_nearest_distance_and_normal() {
        let scene = scene_with_tris(vec![(
            [0.0, 10.0, 0.0],
            [10.0, 10.0, 0.0],
            [0.0, 10.0, 10.0],
        )]);
        let bvh = Bvh::from_scene(&scene);
        let ray = Ray::new([1.0, 0.0, 1.0], [0.0, 2.0, 0.0], 100.0);
        let hit = bvh.raycast(&ray).expect("triangle hit");
        assert!((hit.distance - 5.0).abs() < 1e-4, "hit={hit:?}");
        assert!((hit.point[1] - 10.0).abs() < 1e-4);
        assert!((hit.normal[1].abs() - 1.0).abs() < 1e-4);
    }

    #[test]
    fn nearest_of_two_walls_wins_not_first_leaf() {
        let scene = scene_with_tris(vec![
            ([0.0, 20.0, 0.0], [20.0, 20.0, 0.0], [0.0, 20.0, 20.0]),
            ([0.0, 10.0, 0.0], [20.0, 10.0, 0.0], [0.0, 10.0, 20.0]),
        ]);
        let bvh = Bvh::from_scene(&scene);
        let hit = bvh
            .raycast(&Ray::new([2.0, 0.0, 2.0], [0.0, 1.0, 0.0], 100.0))
            .unwrap();
        assert!((hit.distance - 10.0).abs() < 1e-3, "hit={hit:?}");
    }

    #[test]
    fn max_distance_and_parallel_and_invalid_rays_are_rejected() {
        let scene = scene_with_tris(vec![(
            [0.0, 10.0, 0.0],
            [10.0, 10.0, 0.0],
            [0.0, 10.0, 10.0],
        )]);
        let bvh = Bvh::from_scene(&scene);
        assert!(
            bvh.raycast(&Ray::new([1.0, 0.0, 1.0], [0.0, 1.0, 0.0], 5.0))
                .is_none()
        );
        assert!(
            bvh.raycast(&Ray::new([1.0, 0.0, 1.0], [1.0, 0.0, 0.0], 100.0))
                .is_none()
        );
        assert!(
            bvh.raycast(&Ray::new([1.0, 0.0, 1.0], [0.0, 0.0, 0.0], 100.0))
                .is_none()
        );
        assert!(
            bvh.raycast(&Ray::new([f32::NAN, 0.0, 0.0], [0.0, 1.0, 0.0], 100.0))
                .is_none()
        );
        assert!(
            bvh.raycast(&Ray::new([1.0, 0.0, 1.0], [0.0, 1.0, 0.0], 0.0))
                .is_none()
        );
    }

    #[test]
    fn coplanar_degenerate_and_empty_scenes_return_none() {
        let scene = scene_with_tris(vec![
            ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]),
            ([0.0, 5.0, 0.0], [0.0, 5.0, 10.0], [10.0, 5.0, 10.0]),
        ]);
        let bvh = Bvh::from_scene(&scene);
        assert!(
            bvh.raycast(&Ray::new([0.2, -1.0, 0.0], [0.0, 1.0, 0.0], 100.0))
                .is_none()
        );
        let empty = Bvh::from_scene(&CollisionScene::default());
        assert!(
            empty
                .raycast(&Ray::new([0.0; 3], [1.0, 0.0, 0.0], 10.0))
                .is_none()
        );
    }

    #[test]
    fn deterministic_bvh_layout_for_many_noise_triangles() {
        let mut tris = Vec::new();
        for i in 0..80 {
            let x = (i as f32 * 37.0) % 101.0;
            let y = (i as f32 * 53.0) % 97.0;
            tris.push(([x, y, 0.0], [x + 3.0, y, 0.0], [x, y + 2.0, 1.0]));
        }
        let scene = scene_with_tris(tris);
        let a = Bvh::from_scene(&scene);
        let b = Bvh::from_scene(&scene);
        assert_eq!(a.node_count(), b.node_count());
        assert_eq!(a.triangle_order(), b.triangle_order());
        assert_eq!(a.nodes(), b.nodes());
        assert!(a.nodes().iter().all(|n| n.bounds.is_valid()));
    }

    #[test]
    fn non_solid_attributes_are_excluded() {
        let mut scene = scene_with_tris(vec![(
            [0.0, 10.0, 0.0],
            [10.0, 10.0, 0.0],
            [0.0, 10.0, 10.0],
        )]);
        scene.attributes[0].solid = false;
        let bvh = Bvh::from_scene(&scene);
        assert_eq!(bvh.triangle_count(), 0);
        assert!(bvh.rejected_triangles() == 1);
        assert!(
            bvh.raycast(&Ray::new([1.0, 0.0, 1.0], [0.0, 1.0, 0.0], 100.0))
                .is_none()
        );
    }

    #[test]
    fn wrapper_and_domain_core_return_identical_hits_and_digest() {
        let scene = scene_with_tris(vec![
            ([0.0, 20.0, 0.0], [20.0, 20.0, 0.0], [0.0, 20.0, 20.0]),
            ([0.0, 10.0, 0.0], [20.0, 10.0, 0.0], [0.0, 10.0, 20.0]),
        ]);
        let wrapped = Bvh::from_scene(&scene);
        let direct =
            core::Bvh::from_triangles(scene.triangles.iter().enumerate().map(|(i, tri)| {
                Triangle {
                    vertices: [
                        scene.vertices[tri[0] as usize],
                        scene.vertices[tri[1] as usize],
                        scene.vertices[tri[2] as usize],
                    ],
                    attribute_index: scene.triangle_attributes[i],
                    solid: true,
                }
            }));
        let ray = Ray::new([2.0, 0.0, 2.0], [0.0, 1.0, 0.0], 100.0);
        let mut scratch = core::RaycastScratch::new();
        assert_eq!(
            wrapped.raycast(&ray),
            direct.raycast_with_scratch(&ray, &mut scratch)
        );
        assert_eq!(wrapped.as_domain().digest(), direct.digest());
    }
}
