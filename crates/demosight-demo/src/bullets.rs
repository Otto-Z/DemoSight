//! The direction each bullet really left in.
//!
//! `weapon_fire` only gives where the shooter was looking. `GE_FireBullets` gives the direction of
//! fire with recoil included, which after ten AK-47 rounds is ten degrees above the view. The
//! recoil columns read from entities do not match it, so anything about sprays should use these.

use demosight_domain::{DemoEvent, EventKind, PlayerId};
use pbdems2::PacketMessageIter;
use pbdems2::demo::{Demo, command};
use prost::Message;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

const GE_FIRE_BULLETS: u32 = 452;
/// Entity handles carry the entity index in their low 14 bits.
const HANDLE_INDEX_MASK: u32 = 0x3fff;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FiredBullet {
    pub tick: i32,
    pub shooter_entity: i32,
    pub pitch: f32,
    pub yaw: f32,
    /// Rounds of recoil built up before this one; 0 for a rested weapon.
    pub recoil_index: f32,
}

/// Read every `GE_FireBullets` in the demo. Damaged frames and messages are skipped.
pub fn read_fired_bullets(path: &Path) -> std::io::Result<Vec<FiredBullet>> {
    let file = std::fs::File::open(path)?;
    // SAFETY: the mapping is read-only and lives for this call only.
    let mapping = unsafe { memmap2::Mmap::map(&file) }?;
    let mut out = Vec::new();
    let Ok(demo) = Demo::new(&mapping) else {
        return Ok(out);
    };
    let (mut body, mut scratch) = (Vec::new(), Vec::new());
    for frame in demo.commands().flatten() {
        let header = frame.header();
        if header.cmd == command::STOP {
            break;
        }
        if header.cmd != command::PACKET || frame.decode_body(&mut body).is_err() {
            continue;
        }
        let Ok(packet) = awpy_proto::proto::CDemoPacket::decode(body.as_slice()) else {
            continue;
        };
        let data = packet.data.as_deref().unwrap_or_default();
        for message in PacketMessageIter::new(data).flatten() {
            if message.message_type() != GE_FIRE_BULLETS {
                continue;
            }
            let bullet = message
                .payload_or_copy(&mut scratch)
                .ok()
                .and_then(|payload| awpy_proto::proto::CMsgTeFireBullets::decode(payload).ok())
                .and_then(|fired| fired_bullet(header.tick, &fired));
            out.extend(bullet);
        }
    }
    Ok(out)
}

fn fired_bullet(tick: i32, fired: &awpy_proto::proto::CMsgTeFireBullets) -> Option<FiredBullet> {
    let angles = fired.angles.as_ref()?;
    let (pitch, yaw) = (angles.x?, angles.y?);
    let index = fired.player? & HANDLE_INDEX_MASK;
    (pitch.is_finite() && yaw.is_finite()).then_some(FiredBullet {
        tick,
        shooter_entity: i32::try_from(index).ok()?,
        pitch,
        yaw,
        recoil_index: fired.recoil_index.unwrap_or(0.0),
    })
}

/// Add `bullet_pitch`, `bullet_yaw` and `recoil_index` to the shots the bullets belong to.
/// `shooters` names the player behind each `(tick, entity)` that fired.
pub(crate) fn attach_bullets<'a>(
    shots: impl IntoIterator<Item = &'a mut DemoEvent>,
    shooters: &BTreeMap<(i32, i32), PlayerId>,
    bullets: &[FiredBullet],
) {
    let mut by_shooter: HashMap<(i32, &PlayerId), &FiredBullet> = HashMap::new();
    for bullet in bullets {
        if let Some(shooter) = shooters.get(&(bullet.tick, bullet.shooter_entity)) {
            by_shooter.entry((bullet.tick, shooter)).or_insert(bullet);
        }
    }
    for shot in shots {
        if shot.kind != EventKind::Shot {
            continue;
        }
        let bullet = shot
            .actor
            .as_ref()
            .and_then(|actor| by_shooter.get(&(shot.tick.get(), actor)));
        if let (Some(bullet), Some(extra)) = (bullet, shot.extra.as_object_mut()) {
            extra.insert("bullet_pitch".into(), serde_json::json!(bullet.pitch));
            extra.insert("bullet_yaw".into(), serde_json::json!(bullet.yaw));
            extra.insert(
                "recoil_index".into(),
                serde_json::json!(bullet.recoil_index),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_domain::Tick;

    #[test]
    fn bullets_reach_the_shot_of_the_same_player_and_tick() {
        let player = |id| PlayerId::new(Some(id), None);
        let shot = |tick, id| DemoEvent {
            tick: Tick(tick),
            kind: EventKind::Shot,
            actor: Some(player(id)),
            extra: serde_json::json!({"pitch": 1.0}),
            ..Default::default()
        };
        let bullet = |tick, shooter_entity, pitch| FiredBullet {
            tick,
            shooter_entity,
            pitch,
            yaw: 90.0,
            recoil_index: 3.0,
        };
        let shooters = BTreeMap::from([((10, 70), player(1)), ((10, 71), player(2))]);
        let mut shots = vec![shot(10, 1), shot(10, 2), shot(11, 1)];
        attach_bullets(
            &mut shots,
            &shooters,
            &[bullet(10, 71, -4.0), bullet(11, 70, 7.0)],
        );
        assert_eq!(shots[0].extra.get("bullet_pitch"), None);
        assert_eq!(shots[1].extra["bullet_pitch"], -4.0);
        assert_eq!(shots[1].extra["recoil_index"], 3.0);
        assert_eq!(shots[1].extra["pitch"], 1.0);
        assert_eq!(shots[2].extra.get("bullet_pitch"), None);
    }

    #[test]
    fn a_handle_is_reduced_to_its_entity() {
        let mut fired = awpy_proto::proto::CMsgTeFireBullets {
            player: Some(4_375_031),
            angles: Some(awpy_proto::proto::CMsgQAngle {
                x: Some(0.5),
                y: Some(-169.0),
                z: Some(0.0),
            }),
            ..Default::default()
        };
        let bullet = fired_bullet(5, &fired).unwrap();
        assert_eq!(bullet.shooter_entity, 4_375_031 & 0x3fff);
        assert_eq!((bullet.pitch, bullet.yaw), (0.5, -169.0));
        fired.angles = None;
        assert_eq!(fired_bullet(5, &fired), None);
    }
}
