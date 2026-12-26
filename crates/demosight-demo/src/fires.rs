//! Where a molotov really burns: every flame on the ground, from when to when. The game puts
//! them down one after the other, around corners and down steps, and smoke puts out some.

use demosight_domain::{FireSpread, Flame, WorldPoint};

pub(crate) const INFERNO_CLASS: &str = "CInferno";
/// As many as an inferno has room for.
const MOST_FLAMES: usize = 64;

/// The paths of what is read here, for the filter of the parser.
pub(crate) fn paths(ctx: &awpy::Context) -> Vec<String> {
    let Some(fields) = ctx.serializers().get(INFERNO_CLASS) else {
        return Vec::new();
    };
    let flames = (0..MOST_FLAMES).flat_map(|i| {
        [
            format!("m_firePositions.{i}"),
            format!("m_bFireIsBurning.{i}"),
        ]
    });
    let whole = ["m_fireCount", "m_firePositions", "m_bFireIsBurning"].map(str::to_string);
    let mut paths: Vec<String> = whole.into_iter().chain(flames).collect();
    paths.retain(|path| fields.resolve_field_key(path).is_some());
    paths
}

/// Follows the infernos of a demo from tick to tick.
pub(crate) struct Tracker {
    /// Of the place of each flame, and of whether it burns.
    keys: Vec<(Option<u64>, Option<u64>)>,
    burning: Vec<Burning>,
    done: Vec<FireSpread>,
}

struct Burning {
    entity: (i32, u32),
    flames: Vec<Flame>,
    /// For each place of the entity, the flame that burns there.
    open: [Option<usize>; MOST_FLAMES],
    seen: i32,
}

impl Burning {
    /// `flames` has the place of each flame that burns now.
    fn update(&mut self, tick: i32, flames: impl Iterator<Item = (usize, Option<WorldPoint>)>) {
        self.seen = tick;
        for (slot, place) in flames.take(MOST_FLAMES) {
            match (place, self.open[slot]) {
                (Some(position), None) => {
                    self.open[slot] = Some(self.flames.len());
                    self.flames.push(Flame {
                        position,
                        ticks: tick..tick,
                    });
                }
                (Some(_), Some(flame)) => self.flames[flame].ticks.end = tick,
                (None, _) => {
                    if let Some(flame) = self.open[slot].take() {
                        self.flames[flame].ticks.end = tick;
                    }
                }
            }
        }
    }

    fn end(mut self, tick: i32) -> FireSpread {
        for flame in self.open.into_iter().flatten() {
            self.flames[flame].ticks.end = tick;
        }
        self.flames.retain(|flame| !flame.ticks.is_empty());
        FireSpread {
            entity_id: self.entity.0,
            flames: self.flames,
        }
    }
}

impl Tracker {
    pub(crate) fn new(ctx: &awpy::Context) -> Self {
        let fields = ctx.serializers().get(INFERNO_CLASS);
        let key = |path: String| fields?.resolve_field_key(&path);
        let keys = (0..MOST_FLAMES).map(|i| {
            let place = key(format!("m_firePositions.{i}"));
            (place, key(format!("m_bFireIsBurning.{i}")))
        });
        Self {
            keys: keys.collect(),
            burning: Vec::new(),
            done: Vec::new(),
        }
    }

    pub(crate) fn read(&mut self, ctx: &awpy::Context) {
        let tick = ctx.tick();
        for (_, inferno) in ctx.entities().iter() {
            if !inferno.active || inferno.class_name.as_ref() != INFERNO_CLASS {
                continue;
            }
            let entity = (inferno.index, inferno.serial);
            let known = self.burning.iter().position(|fire| fire.entity == entity);
            let index = known.unwrap_or_else(|| {
                self.burning.push(Burning {
                    entity,
                    flames: Vec::new(),
                    open: [None; MOST_FLAMES],
                    seen: tick,
                });
                self.burning.len() - 1
            });
            let flames = self.keys.iter().enumerate().map(|(slot, (place, burns))| {
                let is_burning = crate::fields::read_bool(inferno, *burns) == Some(true);
                let place = crate::fields::read_vec3(inferno, *place).filter(|_| is_burning);
                (slot, place.map(|[x, y, z]| WorldPoint::new(x, y, z)))
            });
            self.burning[index].update(tick, flames);
        }
        self.end_all(tick, |fire| fire.seen != tick);
    }

    fn end_all(&mut self, tick: i32, is_over: impl Fn(&Burning) -> bool) {
        let ended = self.burning.extract_if(.., |fire| is_over(fire));
        let spreads = ended.map(|fire| fire.end(tick));
        self.done
            .extend(spreads.filter(|spread| !spread.flames.is_empty()));
    }

    pub(crate) fn finish(mut self, last_tick: i32) -> Vec<FireSpread> {
        self.end_all(last_tick, |_| true);
        self.done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_domain::flames_of;

    #[test]
    fn flames_begin_and_go_out_one_by_one() {
        let mut fire = Burning {
            entity: (7, 1),
            flames: Vec::new(),
            open: [None; MOST_FLAMES],
            seen: 0,
        };
        let at = |x: f32| Some(WorldPoint::new(x, 0.0, 0.0));
        let ticks = [
            (100, [at(0.0), None]),
            (104, [at(0.0), at(30.0)]),
            (108, [None, at(30.0)]),
            (112, [None, at(30.0)]),
        ];
        for (tick, flames) in ticks {
            fire.update(tick, flames.into_iter().enumerate());
        }
        let spreads = [fire.end(116)];
        let flames = flames_of(&spreads, 7, 90..200);
        let lit: Vec<_> = flames.iter().map(|flame| flame.ticks.clone()).collect();
        assert_eq!(lit, [100..108, 104..116]);
        assert_eq!(flames[1].position.x, 30.0);
        // Another molotov, and the same number much later.
        assert!(flames_of(&spreads, 8, 90..200).is_empty());
        assert!(flames_of(&spreads, 7, 300..400).is_empty());
    }
}
