//! The smoke clouds of a demo at a moment, each with the room it had on the map.

use demosight_domain::raycast::RaycastScratch;
use demosight_domain::{SmokeRecord, WorldPoint};
use demosight_render3d::smoke::{SmokeShape, SmokeVisual};
use demosight_render3d::{Bvh, Ray};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

/// How long a cloud takes to open up, and to vanish at the end of its time.
const GROW_SECONDS: f64 = 1.2;
const FADE_SECONDS: f64 = 3.0;
/// Working out where the smoke goes takes longer than a frame may, so it starts this early.
const AHEAD_SECONDS: f64 = 2.0;

type Shape = Arc<OnceLock<Arc<SmokeShape>>>;

/// Keeps every shape that was needed, by the grenade and the tick it went off.
#[derive(Default)]
pub struct SmokeClouds {
    shapes: HashMap<(i32, i32), Shape>,
}

impl SmokeClouds {
    /// The demo or the map is another one.
    pub fn clear(&mut self) {
        self.shapes.clear();
    }

    pub fn at(
        &mut self,
        smokes: &[SmokeRecord],
        tick: f64,
        tick_rate: f32,
        map: Option<&Arc<Bvh>>,
    ) -> Vec<SmokeVisual> {
        let rate = f64::from(tick_rate.max(1.0));
        let mut shown = Vec::new();
        for smoke in smokes {
            let age = (tick - f64::from(smoke.start_tick.get())) / rate;
            let left = (f64::from(smoke.end_tick.get()) - tick) / rate;
            if age < -AHEAD_SECONDS || left <= 0.0 {
                continue;
            }
            let key = (smoke.entity_id, smoke.start_tick.get());
            let position = smoke.position;
            if age < 0.0 {
                self.shapes.entry(key).or_insert_with(|| {
                    let shape = Shape::default();
                    let (ahead, map) = (shape.clone(), map.cloned());
                    std::thread::spawn(move || {
                        ahead.get_or_init(|| shape_of(position, map.as_deref()));
                    });
                    shape
                });
                continue;
            }
            let shape = self.shapes.entry(key).or_default();
            let shape = shape.get_or_init(|| shape_of(position, map.map(Arc::as_ref)));
            let growing = 1.0 - (age / GROW_SECONDS).min(1.0);
            shown.push(SmokeVisual {
                shape: shape.clone(),
                // Fast at first.
                grown: 1.0 - growing.powi(3) as f32,
                density: (left / FADE_SECONDS).min(1.0) as f32,
                age: age as f32,
            });
        }
        shown
    }
}

fn shape_of(position: WorldPoint, map: Option<&Bvh>) -> Arc<SmokeShape> {
    let mut scratch = RaycastScratch::new();
    Arc::new(SmokeShape::new(position, |from, to| {
        let Some(map) = map else {
            // Without the map only the ground is certain.
            return to.z < position.z;
        };
        let way = [to.x - from.x, to.y - from.y, to.z - from.z];
        let length = from.distance(to);
        let ray = Ray::new(
            [from.x, from.y, from.z],
            way.map(|along| along / length),
            length,
        );
        map.raycast_with_scratch(&ray, &mut scratch).is_some()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_assets::collision::{CollisionAttribute, CollisionScene};
    use demosight_domain::Tick;

    fn smoke() -> SmokeRecord {
        SmokeRecord {
            start_tick: Tick(640),
            end_tick: Tick(640 + 20 * 64),
            position: WorldPoint::ZERO,
            thrower: None,
            entity_id: 7,
        }
    }

    #[test]
    fn a_cloud_opens_up_and_vanishes_at_its_own_time() {
        let mut clouds = SmokeClouds::default();
        let mut at = |tick| clouds.at(&[smoke()], tick, 64.0, None);
        assert!(at(639.0).is_empty());
        let early = at(650.0).remove(0);
        let full = at(1000.0).remove(0);
        assert!(early.grown > 0.2 && early.grown < 1.0);
        assert_eq!((full.grown, full.density), (1.0, 1.0));
        assert!(at(1900.0)[0].density < 0.5);
        assert!(at(1920.0).is_empty());
        // The shape is worked out once.
        assert!(Arc::ptr_eq(&early.shape, &full.shape));
    }

    #[test]
    fn the_walls_of_the_map_stop_a_cloud() {
        let mut scene = CollisionScene::default();
        scene.attributes.push(CollisionAttribute {
            group: "default".into(),
            interacts_as: vec![],
            solid: true,
        });
        let far = 900.0;
        scene.vertices = vec![
            [-far, -far, 0.0],
            [far, -far, 0.0],
            [far, far, 0.0],
            [-far, far, 0.0],
            [60.0, -far, -far],
            [60.0, far, -far],
            [60.0, far, far],
            [60.0, -far, far],
        ];
        scene.triangles = vec![[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]];
        scene.triangle_attributes = vec![0; 4];
        let map = Arc::new(Bvh::from_scene(&scene));
        let shown = SmokeClouds::default().at(&[smoke()], 1000.0, 64.0, Some(&map));
        assert!(shown[0].shape.contains(WorldPoint::new(40.0, 0.0, 10.0)));
        assert!(!shown[0].shape.contains(WorldPoint::new(90.0, 0.0, 10.0)));
        assert!(!shown[0].shape.contains(WorldPoint::new(0.0, 0.0, -20.0)));
    }
}
