//! Finds the parts of a demo worth sending: a player's kills, or one death from both sides.

use crate::plan::{ClipCamera, ClipSegment};
use demosight_domain::{DemoEvent, PlayerId, RoundInfo};

/// How much to show around a kill, in seconds of the demo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timing {
    pub before: f64,
    pub after: f64,
    /// Kills closer together than this stay in one uninterrupted segment.
    pub join_gap: f64,
}

impl Timing {
    pub const KILL: Self = Self {
        before: 5.0,
        after: 2.0,
        join_gap: 10.0,
    };
    pub const DEATH: Self = Self {
        before: 8.0,
        after: 1.5,
        join_gap: 0.0,
    };
    /// The killer's side of a death, which follows the victim's.
    pub const KILLER: Self = Self {
        before: 4.0,
        after: 1.0,
        join_gap: 0.0,
    };
}

/// The killer's side of a death plays slower, to see how it happened.
pub const KILLER_VIEW_SPEED: f64 = 0.5;

/// The match a moment belongs to.
#[derive(Debug, Clone, Copy)]
pub struct Match<'a> {
    pub kills: &'a [DemoEvent],
    pub rounds: &'a [RoundInfo],
    pub tick_rate: f64,
}

impl Match<'_> {
    /// Kills `player` made on somebody else, in order.
    pub fn kills_by(&self, player: &PlayerId) -> Vec<&DemoEvent> {
        let mut kills: Vec<_> = self
            .kills
            .iter()
            .filter(|kill| kill.actor.as_ref() == Some(player))
            .filter(|kill| kill.target.as_ref().is_some_and(|target| target != player))
            .collect();
        kills.sort_by_key(|kill| kill.tick);
        kills
    }

    /// The given kills of `player` as the player saw them. Leave out the kills that should not
    /// be shown; the rest are joined where they follow each other closely.
    pub fn kill_segments(
        &self,
        player: &PlayerId,
        kills: &[&DemoEvent],
        timing: Timing,
    ) -> Vec<ClipSegment> {
        let mut segments: Vec<ClipSegment> = Vec::new();
        let mut previous: Option<&DemoEvent> = None;
        for kill in kills {
            let (start, end) = self.around(kill, timing);
            let joins = previous.is_some_and(|last| {
                let gap = f64::from(kill.tick.get() - last.tick.get()) / self.tick_rate;
                gap <= timing.join_gap && self.round_of(last) == self.round_of(kill)
            });
            match segments.last_mut() {
                // Never show the same moment twice.
                Some(last) if joins || (start <= last.end_tick && end > last.start_tick) => {
                    last.end_tick = last.end_tick.max(end);
                }
                _ => segments.push(segment(player, start, end, 1.0)),
            }
            previous = Some(kill);
        }
        segments
    }

    /// A death as the victim saw it, then slower as the killer saw it when `both_sides`.
    pub fn death_segments(&self, death: &DemoEvent, both_sides: bool) -> Vec<ClipSegment> {
        let Some(victim) = &death.target else {
            return Vec::new();
        };
        let (start, end) = self.around(death, Timing::DEATH);
        let mut segments = vec![segment(victim, start, end, 1.0)];
        if let Some(killer) = death
            .actor
            .as_ref()
            .filter(|killer| both_sides && *killer != victim)
        {
            let (start, end) = self.around(death, Timing::KILLER);
            segments.push(segment(killer, start, end, KILLER_VIEW_SPEED));
        }
        segments
    }

    fn round_of(&self, event: &DemoEvent) -> Option<&RoundInfo> {
        self.rounds.iter().find(|round| round.contains(event.tick))
    }

    /// The ticks around `event`, without running into the round before or after.
    fn around(&self, event: &DemoEvent, timing: Timing) -> (f64, f64) {
        let tick = f64::from(event.tick.get());
        let start = tick - timing.before * self.tick_rate;
        let end = tick + timing.after * self.tick_rate;
        match self.round_of(event) {
            Some(round) => {
                let first = f64::from(round.first_tick().get());
                let last = f64::from(round.official_end_tick.unwrap_or(round.end_tick).get());
                (start.max(first), end.min(last.max(tick + 1.0)))
            }
            None => (start.max(0.0), end),
        }
    }
}

fn segment(player: &PlayerId, start_tick: f64, end_tick: f64, speed: f64) -> ClipSegment {
    ClipSegment {
        player: player.clone(),
        camera: ClipCamera::FirstPerson,
        start_tick,
        end_tick,
        speed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_domain::{EventKind, Team, Tick};

    fn player(id: u64) -> PlayerId {
        PlayerId::canonical(Some(id), None)
    }

    fn kill(second: f64, killer: u64, victim: u64) -> DemoEvent {
        DemoEvent {
            tick: Tick((second * 64.0) as i32),
            kind: EventKind::Kill,
            actor: Some(player(killer)),
            target: Some(player(victim)),
            ..DemoEvent::default()
        }
    }

    fn round(number: i32, start: f64, end: f64) -> RoundInfo {
        RoundInfo {
            number,
            start_tick: Some(Tick((start * 64.0) as i32)),
            freeze_end_tick: None,
            end_tick: Tick((end * 64.0) as i32),
            official_end_tick: None,
            winner_team: Team::Terrorist,
            reason: String::new(),
            is_knife_round: false,
        }
    }

    fn seconds(segments: &[ClipSegment]) -> Vec<(f64, f64)> {
        segments
            .iter()
            .map(|segment| (segment.start_tick / 64.0, segment.end_tick / 64.0))
            .collect()
    }

    #[test]
    fn close_kills_of_one_round_share_a_segment() {
        let kills = [
            kill(30.0, 1, 5),
            kill(34.0, 2, 6),
            kill(38.0, 1, 7),
            kill(60.0, 1, 8),
            kill(60.0, 1, 1),
        ];
        let rounds = [round(1, 0.0, 100.0)];
        let game = Match {
            kills: &kills,
            rounds: &rounds,
            tick_rate: 64.0,
        };
        let mine = game.kills_by(&player(1));
        assert_eq!(mine.len(), 3, "the own death is not a kill");
        let segments = game.kill_segments(&player(1), &mine, Timing::KILL);
        assert_eq!(seconds(&segments), [(25.0, 40.0), (55.0, 62.0)]);
    }

    #[test]
    fn a_segment_stays_inside_its_round() {
        let kills = [kill(99.0, 1, 5), kill(102.0, 1, 5)];
        let rounds = [round(1, 0.0, 100.0), round(2, 101.0, 200.0)];
        let game = Match {
            kills: &kills,
            rounds: &rounds,
            tick_rate: 64.0,
        };
        let mine = game.kills_by(&player(1));
        let segments = game.kill_segments(&player(1), &mine, Timing::KILL);
        assert_eq!(seconds(&segments), [(94.0, 100.0), (101.0, 104.0)]);
    }

    #[test]
    fn a_death_is_shown_from_both_sides() {
        let kills = [kill(50.0, 1, 5)];
        let rounds = [round(1, 0.0, 100.0)];
        let game = Match {
            kills: &kills,
            rounds: &rounds,
            tick_rate: 64.0,
        };
        let segments = game.death_segments(&kills[0], true);
        assert_eq!(seconds(&segments), [(42.0, 51.5), (46.0, 51.0)]);
        assert_eq!(segments[0].player, player(5));
        assert_eq!(segments[1].player, player(1));
        assert_eq!(segments[1].speed, KILLER_VIEW_SPEED);
        assert_eq!(game.death_segments(&kills[0], false).len(), 1);
    }

    #[test]
    fn no_kills_make_no_segment() {
        let kills = [kill(30.0, 2, 6)];
        let rounds = [round(1, 0.0, 100.0)];
        let game = Match {
            kills: &kills,
            rounds: &rounds,
            tick_rate: 64.0,
        };
        let mine = game.kills_by(&player(1));
        assert!(mine.is_empty());
        assert!(
            game.kill_segments(&player(1), &mine, Timing::KILL)
                .is_empty()
        );
        assert!(game.kill_segments(&player(1), &[], Timing::KILL).is_empty());
    }

    #[test]
    fn one_kill_makes_one_segment_from_five_seconds_before_to_two_after() {
        let kills = [kill(40.0, 1, 5)];
        let rounds = [round(1, 0.0, 100.0)];
        let game = Match {
            kills: &kills,
            rounds: &rounds,
            tick_rate: 64.0,
        };
        let mine = game.kills_by(&player(1));
        assert_eq!(mine.len(), 1);
        let segments = game.kill_segments(&player(1), &mine, Timing::KILL);
        assert_eq!(segments.len(), 1);
        assert_eq!(seconds(&segments), [(35.0, 42.0)]);
        assert_eq!(segments[0].player, player(1));
        assert_eq!(segments[0].camera, ClipCamera::FirstPerson);
        assert_eq!(segments[0].speed, 1.0);
    }

    #[test]
    fn five_kills_in_a_row_of_one_round_make_a_single_segment() {
        let kills = [
            kill(30.0, 1, 5),
            kill(33.0, 1, 6),
            kill(35.5, 1, 7),
            kill(38.0, 1, 8),
            kill(41.0, 1, 9),
        ];
        let rounds = [round(1, 0.0, 100.0)];
        let game = Match {
            kills: &kills,
            rounds: &rounds,
            tick_rate: 64.0,
        };
        let mine = game.kills_by(&player(1));
        assert_eq!(mine.len(), 5, "all five are the player's kills");
        let segments = game.kill_segments(&player(1), &mine, Timing::KILL);
        assert_eq!(
            segments.len(),
            1,
            "a five-kill round is one uninterrupted segment"
        );
        assert_eq!(seconds(&segments), [(25.0, 43.0)]);
    }

    #[test]
    fn kills_of_two_rounds_are_not_joined_even_when_close_in_time() {
        // Three seconds apart, closer than the ten-second join gap, but in different rounds.
        // A real next round opens after its buy time, so the two segments do not overlap.
        let kills = [kill(99.0, 1, 5), kill(102.0, 1, 6)];
        let rounds = [round(1, 0.0, 100.0), round(2, 101.0, 200.0)];
        let game = Match {
            kills: &kills,
            rounds: &rounds,
            tick_rate: 64.0,
        };
        let mine = game.kills_by(&player(1));
        assert_eq!(mine.len(), 2);
        let segments = game.kill_segments(&player(1), &mine, Timing::KILL);
        assert_eq!(segments.len(), 2, "one segment per round");
        assert_eq!(seconds(&segments), [(94.0, 100.0), (101.0, 104.0)]);
        assert!(segments[0].end_tick <= segments[1].start_tick);
    }
}
