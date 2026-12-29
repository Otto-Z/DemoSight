//! Pure-Rust CS2 NM animation support.
//!
//! CS2 character animation lives in `.vnmskel_c` (the 75-bone worldmodel
//! skeleton) and `.vnmclip_c` (quantized per-bone poses). This module decodes
//! both formats directly from the `DATA` KV3 block, samples a clip at an
//! arbitrary time, and evaluates forward kinematics into a 94-bone model
//! skeleton so the renderer can skin the real agent mesh.

use heatel::kv3::Value;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NmSkeleton {
    pub names: Vec<String>,
    pub parents: Vec<i32>,
    pub refs: Vec<[f64; 8]>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct NmTrackSettings {
    pub translation: [[f32; 2]; 3],
    pub scale: [f32; 2],
    pub constant_rotation: [f32; 4],
    pub rotation_static: bool,
    pub translation_static: bool,
    pub scale_static: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NmTrack {
    pub settings: NmTrackSettings,
    pub rotations: Option<Vec<[f32; 4]>>,
    pub translations: Option<Vec<[f32; 3]>>,
    pub scales: Option<Vec<f32>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NmClip {
    pub skeleton: String,
    pub frame_count: u32,
    pub duration: f32,
    pub additive: bool,
    pub tracks: Vec<NmTrack>,
    pub source_path: String,
}

#[derive(Clone, Copy, Debug)]
struct Quat {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
}

fn qslerp(a: Quat, b: Quat, t: f32) -> Quat {
    let mut dot = a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w;
    let mut b = b;
    if dot < 0.0 {
        b = Quat {
            x: -b.x,
            y: -b.y,
            z: -b.z,
            w: -b.w,
        };
        dot = -dot;
    }
    if dot > 0.9995 {
        let r = Quat {
            x: a.x + (b.x - a.x) * t,
            y: a.y + (b.y - a.y) * t,
            z: a.z + (b.z - a.z) * t,
            w: a.w + (b.w - a.w) * t,
        };
        let n = (r.x * r.x + r.y * r.y + r.z * r.z + r.w * r.w)
            .sqrt()
            .max(1e-9);
        return Quat {
            x: r.x / n,
            y: r.y / n,
            z: r.z / n,
            w: r.w / n,
        };
    }
    let theta = dot.clamp(-1.0, 1.0).acos();
    let sin = theta.sin();
    let wa = ((1.0 - t) * theta).sin() / sin;
    let wb = (t * theta).sin() / sin;
    Quat {
        x: a.x * wa + b.x * wb,
        y: a.y * wa + b.y * wb,
        z: a.z * wa + b.z * wb,
        w: a.w * wa + b.w * wb,
    }
}

fn decode_quat(words: &[u16]) -> Quat {
    let mul = std::f32::consts::SQRT_2 / 32767.0;
    let min = -std::f32::consts::FRAC_1_SQRT_2;
    let v0 = (words[0] & 0x7fff) as f32 * mul + min;
    let v1 = (words[1] & 0x7fff) as f32 * mul + min;
    let v2 = words[2] as f32 * mul + min;
    let sum = v0 * v0 + v1 * v1 + v2 * v2;
    let v3 = (1.0 - sum).max(0.0).sqrt();
    let largest = ((words[0] >> 14) & 2) | (words[1] >> 15);
    match largest {
        0 => Quat {
            x: v3,
            y: v0,
            z: v1,
            w: v2,
        },
        1 => Quat {
            x: v0,
            y: v3,
            z: v1,
            w: v2,
        },
        2 => Quat {
            x: v0,
            y: v1,
            z: v3,
            w: v2,
        },
        _ => Quat {
            x: v0,
            y: v1,
            z: v2,
            w: v3,
        },
    }
}

fn decode_float(word: u16, range: [f32; 2]) -> f32 {
    range[0] + (word as f32 / 65535.0) * range[1]
}
fn word_at(blob: &[u8], word: usize) -> Result<u16, String> {
    let at = word * 2;
    blob.get(at..at + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or_else(|| "NM pose stream truncated".to_string())
}
fn read_quat(v: &Value) -> Option<[f32; 4]> {
    let a = v.as_array()?;
    Some([
        a.first()?.as_f64()? as f32,
        a.get(1)?.as_f64()? as f32,
        a.get(2)?.as_f64()? as f32,
        a.get(3)?.as_f64()? as f32,
    ])
}
fn read_range(v: &Value) -> Option<[f32; 2]> {
    Some([
        v.get("m_flRangeStart")?.as_f64()? as f32,
        v.get("m_flRangeLength")?.as_f64()? as f32,
    ])
}

/// Decode the KV3 root of a `.vnmskel_c`.
pub fn decode_skeleton(root: &Value) -> Result<NmSkeleton, String> {
    let names: Vec<String> = root
        .get("m_boneIDs")
        .and_then(Value::as_array)
        .ok_or("vnmskel: no m_boneIDs")?
        .iter()
        .map(|v| v.as_str().unwrap_or_default().to_string())
        .collect();
    let parents: Vec<i32> = root
        .get("m_parentIndices")
        .and_then(Value::as_array)
        .ok_or("vnmskel: no m_parentIndices")?
        .iter()
        .map(|v| v.as_i64().unwrap_or(-1) as i32)
        .collect();
    let refs: Vec<[f64; 8]> = root
        .get("m_parentSpaceReferencePose")
        .and_then(Value::as_array)
        .ok_or("vnmskel: no reference pose")?
        .iter()
        .map(|v| {
            let mut r = [0.0; 8];
            if let Some(a) = v.as_array() {
                for (i, x) in a.iter().take(8).enumerate() {
                    r[i] = x.as_f64().unwrap_or(0.0);
                }
            }
            r
        })
        .collect();
    if names.len() != parents.len() || names.len() != refs.len() {
        return Err(format!(
            "vnmskel: length mismatch {} {} {}",
            names.len(),
            parents.len(),
            refs.len()
        ));
    }
    Ok(NmSkeleton {
        names,
        parents,
        refs,
    })
}

/// Decode the KV3 root of a `.vnmclip_c` into per-frame tracks.
pub fn decode_clip(root: &Value, source_path: &str) -> Result<NmClip, String> {
    let skeleton = root
        .get("m_skeleton")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let frame_count = root
        .get("m_nNumFrames")
        .and_then(|v| v.as_u64().or_else(|| v.as_i64().map(|i| i.max(0) as u64)))
        .unwrap_or(1) as u32;
    let duration = root
        .get("m_flDuration")
        .and_then(Value::as_f64)
        .unwrap_or(0.0) as f32;
    let additive = root
        .get("m_bIsAdditive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let raw_tracks = root
        .get("m_trackCompressionSettings")
        .and_then(Value::as_array)
        .ok_or("vnmclip: no track settings")?;
    let blob = root
        .get("m_compressedPoseData")
        .and_then(Value::as_blob)
        .unwrap_or(&[]);
    let offsets: Vec<usize> = root
        .get("m_compressedPoseOffsets")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|v| {
                    v.as_u64()
                        .or_else(|| v.as_i64().map(|i| i.max(0) as u64))
                        .unwrap_or(0) as usize
                })
                .collect()
        })
        .unwrap_or_default();
    let mut settings = Vec::with_capacity(raw_tracks.len());
    for t in raw_tracks {
        let range = |k: &str| read_range(t.get(k).unwrap_or(&Value::Null)).unwrap_or([0.0, 0.0]);
        let constant_rotation = read_quat(t.get("m_constantRotation").unwrap_or(&Value::Null))
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let is = |k: &str| t.get(k).and_then(Value::as_bool).unwrap_or(false);
        settings.push(NmTrackSettings {
            translation: [
                range("m_translationRangeX"),
                range("m_translationRangeY"),
                range("m_translationRangeZ"),
            ],
            scale: range("m_scaleRange"),
            constant_rotation,
            rotation_static: is("m_bIsRotationStatic"),
            translation_static: is("m_bIsTranslationStatic"),
            scale_static: is("m_bIsScaleStatic"),
        });
    }
    let frames = frame_count as usize;
    let any_animated = settings
        .iter()
        .any(|s| !(s.rotation_static && s.translation_static && s.scale_static));
    if any_animated && offsets.len() < frames {
        return Err("vnmclip: fewer offsets than frames".into());
    }
    let mut tracks: Vec<NmTrack> = settings
        .iter()
        .map(|s| NmTrack {
            settings: *s,
            rotations: (!s.rotation_static).then(|| Vec::with_capacity(frames)),
            translations: (!s.translation_static).then(|| Vec::with_capacity(frames)),
            scales: (!s.scale_static).then(|| Vec::with_capacity(frames)),
        })
        .collect();
    if any_animated {
        for &frame_start in offsets.iter().take(frames) {
            let mut word = frame_start;
            for tr in &mut tracks {
                if let Some(rots) = &mut tr.rotations {
                    let q = decode_quat(&[
                        word_at(blob, word)?,
                        word_at(blob, word + 1)?,
                        word_at(blob, word + 2)?,
                    ]);
                    rots.push([q.x, q.y, q.z, q.w]);
                    word += 3;
                }
                if let Some(trans) = &mut tr.translations {
                    let x = decode_float(word_at(blob, word)?, tr.settings.translation[0]);
                    let y = decode_float(word_at(blob, word + 1)?, tr.settings.translation[1]);
                    let z = decode_float(word_at(blob, word + 2)?, tr.settings.translation[2]);
                    trans.push([x, y, z]);
                    word += 3;
                }
                if let Some(scales) = &mut tr.scales {
                    scales.push(decode_float(word_at(blob, word)?, tr.settings.scale));
                    word += 1;
                }
            }
        }
    }
    Ok(NmClip {
        skeleton,
        frame_count,
        duration,
        additive,
        tracks,
        source_path: source_path.to_string(),
    })
}

/// What the parts of a held weapon do during the clip at `root`, on the weapon's own skeleton,
/// which hangs on the bone that holds the weapon.
pub fn decode_weapon_clip(root: &Value, source_path: &str) -> Option<NmClip> {
    root.get("m_secondaryAnimations")?
        .as_array()?
        .iter()
        .filter_map(|clip| decode_clip(clip, source_path).ok())
        .find(|clip| clip.skeleton.contains("/weapons/") && !clip.additive)
}

fn sample_quat(track: &NmTrack, frame: usize) -> Quat {
    match &track.rotations {
        Some(v) if !v.is_empty() => {
            let q = v[frame.min(v.len() - 1)];
            Quat {
                x: q[0],
                y: q[1],
                z: q[2],
                w: q[3],
            }
        }
        _ => {
            let q = track.settings.constant_rotation;
            Quat {
                x: q[0],
                y: q[1],
                z: q[2],
                w: q[3],
            }
        }
    }
}
fn sample_trans(track: &NmTrack, frame: usize) -> [f32; 3] {
    match &track.translations {
        Some(v) if !v.is_empty() => v[frame.min(v.len() - 1)],
        _ => [
            track.settings.translation[0][0],
            track.settings.translation[1][0],
            track.settings.translation[2][0],
        ],
    }
}
fn sample_scale(track: &NmTrack, frame: usize) -> f32 {
    match &track.scales {
        Some(v) if !v.is_empty() => v[frame.min(v.len() - 1)],
        _ => track.settings.scale[0],
    }
}

/// A sampled pose: 75 parent-space transforms (translation in source inches, rotation xyzw, uniform scale).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NmPose {
    pub translations: Vec<[f32; 3]>,
    pub rotations: Vec<[f32; 4]>,
    pub scales: Vec<f32>,
}

/// Sample a clip at `time` seconds with linear interpolation between frames.
pub fn sample_clip(clip: &NmClip, time: f32) -> NmPose {
    let frames = clip.frame_count.max(1) as usize;
    let t = if clip.duration > 0.0 {
        (time / clip.duration).clamp(0.0, 1.0) * (frames - 1) as f32
    } else {
        0.0
    };
    let i0 = (t.floor() as usize).min(frames - 1);
    let i1 = (i0 + 1).min(frames - 1);
    let f = t - i0 as f32;
    let mut pose = NmPose {
        translations: Vec::with_capacity(clip.tracks.len()),
        rotations: Vec::with_capacity(clip.tracks.len()),
        scales: Vec::with_capacity(clip.tracks.len()),
    };
    for tr in &clip.tracks {
        let a = sample_trans(tr, i0);
        let b = sample_trans(tr, i1);
        pose.translations.push([
            a[0] + (b[0] - a[0]) * f,
            a[1] + (b[1] - a[1]) * f,
            a[2] + (b[2] - a[2]) * f,
        ]);
        let q = qslerp(sample_quat(tr, i0), sample_quat(tr, i1), f);
        pose.rotations.push([q.x, q.y, q.z, q.w]);
        let a = sample_scale(tr, i0);
        let b = sample_scale(tr, i1);
        pose.scales.push(a + (b - a) * f);
    }
    pose
}

/// A bone in the frame of the skeleton: x ahead, y to the left and z up, in inches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub at: [f32; 3],
    pub turn: [f32; 4],
}

/// Characters are not scaled, so that scales are left out.
pub fn placed_bones(nm: &NmSkeleton, pose: &NmPose) -> Vec<Placed> {
    let mut placed: Vec<Placed> = Vec::with_capacity(nm.names.len());
    for i in 0..nm.names.len() {
        let at = pose.translations.get(i).copied().unwrap_or([0.0; 3]);
        let turn = pose.rotations.get(i).copied();
        let turn = quat_norm(turn.unwrap_or([0.0, 0.0, 0.0, 1.0]));
        placed.push(match parent_of(nm, i) {
            Some(parent) => {
                let parent: Placed = placed[parent];
                let out = quat_rotate(parent.turn, at);
                Placed {
                    at: std::array::from_fn(|axis| parent.at[axis] + out[axis]),
                    turn: quat_norm(quat_mul(parent.turn, turn)),
                }
            }
            None => Placed { at, turn },
        });
    }
    placed
}

/// Parents come before their children.
fn parent_of(nm: &NmSkeleton, bone: usize) -> Option<usize> {
    let parent = usize::try_from(*nm.parents.get(bone)?).ok()?;
    (parent < bone).then_some(parent)
}

/// Goes from one pose to another by moving every bone straight to its new place. Where a bone
/// turns half around and its child turns back, blending what each does on its own throws the
/// child far off; this does not.
pub fn blend_placed(nm: &NmSkeleton, a: &NmPose, b: &NmPose, share: f32) -> NmPose {
    let share = share.clamp(0.0, 1.0);
    let bones: Vec<Placed> = placed_bones(nm, a)
        .into_iter()
        .zip(placed_bones(nm, b))
        .map(|(a, b)| Placed {
            at: std::array::from_fn(|axis| a.at[axis] + (b.at[axis] - a.at[axis]) * share),
            turn: quat_slerp(a.turn, b.turn, share),
        })
        .collect();
    let mut pose = blend_nm_pose(a, b, share);
    for (i, bone) in bones.iter().enumerate().take(pose.rotations.len()) {
        let own = match parent_of(nm, i) {
            Some(parent) => {
                let parent = &bones[parent];
                let back = quat_inverse(parent.turn);
                let out = std::array::from_fn(|axis| bone.at[axis] - parent.at[axis]);
                Placed {
                    at: quat_rotate(back, out),
                    turn: quat_norm(quat_mul(back, bone.turn)),
                }
            }
            None => *bone,
        };
        pose.translations[i] = own.at;
        pose.rotations[i] = own.turn;
    }
    pose
}

/// A clip at a time, between its frames as `blend_placed` does.
pub fn sample_clip_placed(nm: &NmSkeleton, clip: &NmClip, seconds: f32) -> NmPose {
    let last = clip.frame_count.max(1) - 1;
    if last == 0 || clip.duration <= 0.0 {
        return sample_clip(clip, 0.0);
    }
    let frame = (seconds / clip.duration).clamp(0.0, 1.0) * last as f32;
    let at = |frame: f32| sample_clip(clip, clip.duration * frame / last as f32);
    let (before, after) = (at(frame.floor()), at(frame.ceil()));
    blend_placed(nm, &before, &after, frame - frame.floor())
}

/// Moves the whole body: first turns it around the up axis, then tips it around `about` (a place
/// after the turn), then shifts it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyMove {
    pub yaw_deg: f32,
    pub about: [f32; 3],
    /// A turn in the frame of the skeleton.
    pub tip: [f32; 4],
    pub shift: [f32; 3],
}

pub fn move_body(nm: &NmSkeleton, pose: &mut NmPose, by: BodyMove) {
    let (sin, cos) = (by.yaw_deg.to_radians() * 0.5).sin_cos();
    let yaw = [0.0, 0.0, sin, cos];
    let tip = quat_norm(by.tip);
    for i in 0..pose.rotations.len().min(pose.translations.len()) {
        if parent_of(nm, i).is_some() {
            continue;
        }
        let at = quat_rotate(yaw, pose.translations[i]);
        let out = quat_rotate(tip, std::array::from_fn(|axis| at[axis] - by.about[axis]));
        pose.translations[i] =
            std::array::from_fn(|axis| by.about[axis] + out[axis] + by.shift[axis]);
        let turn = quat_mul(yaw, quat_norm(pose.rotations[i]));
        pose.rotations[i] = quat_norm(quat_mul(tip, turn));
    }
}

/// Starts a loop of steps at the moment the left foot is highest over the right one, so that
/// the clips of all directions and speeds can be mixed.
fn with_steps_in_time(nm: &NmSkeleton, clip: NmClip) -> NmClip {
    let bone = |name: &str| {
        let mut names = nm.names.iter();
        names.position(|bone| bone.eq_ignore_ascii_case(name))
    };
    let (Some(left), Some(right)) = (bone("ankle_L"), bone("ankle_R")) else {
        return clip;
    };
    // The last frame is the first one again.
    let frames = clip.frame_count.max(1) as usize - 1;
    if frames < 4 || clip.duration <= 0.0 {
        return clip;
    }
    let time = |frame: f32| clip.duration * frame / frames as f32;
    let (mut ahead, mut aside) = (0.0, 0.0);
    for frame in 0..frames {
        let pose = sample_clip(&clip, time(frame as f32));
        let height = |foot| bone_in_skeleton(nm, &pose, foot).0[2];
        let lift = height(left) - height(right);
        let angle = std::f32::consts::TAU * frame as f32 / frames as f32;
        ahead += lift * angle.cos();
        aside += lift * angle.sin();
    }
    if ahead.hypot(aside) < 1e-3 {
        return clip;
    }
    let highest = aside.atan2(ahead) / std::f32::consts::TAU * frames as f32;
    let poses: Vec<NmPose> = (0..=frames)
        .map(|frame| {
            let from = (frame as f32 + highest).rem_euclid(frames as f32);
            sample_clip(&clip, time(from))
        })
        .collect();
    let mut clip = clip;
    for (i, track) in clip.tracks.iter_mut().enumerate() {
        if let Some(rotations) = &mut track.rotations {
            *rotations = poses.iter().map(|pose| pose.rotations[i]).collect();
        }
        if let Some(translations) = &mut track.translations {
            *translations = poses.iter().map(|pose| pose.translations[i]).collect();
        }
        if let Some(scales) = &mut track.scales {
            *scales = poses.iter().map(|pose| pose.scales[i]).collect();
        }
    }
    clip
}

/// Whether a clip is a loop of steps, by its key.
fn is_steps(key: &str) -> bool {
    ["_run", "_walk", "_crouch"].iter().any(|steps| {
        key.find(steps).is_some_and(|at| {
            let rest = &key[at + steps.len()..];
            !key.contains("idle")
                && !key.contains("plant")
                && !key.contains("draw")
                && (rest.is_empty() || rest.starts_with('_'))
        })
    })
}

/// The directions of steps after straight ahead, to the left all the way round. The keys of
/// their clips end like this, and so do their files.
pub const STEP_DIRECTIONS: [&str; 7] = ["nw", "w", "sw", "s", "se", "e", "ne"];

/// A 3x4 row-major affine matrix (glTF frame, metres).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Affine3 {
    pub m: [[f32; 4]; 3],
}

impl Affine3 {
    pub const IDENTITY: Self = Self {
        m: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
    };
    pub fn compose(a: Self, b: Self) -> Self {
        let mut out = [[0.0; 4]; 3];
        for r in 0..3 {
            for c in 0..4 {
                out[r][c] = a.m[r][0] * b.m[0][c]
                    + a.m[r][1] * b.m[1][c]
                    + a.m[r][2] * b.m[2][c]
                    + if c == 3 { a.m[r][3] } else { 0.0 };
            }
        }
        Self { m: out }
    }
    pub fn from_trs(t: [f32; 3], q: [f32; 4], s: f32) -> Self {
        let [x, y, z, w] = q;
        let r00 = 1.0 - 2.0 * (y * y + z * z);
        let r01 = 2.0 * (x * y - z * w);
        let r02 = 2.0 * (x * z + y * w);
        let r10 = 2.0 * (x * y + z * w);
        let r11 = 1.0 - 2.0 * (x * x + z * z);
        let r12 = 2.0 * (y * z - x * w);
        let r20 = 2.0 * (x * z - y * w);
        let r21 = 2.0 * (y * z + x * w);
        let r22 = 1.0 - 2.0 * (x * x + y * y);
        Self {
            m: [
                [r00 * s, r01 * s, r02 * s, t[0]],
                [r10 * s, r11 * s, r12 * s, t[1]],
                [r20 * s, r21 * s, r22 * s, t[2]],
            ],
        }
    }
    pub fn transform_point(&self, p: [f32; 3]) -> [f32; 3] {
        [
            self.m[0][0] * p[0] + self.m[0][1] * p[1] + self.m[0][2] * p[2] + self.m[0][3],
            self.m[1][0] * p[0] + self.m[1][1] * p[1] + self.m[1][2] * p[2] + self.m[1][3],
            self.m[2][0] * p[0] + self.m[2][1] * p[1] + self.m[2][2] * p[2] + self.m[2][3],
        ]
    }
    pub fn transform_dir(&self, p: [f32; 3]) -> [f32; 3] {
        [
            self.m[0][0] * p[0] + self.m[0][1] * p[1] + self.m[0][2] * p[2],
            self.m[1][0] * p[0] + self.m[1][1] * p[1] + self.m[1][2] * p[2],
            self.m[2][0] * p[0] + self.m[2][1] * p[1] + self.m[2][2] * p[2],
        ]
    }
}

/// One bone of the real agent model skeleton (glTF Y-up metres).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelBone {
    pub name: String,
    pub parent: Option<usize>,
    pub rest_translation: [f32; 3],
    pub rest_rotation: [f32; 4],
    pub rest_scale: f32,
}

/// A skinned model skeleton loaded from the real agent GLB (94 bones).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelSkeleton {
    pub bones: Vec<ModelBone>,
    pub inverse_bind: Vec<Affine3>,
}

/// The animation cache: worldmodel NM skeleton plus decoded clips keyed by short name.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AnimationLibrary {
    pub skeleton: Option<NmSkeleton>,
    pub clips: HashMap<String, NmClip>,
    pub failures: Vec<String>,
}

/// A stable clip identifier used by the on-demand animation cache and demand planner.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ClipKey(pub String);

impl ClipKey {
    pub fn new(key: impl Into<String>) -> Self {
        Self(key.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for ClipKey {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

impl From<String> for ClipKey {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// The set of clips needed for the current demo. Constructed from TickStore state and
/// already-deduplicated DemoDocument events; callers must not request clips that never
/// occur in the demo. `missing` records keys without a known VPK path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipDemand {
    pub keys: BTreeSet<ClipKey>,
    pub missing: Vec<String>,
}

impl ClipDemand {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn request(&mut self, key: impl Into<String>) {
        let key = key.into();
        if clip_vpk_path(&key).is_none() {
            if !self.missing.contains(&key) {
                self.missing.push(key);
            }
            return;
        }
        self.keys.insert(ClipKey(key));
    }

    pub fn request_if(&mut self, condition: bool, key: impl Into<String>) {
        if condition {
            self.request(key);
        }
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn contains(&self, key: &str) -> bool {
        self.keys.iter().any(|k| k.0 == key)
    }

    pub fn from_keys(keys: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let mut demand = Self::new();
        for key in keys {
            demand.request(key);
        }
        demand
    }
}

/// Map a short gameplay clip key to its exact VPK path. This mirrors the verified clip
/// set used by `AnimationLibrary::load`, and deliberately includes the one-shot and
/// stance clips needed by D2 (reload/switch/throw/plant/death equivalents).
pub fn clip_vpk_path(key: &str) -> Option<&'static str> {
    let rel = match key {
        "rifle_idle" => "world/rifle/_default_rifle/idle_rifle",
        "rifle_idle_crouch" => "world/rifle/_default_rifle/idle_crouch_rifle",
        "rifle_run" => "world/rifle/_default_rifle/run_n_rifle",
        "rifle_walk" => "world/rifle/_default_rifle/walk_n_rifle",
        "rifle_crouch" => "world/rifle/_default_rifle/crouch_n_rifle",
        "rifle_raw_shoot" => "world/rifle/_default_rifle/shoot_rifle",
        "rifle_inair" => "world/rifle/_default_rifle/inair_stand_rifle",
        "rifle_draw_crouch" => "world/rifle/_default_rifle/crouch_n_rifle",
        "rifle_shoot" | "rifle_fire" => "world/rifle/_default_rifle/shoot_rifle",
        "rifle_jump" => "world/rifle/_default_rifle/jump_stand_rifle",
        "rifle_reload" => "world/rifle/rifle_ak/reload_ak",
        "rifle_draw" | "rifle_switch" => "world/rifle/rifle_ak/draw_ak",
        "rifle_death" => "world/shared/death_chest_a",
        "pistol_idle" => "world/pistol/_default_pistol/idle_pistol",
        "pistol_idle_crouch" => "world/pistol/_default_pistol/idle_crouch_pistol",
        "pistol_run" => "world/pistol/_default_pistol/run_n_pistol",
        "pistol_walk" => "world/pistol/_default_pistol/walk_n_pistol",
        "pistol_crouch" => "world/pistol/_default_pistol/crouch_n_pistol",
        "pistol_shoot" | "pistol_fire" => "world/pistol/pistol_glock/shoot_glock",
        "pistol_jump" => "world/pistol/_default_pistol/jump_stand_pistol",
        "pistol_reload" => "world/pistol/pistol_glock/reload_glock",
        "pistol_draw" | "pistol_switch" => "world/pistol/pistol_glock/draw_glock",
        "pistol_death" => "world/shared/death_chest_b",
        "knife_idle" => "world/knife/_default_knife/idle_knife",
        "knife_idle_crouch" => "world/knife/_default_knife/idle_crouch_knife",
        "knife_run" => "world/knife/_default_knife/run_n_knife",
        "knife_walk" => "world/knife/_default_knife/walk_n_knife",
        "knife_crouch" => "world/knife/_default_knife/crouch_n_knife",
        "knife_jump" => "world/knife/_default_knife/jump_stand_knife",
        "knife_draw" | "knife_switch" => "world/knife/_default_knife/draw_knife",
        "knife_death" => "world/shared/death_gut_a",
        "knife_shoot" => "world/knife/_default_knife/frontswing_knife",
        "knife_reload" => "world/knife/_default_knife/crouch_n_knife",
        "grenade_idle" => "world/grenade/_default_grenade/idle_grenade",
        "grenade_idle_crouch" => "world/grenade/_default_grenade/idle_crouch_grenade",
        "grenade_throw" => "world/grenade/_default_grenade/throw_overhand_grenade",
        "grenade_draw" | "grenade_switch" => "world/grenade/_default_grenade/draw_grenade",
        "grenade_shoot" | "grenade_reload" => {
            "world/grenade/_default_grenade/crouch_throw_far_grenade"
        }
        "c4_idle" => "world/equipment/c4/idle_c4",
        "c4_idle_crouch" => "world/equipment/c4/idle_crouch_c4",
        "c4_plant" => "world/equipment/c4/planting",
        "c4_plant_crouch" => "world/equipment/c4/planting_crouch",
        "c4_draw" | "c4_switch" => "world/equipment/c4/draw_c4",
        _ => return None,
    };
    Some(rel)
}

/// The file of a clip. Some clips, such as standing with a grenade, are stored as changes to
/// another pose, which alone are no pose at all; the game keeps a full version beside them.
fn clip_file(rel: &str, exists: impl Fn(&str) -> bool) -> String {
    let full = format!("animation/anims/{rel}.vnmclip+non_additive.vnmclip_c");
    if exists(&full) {
        full
    } else {
        format!("animation/anims/{rel}.vnmclip_c")
    }
}

/// On-demand animation cache. The 75-bone skeleton is decoded once; individual clips are
/// decoded only when explicitly requested through `ClipDemand`. Failed keys are remembered
/// so a failed VPK read is never retried every frame.
#[derive(Clone, Debug, Default)]
pub struct AnimationCache {
    pub skeleton: Option<NmSkeleton>,
    pub clips: BTreeMap<ClipKey, NmClip>,
    pub failed_keys: BTreeSet<ClipKey>,
    pub requested_count: usize,
    pub loaded_count: usize,
    pub vfs_reads: usize,
}

impl AnimationCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn read_root(vfs: &crate::Vfs, path: &str) -> Result<Value, String> {
        let bytes = vfs.read(path).map_err(|e| e.to_string())?;
        let res = heatel::resource::Resource::parse(&bytes).map_err(|e| e.to_string())?;
        res.data()
            .ok_or_else(|| "resource has no DATA block".to_string())?
            .map_err(|e| e.to_string())
    }

    /// Load/decode the worldmodel skeleton once. Subsequent calls are no-ops.
    pub fn ensure_skeleton(&mut self, vfs: &crate::Vfs) -> Result<(), String> {
        if self.skeleton.is_some() {
            return Ok(());
        }
        let path = "animation/skeletons/characters/worldmodel.vnmskel_c";
        let root = Self::read_root(vfs, path)?;
        let skeleton = decode_skeleton(&root)?;
        self.skeleton = Some(skeleton);
        Ok(())
    }

    /// Request only the keys in `demand`. Already-loaded and previously-failed keys are
    /// skipped, so steady-state calls do no VPK IO. Returns the count newly loaded.
    pub fn request_clips(&mut self, vfs: &crate::Vfs, demand: &ClipDemand) -> usize {
        let _ = self.ensure_skeleton(vfs);
        let mut newly_loaded = 0usize;
        for key in &demand.keys {
            if self.clips.contains_key(key) || self.failed_keys.contains(key) {
                continue;
            }
            self.requested_count += 1;
            let Some(rel) = clip_vpk_path(key.as_str()) else {
                self.failed_keys.insert(key.clone());
                continue;
            };
            let full = clip_file(rel, |path| vfs.exists(path));
            self.vfs_reads += 1;
            match Self::read_root(vfs, &full).and_then(|r| decode_clip(&r, &full)) {
                Ok(clip) => {
                    let clip = match &self.skeleton {
                        Some(nm) if is_steps(key.as_str()) => with_steps_in_time(nm, clip),
                        _ => clip,
                    };
                    self.clips.insert(key.clone(), clip);
                    self.loaded_count += 1;
                    newly_loaded += 1;
                }
                Err(_) => {
                    self.failed_keys.insert(key.clone());
                }
            }
        }
        newly_loaded
    }

    pub fn clip(&self, key: &str) -> Option<&NmClip> {
        self.clips.get(&ClipKey::new(key))
    }

    pub fn get(&self, key: &str) -> Option<&NmClip> {
        self.clip(key)
    }

    pub fn is_failed(&self, key: &str) -> bool {
        self.failed_keys.contains(&ClipKey::new(key))
    }

    /// Resolve a fallback clip in policy order: requested key, same-weapon base clip,
    /// then `rifle_idle` if present.
    pub fn clip_with_fallback<'a>(
        &'a self,
        requested: &str,
        fallback_prefix: &str,
    ) -> Option<&'a NmClip> {
        if let Some(clip) = self.clip(requested) {
            return Some(clip);
        }
        let base = format!("{fallback_prefix}_idle");
        if let Some(clip) = self.clip(&base) {
            return Some(clip);
        }
        self.clip("rifle_idle")
    }

    pub fn clear(&mut self) {
        self.skeleton = None;
        self.clips.clear();
        self.failed_keys.clear();
        self.requested_count = 0;
        self.loaded_count = 0;
        self.vfs_reads = 0;
    }

    /// Convert into the legacy full-map shape for compatibility callers/tests.
    pub fn into_library(self) -> AnimationLibrary {
        AnimationLibrary {
            skeleton: self.skeleton,
            clips: self
                .clips
                .into_iter()
                .map(|(key, clip)| (key.0, clip))
                .collect(),
            failures: self
                .failed_keys
                .into_iter()
                .map(|key| format!("{}: not available", key.0))
                .collect(),
        }
    }
}

/// Continuous lower-body locomotion blend weights. All fields are non-negative and sum to
/// 1; walk/run and stand/crouch transitions use smoothstep rather than hard switches.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LocomotionWeights {
    pub idle: f32,
    pub walk: f32,
    pub run: f32,
    pub crouch_idle: f32,
    pub crouch_walk: f32,
}

impl LocomotionWeights {
    pub fn sum(&self) -> f32 {
        self.idle + self.walk + self.run + self.crouch_idle + self.crouch_walk
    }

    pub fn normalized(mut self) -> Self {
        let sum = self.sum();
        if !sum.is_finite() || sum <= 1e-6 {
            return Self {
                idle: 1.0,
                ..Self::default()
            };
        }
        self.idle /= sum;
        self.walk /= sum;
        self.run /= sum;
        self.crouch_idle /= sum;
        self.crouch_walk /= sum;
        self
    }

    pub fn dominant(&self) -> &'static str {
        let mut best = ("idle", self.idle);
        for (name, value) in [
            ("walk", self.walk),
            ("run", self.run),
            ("crouch_idle", self.crouch_idle),
            ("crouch_walk", self.crouch_walk),
        ] {
            if value > best.1 {
                best = (name, value);
            }
        }
        best.0
    }
}

pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if !x.is_finite() || !edge0.is_finite() || !edge1.is_finite() || (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Compute smooth lower-body weights from horizontal speed (Hammer units/s) and stance.
/// `idle <-> walk <-> run` transitions are continuous; crouch blends smoothly with stand
/// using `crouch_alpha` in [0,1].
pub fn locomotion_weights(speed_hu: f32, crouched: bool) -> LocomotionWeights {
    let speed = if speed_hu.is_finite() {
        speed_hu.abs().min(600.0)
    } else {
        0.0
    };
    let walk_blend = smoothstep(10.0, 65.0, speed);
    let run_blend = smoothstep(120.0, 260.0, speed);
    let idle = (1.0 - walk_blend).max(0.0);
    let walk = walk_blend * (1.0 - run_blend);
    let run = walk_blend * run_blend;
    let crouch_alpha = if crouched { 1.0 } else { 0.0 };
    let crouch_idle = (idle + walk * 0.35) * crouch_alpha;
    let crouch_walk = (walk * 0.65 + run) * crouch_alpha;
    LocomotionWeights {
        idle: idle * (1.0 - crouch_alpha),
        walk: walk * 0.65 * (1.0 - crouch_alpha),
        run: run * (1.0 - crouch_alpha),
        crouch_idle,
        crouch_walk,
    }
    .normalized()
}

fn quat_norm(q: [f32; 4]) -> [f32; 4] {
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if !n.is_finite() || n <= 1e-8 {
        [0.0, 0.0, 0.0, 1.0]
    } else {
        [q[0] / n, q[1] / n, q[2] / n, q[3] / n]
    }
}

fn quat_slerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let a = quat_norm(a);
    let mut b = quat_norm(b);
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if dot < 0.0 {
        b = [-b[0], -b[1], -b[2], -b[3]];
        dot = -dot;
    }
    if dot > 0.9995 {
        return quat_norm([
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
            a[3] + (b[3] - a[3]) * t,
        ]);
    }
    let theta = dot.clamp(-1.0, 1.0).acos();
    let sin = theta.sin();
    if sin.abs() < 1e-6 {
        return a;
    }
    let wa = ((1.0 - t) * theta).sin() / sin;
    let wb = (t * theta).sin() / sin;
    quat_norm([
        a[0] * wa + b[0] * wb,
        a[1] * wa + b[1] * wb,
        a[2] * wa + b[2] * wb,
        a[3] * wa + b[3] * wb,
    ])
}

/// Blend two sampled poses. Translations/scales lerp linearly; rotations use shortest-arc
/// normalized slerp. Missing tracks fall back to identity so mixed skeletons never panic.
pub fn blend_nm_pose(a: &NmPose, b: &NmPose, alpha: f32) -> NmPose {
    let t = if alpha.is_finite() {
        alpha.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let n = a
        .translations
        .len()
        .max(b.translations.len())
        .max(a.rotations.len())
        .max(b.rotations.len())
        .max(a.scales.len())
        .max(b.scales.len());
    let mut out = NmPose {
        translations: Vec::with_capacity(n),
        rotations: Vec::with_capacity(n),
        scales: Vec::with_capacity(n),
    };
    for i in 0..n {
        let at = a.translations.get(i).copied().unwrap_or([0.0; 3]);
        let bt = b.translations.get(i).copied().unwrap_or(at);
        out.translations.push([
            at[0] + (bt[0] - at[0]) * t,
            at[1] + (bt[1] - at[1]) * t,
            at[2] + (bt[2] - at[2]) * t,
        ]);
        let ar = a.rotations.get(i).copied().unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let br = b.rotations.get(i).copied().unwrap_or(ar);
        out.rotations.push(quat_slerp(ar, br, t));
        let asc = a.scales.get(i).copied().unwrap_or(1.0);
        let bsc = b.scales.get(i).copied().unwrap_or(asc);
        out.scales.push(asc + (bsc - asc) * t);
    }
    out
}

/// Bone mask for additive pose layers. By convention mask indices match the pose's bone
/// ordering; an empty mask means all bones. `upper_body_mask` selects spine/chest/neck/head
/// and both arm/hand chains by substring so it works across 75/94-bone skeleton variants.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoneMask {
    pub bones: Vec<usize>,
    pub approximate: bool,
}

impl BoneMask {
    pub fn all() -> Self {
        Self {
            bones: Vec::new(),
            approximate: false,
        }
    }

    pub fn allows(&self, index: usize) -> bool {
        self.bones.is_empty() || self.bones.contains(&index)
    }

    pub fn from_names(names: &[String], upper_body: bool) -> Self {
        let mut bones = Vec::new();
        let mut approximate = true;
        for (i, name) in names.iter().enumerate() {
            let n = name.to_ascii_lowercase();
            let hit = if upper_body {
                n.contains("spine")
                    || n.contains("chest")
                    || n == "neck"
                    || n.contains("neck")
                    || n == "head"
                    || n.contains("head")
                    || n.contains("clavicle")
                    || n.contains("shoulder")
                    || n.contains("arm")
                    || n.contains("hand")
                    || n == "wpn"
            } else {
                n.contains("pelvis")
                    || n.contains("hip")
                    || n.contains("thigh")
                    || n.contains(" calf")
                    || n.contains("calf")
                    || n.contains("leg")
                    || n.contains("foot")
                    || n.contains("ankle")
                    || n.contains("knee")
            };
            if hit {
                bones.push(i);
                approximate = false;
            }
        }
        if upper_body && bones.is_empty() {
            let start = names.len().saturating_sub(names.len() / 2);
            bones.extend(start..names.len());
        }
        Self { bones, approximate }
    }
}

/// Additively layer `additive` onto `base` with a per-bone mask and scalar weight. Rotation
/// composition is base-rotated-by-additive using normalized quaternions; translation and
/// scale are scaled by `weight` before adding. A zero/non-finite weight returns base.
pub fn add_pose(base: &NmPose, additive: &NmPose, weight: f32, mask: &BoneMask) -> NmPose {
    if !weight.is_finite() || weight == 0.0 {
        return base.clone();
    }
    let mut out = base.clone();
    for i in 0..out.translations.len() {
        if !mask.allows(i) {
            continue;
        }
        if let Some(t) = additive.translations.get(i) {
            out.translations[i][0] += t[0] * weight;
            out.translations[i][1] += t[1] * weight;
            out.translations[i][2] += t[2] * weight;
        }
        if let Some(q) = additive.rotations.get(i) {
            let q = quat_norm(*q);
            let a = quat_norm(out.rotations[i]);
            // additive quaternion scaled by weight: identity + weight*(q - identity)
            let scaled = quat_norm([
                q[0] * weight,
                q[1] * weight,
                q[2] * weight,
                1.0 + (q[3] - 1.0) * weight,
            ]);
            out.rotations[i] = quat_norm(quat_mul(a, scaled));
        }
        if let Some(s) = additive.scales.get(i) {
            out.scales[i] += (s - 1.0) * weight;
        }
    }
    out
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

/// What a player's upper body does while the legs stand, walk or run.
#[derive(Clone, Copy, Debug)]
pub enum BodyAction<'a> {
    /// The change since the start of the clip, on top of how the weapon is held already.
    Shake(&'a NmClip, f32),
    /// The clip itself, blended in at its start and out at its end.
    Perform(&'a NmClip, f32),
}

/// `base` with an action of the upper body, and where the hand then holds the weapon.
///
/// The bone of the weapon is not a child of the hand, and stays behind when only the upper body
/// takes another pose. So the weapon is put back to where the clips have it in the right hand.
/// Skeletons without these bones have no such place.
pub fn with_body_action(
    nm: &NmSkeleton,
    base: NmPose,
    action: Option<BodyAction<'_>>,
) -> (NmPose, Option<Affine3>) {
    const BLEND_SECONDS: f32 = 0.15;
    let bone = |name: &str| nm.names.iter().position(|bone| bone == name);
    let (Some(hand), Some(weapon)) = (bone("hand_R"), bone("wpn")) else {
        return (base, None);
    };
    let Some(action) = action else {
        let held_at = nm_globals(nm, &base)[weapon];
        return (base, Some(held_at));
    };
    let in_hand = |pose: &NmPose| {
        let (hand_at, hand_turn) = bone_in_skeleton(nm, pose, hand);
        let (at, turn) = bone_in_skeleton(nm, pose, weapon);
        let back = quat_inverse(hand_turn);
        let offset = std::array::from_fn(|i| at[i] - hand_at[i]);
        (quat_rotate(back, offset), quat_mul(back, turn))
    };
    let mut upper = vec![false; nm.names.len()];
    for (i, name) in nm.names.iter().enumerate() {
        let parent = nm.parents.get(i).and_then(|p| usize::try_from(*p).ok());
        upper[i] = name == "spine_0" || parent.is_some_and(|p| p < i && upper[p]);
    }
    let mut pose = base.clone();
    let (held, held_turn) = in_hand(&base);
    let grip = match action {
        BodyAction::Shake(clip, seconds) => {
            let (start, now) = (sample_clip(clip, 0.0), sample_clip(clip, seconds));
            let bones = pose.rotations.len().min(now.rotations.len());
            for i in (0..bones).filter(|i| upper[*i]) {
                let turned = quat_mul(quat_inverse(start.rotations[i]), now.rotations[i]);
                pose.rotations[i] = quat_norm(quat_mul(pose.rotations[i], turned));
                for axis in 0..3 {
                    pose.translations[i][axis] +=
                        now.translations[i][axis] - start.translations[i][axis];
                }
            }
            let (from, from_turn) = in_hand(&start);
            let (to, to_turn) = in_hand(&now);
            let turned = quat_mul(quat_inverse(from_turn), to_turn);
            (
                std::array::from_fn(|i| held[i] + to[i] - from[i]),
                quat_mul(held_turn, turned),
            )
        }
        BodyAction::Perform(clip, seconds) => {
            let now = sample_clip(clip, seconds);
            let edge = seconds.min(clip.duration - seconds).max(0.0);
            let weight = (edge / BLEND_SECONDS).min(1.0);
            let bones = pose.rotations.len().min(now.rotations.len());
            for i in (0..bones).filter(|i| upper[*i]) {
                pose.rotations[i] = quat_slerp(pose.rotations[i], now.rotations[i], weight);
                for axis in 0..3 {
                    pose.translations[i][axis] +=
                        (now.translations[i][axis] - pose.translations[i][axis]) * weight;
                }
            }
            let (to, to_turn) = in_hand(&now);
            (
                std::array::from_fn(|i| held[i] + (to[i] - held[i]) * weight),
                quat_slerp(held_turn, to_turn, weight),
            )
        }
    };
    let grip = Affine3::from_trs(
        grip.0.map(demosight_domain::hammer_units_to_meters),
        quat_norm(grip.1),
        1.0,
    );
    let held_at = Affine3::compose(nm_globals(nm, &pose)[hand], grip);
    (pose, Some(held_at))
}

/// Bends the back so that the arms, the head and the weapon, which is held at `held_at`, point
/// where the player looks. Down is positive.
pub fn look_up_or_down(
    nm: &NmSkeleton,
    pose: &mut NmPose,
    held_at: Option<Affine3>,
    pitch_deg: f32,
) -> Option<Affine3> {
    /// Part of the way is seen in the arms alone in the game, and far down the head would go
    /// through the chest.
    const SHARE: f32 = 0.85;
    let bone = |name: &str| nm.names.iter().position(|bone| bone == name);
    let back: Vec<usize> = ["spine_1", "spine_2", "spine_3"]
        .into_iter()
        .filter_map(bone)
        .filter(|bone| *bone < pose.rotations.len())
        .collect();
    let Some(chest) = back.last().copied() else {
        return held_at;
    };
    if !pitch_deg.is_finite() {
        return held_at;
    }
    let before = held_at.map(|_| nm_globals(nm, pose)[chest]);
    let angle = pitch_deg.clamp(-89.0, 89.0).to_radians() * SHARE / back.len() as f32;
    // X is ahead and Y to the left.
    let (sin, cos) = (angle * 0.5).sin_cos();
    let bend = [0.0, sin, 0.0, cos];
    for bone in back {
        let (_, turn) = bone_in_skeleton(nm, pose, bone);
        let own = quat_mul(quat_mul(quat_inverse(turn), bend), turn);
        pose.rotations[bone] = quat_norm(quat_mul(pose.rotations[bone], own));
    }
    let after = nm_globals(nm, pose)[chest];
    // The weapon goes with the chest, as the arms do.
    let held_at = Affine3::compose(rigid_inverse(before?), held_at?);
    Some(Affine3::compose(after, held_at))
}

/// Of a turn and a shift without a scale.
fn rigid_inverse(of: Affine3) -> Affine3 {
    let mut inverse = Affine3::IDENTITY;
    for row in 0..3 {
        for column in 0..3 {
            inverse.m[row][column] = of.m[column][row];
        }
        inverse.m[row][3] = -(0..3).map(|i| of.m[i][row] * of.m[i][3]).sum::<f32>();
    }
    inverse
}

/// A bone's place and direction in the frame of the skeleton. Characters are not scaled.
fn bone_in_skeleton(nm: &NmSkeleton, pose: &NmPose, bone: usize) -> ([f32; 3], [f32; 4]) {
    let (mut at, mut turn) = ([0.0; 3], [0.0, 0.0, 0.0, 1.0]);
    let mut next = Some(bone);
    while let Some(i) = next {
        let own = pose
            .rotations
            .get(i)
            .copied()
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let offset = pose.translations.get(i).copied().unwrap_or([0.0; 3]);
        let turned = quat_rotate(quat_norm(own), at);
        at = std::array::from_fn(|axis| offset[axis] + turned[axis]);
        turn = quat_mul(quat_norm(own), turn);
        let parent = nm.parents.get(i).and_then(|p| usize::try_from(*p).ok());
        next = parent.filter(|p| *p < i);
    }
    (at, turn)
}

fn quat_inverse(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

fn quat_rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    Affine3::from_trs([0.0; 3], q, 1.0).transform_dir(v)
}

/// Convert an aim pitch (degrees, +up) to a small additive pose around the model's right
/// axis on the upper-body mask. Creates a zero pose matching the base length so additive
/// layering is safe even when no pitch clip was decoded.
pub fn aim_pitch_pose(base: &NmPose, pitch_deg: f32) -> NmPose {
    let angle = if pitch_deg.is_finite() {
        (pitch_deg.clamp(-89.0, 89.0)).to_radians() * 0.35
    } else {
        0.0
    };
    let (s, c) = (angle * 0.5).sin_cos();
    let q = [s, 0.0, 0.0, c];
    NmPose {
        translations: vec![[0.0; 3]; base.translations.len()],
        rotations: vec![q; base.rotations.len()],
        scales: vec![1.0; base.scales.len()],
    }
}

/// Local transform of a bone attachment expressed as an Affine3 in glTF metres. This is
/// the renderer-facing weapon hand anchor; callers use `AttachmentTransform::matrix()`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AttachmentTransform {
    pub bone_index: Option<usize>,
    pub matrix: Affine3,
}

impl AttachmentTransform {
    pub fn matrix(&self) -> [[f32; 4]; 3] {
        self.matrix.m
    }
}

/// Find the first preferred bone present in the NM skeleton (exact, then case-insensitive),
/// then evaluate its global transform from the sampled pose. Preferred order typically
/// starts with `"wpn"` then hand aliases such as `hand_r`/`righthand`.
pub fn attachment_transform(
    nm: &NmSkeleton,
    pose: &NmPose,
    preferred_bones: &[&str],
) -> Option<AttachmentTransform> {
    let mut found = None;
    for preferred in preferred_bones {
        if let Some(i) = nm.names.iter().position(|name| name == preferred) {
            found = Some(i);
            break;
        }
        if let Some(i) = nm
            .names
            .iter()
            .position(|name| name.eq_ignore_ascii_case(preferred))
        {
            found = Some(i);
            break;
        }
    }
    let index = found?;
    Some(AttachmentTransform {
        bone_index: Some(index),
        matrix: nm_globals(nm, pose)[index],
    })
}

/// Takes a weapon model, as exported by heatel, to the frame of the bone that holds it.
///
/// `attachment_transform` gives that bone's place in a posed player; composed with this, it
/// places the weapon in the player's hands. Weapons without a skeleton are held at their origin.
pub fn weapon_grip(glb: &[u8]) -> Affine3 {
    // The inverse of the rotation that `nm_globals` starts with.
    let from_gltf = Affine3::from_trs([0.0; 3], [0.5, 0.5, 0.5, 0.5], 1.0);
    parse_model_skeleton_from_glb(glb)
        .and_then(|skeleton| {
            let bone = |found: fn(&ModelBone) -> bool| skeleton.bones.iter().position(found);
            let held_by = bone(|bone| bone.name == "weapon");
            let root = bone(|bone| bone.parent.is_none());
            skeleton.inverse_bind.get(held_by.or(root)?).copied()
        })
        .unwrap_or(from_gltf)
}

/// Where a weapon is held in first person, relative to the eye, when its own clip is missing:
/// the place the idle clips of the AK-47 and the Glock have it.
pub fn resting_first_person_weapon(pistol: bool) -> Affine3 {
    let at = if pistol {
        [17.2, -2.8, -2.3]
    } else {
        [14.8, -5.2, -2.5]
    };
    Affine3::compose(
        Affine3::from_trs([0.0; 3], [-0.5, -0.5, -0.5, 0.5], 1.0),
        Affine3::from_trs(
            at.map(demosight_domain::hammer_units_to_meters),
            [0.0, 0.0, 0.0, 1.0],
            1.0,
        ),
    )
}

/// The skinning palette of a model whose bones are not joined like those of `nm`, such as an
/// agent's arms on the first-person skeleton. Every bone that `nm` also has goes where `nm` has
/// it; the others keep their place on their parent.
pub fn skin_palette_by_name(
    nm: &NmSkeleton,
    pose: &NmPose,
    model: &ModelSkeleton,
) -> Vec<[[f32; 4]; 3]> {
    skin_by_name(nm, &nm_globals(nm, pose), model, Affine3::IDENTITY)
}

fn skin_by_name(
    nm: &NmSkeleton,
    posed: &[Affine3],
    model: &ModelSkeleton,
    origin: Affine3,
) -> Vec<[[f32; 4]; 3]> {
    let mut globals: Vec<Affine3> = Vec::with_capacity(model.bones.len());
    for (index, bone) in model.bones.iter().enumerate() {
        let own = nm
            .names
            .iter()
            .position(|name| *name == bone.name)
            .or_else(|| {
                // Dual Berettas' model names its holster root `elite_holster`, while its first-person
                // secondary clips drive it as `eholster` (scaled to 0.0001 to hide it).
                (bone.name == "elite_holster")
                    .then(|| nm.names.iter().position(|name| name == "eholster"))
                    .flatten()
            });
        globals.push(own.map_or_else(
            || {
                let local =
                    Affine3::from_trs(bone.rest_translation, bone.rest_rotation, bone.rest_scale);
                match bone.parent {
                    Some(parent) if parent < index => Affine3::compose(globals[parent], local),
                    _ => Affine3::compose(origin, local),
                }
            },
            |own| posed[own],
        ));
    }
    globals
        .iter()
        .zip(&model.inverse_bind)
        .map(|(global, inverse)| Affine3::compose(*global, *inverse).m)
        .collect()
}

/// The palette of a weapon whose parts move, such as the magazine during a reload.
///
/// `held_at` is the place of the bone that holds it, from `attachment_transform`; `pose` is one of
/// the weapon's own skeleton `parts`. Bones that are not in it stay as they are in the model;
/// without the first one, `parts` belong to something else.
pub fn weapon_palette(
    held_at: Affine3,
    parts: &NmSkeleton,
    pose: &NmPose,
    model: &ModelSkeleton,
) -> Option<Vec<[[f32; 4]; 3]>> {
    let root = model.bones.iter().find(|bone| bone.parent.is_none())?;
    parts
        .names
        .contains(&root.name)
        .then(|| skin_by_name(parts, &globals_from(held_at, parts, pose), model, held_at))
}

/// Every NM bone's transform in the model's glTF frame (Y up, metres), at `pose`.
fn nm_globals(nm: &NmSkeleton, pose: &NmPose) -> Vec<Affine3> {
    // NM poses are in Source's frame; the root gets the same rotation heatel gives the model
    // skeleton, for its position as well as its direction.
    let to_gltf = Affine3::from_trs([0.0; 3], [-0.5, -0.5, -0.5, 0.5], 1.0);
    globals_from(to_gltf, nm, pose)
}

fn globals_from(origin: Affine3, nm: &NmSkeleton, pose: &NmPose) -> Vec<Affine3> {
    let mut globals: Vec<Affine3> = Vec::with_capacity(nm.names.len());
    for i in 0..nm.names.len() {
        let t = pose.translations.get(i).copied().unwrap_or([0.0; 3]);
        let q = pose
            .rotations
            .get(i)
            .copied()
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let s = pose.scales.get(i).copied().unwrap_or(1.0);
        let local = Affine3::from_trs(
            t.map(demosight_domain::hammer_units_to_meters),
            quat_norm(q),
            s,
        );
        let parent = nm
            .parents
            .get(i)
            .and_then(|&p| usize::try_from(p).ok())
            .filter(|&p| p < i);
        globals.push(match parent {
            Some(p) => Affine3::compose(globals[p], local),
            None => Affine3::compose(origin, local),
        });
    }
    globals
}

/// Stable per-player phase offset in [0, 1), derived only from a player's display key.
/// Identical ids always get the same phase; nearby ids get well-distributed phases.
pub fn player_phase_offset(player_key: &str) -> f32 {
    let bytes = player_key.as_bytes();
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    // Mix high bits down before taking the fractional phase.
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(0xff51_afd7_ed55_8ccd);
    hash ^= hash >> 33;
    (hash as f64 / (u64::MAX as f64 + 1.0)) as f32
}

/// Reference ground speed (Hammer units/s) at which a locomotion clip plays at 1.0x.
pub const LOCOMOTION_REFERENCE_SPEED: f32 = 250.0;

/// Scale a looping animation's playback speed by actual movement speed. Idle remains
/// 1.0x so breathing/pose clips do not freeze; zero/negative/non-finite speeds clamp to
/// `min_speed`; unreasonably large speeds clamp to `max_speed`, avoiding animation blow-ups.
pub fn speed_scaled_playback_rate(actual_speed: f32, reference_speed: f32) -> f32 {
    let reference = if reference_speed.is_finite() && reference_speed > 0.0 {
        reference_speed
    } else {
        LOCOMOTION_REFERENCE_SPEED
    };
    if !actual_speed.is_finite() || actual_speed <= 0.0 {
        return 0.0;
    }
    (actual_speed.abs() / reference).clamp(0.05, 4.0)
}

/// Compute the loop sample time for a player. `looping` animation uses the speed-scaled
/// rate and a stable per-player phase offset; non-looping clips are clamped to duration.
pub fn looping_sample_time(
    clip_time_seconds: f32,
    duration: f32,
    actual_speed: f32,
    player_key: &str,
) -> f32 {
    let duration = if duration.is_finite() && duration > 0.0 {
        duration
    } else {
        0.05
    };
    let rate = speed_scaled_playback_rate(actual_speed, LOCOMOTION_REFERENCE_SPEED);
    let phase = player_phase_offset(player_key);
    if rate <= 0.0 {
        // Paused/zero-speed: hold a stable, non-frozen idle pose (breathing differs per player).
        return (phase * duration).rem_euclid(duration);
    }
    (clip_time_seconds * rate + phase * duration).rem_euclid(duration)
}

/// Where in its loop, 0 to 1, a clip is `seconds` after it was at `phase`. The steps so far are
/// kept when the speed changes, so the legs of a player who slows down do not jump. Negative
/// seconds play it backwards.
pub fn advance_loop_phase(phase: f32, seconds: f32, duration: f32, actual_speed: f32) -> f32 {
    let rate = speed_scaled_playback_rate(actual_speed, LOCOMOTION_REFERENCE_SPEED);
    let next = phase + seconds * rate / duration.max(0.05);
    if next.is_finite() {
        next.rem_euclid(1.0)
    } else {
        phase
    }
}

/// Normalized [0,1] phase for a player, matching `player_phase_offset` (test helper).
pub fn normalized_phase(player_key: &str) -> f32 {
    player_phase_offset(player_key)
}
/// Resolve the model bone that corresponds to an NM bone name. Models exported by heatel
/// can contain 86–94 joints depending on the agent, so never assume the NM index is the
/// model index; resolve by name and fall back to the same index only when names are absent.
fn resolve_model_bone_index(
    model: &ModelSkeleton,
    nm_name: &str,
    nm_index: usize,
) -> Option<usize> {
    model
        .bones
        .iter()
        .position(|bone| !bone.name.is_empty() && bone.name == nm_name)
        .or_else(|| {
            (nm_index < model.bones.len() && model.bones[nm_index].name.is_empty())
                .then_some(nm_index)
        })
}

/// Collect the model joint indices referenced by each NM bone through exact bone-name
/// matches. A model bone absent from the NM skeleton is left at its bind pose by callers.
fn nm_to_model_bone_map(nm: &NmSkeleton, model: &ModelSkeleton) -> Vec<Option<usize>> {
    nm.names
        .iter()
        .enumerate()
        .map(|(i, name)| resolve_model_bone_index(model, name, i))
        .collect()
}

/// Evaluate a sampled NM pose into skinning matrices for the 94-bone model skeleton.
///
/// The NM skeleton's global transforms are in the model's glTF frame (verified
/// against the exported bind pose); bones absent from NM keep their model bind
/// local under their (possibly animated) parent. Root motion translation is
/// ignored: the player position is the anchor and clips are played in place.
pub fn skin_palette(nm: &NmSkeleton, pose: &NmPose, model: &ModelSkeleton) -> Vec<[[f32; 4]; 3]> {
    // NM poses are in Source's frame; apply the same root TO_GLTF rotation heatel uses
    // for the model skeleton, then evaluate both hierarchies in glTF's Y-up frame.
    let to_gltf = [-0.5_f32, -0.5, -0.5, 0.5];
    let qmul = |a: [f32; 4], b: [f32; 4]| -> [f32; 4] {
        [
            a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
            a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
            a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
            a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
        ]
    };
    let qrot = |q: [f32; 4], v: [f32; 3]| -> [f32; 3] {
        let [x, y, z, w] = q;
        let t = [
            2.0 * (y * v[2] - z * v[1]),
            2.0 * (z * v[0] - x * v[2]),
            2.0 * (x * v[1] - y * v[0]),
        ];
        [
            v[0] + w * t[0] + (y * t[2] - z * t[1]),
            v[1] + w * t[1] + (z * t[0] - x * t[2]),
            v[2] + w * t[2] + (x * t[1] - y * t[0]),
        ]
    };
    // Resolve each NM bone to a model bone by name. Models with fewer than 94 joints
    // (86/91/94 depending on agent) do not share the NM skeleton's joint ordering, so
    // never index the NM pose directly into the model skeleton.
    let bone_map = nm_to_model_bone_map(nm, model);
    let mut globals = vec![Affine3::IDENTITY; model.bones.len()];
    for (mi, mb) in model.bones.iter().enumerate() {
        let bind_local = Affine3::from_trs(mb.rest_translation, mb.rest_rotation, mb.rest_scale);
        let local = if let Some(ni) = bone_map.iter().position(|mapped| *mapped == Some(mi)) {
            let nm_parent = nm.parents.get(ni).copied().unwrap_or(-1);
            let parent_ok = match (mb.parent, nm_parent) {
                (Some(p), np) if np >= 0 => nm
                    .names
                    .get(np as usize)
                    .is_some_and(|name| name == &model.bones[p].name),
                (None, np) => np < 0,
                _ => false,
            };
            // The mesh skeleton's wpn helper bone is a placeholder bind (its exported rest pose
            // is zeroed); the NM skeleton's wpn is the real weapon attachment. Keep the mesh bind
            // for that helper so the reference pose is the identity skinning matrix.
            if parent_ok && mb.name != "wpn" {
                let t = pose.translations.get(ni).copied().unwrap_or([0.0; 3]);
                let q = pose
                    .rotations
                    .get(ni)
                    .copied()
                    .unwrap_or([0.0, 0.0, 0.0, 1.0]);
                let s = pose.scales.get(ni).copied().unwrap_or(1.0);
                if nm_parent < 0 {
                    Affine3::from_trs(
                        qrot(to_gltf, t.map(demosight_domain::hammer_units_to_meters)),
                        qmul(to_gltf, q),
                        s,
                    )
                } else {
                    Affine3::from_trs(t.map(demosight_domain::hammer_units_to_meters), q, s)
                }
            } else {
                bind_local
            }
        } else {
            bind_local
        };
        globals[mi] = match mb.parent {
            Some(p) if p < mi => Affine3::compose(globals[p], local),
            _ => local,
        };
    }
    model
        .bones
        .iter()
        .enumerate()
        .map(|(i, _)| Affine3::compose(globals[i], model.inverse_bind[i]).m)
        .collect()
}

impl AnimationLibrary {
    pub fn clip(&self, key: &str) -> Option<&NmClip> {
        self.clips.get(key)
    }

    /// Load the worldmodel skeleton and the gameplay clips from the mounted CS2 VFS.
    pub fn load(vfs: &crate::Vfs) -> Self {
        let mut out = Self::default();
        let read_root = |path: &str| -> Result<Value, String> {
            let bytes = vfs.read(path).map_err(|e| e.to_string())?;
            let res = heatel::resource::Resource::parse(&bytes).map_err(|e| e.to_string())?;
            res.data()
                .ok_or_else(|| "resource has no DATA block".to_string())?
                .map_err(|e| e.to_string())
        };
        match read_root("animation/skeletons/characters/worldmodel.vnmskel_c")
            .and_then(|r| decode_skeleton(&r))
        {
            Ok(s) => out.skeleton = Some(s),
            Err(e) => {
                out.failures.push(format!("skeleton: {e}"));
                return out;
            }
        }
        let clips: &[(&str, &str)] = &[
            ("rifle_idle", "world/rifle/_default_rifle/idle_rifle"),
            (
                "rifle_idle_crouch",
                "world/rifle/_default_rifle/idle_crouch_rifle",
            ),
            ("rifle_run", "world/rifle/_default_rifle/run_n_rifle"),
            ("rifle_walk", "world/rifle/_default_rifle/walk_n_rifle"),
            ("rifle_crouch", "world/rifle/_default_rifle/crouch_n_rifle"),
            ("rifle_shoot", "world/rifle/_default_rifle/shoot_rifle"),
            ("rifle_jump", "world/rifle/_default_rifle/jump_stand_rifle"),
            ("pistol_idle", "world/pistol/_default_pistol/idle_pistol"),
            (
                "pistol_idle_crouch",
                "world/pistol/_default_pistol/idle_crouch_pistol",
            ),
            ("pistol_run", "world/pistol/_default_pistol/run_n_pistol"),
            ("pistol_walk", "world/pistol/_default_pistol/walk_n_pistol"),
            (
                "pistol_crouch",
                "world/pistol/_default_pistol/crouch_n_pistol",
            ),
            (
                "pistol_jump",
                "world/pistol/_default_pistol/jump_stand_pistol",
            ),
            ("knife_idle", "world/knife/_default_knife/idle_knife"),
            (
                "knife_idle_crouch",
                "world/knife/_default_knife/idle_crouch_knife",
            ),
            ("knife_run", "world/knife/_default_knife/run_n_knife"),
            ("knife_walk", "world/knife/_default_knife/walk_n_knife"),
            ("knife_crouch", "world/knife/_default_knife/crouch_n_knife"),
            ("knife_jump", "world/knife/_default_knife/jump_stand_knife"),
            (
                "grenade_idle",
                "world/grenade/_default_grenade/idle_grenade",
            ),
            (
                "grenade_idle_crouch",
                "world/grenade/_default_grenade/idle_crouch_grenade",
            ),
            (
                "grenade_throw",
                "world/grenade/_default_grenade/crouch_throw_far_grenade",
            ),
            (
                "grenade_run",
                "world/grenade/_default_grenade/run_n_grenade",
            ),
            (
                "grenade_walk",
                "world/grenade/_default_grenade/walk_n_grenade",
            ),
            (
                "grenade_crouch",
                "world/grenade/_default_grenade/crouch_n_grenade",
            ),
            ("c4_run", "world/equipment/c4/run_n_c4"),
            ("c4_walk", "world/equipment/c4/walk_n_c4"),
            ("c4_crouch", "world/equipment/c4/crouch_n_c4"),
            ("c4_idle", "world/equipment/c4/idle_c4"),
            ("c4_idle_crouch", "world/equipment/c4/idle_crouch_c4"),
            ("c4_plant", "world/equipment/c4/planting"),
            ("c4_plant_crouch", "world/equipment/c4/planting_crouch"),
            ("death_chest_a", "world/shared/death_chest_a"),
            ("death_gut_a", "world/shared/death_gut_a"),
            ("death_gut_b", "world/shared/death_gut_b"),
            ("death_lowviolence", "world/shared/death_lowviolence"),
            ("death_rshoulder", "world/shared/death_rshoulder"),
        ];
        let mut clips: Vec<(String, String)> = clips
            .iter()
            .map(|(key, path)| ((*key).to_string(), (*path).to_string()))
            .collect();
        for hold in ["rifle", "pistol", "knife"] {
            for steps in ["run", "walk", "crouch"] {
                clips.extend(STEP_DIRECTIONS.map(|to| {
                    let path = format!("world/{hold}/_default_{hold}/{steps}_{to}_{hold}");
                    (format!("{hold}_{steps}_{to}"), path)
                }));
            }
        }
        for (key, path) in clips {
            let full = clip_file(&path, |path| vfs.exists(path));
            match read_root(&full).and_then(|r| decode_clip(&r, &full)) {
                Ok(clip) => {
                    let clip = match &out.skeleton {
                        Some(nm) if is_steps(&key) => with_steps_in_time(nm, clip),
                        _ => clip,
                    };
                    out.clips.insert(key, clip);
                }
                Err(e) => out.failures.push(format!("{key}: {e}")),
            }
        }
        out
    }
}

/// Parse the 94-bone skeleton from the heatel-exported agent GLB (nodes + skin + inverse bind matrices).
pub fn parse_model_skeleton_from_glb(glb: &[u8]) -> Option<ModelSkeleton> {
    if glb.len() < 20 || &glb[0..4] != b"glTF" {
        return None;
    }
    let json_len = u32::from_le_bytes(glb[12..16].try_into().ok()?) as usize;
    let json_end = 20usize.checked_add(json_len)?;
    if json_end > glb.len() {
        return None;
    }
    let doc: serde_json::Value = serde_json::from_slice(&glb[20..json_end]).ok()?;
    let mut bin = &[][..];
    let mut at = json_end;
    while at + 8 <= glb.len() {
        let len = u32::from_le_bytes(glb[at..at + 4].try_into().ok()?) as usize;
        let kind = &glb[at + 4..at + 8];
        let start = at + 8;
        let end = start.checked_add(len)?;
        if end > glb.len() {
            break;
        }
        if kind == b"BIN\0" {
            bin = &glb[start..end];
            break;
        }
        at = end;
    }
    let nodes = doc.get("nodes")?.as_array()?;
    let skin = doc.get("skins")?.as_array()?.first()?;
    let joints: Vec<usize> = skin
        .get("joints")?
        .as_array()?
        .iter()
        .filter_map(|v| v.as_u64().map(|x| x as usize))
        .collect();
    let accessors = doc.get("accessors")?.as_array()?;
    let views = doc.get("bufferViews")?.as_array()?;
    let ibm_acc = accessors.get(skin.get("inverseBindMatrices")?.as_u64()? as usize)?;
    let view = views.get(ibm_acc.get("bufferView")?.as_u64()? as usize)?;
    let off = view.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize
        + ibm_acc
            .get("byteOffset")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
    let stride = view
        .get("byteStride")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize)
        .unwrap_or(64);
    let count = ibm_acc.get("count")?.as_u64()? as usize;
    let ibm_bytes = count
        .checked_sub(1)
        .and_then(|last| last.checked_mul(stride))
        .and_then(|last_off| last_off.checked_add(64))
        .and_then(|need| off.checked_add(need));
    if count != joints.len() || (count > 0 && ibm_bytes.is_none_or(|end| end > bin.len())) {
        return None;
    }
    let mut parent_node = vec![usize::MAX; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        if let Some(children) = n.get("children").and_then(|v| v.as_array()) {
            for c in children {
                if let Some(ci) = c.as_u64()
                    && (ci as usize) < nodes.len()
                {
                    parent_node[ci as usize] = i;
                }
            }
        }
    }
    let node_to_bone: HashMap<usize, usize> =
        joints.iter().enumerate().map(|(b, &n)| (n, b)).collect();
    let mut bones = Vec::with_capacity(joints.len());
    let mut inverse_bind = Vec::with_capacity(joints.len());
    for (b, &node) in joints.iter().enumerate() {
        let n = nodes.get(node)?;
        let t = n.get("translation").and_then(|v| v.as_array());
        let r = n.get("rotation").and_then(|v| v.as_array());
        let sc = n
            .get("scale")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0) as f32;
        let rest_translation = [
            t.and_then(|a| a.first())
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
            t.and_then(|a| a.get(1))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
            t.and_then(|a| a.get(2))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
        ];
        let rest_rotation = [
            r.and_then(|a| a.first())
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
            r.and_then(|a| a.get(1))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
            r.and_then(|a| a.get(2))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
            r.and_then(|a| a.get(3))
                .and_then(|v| v.as_f64())
                .unwrap_or(1.0) as f32,
        ];
        let parent = node_to_bone.get(&parent_node[node]).copied();
        bones.push(ModelBone {
            name: n
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            parent,
            rest_translation,
            rest_rotation,
            rest_scale: sc,
        });
        let base = off + b * stride;
        let mut m = [[0.0f32; 4]; 3];
        for (row, out_row) in m.iter_mut().enumerate() {
            for (col, out) in out_row.iter_mut().enumerate() {
                let at = base + (col * 4 + row) * 4;
                *out = f32::from_le_bytes(bin[at..at + 4].try_into().ok()?);
            }
        }
        inverse_bind.push(Affine3 { m });
    }
    Some(ModelSkeleton {
        bones,
        inverse_bind,
    })
}

/// Evaluate the NM skeleton's reference pose through the same pipeline, for bind-pose verification.
pub fn reference_pose(nm: &NmSkeleton) -> NmPose {
    NmPose {
        translations: nm
            .refs
            .iter()
            .map(|r| [r[0] as f32, r[1] as f32, r[2] as f32])
            .collect(),
        rotations: nm
            .refs
            .iter()
            .map(|r| [r[4] as f32, r[5] as f32, r[6] as f32, r[7] as f32])
            .collect(),
        scales: nm.refs.iter().map(|r| r[3] as f32).collect(),
    }
}

/// Per-bone bind-pose error, sorted worst first, for calibrating the NM -> mesh skeleton mapping.
pub fn bind_pose_errors(
    nm: &NmSkeleton,
    model: &ModelSkeleton,
) -> Vec<(String, f32, [f32; 4], [f32; 4])> {
    let pose = reference_pose(nm);
    let palette = skin_palette(nm, &pose, model);
    let mut out = Vec::new();
    for (i, p) in palette.iter().enumerate() {
        let t = [p[0][3], p[1][3], p[2][3]];
        let err = t[0].abs().max(t[1].abs()).max(t[2].abs());
        if err > 0.02 {
            // Translation and scale/rotation diagonal to see whether the bone is at bind orientation.
            let nm_local = nm
                .names
                .iter()
                .position(|n| n == &model.bones[i].name)
                .map(|ni| (pose.translations[ni], pose.rotations[ni]));
            let r = nm_local.map(|(_, q)| q).unwrap_or([0.0; 4]);
            let nt = nm_local.map(|(t, _)| t).unwrap_or([0.0; 3]);
            out.push((
                model.bones[i].name.clone(),
                err,
                [t[0], t[1], t[2], 0.0],
                [r[0], r[1], r[2], r[3]],
            ));
            let _ = nt;
        }
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

/// Maximum distance (metres) between the bind-pose globals of the model and the NM reference pose.
pub fn bind_pose_error(nm: &NmSkeleton, model: &ModelSkeleton) -> f32 {
    let pose = reference_pose(nm);
    let palette = skin_palette(nm, &pose, model);
    let _ = &palette;
    let pose2 = reference_pose(nm);
    let mut worst = (String::new(), 0.0f32);
    let mut nm_g = vec![Affine3::IDENTITY; nm.names.len()];
    let to_gltf = [-0.5_f32, -0.5, -0.5, 0.5];
    let qmul = |a: [f32; 4], b: [f32; 4]| -> [f32; 4] {
        [
            a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
            a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
            a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
            a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
        ]
    };
    let qrot = |q: [f32; 4], v: [f32; 3]| -> [f32; 3] {
        let [x, y, z, w] = q;
        let t = [
            2.0 * (y * v[2] - z * v[1]),
            2.0 * (z * v[0] - x * v[2]),
            2.0 * (x * v[1] - y * v[0]),
        ];
        [
            v[0] + w * t[0] + (y * t[2] - z * t[1]),
            v[1] + w * t[1] + (z * t[0] - x * t[2]),
            v[2] + w * t[2] + (x * t[1] - y * t[0]),
        ]
    };
    for i in 0..nm.names.len() {
        let p = nm.parents[i];
        let t = pose2.translations[i];
        let q = pose2.rotations[i];
        let s = pose2.scales[i];
        let (lt, lq) = if p < 0 {
            (
                qrot(to_gltf, t.map(demosight_domain::hammer_units_to_meters)),
                qmul(to_gltf, q),
            )
        } else {
            (t.map(demosight_domain::hammer_units_to_meters), q)
        };
        let l = Affine3::from_trs(lt, lq, s);
        nm_g[i] = if p >= 0 {
            Affine3::compose(nm_g[p as usize], l)
        } else {
            l
        };
    }
    let mut globals = vec![Affine3::IDENTITY; model.bones.len()];
    for (mi, mb) in model.bones.iter().enumerate() {
        let bind_local = Affine3::from_trs(mb.rest_translation, mb.rest_rotation, mb.rest_scale);
        let local = if let Some(ni) = nm.names.iter().position(|n| n == &mb.name) {
            let nm_parent = nm.parents[ni];
            let parent_ok = match (mb.parent, nm_parent) {
                (Some(p), np) if np >= 0 => nm
                    .names
                    .get(np as usize)
                    .is_some_and(|n| n == &model.bones[p].name),
                (None, np) => np < 0,
                _ => false,
            };
            if parent_ok && mb.name != "wpn" {
                let t = pose2.translations[ni];
                let q = pose2.rotations[ni];
                let s = pose2.scales[ni];
                if nm_parent < 0 {
                    Affine3::from_trs(
                        qrot(to_gltf, t.map(demosight_domain::hammer_units_to_meters)),
                        qmul(to_gltf, q),
                        s,
                    )
                } else {
                    Affine3::from_trs(t.map(demosight_domain::hammer_units_to_meters), q, s)
                }
            } else {
                bind_local
            }
        } else {
            bind_local
        };
        globals[mi] = match mb.parent {
            Some(p) if p < mi => Affine3::compose(globals[p], local),
            _ => local,
        };
    }
    for (i, mb) in model.bones.iter().enumerate() {
        let want = Affine3::compose(globals[i], model.inverse_bind[i]);
        let err = (want.m[0][3])
            .abs()
            .max(want.m[1][3].abs())
            .max(want.m[2][3].abs());
        if err > worst.1 {
            worst = (mb.name.clone(), err);
        }
        let _ = &palette;
    }
    if worst.1 > 0.02 {
        eprintln!("bind translation worst {} {:.3}", worst.0, worst.1);
    }
    worst.1
}

/// Diagnostic version of the GLB skeleton parse returning the failing stage.
pub fn parse_model_skeleton_from_glb_debug(glb: &[u8]) -> Result<ModelSkeleton, String> {
    if glb.len() < 20 || &glb[0..4] != b"glTF" {
        return Err("not gltf".into());
    }
    let json_len = u32::from_le_bytes(
        glb[12..16]
            .try_into()
            .map_err(|e: std::array::TryFromSliceError| e.to_string())?,
    ) as usize;
    let json_end = 20usize.checked_add(json_len).ok_or("json end overflow")?;
    if json_end > glb.len() {
        return Err("json chunk out of bounds".into());
    }
    let doc: serde_json::Value =
        serde_json::from_slice(&glb[20..json_end]).map_err(|e| e.to_string())?;
    let mut bin = &[][..];
    let mut at = json_end;
    while at + 8 <= glb.len() {
        let len = u32::from_le_bytes(
            glb[at..at + 4]
                .try_into()
                .map_err(|e: std::array::TryFromSliceError| e.to_string())?,
        ) as usize;
        let kind = &glb[at + 4..at + 8];
        let start = at + 8;
        let end = start.checked_add(len).ok_or("chunk overflow")?;
        if end > glb.len() {
            return Err("bin chunk out of bounds".into());
        }
        if kind == b"BIN\0" {
            bin = &glb[start..end];
            break;
        }
        at = end;
    }
    if bin.is_empty() {
        return Err("no bin".into());
    }
    let nodes = doc
        .get("nodes")
        .and_then(|v| v.as_array())
        .ok_or("no nodes")?;
    let skin = doc
        .get("skins")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .ok_or("no skin")?;
    let joints: Vec<usize> = skin
        .get("joints")
        .and_then(|v| v.as_array())
        .ok_or("no joints")?
        .iter()
        .filter_map(|v| v.as_u64().map(|x| x as usize))
        .collect();
    let accessors = doc
        .get("accessors")
        .and_then(|v| v.as_array())
        .ok_or("no accessors")?;
    let views = doc
        .get("bufferViews")
        .and_then(|v| v.as_array())
        .ok_or("no views")?;
    let ibm_idx = skin
        .get("inverseBindMatrices")
        .and_then(|v| v.as_u64())
        .ok_or("no ibm")? as usize;
    let ibm_acc = accessors.get(ibm_idx).ok_or("no ibm acc")?;
    let view = views
        .get(
            ibm_acc
                .get("bufferView")
                .and_then(|v| v.as_u64())
                .ok_or("no view idx")? as usize,
        )
        .ok_or("no view")?;
    let off = view.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize
        + ibm_acc
            .get("byteOffset")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
    let count = ibm_acc
        .get("count")
        .and_then(|v| v.as_u64())
        .ok_or("no count")? as usize;
    let stride = view
        .get("byteStride")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize)
        .unwrap_or(64);
    if count != joints.len() {
        return Err(format!("count {count} != joints {}", joints.len()));
    }
    if off + count.saturating_sub(1) * stride + 64 > bin.len() {
        return Err(format!(
            "ibm out of bin off={off} count={count} stride={stride} bin={}",
            bin.len()
        ));
    }
    let mut parent_node = vec![usize::MAX; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        if let Some(children) = n.get("children").and_then(|v| v.as_array()) {
            for c in children {
                if let Some(ci) = c.as_u64()
                    && (ci as usize) < nodes.len()
                {
                    parent_node[ci as usize] = i;
                }
            }
        }
    }
    let node_to_bone: HashMap<usize, usize> =
        joints.iter().enumerate().map(|(b, &n)| (n, b)).collect();
    let mut bones = Vec::with_capacity(joints.len());
    let mut inverse_bind = Vec::with_capacity(joints.len());
    for (b, &node) in joints.iter().enumerate() {
        let n = nodes.get(node).ok_or("node missing")?;
        let t = n.get("translation").and_then(|v| v.as_array());
        let r = n.get("rotation").and_then(|v| v.as_array());
        let sc = n
            .get("scale")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0) as f32;
        let rest_translation = [
            t.and_then(|a| a.first())
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
            t.and_then(|a| a.get(1))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
            t.and_then(|a| a.get(2))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
        ];
        let rest_rotation = [
            r.and_then(|a| a.first())
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
            r.and_then(|a| a.get(1))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
            r.and_then(|a| a.get(2))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
            r.and_then(|a| a.get(3))
                .and_then(|v| v.as_f64())
                .unwrap_or(1.0) as f32,
        ];
        let parent = node_to_bone.get(&parent_node[node]).copied();
        bones.push(ModelBone {
            name: n
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            parent,
            rest_translation,
            rest_rotation,
            rest_scale: sc,
        });
        let base = off + b * stride;
        let mut m = [[0.0f32; 4]; 3];
        for (row, out_row) in m.iter_mut().enumerate() {
            for (col, out) in out_row.iter_mut().enumerate() {
                let at = base + (col * 4 + row) * 4;
                *out = f32::from_le_bytes(
                    bin[at..at + 4]
                        .try_into()
                        .map_err(|e: std::array::TryFromSliceError| e.to_string())?,
                );
            }
        }
        inverse_bind.push(Affine3 { m });
    }
    Ok(ModelSkeleton {
        bones,
        inverse_bind,
    })
}

#[cfg(test)]
mod a5_animation_tests {
    use super::*;

    #[test]
    fn player_phase_offsets_are_stable_and_distinct() {
        let a = player_phase_offset("player-1");
        let a_again = player_phase_offset("player-1");
        let b = player_phase_offset("player-2");
        assert_eq!(a, a_again);
        assert!((0.0..1.0).contains(&a));
        assert!((0.0..1.0).contains(&b));
        assert!(
            (a - b).abs() > 0.001,
            "different players should not share a phase"
        );
    }

    #[test]
    fn speed_scaling_is_linear_at_reference_and_clamped_for_extremes() {
        assert_eq!(speed_scaled_playback_rate(250.0, 250.0), 1.0);
        assert!((speed_scaled_playback_rate(125.0, 250.0) - 0.5).abs() < 1e-6);
        assert!((speed_scaled_playback_rate(0.0, 250.0)).abs() < f32::EPSILON);
        assert_eq!(speed_scaled_playback_rate(f32::NAN, 250.0), 0.0);
        assert_eq!(speed_scaled_playback_rate(1_000_000.0, 250.0), 4.0);
        assert_eq!(speed_scaled_playback_rate(0.001, 250.0), 0.05);
        // A zero reference never divides by zero.
        assert_eq!(speed_scaled_playback_rate(250.0, 0.0), 1.0);
    }

    #[test]
    fn nm_to_model_bone_map_matches_by_name_for_different_joint_counts() {
        let nm = NmSkeleton {
            names: vec![
                "root".into(),
                "pelvis".into(),
                "spine".into(),
                "extra_nm".into(),
            ],
            parents: vec![-1, 0, 1, 2],
            refs: vec![[0.0; 8]; 4],
        };
        let bone = |name: &str| ModelBone {
            name: name.into(),
            parent: None,
            rest_translation: [0.0; 3],
            rest_rotation: [0.0, 0.0, 0.0, 1.0],
            rest_scale: 1.0,
        };
        let model = ModelSkeleton {
            bones: vec![
                bone("root"),
                bone("spine"),
                bone("pelvis"),
                bone("unmapped"),
            ],
            inverse_bind: vec![Affine3::IDENTITY; 4],
        };
        let map = nm_to_model_bone_map(&nm, &model);
        assert_eq!(map, vec![Some(0), Some(2), Some(1), None]);
    }

    #[test]
    fn looping_sample_time_uses_player_phase_and_speed() {
        let slow = looping_sample_time(0.0, 2.0, 125.0, "p1");
        let fast = looping_sample_time(0.0, 2.0, 500.0, "p1");
        // offset initializes phase at t=0, while different speeds change the winding rate.
        assert_eq!(slow, fast);
        let t1 = looping_sample_time(1.0, 2.0, 125.0, "p1");
        let t2 = looping_sample_time(1.0, 2.0, 500.0, "p1");
        assert_ne!(t1, t2);
        let p1 = looping_sample_time(0.75, 2.0, 250.0, "p1");
        let p2 = looping_sample_time(0.75, 2.0, 250.0, "p2");
        assert_ne!(p1, p2);
        // Zero speed holds a stable idle pose rather than NaN/panic.
        let still = looping_sample_time(5.0, 2.0, 0.0, "p1");
        assert!(still.is_finite() && (0.0..2.0).contains(&still));
    }

    /// A body whose gun hangs on the root, as in the game, with a clip that turns the spine.
    fn body() -> (NmSkeleton, NmPose, NmClip) {
        let names = ["root_motion", "pelvis", "spine_0", "hand_R", "leg", "wpn"];
        let nm = NmSkeleton {
            names: names.map(String::from).to_vec(),
            parents: vec![-1, 0, 1, 2, 1, 0],
            refs: vec![[0.0; 8]; 6],
        };
        let translations = vec![
            [0.0; 3],
            [0.0, 0.0, 40.0],
            [0.0, 0.0, 10.0],
            [20.0, 0.0, 0.0],
            [0.0, 0.0, -40.0],
            [25.0, 0.0, 50.0],
        ];
        let still = [0.0, 0.0, 0.0, 1.0];
        let base = NmPose {
            rotations: vec![still; 6],
            scales: vec![1.0; 6],
            translations: translations.clone(),
        };
        let quarter = [0.0, 0.0, 0.5f32.sqrt(), 0.5f32.sqrt()];
        let tracks = translations
            .iter()
            .enumerate()
            .map(|(bone, at)| {
                let turn = if matches!(bone, 2 | 4 | 5) {
                    quarter
                } else {
                    still
                };
                // The gun is held a little further away than in the base pose.
                let end = if bone == 5 { [0.0, 27.0, 50.0] } else { *at };
                NmTrack {
                    settings: NmTrackSettings {
                        translation: [[0.0; 2]; 3],
                        scale: [1.0; 2],
                        constant_rotation: still,
                        rotation_static: false,
                        translation_static: false,
                        scale_static: true,
                    },
                    rotations: Some(vec![still, turn, turn]),
                    translations: Some(vec![*at, end, end]),
                    scales: None,
                }
            })
            .collect();
        let clip = NmClip {
            skeleton: String::new(),
            frame_count: 3,
            duration: 2.0,
            additive: false,
            tracks,
            source_path: String::new(),
        };
        (nm, base, clip)
    }

    fn gun_place(held_at: Affine3) -> [f32; 3] {
        let at = [0, 1, 2].map(|i| held_at.m[i][3]);
        let world = demosight_domain::gltf_to_world(at);
        [world.x, world.y, world.z]
    }

    #[test]
    fn an_action_of_the_upper_body_keeps_the_gun_in_the_hand_and_leaves_the_legs() {
        let (nm, mut base, clip) = body();
        let (_, held_at) = with_body_action(&nm, base.clone(), None);
        let close = |a: [f32; 3], b: [f32; 3]| {
            assert!(
                a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01),
                "{a:?} {b:?}"
            );
        };
        close(gun_place(held_at.unwrap()), [25.0, 0.0, 50.0]);
        // While running, the body is somewhere else than in the clip.
        base.translations[1][0] += 5.0;
        base.translations[5][0] += 5.0;
        for (action, gun) in [
            (BodyAction::Perform(&clip, 1.0), [5.0, 27.0, 50.0]),
            (BodyAction::Shake(&clip, 1.0), [5.0, 27.0, 50.0]),
            (BodyAction::Perform(&clip, 0.0), [30.0, 0.0, 50.0]),
            (BodyAction::Shake(&clip, 0.0), [30.0, 0.0, 50.0]),
        ] {
            let (pose, held_at) = with_body_action(&nm, base.clone(), Some(action));
            close(gun_place(held_at.unwrap()), gun);
            assert_eq!(pose.rotations[4], base.rotations[4], "the legs go on");
        }
    }

    #[test]
    fn who_looks_down_points_the_gun_down() {
        let names = ["pelvis", "spine_1", "spine_2", "spine_3", "hand_R", "leg"];
        let nm = NmSkeleton {
            names: names.map(String::from).to_vec(),
            parents: vec![-1, 0, 1, 2, 3, 0],
            refs: vec![[0.0; 8]; 6],
        };
        // The bones of the back are turned in some way of their own.
        let turned = [0.5, 0.5, 0.5, 0.5];
        let still = [0.0, 0.0, 0.0, 1.0];
        let pose = NmPose {
            rotations: vec![still, turned, still, still, still, still],
            scales: vec![1.0; 6],
            translations: vec![
                [0.0, 0.0, 40.0],
                [0.0; 3],
                [0.0; 3],
                [0.0; 3],
                // Ahead of the player in the frame of the turned bones.
                quat_rotate(quat_inverse(turned), [20.0, 0.0, 0.0]),
                [0.0, 0.0, -40.0],
            ],
        };
        for (pitch, sign) in [(60.0, -1.0), (-60.0, 1.0)] {
            let mut bent = pose.clone();
            let gun = nm_globals(&nm, &pose)[4];
            let gun = look_up_or_down(&nm, &mut bent, Some(gun), pitch).unwrap();
            let (hand, _) = bone_in_skeleton(&nm, &bent, 4);
            let (sin, cos) = (60.0f32 * 0.85).to_radians().sin_cos();
            let wanted = [20.0 * cos, 0.0, 40.0 + sign * 20.0 * sin];
            for axis in 0..3 {
                assert!((hand[axis] - wanted[axis]).abs() < 0.01, "{hand:?}");
                assert!((gun_place(gun)[axis] - wanted[axis]).abs() < 0.01);
            }
            assert_eq!(bent.rotations[5], pose.rotations[5]);
        }
    }

    #[test]
    fn the_parts_of_a_weapon_move_with_its_own_skeleton() {
        let bone = |name: &str, parent, rest_translation| ModelBone {
            name: name.into(),
            parent,
            rest_translation,
            rest_rotation: [0.0, 0.0, 0.0, 1.0],
            rest_scale: 1.0,
        };
        let moved = |x: f32| {
            let mut inverse = Affine3::IDENTITY;
            inverse.m[0][3] = -x;
            inverse
        };
        let model = ModelSkeleton {
            bones: vec![
                bone("weapon", None, [0.0; 3]),
                bone("clip", Some(0), [1.0, 0.0, 0.0]),
                bone("strap", Some(1), [0.5, 0.0, 0.0]),
            ],
            inverse_bind: vec![moved(0.0), moved(1.0), moved(1.5)],
        };
        let mut parts = NmSkeleton {
            names: vec!["weapon".into(), "clip".into()],
            parents: vec![-1, 0],
            refs: vec![[0.0; 8]; 2],
        };
        // The magazine is 10 inches below its place.
        let pose = NmPose {
            translations: vec![[0.0; 3], [1.0 / 0.0254, 0.0, -10.0]],
            rotations: vec![[0.0, 0.0, 0.0, 1.0]; 2],
            scales: vec![1.0; 2],
        };
        let palette = weapon_palette(Affine3::IDENTITY, &parts, &pose, &model).unwrap();
        let shift = |matrix: [[f32; 4]; 3]| matrix.map(|row| row[3]);
        assert_eq!(shift(palette[0]), [0.0; 3]);
        for part in &palette[1..] {
            let [x, y, z] = shift(*part);
            assert!(x.abs() < 1e-4 && y == 0.0 && (z + 0.254).abs() < 1e-4);
        }
        parts.names[0] = "other".into();
        assert!(weapon_palette(Affine3::IDENTITY, &parts, &pose, &model).is_none());
    }

    #[test]
    fn unmapped_weapon_root_bone_follows_held_at_instead_of_eye_origin() {
        let bone = |name: &str, parent, rest_translation| ModelBone {
            name: name.into(),
            parent,
            rest_translation,
            rest_rotation: [0.0, 0.0, 0.0, 1.0],
            rest_scale: 1.0,
        };
        let moved = |x: f32| {
            let mut inverse = Affine3::IDENTITY;
            inverse.m[0][3] = -x;
            inverse
        };
        // Mirrors weapon_pist_elite: a secondary root bone (`elite_holster`) absent from the
        // weapon clip skeleton (`eholster` instead).
        let model = ModelSkeleton {
            bones: vec![
                bone("weapon", None, [0.0; 3]),
                bone("elite_holster", None, [0.25, 0.0, 0.0]),
            ],
            inverse_bind: vec![moved(0.0), moved(0.25)],
        };
        let parts = NmSkeleton {
            names: vec!["weapon".into()],
            parents: vec![-1],
            refs: vec![[0.0; 8]],
        };
        let pose = NmPose {
            translations: vec![[0.0; 3]],
            rotations: vec![[0.0, 0.0, 0.0, 1.0]],
            scales: vec![1.0],
        };
        let mut held_at = Affine3::IDENTITY;
        held_at.m[0][3] = 0.5;
        held_at.m[1][3] = -0.2;
        held_at.m[2][3] = 0.3;
        let palette = weapon_palette(held_at, &parts, &pose, &model).unwrap();
        let shift = |matrix: [[f32; 4]; 3]| matrix.map(|row| row[3]);
        // Without anchoring to `held_at`, the unmapped root would collapse to [0, 0, 0] (the eye).
        assert_eq!(shift(palette[1]), [0.5, -0.2, 0.3]);

        // When the clip provides `eholster`, `elite_holster` inherits its transform (including
        // the tiny scale used by Dual Berettas first-person clips to hide the holster).
        let parts_with_eholster = NmSkeleton {
            names: vec!["weapon".into(), "eholster".into()],
            parents: vec![-1, 0],
            refs: vec![[0.0; 8]; 2],
        };
        let pose_with_eholster = NmPose {
            translations: vec![[0.0; 3], [0.0; 3]],
            rotations: vec![[0.0, 0.0, 0.0, 1.0]; 2],
            scales: vec![1.0, 0.0001],
        };
        let palette =
            weapon_palette(held_at, &parts_with_eholster, &pose_with_eholster, &model).unwrap();
        assert!((palette[1][0][0] - 0.0001).abs() < 1e-6);
        assert!((palette[1][1][1] - 0.0001).abs() < 1e-6);
        assert!((palette[1][2][2] - 0.0001).abs() < 1e-6);
    }

    #[test]
    fn a_loop_goes_on_from_where_it_was_when_the_speed_changes() {
        let run = advance_loop_phase(0.9, 0.2, 1.0, 250.0);
        assert!((run - 0.1).abs() < 1e-5, "{run}");
        // An hour into a match a slower step still is one small step.
        let walk = advance_loop_phase(run, 1.0 / 64.0, 1.0, 125.0);
        assert!((walk - run - 0.5 / 64.0).abs() < 1e-5, "{walk}");
        assert_eq!(advance_loop_phase(0.3, 1.0, 1.0, 0.0), 0.3);
        assert_eq!(advance_loop_phase(0.3, f32::NAN, 1.0, 100.0), 0.3);
    }

    #[test]
    fn clip_demand_only_contains_requested_known_keys() {
        let mut demand = ClipDemand::new();
        demand.request("rifle_idle");
        demand.request_if(true, "rifle_run");
        demand.request_if(false, "rifle_death");
        demand.request("does_not_exist");
        assert!(demand.contains("rifle_idle"));
        assert!(demand.contains("rifle_run"));
        assert!(!demand.contains("rifle_death"));
        assert_eq!(demand.missing, vec!["does_not_exist".to_string()]);
        assert!(ClipDemand::new().is_empty());
    }

    #[test]
    fn empty_vfs_animation_cache_reports_failures_without_panic() {
        let vfs = crate::Vfs::new();
        let mut cache = AnimationCache::new();
        let demand = ClipDemand::from_keys(["rifle_idle", "rifle_run"]);
        let loaded = cache.request_clips(&vfs, &demand);
        assert_eq!(loaded, 0);
        assert!(cache.skeleton.is_none());
        assert!(cache.is_failed("rifle_idle"));
        assert!(cache.is_failed("rifle_run"));
        assert!(cache.clip_with_fallback("rifle_run", "rifle").is_none());
        // second call must not retry failed keys
        let reads = cache.vfs_reads;
        assert_eq!(cache.request_clips(&vfs, &demand), 0);
        assert_eq!(cache.vfs_reads, reads);
    }

    #[test]
    fn locomotion_weights_are_nonnegative_normalized_and_continuous() {
        for speed in [0.0, 10.0, 40.0, 65.0, 120.0, 200.0, 260.0, 600.0] {
            for crouched in [false, true] {
                let w = locomotion_weights(speed, crouched);
                assert!(w.idle >= 0.0 && w.walk >= 0.0 && w.run >= 0.0);
                assert!(w.crouch_idle >= 0.0 && w.crouch_walk >= 0.0);
                assert!((w.sum() - 1.0).abs() < 1e-5, "{speed} {crouched} {w:?}");
            }
        }
        let a = locomotion_weights(164.9, false);
        let b = locomotion_weights(165.1, false);
        assert!((a.walk - b.walk).abs() < 0.01);
        assert!((a.run - b.run).abs() < 0.01);
        assert!(locomotion_weights(0.0, false).idle > 0.99);
        assert!(locomotion_weights(300.0, false).run > 0.99);
        assert!(locomotion_weights(0.0, true).crouch_idle > 0.99);
    }

    #[test]
    fn smoothstep_handles_edges_and_nan() {
        assert_eq!(smoothstep(0.0, 1.0, 0.0), 0.0);
        assert_eq!(smoothstep(0.0, 1.0, 1.0), 1.0);
        assert!((smoothstep(0.0, 1.0, 0.5) - 0.5).abs() < 1e-6);
        assert_eq!(smoothstep(0.0, 1.0, f32::NAN), 0.0);
    }

    fn test_pose(rot: [f32; 4], t: [f32; 3]) -> NmPose {
        NmPose {
            translations: vec![t, t],
            rotations: vec![rot, [0.0, 0.0, 0.0, 1.0]],
            scales: vec![1.0, 1.0],
        }
    }

    #[test]
    fn blend_nm_pose_slerps_shortest_arc_and_handles_endpoints() {
        let a = test_pose([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0]);
        let b = test_pose([0.0, 0.0, 0.0, -1.0], [2.0, 4.0, 6.0]);
        let mid = blend_nm_pose(&a, &b, 0.5);
        assert!((mid.translations[0][0] - 1.0).abs() < 1e-5);
        let q = mid.rotations[0];
        // shortest arc from identity to -identity must stay at identity, not flip
        assert!(q[3].abs() > 0.99);
        assert!(mid.rotations.iter().flatten().all(|v| v.is_finite()));
        let start = blend_nm_pose(&a, &b, -1.0);
        assert_eq!(start.translations[0], [0.0, 0.0, 0.0]);
    }

    #[test]
    fn upper_body_mask_and_aim_pitch_only_change_masked_bones() {
        let base = test_pose([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0]);
        let names = vec!["pelvis".to_string(), "spine".to_string()];
        let mask = BoneMask::from_names(&names, true);
        assert!(mask.allows(1));
        assert!(!mask.allows(0));
        let add = aim_pitch_pose(&base, 30.0);
        let out = add_pose(&base, &add, 1.0, &mask);
        assert_eq!(out.rotations[0], base.rotations[0]);
        assert_ne!(out.rotations[1], base.rotations[1]);
        let zero = add_pose(&base, &add, 0.0, &mask);
        assert_eq!(zero.rotations, base.rotations);
        let neutral = aim_pitch_pose(&base, 0.0);
        assert!((neutral.rotations[0][3] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_weapon_without_a_skeleton_is_held_at_its_origin() {
        let nm = NmSkeleton {
            names: vec!["wpn".into()],
            parents: vec![-1],
            refs: vec![[0.0; 8]],
        };
        let pose = test_pose([0.0, 0.0, 0.0, 1.0], [0.0; 3]);
        let hand = attachment_transform(&nm, &pose, &["wpn"]).unwrap().matrix;
        let placed = Affine3::compose(hand, weapon_grip(&[]));
        for (r, row) in placed.m.iter().enumerate() {
            for (c, value) in row.iter().enumerate() {
                assert!((value - f32::from(u8::from(r == c))).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn attachment_transform_prefers_wpn_then_hand_alias() {
        let nm = NmSkeleton {
            names: vec![
                "root".into(),
                "wpn".into(),
                "hand_r".into(),
                "righthand".into(),
            ],
            parents: vec![-1, 0, 0, 2],
            refs: vec![[0.0; 8]; 4],
        };
        let pose = test_pose([0.0, 0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let wpn = attachment_transform(&nm, &pose, &["wpn", "hand_r", "righthand"]).unwrap();
        assert_eq!(wpn.bone_index, Some(1));
        let hand = attachment_transform(&nm, &pose, &["missing", "hand_r"]).unwrap();
        assert_eq!(hand.bone_index, Some(2));
        assert!(attachment_transform(&nm, &pose, &["nope"]).is_none());
    }

    /// Moves of one bone per frame, `(place, turn)`, on a skeleton where each bone is on the
    /// one before.
    fn chain(names: &[&str], frames: &[Vec<([f32; 3], [f32; 4])>]) -> (NmSkeleton, NmClip) {
        let nm = NmSkeleton {
            names: names.iter().map(|name| (*name).to_string()).collect(),
            parents: (0..names.len() as i32).map(|bone| bone - 1).collect(),
            refs: vec![[0.0; 8]; names.len()],
        };
        let tracks = (0..names.len()).map(|bone| NmTrack {
            settings: NmTrackSettings {
                translation: [[0.0; 2]; 3],
                scale: [1.0; 2],
                constant_rotation: [0.0, 0.0, 0.0, 1.0],
                rotation_static: false,
                translation_static: false,
                scale_static: true,
            },
            rotations: Some(frames.iter().map(|frame| frame[bone].1).collect()),
            translations: Some(frames.iter().map(|frame| frame[bone].0).collect()),
            scales: None,
        });
        let clip = NmClip {
            skeleton: String::new(),
            frame_count: frames.len() as u32,
            duration: 1.0,
            additive: false,
            tracks: tracks.collect(),
            source_path: String::new(),
        };
        (nm, clip)
    }

    #[test]
    fn a_bone_that_flips_over_does_not_throw_the_next_one() {
        let still = [0.0, 0.0, 0.0, 1.0];
        // Half a turn around z, and back in the child, which is off the axis.
        let flipped = [0.0, 0.0, 1.0, 0.0];
        let (nm, clip) = chain(
            &["pelvis", "spine", "head"],
            &[
                vec![
                    ([0.0; 3], still),
                    ([10.0, 0.0, 0.0], still),
                    ([20.0, 0.0, 0.0], still),
                ],
                vec![
                    ([0.0; 3], still),
                    ([10.0, 0.0, 0.0], flipped),
                    ([-20.0, 0.0, 0.0], flipped),
                ],
            ],
        );
        let head = |pose: &NmPose| placed_bones(&nm, pose)[2];
        assert!(head(&sample_clip(&clip, 0.5)).at[0] < 25.0);
        for step in 0..=10 {
            let now = head(&sample_clip_placed(&nm, &clip, step as f32 * 0.1));
            for (is, should) in now.at.iter().zip([30.0, 0.0, 0.0]) {
                assert!((is - should).abs() < 1e-3, "{now:?}");
            }
            assert!(now.turn[3].abs() > 0.999, "{now:?}");
        }
    }

    #[test]
    fn a_body_is_turned_tipped_and_shifted_in_this_order() {
        let still = [0.0, 0.0, 0.0, 1.0];
        let (nm, clip) = chain(
            &["pelvis", "head"],
            &[vec![([10.0, 0.0, 0.0], still), ([10.0, 0.0, 0.0], still)]],
        );
        let mut pose = sample_clip(&clip, 0.0);
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let by = BodyMove {
            yaw_deg: 90.0,
            about: [0.0, 10.0, 0.0],
            // A quarter turn around x takes y up.
            tip: [half, 0.0, 0.0, half],
            shift: [1.0, 2.0, 3.0],
        };
        move_body(&nm, &mut pose, by);
        let bones = placed_bones(&nm, &pose);
        for (bone, should) in bones.iter().zip([[1.0, 12.0, 3.0], [1.0, 12.0, 13.0]]) {
            for (is, should) in bone.at.iter().zip(should) {
                assert!((is - should).abs() < 1e-3, "{bones:?}");
            }
        }
    }

    #[test]
    fn loops_of_steps_start_with_the_left_foot_up() {
        let still = [0.0, 0.0, 0.0, 1.0];
        // The left foot is highest at 0.3 of the loop.
        let frames: Vec<_> = (0..=20)
            .map(|frame| {
                let angle = std::f32::consts::TAU * (frame as f32 / 20.0 - 0.3);
                vec![
                    ([0.0, 5.0, 5.0 + angle.cos()], still),
                    ([0.0, -10.0, 0.0], still),
                ]
            })
            .collect();
        let (mut nm, clip) = chain(&["ankle_L", "ankle_R"], &frames);
        nm.parents = vec![-1, -1];
        let steps = with_steps_in_time(&nm, clip);
        for (seconds, height) in [(0.0, 6.0), (0.25, 5.0), (0.5, 4.0), (1.0, 6.0)] {
            let left = placed_bones(&nm, &sample_clip(&steps, seconds))[0].at[2];
            assert!((left - height).abs() < 0.03, "{seconds}: {left}");
        }
        assert!(is_steps("rifle_run") && is_steps("c4_crouch") && is_steps("knife_walk_sw"));
        assert!(!is_steps("rifle_idle_crouch") && !is_steps("c4_plant_crouch"));
    }
}
