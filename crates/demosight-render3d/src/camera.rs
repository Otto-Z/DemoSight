//! Camera state, projection and pure camera logic.
//!
//! All coordinate and unit conversions go through `demosight_domain`.

use crate::raycast::{Bvh, Ray};
use demosight_domain::{
    ViewAngles, WorldPoint, gltf_dir_to_world, gltf_to_world, hammer_units_to_meters,
    meters_to_hammer_units, raycast, world_dir_to_render, world_to_gltf,
};
use glam::Mat4;
use std::sync::Arc;

pub const CAMERA_TRANSITION_SECONDS: f32 = 0.2;
pub const DEFAULT_STANDING_EYE_HEIGHT: f32 = 64.0;
pub const DEFAULT_CROUCH_EYE_HEIGHT: f32 = 46.0;
pub const CS2_4_3_ASPECT: f32 = 4.0 / 3.0;
pub const CS2_BASE_HORIZONTAL_FOV_DEG: f32 = 90.0;
pub const DEFAULT_VERTICAL_FOV_RAD: f32 = 1.2870022;
pub const THIRD_PERSON_FOCUS_HEIGHT: f32 = 42.0;
pub const FREE_MOVE_SPEED: f32 = 600.0;
pub const FREE_FAST_MULTIPLIER: f32 = 2.5;
pub const FOLLOW_MIN_DISTANCE: f32 = 60.0;
pub const FOLLOW_MAX_DISTANCE: f32 = 4000.0;
pub const FOLLOW_DEFAULT_YAW_DEG: f32 = 45.0;
/// Positive pitch looks down, so the camera sits above its target.
pub const FOLLOW_DEFAULT_PITCH_DEG: f32 = 35.0;
pub const FOLLOW_DEFAULT_DISTANCE: f32 = 560.0;
pub const OCCLUSION_SAFETY_MARGIN: f32 = 12.0;
pub const OCCLUSION_MIN_DISTANCE: f32 = 24.0;
/// How long the follow camera stays where the user turned it, even against a wall.
const USER_TURN_HOLD_SECONDS: f32 = 4.0;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CameraUniform {
    pub view_proj: [[f32; 4]; 4],
    pub eye: [f32; 4],
    pub light_dir: [f32; 4],
    pub ambient: [f32; 4],
    /// Turns a pixel back into the direction it looks; only the sky needs it.
    pub inv_view_proj: [[f32; 4]; 4],
    /// From render space to the shadow of the map; `light_dir[3]` is the size of its texels.
    pub sun_view_proj: [[f32; 4]; 4],
    pub sun_color: [f32; 4],
    /// Linear RGB fog colour; `w` is effective max opacity (0 disables fog).
    pub fog_color: [f32; 4],
    /// `x`: start distance, `y`: end distance, `z`: falloff exponent, `w`: height fog enabled.
    pub fog_distance: [f32; 4],
    /// `x`: start height (render Y), `y`: end height (render Y), `z`: vertical exponent.
    pub fog_height: [f32; 4],
    /// `x`: 1.0 when map irradiance lightmap is active, `y`: irradiance scale factor,
    /// `z`: 1.0 when directional irradiance is active, `w`: 1.0 when direct shadows use gamma 2.0.
    pub lightmap_params: [f32; 4],
    /// One-hot channel mask (`0..=3`) for the sun in `direct_light_shadows` / LPV shadow atlas.
    pub sun_shadow_mask: [f32; 4],
    /// `x`: 1.0 when 3D LPV is active, `y`: volume count, `z`: irrad depth, `w`: shadow depth.
    pub lpv_params: [f32; 4],
    /// Render-space minimum corner of the 32x8x32 LPV spatial acceleration grid.
    pub lpv_grid_min: [f32; 4],
    /// `grid_dims / (grid_max - grid_min)` for O(1) LPV cell lookup.
    pub lpv_grid_inv_size: [f32; 4],
    /// Where the shadow of the map can have moving shadows on it, see `lighting::shadow_cells`.
    pub shadow_cells: [[u32; 4]; 8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraMode {
    Free,
    Follow,
    FirstPerson,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FirstPersonCameraInput {
    pub foot: WorldPoint,
    pub view: ViewAngles,
    pub eye_height: f32,
    pub is_crouched: bool,
    pub punch: [f32; 2],
    pub fov: u8,
    pub is_scoped: bool,
    pub apply_recoil: bool,
}

impl Default for FirstPersonCameraInput {
    fn default() -> Self {
        Self {
            foot: WorldPoint::ZERO,
            view: ViewAngles::default(),
            eye_height: 0.0,
            is_crouched: false,
            punch: [0.0, 0.0],
            fov: 0,
            is_scoped: false,
            apply_recoil: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraPose {
    pub eye: WorldPoint,
    pub view: ViewAngles,
    pub vertical_fov_rad: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraTransition {
    pub from: CameraPose,
    pub elapsed: f32,
    pub duration: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FreeCameraState {
    pub position: WorldPoint,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
}

impl Default for FreeCameraState {
    fn default() -> Self {
        Self {
            position: WorldPoint::new(-318.0, -318.0, 610.0),
            yaw_deg: FOLLOW_DEFAULT_YAW_DEG,
            pitch_deg: FOLLOW_DEFAULT_PITCH_DEG,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldAabb {
    pub min: WorldPoint,
    pub max: WorldPoint,
}

impl WorldAabb {
    pub fn new(min: WorldPoint, max: WorldPoint) -> Self {
        Self {
            min: WorldPoint::new(min.x.min(max.x), min.y.min(max.y), min.z.min(max.z)),
            max: WorldPoint::new(min.x.max(max.x), min.y.max(max.y), min.z.max(max.z)),
        }
    }

    pub fn contains(&self, p: WorldPoint) -> bool {
        p.x >= self.min.x
            && p.x <= self.max.x
            && p.y >= self.min.y
            && p.y <= self.max.y
            && p.z >= self.min.z
            && p.z <= self.max.z
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewmodelAnchors {
    pub right_hand: WorldPoint,
    pub left_hand: WorldPoint,
    pub weapon: WorldPoint,
    pub muzzle: WorldPoint,
}

/// Where the picture sits in its view, for a view that is partly covered by panels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lens {
    /// How far the middle of the picture is moved, in halves of the view: right and up.
    pub shift: [f32; 2],
    /// Size of the picture; below 1 the view shows more around it.
    pub scale: f32,
}

impl Default for Lens {
    fn default() -> Self {
        Self {
            shift: [0.0, 0.0],
            scale: 1.0,
        }
    }
}

impl Lens {
    fn matrix(self) -> Mat4 {
        let [x, y] = self.shift;
        Mat4::from_translation(glam::Vec3::new(x, y, 0.0))
            * Mat4::from_scale(glam::Vec3::new(self.scale, self.scale, 1.0))
    }
}

#[derive(Debug, Clone)]
pub struct Camera {
    pub mode: CameraMode,
    pub target: WorldPoint,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub distance: f32,
    pub effective_distance: f32,
    pub vertical_fov_rad: f32,
    pub near: f32,
    pub far: f32,
    pub free: FreeCameraState,
    pub first_person: FirstPersonCameraInput,
    pub apply_recoil: bool,
    pub transition: Option<CameraTransition>,
    pub obstacles: Vec<WorldAabb>,
    /// Map collision that keeps the follow camera on the target's side of walls.
    pub collision: Option<Arc<Bvh>>,
    /// Where the follow camera is turning to, away from a wall.
    pub turning_to: Option<f32>,
    /// Seconds the follow camera has been pushed up to its target; below 0, how much longer
    /// it is left where the user turned it.
    pub cramped_for: f32,
    pub lens: Lens,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            mode: CameraMode::Free,
            target: WorldPoint::new(0.0, 0.0, 128.0),
            yaw_deg: FOLLOW_DEFAULT_YAW_DEG,
            pitch_deg: FOLLOW_DEFAULT_PITCH_DEG,
            distance: FOLLOW_DEFAULT_DISTANCE,
            effective_distance: FOLLOW_DEFAULT_DISTANCE,
            vertical_fov_rad: DEFAULT_VERTICAL_FOV_RAD,
            near: 1.0,
            far: 20000.0,
            free: FreeCameraState::default(),
            first_person: FirstPersonCameraInput::default(),
            apply_recoil: true,
            transition: None,
            obstacles: Vec::new(),
            collision: None,
            turning_to: None,
            cramped_for: 0.0,
            lens: Lens::default(),
        }
    }
}

/// Resolve the eye height: prefer a finite positive TickStore value, otherwise use the
/// standing/crouching Hammer-unit approximation.
pub fn resolve_eye_height(input: &FirstPersonCameraInput) -> f32 {
    if input.eye_height.is_finite() && input.eye_height > 0.0 {
        input.eye_height
    } else if input.is_crouched {
        DEFAULT_CROUCH_EYE_HEIGHT
    } else {
        DEFAULT_STANDING_EYE_HEIGHT
    }
}

pub fn cs2_horizontal_fov_to_vertical_rad(horizontal_deg: f32) -> f32 {
    let h = if horizontal_deg.is_finite() {
        horizontal_deg.clamp(1.0, 179.0)
    } else {
        CS2_BASE_HORIZONTAL_FOV_DEG
    };
    2.0 * (h.to_radians() * 0.5).tan().mul_add(0.75, 0.0).atan()
}

pub fn default_vertical_fov_rad() -> f32 {
    DEFAULT_VERTICAL_FOV_RAD
}

pub fn vertical_fov_rad_for_state(is_scoped: bool, fov: u8) -> f32 {
    if is_scoped && fov > 0 {
        cs2_horizontal_fov_to_vertical_rad(fov as f32)
    } else {
        default_vertical_fov_rad()
    }
}

pub fn projection_aspect_for(size: [u32; 2], stretch_4_3: bool) -> f32 {
    if stretch_4_3 {
        CS2_4_3_ASPECT
    } else {
        size[0].max(1) as f32 / size[1].max(1) as f32
    }
}

pub fn horizontal_fov_rad_from_vertical(vertical_rad: f32, aspect: f32) -> f32 {
    2.0 * ((vertical_rad * 0.5).tan() * aspect.max(0.01)).atan()
}

pub fn occlude_follow_eye(
    target: WorldPoint,
    desired_eye: WorldPoint,
    obstacles: &[WorldAabb],
) -> f32 {
    let dx = desired_eye.x - target.x;
    let dy = desired_eye.y - target.y;
    let dz = desired_eye.z - target.z;
    let distance = (dx * dx + dy * dy + dz * dz).sqrt();
    if !distance.is_finite() || distance <= 1e-4 {
        return OCCLUSION_MIN_DISTANCE;
    }
    let dir = [dx / distance, dy / distance, dz / distance];
    let mut nearest = distance;
    for aabb in obstacles {
        if aabb.contains(target) {
            continue;
        }
        let Some(hit) = ray_aabb_entry(target, dir, aabb) else {
            continue;
        };
        if hit > 0.0 && hit < nearest {
            nearest = hit;
        }
    }
    if nearest >= distance {
        distance
    } else {
        (nearest - OCCLUSION_SAFETY_MARGIN).clamp(OCCLUSION_MIN_DISTANCE, distance)
    }
}

fn ray_aabb_entry(origin: WorldPoint, dir: [f32; 3], aabb: &WorldAabb) -> Option<f32> {
    let o = [origin.x, origin.y, origin.z];
    let bmin = [aabb.min.x, aabb.min.y, aabb.min.z];
    let bmax = [aabb.max.x, aabb.max.y, aabb.max.z];
    let mut t_min = 0.0_f32;
    let mut t_max = f32::INFINITY;
    for i in 0..3 {
        if dir[i].abs() < 1e-8 {
            if o[i] < bmin[i] || o[i] > bmax[i] {
                return None;
            }
        } else {
            let inv = 1.0 / dir[i];
            let mut t1 = (bmin[i] - o[i]) * inv;
            let mut t2 = (bmax[i] - o[i]) * inv;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            t_min = t_min.max(t1);
            t_max = t_max.min(t2);
            if t_min > t_max {
                return None;
            }
        }
    }
    if t_max < 0.0 { None } else { Some(t_min) }
}

fn wrap_degrees(degrees: f32) -> f32 {
    (degrees + 180.0).rem_euclid(360.0) - 180.0
}

/// From far away the follow camera looks at the middle of a player. Close to them, as in a small
/// room, it looks at the shoulders, or their head would be above the picture.
fn lift_when_close(distance: f32) -> f32 {
    const LIFT: f32 = 20.0;
    const NEAR: f32 = 80.0;
    const FAR: f32 = 200.0;
    let part = ((FAR - distance) / (FAR - NEAR)).clamp(0.0, 1.0);
    LIFT * part * part * (3.0 - 2.0 * part)
}

impl Camera {
    pub fn follow_target(&mut self, target: WorldPoint, _player_height_hint: f32) {
        self.target = WorldPoint::new(target.x, target.y, target.z + THIRD_PERSON_FOCUS_HEIGHT);
    }

    /// Look at the target from behind a player who faces `yaw`, or from the nearest side that
    /// leaves the camera room when there is a wall behind them.
    pub fn place_behind(&mut self, yaw: f32, pitch: f32, distance: f32) {
        self.pitch_deg = pitch;
        self.distance = distance;
        self.yaw_deg = self.roomiest_yaw(yaw).1;
        self.turning_to = None;
        self.cramped_for = 0.0;
    }

    /// The direction nearest to `yaw` that leaves the camera its distance, or else the one that
    /// leaves it the most, with how far back it fits.
    fn roomiest_yaw(&self, yaw: f32) -> (f32, f32) {
        let mut best = (f32::NEG_INFINITY, yaw);
        for turn in [0.0, 25.0, 50.0, 75.0, 100.0, 130.0, 160.0, 180.0f32] {
            for turned in [yaw + turn, yaw - turn] {
                let room = self.room_behind(turned);
                if room > best.0 {
                    best = (room, turned);
                }
            }
            if best.0 >= self.distance * 0.85 {
                break;
            }
        }
        (best.0, wrap_degrees(best.1))
    }

    /// When walls push the follow camera up to a player who faces `yaw`, turn it to where there
    /// is room, unless the user has just turned it.
    pub fn turn_away_from_walls(&mut self, yaw: f32, dt: f32) {
        const PATIENCE_SECONDS: f32 = 0.3;
        const TURNS_PER_SECOND: f32 = 5.0;
        // Players look around a lot; do not swing back and forth with them.
        const REST_SECONDS: f32 = 1.5;
        if self.mode != CameraMode::Follow {
            self.turning_to = None;
            self.cramped_for = 0.0;
            return;
        }
        if let Some(goal) = self.turning_to {
            let left = wrap_degrees(goal - self.yaw_deg);
            if left.abs() < 1.0 {
                self.turning_to = None;
                self.cramped_for = -REST_SECONDS;
            } else {
                let step = left * (1.0 - (-TURNS_PER_SECOND * dt).exp());
                self.yaw_deg = wrap_degrees(self.yaw_deg + step);
            }
            return;
        }
        let forward = ViewAngles::new(self.pitch_deg, self.yaw_deg).forward();
        let back = forward.map(|v| -v * self.distance);
        let room = self.unobstructed_distance(self.target.offset(back[0], back[1], back[2]));
        if self.cramped_for >= 0.0 && room > self.distance * 0.45 {
            self.cramped_for = 0.0;
            return;
        }
        self.cramped_for += dt;
        if self.cramped_for > PATIENCE_SECONDS {
            self.cramped_for = 0.0;
            let (found, goal) = self.roomiest_yaw(yaw);
            self.turning_to = (found > room * 1.5).then_some(goal);
        }
    }

    /// How far back the camera fits when it looks towards `yaw`, with some space on both sides
    /// so that a wall next to it does not fill half the view.
    fn room_behind(&self, yaw: f32) -> f32 {
        const SIDE: f32 = 40.0;
        let basis = ViewAngles::new(self.pitch_deg, yaw).basis();
        let back = |side: f32| {
            let eye: [f32; 3] =
                std::array::from_fn(|i| basis.right[i] * side - basis.forward[i] * self.distance);
            let length = eye.iter().map(|v| v * v).sum::<f32>().sqrt();
            let eye = self.target.offset(eye[0], eye[1], eye[2]);
            self.unobstructed_distance(eye) / length * self.distance
        };
        back(0.0).min(back(SIDE)).min(back(-SIDE))
    }

    pub fn apply_first_person(&mut self, input: FirstPersonCameraInput) {
        self.first_person = input;
        self.apply_recoil = input.apply_recoil;
        let eye_height = resolve_eye_height(&input);
        self.target = WorldPoint::new(input.foot.x, input.foot.y, input.foot.z + eye_height);
        self.vertical_fov_rad = vertical_fov_rad_for_state(input.is_scoped, input.fov);
        self.yaw_deg = input.view.yaw;
        self.pitch_deg = input.view.pitch;
    }

    /// How far towards `desired_eye` the follow camera can move before something is in the way.
    fn unobstructed_distance(&self, desired_eye: WorldPoint) -> f32 {
        let free = if self.obstacles.is_empty() {
            self.distance
        } else {
            occlude_follow_eye(self.target, desired_eye, &self.obstacles)
        };
        let Some(collision) = &self.collision else {
            return free;
        };
        let from = [self.target.x, self.target.y, self.target.z];
        let to = [desired_eye.x, desired_eye.y, desired_eye.z];
        let Some(dir) = raycast::normalize(raycast::sub(to, from)) else {
            return free;
        };
        match collision.raycast(&Ray::new(from, dir, free)) {
            Some(hit) => (hit.distance - OCCLUSION_SAFETY_MARGIN).max(OCCLUSION_MIN_DISTANCE),
            None => free,
        }
    }

    /// How much of `lift` fits between `eye` and the ceiling.
    fn room_above(&self, eye: WorldPoint, lift: f32) -> f32 {
        let Some(collision) = self.collision.as_ref().filter(|_| lift > 0.0) else {
            return lift;
        };
        let up = Ray::new(
            [eye.x, eye.y, eye.z],
            [0.0, 0.0, 1.0],
            lift + OCCLUSION_SAFETY_MARGIN,
        );
        match collision.raycast(&up) {
            Some(hit) => (hit.distance - OCCLUSION_SAFETY_MARGIN).max(0.0),
            None => lift,
        }
    }

    pub fn current_pose(&self) -> CameraPose {
        let raw = self.raw_pose();
        if let Some(t) = self.transition {
            let progress = if t.duration > 0.0 {
                (t.elapsed / t.duration).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let w = progress * progress * (3.0 - 2.0 * progress);
            let to = raw;
            return CameraPose {
                eye: t.from.eye.lerp(to.eye, w),
                view: t.from.view.lerp_degrees(to.view, w),
                vertical_fov_rad: t.from.vertical_fov_rad
                    + (to.vertical_fov_rad - t.from.vertical_fov_rad) * w,
            };
        }
        raw
    }

    pub fn raw_pose(&self) -> CameraPose {
        match self.mode {
            CameraMode::Free => CameraPose {
                eye: self.free.position,
                view: ViewAngles::new(self.free.pitch_deg, self.free.yaw_deg),
                vertical_fov_rad: self.vertical_fov_rad,
            },
            CameraMode::Follow => {
                let view = ViewAngles::new(self.pitch_deg, self.yaw_deg);
                let forward = view.forward();
                let desired = WorldPoint::new(
                    self.target.x - forward[0] * self.distance,
                    self.target.y - forward[1] * self.distance,
                    self.target.z - forward[2] * self.distance,
                );
                let effective = self.unobstructed_distance(desired);
                // Keep the public diagnostic field synchronized with the occlusion solve
                // without mutating the user's desired distance.
                // (raw_pose takes &self; effective_distance is refreshed in eye() below.)
                let actual = WorldPoint::new(
                    self.target.x - forward[0] * effective,
                    self.target.y - forward[1] * effective,
                    self.target.z - forward[2] * effective,
                );
                let lift = self.room_above(actual, lift_when_close(effective));
                CameraPose {
                    eye: actual.offset(0.0, 0.0, lift),
                    view,
                    vertical_fov_rad: self.vertical_fov_rad,
                }
            }
            CameraMode::FirstPerson => {
                // TickStore exposes raw predictable base angles. On real GOTV rows these
                // can be ~89/266 degrees; only plausible aiming punch values are added.
                let punch = self.first_person.punch;
                let plausible_punch = (punch[0].abs() > 0.01 && punch[0].abs() <= 45.0)
                    || (punch[1].abs() > 0.01 && punch[1].abs() <= 45.0);
                let view =
                    if (self.apply_recoil || self.first_person.apply_recoil) && plausible_punch {
                        self.first_person.view.with_punch(punch)
                    } else {
                        self.first_person.view
                    };
                CameraPose {
                    eye: self.target,
                    view,
                    vertical_fov_rad: self.vertical_fov_rad,
                }
            }
        }
    }

    pub fn eye(&mut self) -> WorldPoint {
        if self.mode == CameraMode::Follow {
            let view = ViewAngles::new(self.pitch_deg, self.yaw_deg);
            let f = view.forward();
            let desired = WorldPoint::new(
                self.target.x - f[0] * self.distance,
                self.target.y - f[1] * self.distance,
                self.target.z - f[2] * self.distance,
            );
            self.effective_distance = self.unobstructed_distance(desired);
        } else {
            self.effective_distance = self.distance;
        }
        self.current_pose().eye
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.view_proj_with(aspect, self.current_pose().vertical_fov_rad)
    }

    /// The same view through a lens of another angle, as the game shows the hands.
    pub(crate) fn view_proj_with(&self, aspect: f32, vertical_fov_rad: f32) -> Mat4 {
        let pose = self.current_pose();
        let eye = pose.eye.to_render();
        let basis = pose.view.basis();
        let dir = world_dir_to_render(basis.forward);
        let up = world_dir_to_render(basis.up);
        let view = glam::camera::rh::view::look_to_mat4(
            glam::Vec3::from_array(eye),
            glam::Vec3::from_array(dir),
            glam::Vec3::from_array(up),
        );
        let proj = glam::camera::rh::proj::directx::perspective(
            vertical_fov_rad.max(1e-4),
            aspect.max(0.01),
            self.near.max(0.01),
            self.far.max(self.near.max(0.01) + 1.0),
        );
        self.lens.matrix() * proj * view
    }

    pub fn set_mode(&mut self, mode: CameraMode) {
        if mode == self.mode {
            return;
        }
        let from = self.current_pose();
        if mode == CameraMode::Free {
            let view = from.view;
            self.free = FreeCameraState {
                position: from.eye,
                yaw_deg: view.yaw,
                pitch_deg: view.pitch,
            };
        }
        self.mode = mode;
        self.transition = Some(CameraTransition {
            from,
            elapsed: 0.0,
            duration: CAMERA_TRANSITION_SECONDS,
        });
    }

    pub fn update_transition(&mut self, dt: f32) {
        let Some(t) = self.transition.as_mut() else {
            return;
        };
        let dt = if dt.is_finite() {
            dt.clamp(0.0, 0.1)
        } else {
            0.0
        };
        t.elapsed = (t.elapsed + dt).min(t.duration);
        if t.elapsed >= t.duration {
            self.transition = None;
        }
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        if self.mode == CameraMode::FirstPerson {
            return;
        }
        self.turning_to = None;
        self.cramped_for = -USER_TURN_HOLD_SECONDS;
        let yaw = if self.mode == CameraMode::Free {
            &mut self.free.yaw_deg
        } else {
            &mut self.yaw_deg
        };
        let pitch = if self.mode == CameraMode::Free {
            &mut self.free.pitch_deg
        } else {
            &mut self.pitch_deg
        };
        // Dragging right looks right and dragging down looks down, as with the mouse in game.
        *yaw -= dx * 0.35;
        *pitch = (*pitch + dy * 0.25).clamp(-89.0, 89.0);
    }

    pub fn zoom(&mut self, factor: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let factor = factor.clamp(0.05, 20.0);
        if self.mode == CameraMode::Follow {
            self.distance =
                (self.distance * factor).clamp(FOLLOW_MIN_DISTANCE, FOLLOW_MAX_DISTANCE);
        } else {
            self.distance = (self.distance * factor).clamp(20.0, 12000.0);
        }
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        if self.mode == CameraMode::FirstPerson {
            return;
        }
        let yaw = if self.mode == CameraMode::Free {
            self.free.yaw_deg
        } else {
            self.yaw_deg
        };
        let forward = ViewAngles::new(0.0, yaw).forward();
        let right = ViewAngles::new(0.0, yaw - 90.0).forward();
        let scale = self.distance * 0.0015;
        let mx = (right[0] * dx + forward[0] * dy) * scale;
        let my = (right[1] * dx + forward[1] * dy) * scale;
        if self.mode == CameraMode::Free {
            self.free.position.x += mx;
            self.free.position.y += my;
        } else {
            self.target.x += mx;
            self.target.y += my;
        }
    }

    pub fn move_free(
        &mut self,
        dt: f32,
        forward_axis: f32,
        right_axis: f32,
        up_axis: f32,
        fast: bool,
    ) {
        if self.mode != CameraMode::Free {
            return;
        }
        let dt = if dt.is_finite() {
            dt.clamp(0.0, 0.1)
        } else {
            0.0
        };
        let fwd = ViewAngles::new(0.0, self.free.yaw_deg).forward();
        let right = ViewAngles::new(0.0, self.free.yaw_deg - 90.0).forward();
        let mut dir = [
            fwd[0] * forward_axis + right[0] * right_axis,
            fwd[1] * forward_axis + right[1] * right_axis,
            up_axis,
        ];
        let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
        if len > 1.0 {
            dir[0] /= len;
            dir[1] /= len;
            dir[2] /= len;
        }
        let speed = FREE_MOVE_SPEED * if fast { FREE_FAST_MULTIPLIER } else { 1.0 };
        let step = speed * dt;
        let next = WorldPoint::new(
            self.free.position.x + dir[0] * step,
            self.free.position.y + dir[1] * step,
            self.free.position.z + dir[2] * step,
        );
        if next.x.is_finite() && next.y.is_finite() && next.z.is_finite() {
            self.free.position = next;
        }
    }

    pub fn viewmodel_anchors(
        &self,
        eye_offset_forward: f32,
        right_offset: f32,
        down_offset: f32,
    ) -> ViewmodelAnchors {
        let pose = self.current_pose();
        let basis = pose.view.basis();
        let base = pose.eye;
        let at = |fwd: f32, right: f32, down: f32| {
            WorldPoint::new(
                base.x + basis.forward[0] * fwd + basis.right[0] * right + basis.up[0] * (-down),
                base.y + basis.forward[1] * fwd + basis.right[1] * right + basis.up[1] * (-down),
                base.z + basis.forward[2] * fwd + basis.right[2] * right + basis.up[2] * (-down),
            )
        };
        ViewmodelAnchors {
            right_hand: at(eye_offset_forward, right_offset, down_offset),
            left_hand: at(eye_offset_forward, -right_offset, down_offset),
            weapon: at(eye_offset_forward + 4.0, 0.0, down_offset),
            muzzle: at(eye_offset_forward + 18.0, 0.0, down_offset - 2.0),
        }
    }
}

/// Convert a glTF vector in metres to a render-space direction. Kept here for
/// renderer callers that already have glTF data.
pub fn gltf_vec_to_render_dir(v: [f32; 3]) -> [f32; 3] {
    world_dir_to_render(gltf_dir_to_world(v))
}

/// Convert a glTF point in metres to render space. Kept here for renderer callers.
pub fn gltf_point_to_render(p: [f32; 3]) -> [f32; 3] {
    gltf_to_world(p).to_render()
}

/// Convert a render point to glTF metres.
pub fn render_point_to_gltf(p: [f32; 3]) -> [f32; 3] {
    let w = WorldPoint::from_render(p);
    world_to_gltf(w)
}

/// Convert Hammer units to metres (re-export helper for camera tests).
pub fn hammer_to_meters(u: f32) -> f32 {
    hammer_units_to_meters(u)
}

/// Convert metres to Hammer units (re-export helper for camera tests).
pub fn meters_to_hammer(m: f32) -> f32 {
    meters_to_hammer_units(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    const EPS: f32 = 1e-4;

    fn approx(a: f32, b: f32, eps: f32) {
        assert!((a - b).abs() <= eps, "a={a} b={b}");
    }

    #[test]
    fn the_lens_moves_the_middle_of_the_picture_without_bending_it() {
        let mut camera = Camera::default();
        let ahead = {
            let pose = camera.current_pose();
            let forward = pose.view.basis().forward;
            pose.eye
                .offset(forward[0] * 500.0, forward[1] * 500.0, forward[2] * 500.0)
        };
        let on_screen = |camera: &Camera| {
            let clip = camera.view_proj(16.0 / 9.0)
                * glam::Vec3::from_array(ahead.to_render()).extend(1.0);
            [clip.x / clip.w, clip.y / clip.w]
        };
        let straight = on_screen(&camera);
        assert!(straight[0].abs() < 1e-3 && straight[1].abs() < 1e-3);
        camera.lens = Lens {
            shift: [-0.2, 0.1],
            scale: 0.9,
        };
        let moved = on_screen(&camera);
        assert!((moved[0] + 0.2).abs() < 1e-3 && (moved[1] - 0.1).abs() < 1e-3);
    }

    #[test]
    fn resolve_eye_height_prefers_real_value_and_falls_back() {
        let mut input = FirstPersonCameraInput {
            eye_height: 72.5,
            ..Default::default()
        };
        approx(resolve_eye_height(&input), 72.5, EPS);
        input.eye_height = 0.0;
        input.is_crouched = false;
        approx(resolve_eye_height(&input), DEFAULT_STANDING_EYE_HEIGHT, EPS);
        input.is_crouched = true;
        approx(resolve_eye_height(&input), DEFAULT_CROUCH_EYE_HEIGHT, EPS);
        input.eye_height = f32::NAN;
        approx(resolve_eye_height(&input), DEFAULT_CROUCH_EYE_HEIGHT, EPS);
        input.eye_height = -5.0;
        approx(resolve_eye_height(&input), DEFAULT_CROUCH_EYE_HEIGHT, EPS);
    }

    #[test]
    fn implausible_raw_punch_does_not_swing_camera() {
        let mut c = Camera::default();
        c.set_mode(CameraMode::FirstPerson);
        c.transition = None;
        c.apply_first_person(FirstPersonCameraInput {
            foot: WorldPoint::ZERO,
            view: ViewAngles::new(10.0, 20.0),
            eye_height: 64.0,
            is_crouched: false,
            punch: [269.0, 266.0],
            fov: 0,
            is_scoped: false,
            apply_recoil: true,
        });
        let pose = c.raw_pose();
        assert_eq!(pose.view.pitch, 10.0);
        assert_eq!(pose.view.yaw, 20.0);
    }
    #[test]
    fn fov_formulas_match_cs2_4_3_convention() {
        let d = default_vertical_fov_rad();
        approx(d.to_degrees(), 73.7398, 0.001);
        let h16 = horizontal_fov_rad_from_vertical(d, 16.0 / 9.0).to_degrees();
        approx(h16, 106.26, 0.02);
        let scoped = vertical_fov_rad_for_state(true, 40).to_degrees();
        approx(scoped, 30.5, 0.2);
        approx(
            vertical_fov_rad_for_state(false, 40).to_degrees(),
            73.7398,
            0.001,
        );
        approx(
            vertical_fov_rad_for_state(true, 0).to_degrees(),
            73.7398,
            0.001,
        );
        approx(
            cs2_horizontal_fov_to_vertical_rad(f32::NAN).to_degrees(),
            73.7398,
            0.001,
        );
    }

    #[test]
    fn vertical_fov_is_constant_across_aspects() {
        let proj = |aspect: f32| {
            glam::camera::rh::proj::directx::perspective(
                DEFAULT_VERTICAL_FOV_RAD,
                aspect,
                1.0,
                20000.0,
            )
        };
        for aspect in [4.0 / 3.0, 16.0 / 9.0, 21.0 / 9.0] {
            let m = proj(aspect);
            approx(
                m.y_axis.y,
                1.0 / (DEFAULT_VERTICAL_FOV_RAD * 0.5).tan(),
                0.01,
            );
        }
        let c = Camera::default();
        assert!(
            c.view_proj(16.0 / 9.0)
                .to_cols_array()
                .iter()
                .all(|v| v.is_finite())
        );
        approx(projection_aspect_for([1920, 1080], false), 16.0 / 9.0, EPS);
        approx(projection_aspect_for([1920, 1080], true), 4.0 / 3.0, EPS);
    }

    #[test]
    fn projection_maps_near_to_zero_and_far_to_one() {
        let mut c = Camera {
            mode: CameraMode::Free,
            near: 1.0,
            far: 20_000.0,
            ..Default::default()
        };
        c.free.position = WorldPoint::new(0.0, 0.0, 0.0);
        c.free.yaw_deg = 0.0;
        c.free.pitch_deg = 0.0;
        let vp = c.view_proj(16.0 / 9.0);
        let ndc_z = |dist: f32| {
            let p = WorldPoint::new(dist, 0.0, 0.0).to_render();
            let clip = vp * glam::Vec4::new(p[0], p[1], p[2], 1.0);
            clip.z / clip.w
        };
        approx(ndc_z(1.0), 0.0, 1e-4);
        approx(ndc_z(20_000.0), 1.0, 1e-4);
        let mid = ndc_z(1.5);
        assert!(mid > 0.0 && mid < 1.0, "1.5*near ndc z = {mid}");
    }

    #[test]
    fn first_person_uses_pitch_yaw_and_recoil_switch() {
        let mut c = Camera::default();
        c.set_mode(CameraMode::FirstPerson);
        c.transition = None;
        let input = FirstPersonCameraInput {
            foot: WorldPoint::new(10.0, 20.0, 30.0),
            view: ViewAngles::new(15.0, 45.0),
            eye_height: 70.0,
            is_crouched: false,
            punch: [4.0, -6.0],
            fov: 40,
            is_scoped: true,
            apply_recoil: true,
        };
        c.apply_first_person(input);
        let p = c.raw_pose();
        approx(p.eye.z, 100.0, EPS);
        approx(p.view.pitch, 19.0, EPS);
        approx(p.view.yaw, 39.0, EPS);
        approx(p.vertical_fov_rad.to_degrees(), 30.5, 0.2);
        let mut off = input;
        off.apply_recoil = false;
        c.apply_first_person(off);
        let p2 = c.raw_pose();
        approx(p2.view.pitch, 15.0, EPS);
        approx(p2.view.yaw, 45.0, EPS);
    }

    #[test]
    fn follow_target_preserves_angle_and_zoom() {
        let mut c = Camera::default();
        c.set_mode(CameraMode::Follow);
        c.transition = None;
        c.yaw_deg = 123.0;
        c.pitch_deg = -27.0;
        c.distance = 420.0;
        for i in 0..100 {
            c.follow_target(WorldPoint::new(i as f32, i as f32 * 2.0, 10.0), 72.0);
            approx(c.yaw_deg, 123.0, 0.0);
            approx(c.pitch_deg, -27.0, 0.0);
            approx(c.distance, 420.0, 0.0);
        }
        c.zoom(0.5);
        approx(c.distance, 210.0, EPS);
    }

    #[test]
    fn a_close_follow_camera_keeps_the_head_in_the_picture() {
        const HEAD: f32 = 72.0;
        let mut camera = Camera::default();
        camera.set_mode(CameraMode::Follow);
        camera.transition = None;
        camera.pitch_deg = 12.0;
        camera.follow_target(WorldPoint::ZERO, 72.0);
        for distance in [60.0, 80.0, 120.0, 200.0, 420.0] {
            camera.distance = distance;
            let pose = camera.raw_pose();
            let away = pose.eye.x.hypot(pose.eye.y);
            let above = ((HEAD - pose.eye.z) / away).atan().to_degrees() + pose.view.pitch;
            let edge = pose.vertical_fov_rad.to_degrees() / 2.0;
            assert!(above < edge * 0.6, "{distance}: {above} of {edge}");
        }
        approx(lift_when_close(200.0), 0.0, EPS);
        approx(lift_when_close(60.0), 20.0, EPS);
    }

    #[test]
    fn follow_occlusion_only_changes_effective_eye() {
        let mut c = Camera::default();
        c.set_mode(CameraMode::Follow);
        c.transition = None;
        c.target = WorldPoint::new(0.0, 0.0, 64.0);
        c.yaw_deg = 0.0;
        c.pitch_deg = 0.0;
        c.distance = 300.0;
        // In Follow mode the desired eye is target - forward * distance (behind the target).
        // Put the wall on the -X side where the eye actually sits.
        let desired = c.raw_pose().eye;
        let wall = WorldAabb::new(
            WorldPoint::new(-120.0, -50.0, -50.0),
            WorldPoint::new(-100.0, 50.0, 200.0),
        );
        let eff = occlude_follow_eye(c.target, desired, &[wall]);
        assert!(eff < 300.0);
        assert!(eff >= OCCLUSION_MIN_DISTANCE);
        let none = WorldAabb::new(
            WorldPoint::new(-120.0, 500.0, -50.0),
            WorldPoint::new(-100.0, 600.0, 200.0),
        );
        approx(occlude_follow_eye(c.target, desired, &[none]), 300.0, EPS);
        let contains = WorldAabb::new(
            WorldPoint::new(-100.0, -100.0, -100.0),
            WorldPoint::new(100.0, 100.0, 200.0),
        );
        approx(
            occlude_follow_eye(c.target, desired, &[contains]),
            300.0,
            EPS,
        );
        c.obstacles = vec![wall];
        let pose = c.raw_pose();
        approx(c.distance, 300.0, 0.0);
        assert!(pose.eye.distance(c.target) < 300.0);
    }

    #[test]
    fn follow_camera_looks_down_on_its_target_and_stops_at_walls() {
        let mut c = Camera::default();
        c.set_mode(CameraMode::Follow);
        c.transition = None;
        c.follow_target(WorldPoint::ZERO, 72.0);
        c.yaw_deg = 0.0;
        assert!(c.raw_pose().eye.z > c.target.z);

        c.pitch_deg = 0.0;
        let scene = demosight_assets::collision::CollisionScene {
            vertices: vec![
                [-100.0, -500.0, -500.0],
                [-100.0, 500.0, -500.0],
                [-100.0, 0.0, 900.0],
            ],
            triangles: vec![[0, 1, 2]],
            ..Default::default()
        };
        c.collision = Some(Arc::new(Bvh::from_scene(&scene)));
        approx(c.raw_pose().eye.x, -100.0 + OCCLUSION_SAFETY_MARGIN, 1e-2);
        approx(c.eye().x, -100.0 + OCCLUSION_SAFETY_MARGIN, 1e-2);
        // Nothing in the way on the other side.
        c.yaw_deg = 180.0;
        approx(c.raw_pose().eye.x, FOLLOW_DEFAULT_DISTANCE, 1e-1);
    }

    #[test]
    fn free_camera_moves_axes_normalizes_and_clamps_dt() {
        let mut c = Camera {
            mode: CameraMode::Free,
            ..Default::default()
        };
        c.free.position = WorldPoint::ZERO;
        c.free.yaw_deg = 90.0;
        c.free.pitch_deg = -40.0;
        c.move_free(0.1, 1.0, 0.0, 0.0, false);
        approx(c.free.position.x, 0.0, 1e-3);
        approx(c.free.position.y, 60.0, 1e-3);
        approx(c.free.position.z, 0.0, 1e-3);
        c.free.position = WorldPoint::ZERO;
        c.move_free(0.1, 1.0, 1.0, 0.0, false);
        let len =
            (c.free.position.x * c.free.position.x + c.free.position.y * c.free.position.y).sqrt();
        approx(len, 60.0, 1e-3);
        c.free.position = WorldPoint::ZERO;
        c.move_free(1.0, 0.0, 0.0, 1.0, true);
        approx(
            c.free.position.z,
            FREE_MOVE_SPEED * FREE_FAST_MULTIPLIER * 0.1,
            1e-3,
        );
        c.orbit(10000.0, 10000.0);
        assert!(c.free.pitch_deg <= 89.0 && c.free.pitch_deg >= -89.0);
    }

    fn wall_at_minus_50() -> Bvh {
        let wall = demosight_assets::collision::CollisionScene {
            attributes: vec![demosight_assets::collision::CollisionAttribute {
                group: "default".into(),
                solid: true,
                ..Default::default()
            }],
            vertices: vec![
                [-50.0, -900.0, -900.0],
                [-50.0, 900.0, -900.0],
                [-50.0, 0.0, 900.0],
            ],
            triangles: vec![[0, 1, 2]],
            triangle_attributes: vec![0],
            ..Default::default()
        };
        Bvh::from_scene(&wall)
    }

    #[test]
    fn a_follow_camera_turns_away_from_a_wall_but_not_from_the_user() {
        let mut c = Camera::default();
        c.set_mode(CameraMode::Follow);
        c.transition = None;
        c.collision = Some(Arc::new(wall_at_minus_50()));
        c.follow_target(WorldPoint::new(800.0, 0.0, 0.0), 72.0);
        c.place_behind(0.0, 18.0, 240.0);
        let run = |c: &mut Camera, seconds: f32| {
            for _ in 0..(seconds * 60.0) as usize {
                c.turn_away_from_walls(0.0, 1.0 / 60.0);
            }
            c.eye();
            c.effective_distance
        };
        assert!(run(&mut c, 2.0) > 239.0);
        approx(c.yaw_deg, 0.0, EPS);
        // The player walks up to the wall behind them.
        c.follow_target(WorldPoint::ZERO, 72.0);
        assert!(run(&mut c, 0.1) < 60.0);
        assert!(run(&mut c, 2.0) > 200.0, "{}", c.effective_distance);
        c.orbit(1.0, 0.0);
        c.yaw_deg = 0.0;
        assert!(run(&mut c, 2.0) < 60.0, "the user looks at this on purpose");
        assert!(run(&mut c, 5.0) > 200.0);
    }

    #[test]
    fn a_player_with_their_back_to_a_wall_is_followed_from_the_side() {
        let mut c = Camera::default();
        c.set_mode(CameraMode::Follow);
        c.transition = None;
        c.follow_target(WorldPoint::ZERO, 72.0);
        c.place_behind(0.0, 18.0, 240.0);
        approx(c.yaw_deg, 0.0, EPS);
        c.collision = Some(Arc::new(wall_at_minus_50()));
        c.place_behind(0.0, 18.0, 240.0);
        assert!(c.yaw_deg.abs() >= 75.0, "yaw {}", c.yaw_deg);
        c.eye();
        assert!(c.effective_distance > 200.0, "{}", c.effective_distance);
        // Facing the wall there is room behind.
        c.place_behind(180.0, 18.0, 240.0);
        approx(c.yaw_deg.abs(), 180.0, EPS);
    }

    #[test]
    fn mode_transition_is_smooth_and_shortest_arc() {
        let mut c = Camera {
            mode: CameraMode::Free,
            ..Default::default()
        };
        c.free.position = WorldPoint::new(0.0, 0.0, 64.0);
        c.free.yaw_deg = 170.0;
        c.free.pitch_deg = 0.0;
        c.target = WorldPoint::new(100.0, 0.0, 64.0);
        c.yaw_deg = -170.0;
        c.pitch_deg = 0.0;
        c.distance = 100.0;
        c.set_mode(CameraMode::Follow);
        let t = c.transition.expect("transition");
        approx(t.duration, 0.2, EPS);
        let from = c.current_pose();
        c.update_transition(0.1);
        let mid = c.current_pose();
        assert!(mid.eye.distance(from.eye) > 0.0);
        approx(mid.view.yaw.abs(), 180.0, 1e-3);
        c.update_transition(0.1);
        assert!(c.transition.is_none());
        approx(c.current_pose().view.yaw, -170.0, 1e-3);
        c.set_mode(CameraMode::Follow);
        assert!(c.transition.is_none());
    }

    #[test]
    fn viewmodel_anchors_follow_eye_and_basis() {
        let mut c = Camera {
            mode: CameraMode::FirstPerson,
            target: WorldPoint::new(10.0, 20.0, 64.0),
            ..Default::default()
        };
        c.first_person.view = ViewAngles::new(0.0, 0.0);
        c.first_person.foot = WorldPoint::new(10.0, 20.0, 0.0);
        c.first_person.eye_height = 64.0;
        let anchors = c.viewmodel_anchors(8.0, 6.0, -10.0);
        approx(anchors.right_hand.x, 18.0, EPS);
        approx(anchors.right_hand.z, 74.0, EPS);
        approx(anchors.left_hand.y, 26.0, EPS);
        assert!(anchors.muzzle.x > anchors.weapon.x);
    }

    #[test]
    fn camera_projection_finite_and_orbit_clamps() {
        let mut c = Camera {
            mode: CameraMode::Follow,
            ..Default::default()
        };
        let m = c.view_proj(16.0 / 9.0);
        assert!(m.to_cols_array().iter().all(|v| v.is_finite()));
        c.orbit(10000.0, 10000.0);
        assert!(c.pitch_deg <= 89.0 && c.pitch_deg >= -89.0);
        c.zoom(0.001);
        assert!(c.distance >= FOLLOW_MIN_DISTANCE);
        let _ = PI;
    }
}
