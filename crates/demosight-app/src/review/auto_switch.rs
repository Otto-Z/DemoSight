//! Keep watching a living player when the one on screen dies during playback.
//!
//! While the clock runs on the watch screen, a dead watched player is replaced by the next living
//! player in key order, same team first. Choosing a dead player by hand pins that choice so their
//! fall can be inspected; choosing a living player, or reaching a tick where they live again,
//! releases the pin. Death playback, the free camera, pause, stepping and the other pages never
//! cause a switch.

use super::data::{ReviewMatch, ReviewRound};
use super::state::Tab;
use crate::app::DemoSightApp;
use demosight_domain::PlayerId;
use demosight_render3d::CameraMode;

/// Whether the user chose the dead player on purpose and wants to stay on them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutoSwitchState {
    pinned_dead: bool,
}

impl AutoSwitchState {
    /// Remember a manual choice: a dead player pins the view, a living one arms the switch.
    pub fn pin_selection(&mut self, alive: bool) {
        self.pinned_dead = !alive;
    }

    /// Forget any pin, for example when a death replay takes over the view.
    pub fn reset(&mut self) {
        self.pinned_dead = false;
    }

    /// Whether this frame should move off the watched player. Seeing them alive releases any
    /// earlier pin, so a player who respawns is followed normally again.
    pub fn should_switch(&mut self, alive: bool, watching: bool) -> bool {
        if alive {
            self.pinned_dead = false;
            return false;
        }
        watching && !self.pinned_dead
    }
}

/// The next living player after `dead` dies: the next living teammate in the round's key order,
/// wrapping around; only when no teammate is left, the next living opponent in key order. `None`
/// means nobody in the round is alive. `alive` must come from TickStore for the current tick.
pub fn next_alive_after_death(
    game: &ReviewMatch,
    round: &ReviewRound,
    dead: usize,
    alive: impl Fn(usize) -> bool,
) -> Option<usize> {
    let dead_player = game.players.get(dead)?;
    let lineup: Vec<usize> = round
        .lineup
        .iter()
        .flatten()
        .copied()
        .filter(|player| *player < game.players.len())
        .collect();
    if lineup.is_empty() {
        return None;
    }
    let start = lineup.iter().position(|player| *player == dead);
    let next_at = |offset: usize| -> usize {
        match start {
            Some(at) => (at + offset) % lineup.len(),
            // Someone outside this round's lineup: start with the first player.
            None => offset - 1,
        }
    };
    let take = |offset: usize, same_team: bool| -> Option<usize> {
        let player = lineup[next_at(offset)];
        let team_matches = (game.players[player].team == dead_player.team) == same_team;
        (player != dead && team_matches && alive(player)).then_some(player)
    };
    (1..=lineup.len())
        .find_map(|offset| take(offset, true))
        .or_else(|| (1..=lineup.len()).find_map(|offset| take(offset, false)))
}

impl DemoSightApp {
    /// Pin the current view to `player`, if that player exists and TickStore knows whether they
    /// are alive at the tick on screen. Used after a choice the user made by hand.
    pub(super) fn pin_auto_switch_to(&mut self, player: &PlayerId) {
        let tick = self.clock.exact_tick().get();
        let alive = self
            .demo
            .as_ref()
            .and_then(|demo| demo.doc.tick_store().player_row(player, tick))
            .map(|row| row.alive);
        if let Some(alive) = alive {
            self.review.auto_switch.pin_selection(alive);
        }
    }

    /// A manual jump or scrub to another tick: watching a dead player there was asked for, so do
    /// not let the automatic follow yank the view somewhere else when playback continues.
    pub(super) fn refresh_auto_switch_pin(&mut self) {
        if let Some(player) = self.selected_player.clone() {
            self.pin_auto_switch_to(&player);
        }
    }

    /// Switch away from a dead watched player while playback runs on the watch screen.
    pub(super) fn update_auto_switch(&mut self, game: &ReviewMatch) {
        // A death replay is a deliberate look at a death; it never triggers a switch.
        if self.review.replay.is_some() {
            self.review.auto_switch.reset();
            return;
        }
        let Some(player) = self.selected_player.clone() else {
            self.review.auto_switch.reset();
            return;
        };
        let tick = self.clock.exact_tick().get();
        let alive = self.demo.as_ref().and_then(|demo| {
            demo.doc
                .tick_store()
                .player_row(&player, tick)
                .map(|row| row.alive)
        });
        let Some(alive) = alive else {
            // No row for this tick: we cannot tell whether they are alive, so do not guess.
            self.review.auto_switch.reset();
            return;
        };
        let watching = self.clock.playing()
            && self.review.tab == Tab::Watch
            && !self.review.library
            && self.camera_mode != CameraMode::Free;
        if !self.review.auto_switch.should_switch(alive, watching) {
            return;
        }
        let Some(dead) = game.player_of(&player) else {
            return;
        };
        let Some(round) = game.rounds.get(game.round_at(tick)) else {
            return;
        };
        // Before a round goes live the rows can still show the previous round's fallen state;
        // that is not a death to follow, and the lineup for this round is not settled yet.
        if tick < round.live {
            return;
        }
        let Some(demo) = self.demo.as_ref() else {
            return;
        };
        let store = demo.doc.tick_store();
        let next = next_alive_after_death(game, round, dead, |player| {
            store
                .player_row(&game.players[player].id, tick)
                .is_some_and(|row| row.alive)
        });
        let Some(next) = next else {
            // The last living player died. Staying on the fallen view until the next round's
            // respawn is better than showing nothing or jumping to a corpse.
            return;
        };
        let id = game.players[next].id.clone();
        let name = game.players[next].name.clone();
        let dead_name = game.players[dead].name.clone();
        self.review.selected = next;
        self.select_player(id);
        self.review
            .say(format!("{dead_name} 已阵亡，自动切到 {name}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::data::{LINEUP, ReviewPlayer, ReviewRound};
    use demosight_domain::Team;

    fn game() -> ReviewMatch {
        let players = (0..LINEUP)
            .map(|index| ReviewPlayer {
                id: PlayerId::canonical(Some(76_561_190_000_000_000 + index as u64), None),
                name: format!("选手 {index}"),
                team: index / 5,
            })
            .collect();
        let round = ReviewRound {
            number: 1,
            opened: 100,
            start: 200,
            live: 300,
            end: 4_000,
            seconds: 115.0,
            off: 4_400,
            sides: [Team::Terrorist, Team::CounterTerrorist],
            winner: None,
            score: [0, 0],
            lineup: std::array::from_fn(Some),
            kills: Vec::new(),
            bombs: Vec::new(),
            clutches: Vec::new(),
            damage: vec![0; LINEUP],
            utility_damage: vec![0; LINEUP],
            equipment: [0, 0],
            pistol: false,
        };
        ReviewMatch {
            tick_rate: 64.0,
            team_names: ["甲队".into(), "乙队".into()],
            players,
            rounds: vec![round],
            throws: Vec::new(),
            blinds: Vec::new(),
        }
    }

    fn alive_only(ids: &[usize]) -> impl Fn(usize) -> bool {
        let ids = ids.to_vec();
        move |player| ids.contains(&player)
    }

    #[test]
    fn the_next_living_teammate_in_key_order_is_chosen() {
        let game = game();
        // Watched player 1 (key 2). Teammate 0 is alive behind them, 2 is dead, 3 is next alive.
        let next = next_alive_after_death(&game, &game.rounds[0], 1, alive_only(&[0, 3, 4, 7]));
        assert_eq!(next, Some(3));
    }

    #[test]
    fn dead_teammates_are_skipped_and_the_search_wraps_around() {
        let game = game();
        // Watched player 4 (the last key of the first team): wraps to player 0.
        let next = next_alive_after_death(&game, &game.rounds[0], 4, alive_only(&[0, 2]));
        assert_eq!(next, Some(0));
        // From player 3, player 4 is next even though player 0 also lives.
        let next = next_alive_after_death(&game, &game.rounds[0], 3, alive_only(&[0, 1, 4, 6]));
        assert_eq!(next, Some(4));
        let next = next_alive_after_death(&game, &game.rounds[0], 3, alive_only(&[0, 1, 6]));
        assert_eq!(next, Some(0));
    }

    #[test]
    fn a_living_opponent_is_used_only_when_no_teammate_is_alive() {
        let game = game();
        let next = next_alive_after_death(&game, &game.rounds[0], 1, alive_only(&[5, 8]));
        assert_eq!(next, Some(5));
        // Wrapping over the end of the other team still finds their first living player.
        let next = next_alive_after_death(&game, &game.rounds[0], 8, alive_only(&[6]));
        assert_eq!(next, Some(6));
    }

    #[test]
    fn nobody_alive_means_no_switch() {
        let game = game();
        let next = next_alive_after_death(&game, &game.rounds[0], 1, alive_only(&[]));
        assert_eq!(next, None);
    }

    #[test]
    fn a_watched_player_who_dies_during_playback_is_switched() {
        let mut state = AutoSwitchState::default();
        assert!(!state.should_switch(true, true));
        assert!(state.should_switch(false, true));
    }

    #[test]
    fn paused_stepping_free_camera_and_replay_stay_on_the_player() {
        let mut state = AutoSwitchState::default();
        assert!(!state.should_switch(false, false));
        // Once playback is running on the watch screen again, a dead player is replaced.
        assert!(state.should_switch(false, true));
    }

    #[test]
    fn picking_a_dead_player_by_hand_pins_the_view_until_they_live_again() {
        let mut state = AutoSwitchState::default();
        state.pin_selection(false);
        assert!(!state.should_switch(false, true));
        assert!(!state.should_switch(false, true));
        // Next round: alive again, the pin is released. Their next death switches automatically.
        assert!(!state.should_switch(true, true));
        assert!(state.should_switch(false, true));
    }

    #[test]
    fn picking_a_living_player_arms_the_switch_again() {
        let mut state = AutoSwitchState::default();
        state.pin_selection(false);
        assert!(!state.should_switch(false, true));
        state.pin_selection(true);
        assert!(state.should_switch(false, true));
    }

    #[test]
    fn seeing_the_player_alive_while_paused_releases_the_pin() {
        let mut state = AutoSwitchState::default();
        state.pin_selection(false);
        assert!(!state.should_switch(false, false));
        assert!(!state.should_switch(true, false));
        assert!(state.should_switch(false, true));
    }

    #[test]
    fn reset_forgets_a_pin_for_a_death_replay() {
        let mut state = AutoSwitchState::default();
        state.pin_selection(false);
        state.reset();
        assert!(!state.should_switch(false, false));
        assert!(state.should_switch(false, true));
    }
}
