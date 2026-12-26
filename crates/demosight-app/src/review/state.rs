//! What the review screens are showing, and what the buttons and keys on them do.

use super::auto_switch::AutoSwitchState;
use super::cover::Cover;
use super::data::{KillRef, Metric, Moment, ReviewMatch, ReviewRound, StatMoment};
use super::export::Export;
use super::history::HistoryUi;
use super::library::{Asking, MatchCards, cards_path};
use super::places::Places;
use super::radar::RadarArt;
use super::sight::{self, Sight};
use crate::app::DemoSightApp;
use demosight_playback::ShortcutAction;
use demosight_render3d::{CameraMode, FIVE_VIEW_COUNT};
use eframe::egui;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

/// Jumping to a moment starts this long before it.
const MOMENT_LEAD_SECONDS: f32 = 2.0;
/// From the summary there is no list next to it that says what is coming.
const SUMMARY_LEAD_SECONDS: f32 = 2.5;
pub const REPLAY_SPEED: f32 = 0.5;
const TOAST_SECONDS: f32 = 2.6;
pub const NOTE_TAGS: [&str; 4] = ["走位", "道具", "枪法", "沟通"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Watch,
    Utility,
    Summary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    One,
    Map,
    Five,
}

impl View {
    fn next(self) -> Self {
        match self {
            Self::One => Self::Map,
            Self::Map => Self::Five,
            Self::Five => Self::One,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Side {
    #[default]
    Moments,
    Notes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReplayView {
    #[default]
    Both,
    Killer,
    Victim,
}

/// A death being played again and again, slowly, with both players' views.
#[derive(Debug, Clone)]
pub struct Replay {
    pub at: KillRef,
    pub from: i32,
    pub to: i32,
    pub killer: usize,
    pub victim: usize,
    pub sight: Sight,
    /// The map can arrive after the replay has started; then the sight is worked out again.
    walls_known: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsPage {
    #[default]
    Picture,
    Overlay,
    Sound,
    Folders,
    Performance,
    Keys,
}

impl SettingsPage {
    pub const ALL: [(Self, &'static str); 6] = [
        (Self::Picture, "画面"),
        (Self::Overlay, "画面信息"),
        (Self::Sound, "声音"),
        (Self::Folders, "文件夹"),
        (Self::Performance, "性能"),
        (Self::Keys, "按键"),
    ];
}

#[derive(Debug, Clone, Default)]
pub struct NoteDraft {
    pub tick: i32,
    pub player: usize,
    pub words: String,
    pub tag: Option<&'static str>,
}

/// How far into the large map one has zoomed, and which part of it is in the middle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapZoom {
    pub scale: f32,
    /// Offset of the middle in radar pixels.
    pub middle: egui::Vec2,
}

impl Default for MapZoom {
    fn default() -> Self {
        Self {
            scale: 1.0,
            middle: egui::Vec2::ZERO,
        }
    }
}

/// What is worked out about a demo after it was opened.
enum Built {
    Match(Arc<ReviewMatch>),
    Places(Arc<Places>),
}

pub struct ReviewUi {
    pub game: Option<Arc<ReviewMatch>>,
    /// Which loaded demo `game` is about.
    session: Option<u64>,
    building: Option<Receiver<Built>>,
    /// Names of places, which take a little longer to read.
    pub places: Option<Arc<Places>>,
    pub tab: Tab,
    pub view: View,
    pub side: Side,
    /// Only list moments the selected player took part in.
    pub mine: bool,
    /// Index into `ReviewMatch::players`.
    pub selected: usize,
    /// Off: only the picture.
    pub panels: bool,
    pub replay: Option<Replay>,
    pub replay_view: ReplayView,
    pub kinds: [bool; 4],
    pub throws_of_round: bool,
    pub throws_of_all: bool,
    pub throw: Option<usize>,
    pub summary_of_round: bool,
    pub cell: Option<(usize, Metric)>,
    pub draft: Option<NoteDraft>,
    pub help: bool,
    pub settings: Option<SettingsPage>,
    pub library: bool,
    toast: Option<(String, Instant)>,
    pub zoom: MapZoom,
    pub radar: Option<RadarArt>,
    /// The floor of the map to look at. Without one, it is the floor of the selected player.
    pub floor: Option<usize>,
    pub backdrop: Option<demosight_render3d::Backdrop>,
    pub backdrop_image: Option<egui::TextureId>,
    /// The map of a demo that is being opened, when it is known already.
    pub opening: Option<String>,
    pub cards: MatchCards,
    pub cover: Cover,
    pub asking: Option<Asking>,
    pub export: Export,
    pub history: HistoryUi,
    /// Watched player on the last frame; notices a death crossed by natural playback.
    pub auto_switch: AutoSwitchState,
}

impl Default for ReviewUi {
    fn default() -> Self {
        Self {
            game: None,
            session: None,
            building: None,
            places: None,
            tab: Tab::default(),
            view: View::default(),
            side: Side::default(),
            mine: false,
            selected: 0,
            panels: true,
            replay: None,
            replay_view: ReplayView::default(),
            kinds: [true; 4],
            throws_of_round: false,
            throws_of_all: false,
            throw: None,
            summary_of_round: false,
            cell: None,
            draft: None,
            help: false,
            settings: None,
            library: true,
            toast: None,
            zoom: MapZoom::default(),
            radar: None,
            floor: None,
            backdrop: None,
            backdrop_image: None,
            opening: None,
            cards: MatchCards::load(&cards_path()),
            cover: Cover::default(),
            asking: None,
            export: Export::default(),
            history: HistoryUi::default(),
            auto_switch: AutoSwitchState::default(),
        }
    }
}

impl ReviewUi {
    pub fn say(&mut self, words: impl Into<String>) {
        self.toast = Some((words.into(), Instant::now()));
    }

    /// The message on screen, while it is new.
    pub fn toast(&self) -> Option<&str> {
        let (words, since) = self.toast.as_ref()?;
        (since.elapsed() < Duration::from_secs_f32(TOAST_SECONDS)).then_some(words.as_str())
    }

    /// The death being replayed is shown from both sides at once.
    pub fn side_by_side(&self) -> bool {
        self.replay.is_some() && self.replay_view == ReplayView::Both
    }

    /// How many pictures of the match are on the screen at once.
    pub fn picture_count(&self) -> usize {
        let five = self.tab == Tab::Watch && self.panels && self.view == View::Five;
        match &self.replay {
            Some(_) if self.side_by_side() => 2,
            None if five => FIVE_VIEW_COUNT,
            _ => 1,
        }
    }

    /// Whose eyes the main picture shows.
    pub fn watched(&self) -> usize {
        match &self.replay {
            Some(replay) if self.replay_view == ReplayView::Killer => replay.killer,
            Some(replay) => replay.victim,
            None => self.selected,
        }
    }
}

/// The keys of the review screens. The keys for playing, stepping and choosing players are in
/// the shortcut map and can be changed; these are fixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewKey {
    PreviousMoment,
    NextMoment,
    PreviousRound,
    NextRound,
    Replay,
    Eyes,
    View,
    Note,
    Panels,
    Fullscreen,
    Close,
}

impl ReviewKey {
    /// Every fixed key, in the order the key sheet lists them.
    pub const ALL: [Self; 11] = [
        Self::PreviousMoment,
        Self::NextMoment,
        Self::PreviousRound,
        Self::NextRound,
        Self::Replay,
        Self::Eyes,
        Self::View,
        Self::Note,
        Self::Panels,
        Self::Fullscreen,
        Self::Close,
    ];

    /// The key this action is fixed to.
    pub fn key(self) -> egui::Key {
        match self {
            Self::PreviousMoment => egui::Key::Z,
            Self::NextMoment => egui::Key::X,
            Self::PreviousRound => egui::Key::OpenBracket,
            Self::NextRound => egui::Key::CloseBracket,
            Self::Replay => egui::Key::R,
            Self::Eyes => egui::Key::C,
            Self::View => egui::Key::V,
            Self::Note => egui::Key::M,
            Self::Panels => egui::Key::H,
            Self::Fullscreen => egui::Key::F11,
            Self::Close => egui::Key::Escape,
        }
    }

    /// The fixed action a key does, if any. These keys are taken before the changeable ones,
    /// so a changeable action bound to the same key never runs.
    pub fn for_key(key: egui::Key) -> Option<Self> {
        Self::of(key)
    }

    /// The fixed key that takes a binding before the changeable shortcut map sees it, if any.
    /// Fixed keys are only taken without modifiers (`ReviewKey::take`), so `Shift+V` or
    /// `Ctrl+R` is not shadowed and can still be bound to a changeable action.
    pub fn fixed_key_for(binding: &demosight_playback::ShortcutBinding) -> Option<Self> {
        if binding.modifiers != demosight_playback::ModifierMask::NONE {
            return None;
        }
        Self::ALL
            .into_iter()
            .find(|own| crate::shortcuts::key_name(own.key()) == binding.key)
    }

    /// How the key is written in the key sheet and in the documentation.
    pub fn key_label(self) -> &'static str {
        match self {
            Self::PreviousMoment => "Z",
            Self::NextMoment => "X",
            Self::PreviousRound => "[",
            Self::NextRound => "]",
            Self::Replay => "R",
            Self::Eyes => "C",
            Self::View => "V",
            Self::Note => "M",
            Self::Panels => "H",
            Self::Fullscreen => "F11",
            Self::Close => "Esc",
        }
    }

    fn of(key: egui::Key) -> Option<Self> {
        Self::ALL.into_iter().find(|own| own.key() == key)
    }

    /// Take the review keys out of the input, so that no other shortcut also acts on them.
    pub fn take(events: &mut Vec<egui::Event>) -> Vec<Self> {
        let mut taken = Vec::new();
        events.retain(|event| {
            let egui::Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = event
            else {
                return true;
            };
            let Some(own) = Self::of(*key).filter(|_| modifiers.is_none()) else {
                return true;
            };
            if !repeat {
                taken.push(own);
            }
            false
        });
        taken
    }
}

impl DemoSightApp {
    /// The match on screen, once it has been worked out.
    pub fn game(&self) -> Option<Arc<ReviewMatch>> {
        self.review.game.clone()
    }

    /// Follow the loaded demo and the clock. Runs before the cameras are placed.
    pub fn update_review(&mut self) {
        self.build_review_match();
        let Some(game) = self.game() else {
            return;
        };
        self.keep_to_the_action(&game);
        self.refresh_replay_sight(&game);
        let watched = game.players.get(self.review.watched());
        if let Some(player) = watched
            && self.selected_player.as_ref() != Some(&player.id)
        {
            let free = self.camera_mode == CameraMode::Free;
            self.select_player(player.id.clone());
            if free && self.review.replay.is_none() {
                // Choosing someone else does not take the free camera away here: the screens
                // have a button for that.
                self.set_camera_mode(CameraMode::Free);
            }
            if self.review.replay.is_none() {
                self.pin_auto_switch_to(&player.id);
            }
            return;
        }
        self.update_auto_switch(&game);
    }

    /// Put the killer in the second picture of a replay. Runs after the views were assigned.
    pub fn assign_replay_views(&mut self) {
        let Some(replay) = self
            .review
            .replay
            .as_ref()
            .filter(|_| self.review.side_by_side())
        else {
            return;
        };
        let killer = self
            .review
            .game
            .as_ref()
            .and_then(|game| game.players.get(replay.killer))
            .map(|player| player.id.clone());
        self.five_view.plan.slots[1].player = killer;
    }

    fn build_review_match(&mut self) {
        let session = self.demo.as_ref().map(|demo| demo.session_id.0);
        if session != self.review.session {
            let kept = std::mem::take(&mut self.review);
            self.review = ReviewUi {
                session,
                panels: kept.panels,
                cards: kept.cards,
                cover: kept.cover,
                asking: kept.asking,
                library: session.is_none() && kept.library,
                settings: kept.settings,
                backdrop: kept.backdrop,
                backdrop_image: kept.backdrop_image,
                toast: kept.toast,
                export: kept.export.carried_over(),
                history: kept.history,
                ..ReviewUi::default()
            };
            if let Some(demo) = &self.demo {
                let doc = demo.doc.clone();
                let (done, building) = channel();
                std::thread::spawn(move || {
                    let game = Arc::new(ReviewMatch::build(&doc));
                    // Nobody is waiting any more when another demo was opened meanwhile.
                    if done.send(Built::Match(game.clone())).is_ok() {
                        let places = Arc::new(Places::read(&doc, &game));
                        let _ = done.send(Built::Places(places));
                    }
                });
                self.review.building = Some(building);
            }
        }
        let Some(building) = &self.review.building else {
            return;
        };
        match building.try_recv() {
            Ok(Built::Places(places)) => {
                self.review.building = None;
                self.review.places = Some(places);
            }
            Ok(Built::Match(game)) => {
                let first = game.rounds.first().map(|round| round.live);
                self.keep_card(&game);
                self.review.game = Some(game);
                let keep_seek = self.had_initial_seek;
                self.had_initial_seek = false;
                if let Some(first) = first
                    && !keep_seek
                {
                    self.review_seek(first);
                }
                self.set_camera_mode(CameraMode::FirstPerson);
                self.show_wanted_death();
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.review.building = None;
                if self.review.game.is_none() {
                    self.review.say("整理这场对局的数据时出错，打不开它");
                }
            }
        }
    }

    pub fn building_review(&self) -> bool {
        self.review.building.is_some() && self.review.game.is_none()
    }

    /// Nothing happens between the end of one round and the start of the next, so playback goes
    /// straight on; a replay starts again when it is over.
    fn keep_to_the_action(&mut self, game: &ReviewMatch) {
        let tick = self.clock.exact_tick().get();
        if let Some(replay) = &self.review.replay {
            if tick < replay.from || tick > replay.to {
                let from = replay.from;
                self.move_clock(from);
            }
            return;
        }
        if !self.clock.playing() {
            return;
        }
        let index = game.round_at(tick);
        let Some(round) = game.rounds.get(index) else {
            return;
        };
        if tick < round.start {
            self.move_clock(round.start);
        } else if tick >= round.off {
            match game.rounds.get(index + 1) {
                Some(next) => self.move_clock(next.start),
                None => self.clock.pause(),
            }
        }
    }

    fn refresh_replay_sight(&mut self, game: &ReviewMatch) {
        let walls_known = self.walls_known();
        let Some(replay) = &self.review.replay else {
            return;
        };
        if replay.walls_known == walls_known {
            return;
        }
        let sight = self.sight_of(game, replay.at, replay.from);
        if let (Some(replay), Some(sight)) = (&mut self.review.replay, sight) {
            replay.sight = sight;
            replay.walls_known = walls_known;
        }
    }

    fn walls_known(&self) -> bool {
        self.map
            .as_ref()
            .is_some_and(|map| map.collision_bvh.is_some())
    }

    fn sight_of(&self, game: &ReviewMatch, at: KillRef, from: i32) -> Option<Sight> {
        let demo = self.demo.as_ref()?;
        let clear = self
            .map
            .as_ref()
            .map(|map| sight::clear_attributes(&map.scene.collision))
            .unwrap_or_default();
        let walls = self.map.as_ref().and_then(|map| {
            let bvh = map.collision_bvh.as_deref()?;
            Some(sight::Walls { bvh, clear: &clear })
        });
        let kill = game.kill(at)?;
        Some(sight::before_kill(
            game,
            kill,
            from,
            demo.doc.tick_store(),
            walls,
        ))
    }

    /// Go to a tick without asking which round it is in.
    pub fn move_clock(&mut self, tick: i32) {
        self.clock.seek(f64::from(tick));
        self.audio_cursor.reset();
        self.ab_loop.clear_wait();
        self.invalidate_scene_cache();
        // Asking to be at this tick (jumping, dragging, stepping) is not a death to follow.
        self.refresh_auto_switch_pin();
    }

    /// Go to a tick, within the round it is in.
    pub fn review_seek(&mut self, tick: i32) {
        let tick = match &self.review.game {
            Some(game) => match game.rounds.get(game.round_at(tick)) {
                Some(round) => tick.clamp(round.start, round.off),
                None => tick,
            },
            None => tick,
        };
        self.move_clock(tick);
    }

    /// Seconds forward or back, staying in the round.
    pub fn review_skip(&mut self, seconds: f32) {
        let Some(game) = self.game() else {
            return;
        };
        let tick = self.clock.exact_tick().get();
        let target = tick + (seconds * game.tick_rate).round() as i32;
        if let Some(replay) = &self.review.replay {
            let target = target.clamp(replay.from, replay.to);
            self.move_clock(target);
        } else if let Some(round) = game.rounds.get(game.round_at(tick)) {
            self.move_clock(target.clamp(round.start, round.off));
        }
    }

    /// The round on screen and its place in the match.
    pub fn round_on_screen<'a>(&self, game: &'a ReviewMatch) -> Option<(usize, &'a ReviewRound)> {
        let index = game.round_at(self.clock.exact_tick().get());
        Some((index, game.rounds.get(index)?))
    }

    pub fn go_to_round(&mut self, index: usize) {
        let Some(live) = self
            .review
            .game
            .as_ref()
            .and_then(|game| game.rounds.get(index))
            .map(|round| round.live)
        else {
            return;
        };
        self.leave_replay_quietly();
        self.review.throw = None;
        self.move_clock(live);
    }

    fn step_round(&mut self, by: isize) {
        let Some(game) = self.game() else {
            return;
        };
        let Some((index, _)) = self.round_on_screen(&game) else {
            return;
        };
        let last = game.rounds.len() as isize - 1;
        self.go_to_round((index as isize + by).clamp(0, last) as usize);
    }

    /// Watch another player. During a replay this goes to their death in the same round.
    pub fn choose_player(&mut self, player: usize) {
        let Some(game) = self.game() else {
            return;
        };
        if player >= game.players.len() {
            return;
        }
        if let Some(replay) = &self.review.replay {
            let round = replay.at.round;
            if let Some(at) = game
                .deaths_of(player)
                .into_iter()
                .find(|at| at.round == round)
            {
                self.start_replay(at);
                return;
            }
            self.leave_replay();
        }
        self.review.selected = player;
        self.review.floor = None;
        if let Some(id) = game.players.get(player).map(|player| player.id.clone()) {
            self.pin_auto_switch_to(&id);
        }
        if self.camera_mode == CameraMode::Free {
            self.set_camera_mode(CameraMode::FirstPerson);
        }
    }

    /// The player on a number key in the round on screen.
    pub fn choose_key(&mut self, key: usize) {
        let player = self.game().and_then(|game| {
            let (_, round) = self.round_on_screen(&game)?;
            round.lineup.get(key).copied().flatten()
        });
        if let Some(player) = player {
            self.choose_player(player);
        }
    }

    /// Who a jump to a moment should show: the person the list is about, or who did it.
    fn actor_of(&self, round: &ReviewRound, moment: Moment) -> usize {
        let selected = self.review.selected;
        match moment {
            Moment::Kill(_) if self.review.mine => selected,
            Moment::Kill(index) => {
                let kill = &round.kills[index];
                kill.attacker.unwrap_or(kill.victim)
            }
            Moment::Bomb(index) => round.bombs[index].player.unwrap_or(selected),
            Moment::Clutch(index) => round.clutches[index].player,
        }
    }

    pub fn go_to_moment(&mut self, round: usize, tick: i32, moment: Moment) {
        let Some(game) = self.game() else {
            return;
        };
        let Some(info) = game.rounds.get(round) else {
            return;
        };
        let player = self.actor_of(info, moment);
        self.watch_from(&game, tick, MOMENT_LEAD_SECONDS, player);
    }

    fn watch_from(&mut self, game: &ReviewMatch, tick: i32, lead: f32, player: usize) {
        self.leave_replay_quietly();
        self.review.tab = Tab::Watch;
        self.review.selected = player;
        if self.camera_mode == CameraMode::Free {
            self.set_camera_mode(CameraMode::FirstPerson);
        }
        let from = tick - (lead * game.tick_rate).round() as i32;
        let start = game
            .rounds
            .get(game.round_at(tick))
            .map_or(from, |round| round.start);
        self.move_clock(from.max(start));
        // A jump to a moment is a deliberate choice; if the player is already dead there, keep
        // showing their fall rather than immediately moving to someone else.
        if let Some(id) = game.players.get(player).map(|player| player.id.clone()) {
            self.pin_auto_switch_to(&id);
        }
        self.clock.play();
    }

    /// Where a number in the summary comes from.
    pub fn go_to_stat(&mut self, player: usize, moment: StatMoment) {
        let Some(game) = self.game() else {
            return;
        };
        match moment {
            StatMoment::Kill(at) => {
                let Some(kill) = game.kill(at) else {
                    return;
                };
                if kill.victim == player && kill.by_opponent {
                    self.start_replay(at);
                } else {
                    self.watch_from(&game, kill.tick, SUMMARY_LEAD_SECONDS, player);
                }
            }
            StatMoment::Clutch(round) => {
                let clutch = game.rounds.get(round).and_then(|r| r.clutch_of(player));
                if let Some(clutch) = clutch {
                    self.watch_from(&game, clutch.tick, 0.0, player);
                }
            }
            StatMoment::Throw(index) => self.watch_throw(index),
        }
    }

    pub fn watch_throw(&mut self, index: usize) {
        let Some(game) = self.game() else {
            return;
        };
        let Some(throw) = game.throws.get(index) else {
            return;
        };
        let player = throw.player.unwrap_or(self.review.selected);
        self.watch_from(&game, throw.start, MOMENT_LEAD_SECONDS, player);
        self.set_camera_mode(CameraMode::FirstPerson);
        self.review.view = View::One;
    }

    /// The moment before or after now, through the whole match.
    pub fn step_moment(&mut self, forward: bool) {
        if self.review.replay.is_some() {
            self.step_replay(forward);
            return;
        }
        let Some(game) = self.game() else {
            return;
        };
        let lead = (MOMENT_LEAD_SECONDS * game.tick_rate).round() as i32;
        let now = self.clock.exact_tick().get();
        let selected = self.review.selected;
        let mut moments = game.rounds.iter().enumerate().flat_map(|(index, round)| {
            round
                .moments()
                .into_iter()
                .map(move |(tick, moment)| (index, round, tick, moment))
        });
        let wanted = |round: &ReviewRound, moment| {
            !self.review.mine || game.involves(round, moment, selected)
        };
        let found = if forward {
            moments.find(|(_, round, tick, moment)| tick - lead > now + 8 && wanted(round, *moment))
        } else {
            moments
                .take_while(|(_, _, tick, _)| tick - lead < now - 40)
                .filter(|(_, round, _, moment)| wanted(round, *moment))
                .last()
        };
        match found.map(|(index, _, tick, moment)| (index, tick, moment)) {
            Some((round, tick, moment)) => self.go_to_moment(round, tick, moment),
            None if forward => self.review.say("后面没有别的时刻了"),
            None => self.review.say("前面没有别的时刻了"),
        }
    }

    /// The selected player's last death in the round on screen.
    pub fn death_on_screen(&self, game: &ReviewMatch) -> Option<KillRef> {
        let (round, _) = self.round_on_screen(game)?;
        let deaths = game.deaths_of(self.review.selected);
        deaths.into_iter().rfind(|at| at.round == round)
    }

    pub fn start_replay(&mut self, at: KillRef) {
        let Some(game) = self.game() else {
            return;
        };
        let (Some(kill), Some((from, to))) = (game.kill(at), game.replay_window(at)) else {
            return;
        };
        let Some(killer) = kill.attacker else {
            return;
        };
        let Some(sight) = self.sight_of(&game, at, from) else {
            return;
        };
        let live = game.rounds.get(at.round).map_or(from, |round| round.live);
        self.review.replay = Some(Replay {
            at,
            from,
            to,
            killer,
            victim: kill.victim,
            sight,
            walls_known: self.walls_known(),
        });
        self.review.selected = kill.victim;
        self.review.tab = Tab::Watch;
        self.review.side = Side::Moments;
        self.five_view_snapshots_tick = f64::NAN;
        self.review.auto_switch.reset();
        self.set_camera_mode(CameraMode::FirstPerson);
        self.move_clock(from.max(live));
        self.clock.set_speed(REPLAY_SPEED);
        self.clock.play();
    }

    pub fn step_replay(&mut self, forward: bool) {
        let (Some(game), Some(replay)) = (self.game(), &self.review.replay) else {
            return;
        };
        let deaths = game.deaths_of(replay.victim);
        let Some(index) = deaths.iter().position(|at| *at == replay.at) else {
            return;
        };
        let step = if forward { 1 } else { deaths.len() - 1 };
        self.start_replay(deaths[(index + step) % deaths.len()]);
    }

    /// Stop replaying and stay where the replay was.
    pub fn leave_replay(&mut self) {
        if self.review.replay.is_some() {
            self.leave_replay_quietly();
            self.clock.pause();
        }
    }

    fn leave_replay_quietly(&mut self) {
        if self.review.replay.take().is_some() {
            self.clock.set_speed(1.0);
            // The second picture belongs to a teammate again.
            self.five_view_snapshots_tick = f64::NAN;
        }
    }

    pub fn open_tab(&mut self, tab: Tab) {
        if tab != Tab::Watch {
            self.clock.pause();
        }
        self.leave_replay_quietly();
        self.review.tab = tab;
        self.review.throw = None;
        self.review.floor = None;
        self.review.zoom = MapZoom::default();
    }

    pub fn show_view(&mut self, view: View) {
        self.review.view = view;
        self.review.zoom = MapZoom::default();
        if view == View::Five && self.camera_mode == CameraMode::Free {
            self.set_camera_mode(CameraMode::FirstPerson);
        }
        if view == View::Five {
            self.five_view_snapshots_tick = f64::NAN;
        }
    }

    pub fn start_note(&mut self) {
        if self.review.game.is_none() {
            return;
        }
        self.clock.pause();
        self.review.panels = true;
        self.review.draft = Some(NoteDraft {
            tick: self.clock.exact_tick().get(),
            player: self.review.selected,
            ..NoteDraft::default()
        });
    }

    /// Keep the note being written. A tag alone is a note too.
    pub fn save_note(&mut self) {
        let Some(draft) = self.review.draft.take() else {
            return;
        };
        let words = draft.words.trim();
        let Some(words) = (!words.is_empty())
            .then_some(words)
            .or(draft.tag)
            .map(str::to_owned)
        else {
            return;
        };
        let tags: Vec<String> = draft.tag.map(str::to_owned).into_iter().collect();
        let player = self
            .review
            .game
            .as_ref()
            .and_then(|game| game.players.get(draft.player))
            .map(|player| player.id.display_key());
        match self.add_note(draft.tick, &words, &tags, player) {
            Ok(()) => self.review.side = Side::Notes,
            Err(why) => self.review.say(format!("笔记没有存下来：{why}")),
        }
    }

    pub fn press_review_key(&mut self, key: ReviewKey) {
        if key == ReviewKey::Close {
            self.close_topmost();
            return;
        }
        if key == ReviewKey::Fullscreen {
            self.toggle_fullscreen();
            return;
        }
        // The sheets cover the screen that the other keys act on.
        let review = &self.review;
        let covered = review.help || review.settings.is_some() || review.export.open;
        if covered || self.review.game.is_none() || self.review.library {
            return;
        }
        match key {
            ReviewKey::PreviousMoment => self.step_moment(false),
            ReviewKey::NextMoment => self.step_moment(true),
            ReviewKey::PreviousRound => self.step_round(-1),
            ReviewKey::NextRound => self.step_round(1),
            ReviewKey::Replay => self.toggle_replay(),
            ReviewKey::Eyes => {
                if self.review.replay.is_none() {
                    self.set_camera_mode(match self.camera_mode {
                        CameraMode::FirstPerson => CameraMode::Follow,
                        _ => CameraMode::FirstPerson,
                    });
                }
            }
            ReviewKey::View => {
                if self.review.replay.is_none() {
                    let next = self.review.view.next();
                    self.show_view(next);
                }
            }
            ReviewKey::Note => self.start_note(),
            ReviewKey::Panels => self.review.panels = !self.review.panels,
            ReviewKey::Fullscreen | ReviewKey::Close => {}
        }
    }

    /// The keys one can choose, for the match on screen. Returns whether the key was used.
    pub fn review_shortcut(&mut self, action: ShortcutAction) -> bool {
        let Some(game) = self.game() else {
            return false;
        };
        match action {
            ShortcutAction::SeekBack5s => self.review_skip(-5.0),
            ShortcutAction::SeekForward5s => self.review_skip(5.0),
            ShortcutAction::SeekBack1s => self.review_skip(-1.0),
            ShortcutAction::SeekForward1s => self.review_skip(1.0),
            ShortcutAction::StepBackward => self.step_ticks(-1),
            ShortcutAction::StepForward => self.step_ticks(1),
            ShortcutAction::RoundStart | ShortcutAction::RoundEnd => {
                let Some((index, round)) = self.round_on_screen(&game) else {
                    return true;
                };
                self.go_to_round(index);
                if action == ShortcutAction::RoundEnd {
                    self.clock.pause();
                    self.move_clock(round.end);
                }
            }
            ShortcutAction::PrevRound => self.step_round(-1),
            ShortcutAction::NextRound => self.step_round(1),
            ShortcutAction::FollowPlayer => self.press_review_key(ReviewKey::Eyes),
            ShortcutAction::NextKill => self.step_moment(true),
            ShortcutAction::OpenFile => return false,
            other => match other.player_rank() {
                Some(rank) => self.choose_key(rank - 1),
                None => return false,
            },
        }
        true
    }

    /// One picture of the demo forward or back.
    fn step_ticks(&mut self, by: i32) {
        self.clock.pause();
        let tick = self.clock.exact_tick().get() + by;
        match self
            .review
            .replay
            .as_ref()
            .map(|replay| (replay.from, replay.to))
        {
            Some((from, to)) => self.move_clock(tick.clamp(from, to)),
            None => self.review_seek(tick),
        }
    }

    fn toggle_replay(&mut self) {
        if self.review.replay.is_some() {
            self.leave_replay();
            return;
        }
        let Some(game) = self.game() else {
            return;
        };
        match self.death_on_screen(&game) {
            Some(at) => self.start_replay(at),
            None => {
                let name = game
                    .players
                    .get(self.review.selected)
                    .map_or("这名选手", |p| p.name.as_str());
                self.review.say(format!("{name} 这回合没有被击杀"));
            }
        }
    }

    fn close_topmost(&mut self) {
        if self.fullscreen {
            self.set_fullscreen(false);
            return;
        }
        let review = &mut self.review;
        if review.draft.take().is_some() {
            return;
        }
        if review.settings.is_some() {
            self.close_options();
        } else if review.export.open {
            review.export.open = false;
        } else if review.library && review.history.open {
            self.leave_history();
        } else if review.help {
            review.help = false;
        } else if review.replay.is_some() {
            self.leave_replay();
        } else if review.throw.is_some() {
            review.throw = None;
        } else if !review.panels {
            review.panels = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn review_keys_are_taken_and_others_are_left() {
        let mut events = vec![
            press(egui::Key::Z, egui::Modifiers::NONE),
            press(egui::Key::Space, egui::Modifiers::NONE),
            press(egui::Key::R, egui::Modifiers::NONE),
            press(egui::Key::R, egui::Modifiers::CTRL),
        ];
        let taken = ReviewKey::take(&mut events);
        assert_eq!(taken, [ReviewKey::PreviousMoment, ReviewKey::Replay]);
        assert_eq!(events.len(), 2, "space and Ctrl+R are for others");
    }

    #[test]
    fn f11_is_taken_as_fullscreen_and_ignores_modifiers_and_repeats() {
        let mut events = vec![
            press(egui::Key::F11, egui::Modifiers::NONE),
            egui::Event::Key {
                key: egui::Key::F11,
                physical_key: None,
                pressed: true,
                repeat: true,
                modifiers: egui::Modifiers::NONE,
            },
            press(egui::Key::F11, egui::Modifiers::CTRL),
        ];
        let taken = ReviewKey::take(&mut events);
        assert_eq!(taken, [ReviewKey::Fullscreen]);
        assert_eq!(events.len(), 1, "Ctrl+F11 is left for other handlers");
    }

    #[test]
    fn fullscreen_toggles_anywhere_and_escape_exits_fullscreen_before_closing_overlays() {
        let dir = std::env::temp_dir().join(format!(
            "otto-t1-fullscreen-keys-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = DemoSightApp::new(&cc);
        app.set_hotkeys_enabled(false);
        app.window_controller = crate::window_controller::WindowController::new(
            demosight_platform::window::WindowLayouts::default(),
            dir.join("window-layout.json"),
        );
        app.review.library = true;

        // Toggle on from the library screen.
        app.press_review_key(ReviewKey::Fullscreen);
        assert!(app.is_fullscreen());
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        let cmds: Vec<_> = output
            .viewport_output
            .into_values()
            .flat_map(|v| v.commands)
            .collect();
        assert!(cmds.contains(&egui::ViewportCommand::Fullscreen(true)));

        // Toggle back off.
        app.press_review_key(ReviewKey::Fullscreen);
        assert!(!app.is_fullscreen());
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        let cmds: Vec<_> = output
            .viewport_output
            .into_values()
            .flat_map(|v| v.commands)
            .collect();
        assert!(cmds.contains(&egui::ViewportCommand::Fullscreen(false)));

        // Esc exits fullscreen first, before closing settings or restoring panels.
        app.press_review_key(ReviewKey::Fullscreen);
        app.review.settings = Some(SettingsPage::Picture);
        app.review.panels = false;
        app.press_review_key(ReviewKey::Close);
        assert!(!app.is_fullscreen());
        assert_eq!(app.review.settings, Some(SettingsPage::Picture));
        assert!(!app.review.panels);

        app.press_review_key(ReviewKey::Close);
        assert!(app.review.settings.is_none());
        assert!(!app.review.panels);

        app.press_review_key(ReviewKey::Close);
        assert!(app.review.panels);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_replay_shows_the_victim_unless_the_killer_is_asked_for() {
        let mut review = ReviewUi {
            selected: 3,
            ..ReviewUi::default()
        };
        assert_eq!(review.watched(), 3);
        review.replay = Some(Replay {
            at: KillRef { round: 0, kill: 0 },
            from: 0,
            to: 10,
            killer: 7,
            victim: 3,
            sight: Sight {
                killer: Vec::new(),
                victim: Vec::new(),
                headline: String::new(),
            },
            walls_known: false,
        });
        assert!(review.side_by_side());
        assert_eq!((review.watched(), review.picture_count()), (3, 2));
        review.replay_view = ReplayView::Killer;
        assert_eq!((review.watched(), review.picture_count()), (7, 1));
        assert!(!review.side_by_side());
    }

    #[test]
    fn the_view_key_goes_through_all_views() {
        let mut view = View::One;
        for expected in [View::Map, View::Five, View::One] {
            view = view.next();
            assert_eq!(view, expected);
        }
    }

    #[test]
    fn every_fixed_key_and_every_review_key_is_in_the_shortcut_document() {
        let document = include_str!("../../../../docs/shortcuts.md");
        let fixed = document
            .split("## 固定按键")
            .nth(1)
            .expect("the document has a section for the fixed keys");
        let fixed = fixed
            .split("\n## ")
            .next()
            .expect("the section ends before the next heading");
        for key in ReviewKey::ALL {
            let label = key.key_label();
            assert!(
                fixed
                    .lines()
                    .any(|line| line.starts_with(&format!("| `{label}` |"))),
                "the fixed-keys table has no row for {label}"
            );
        }
        for action in ShortcutAction::ALL {
            let label = action.label();
            assert!(
                document
                    .lines()
                    .any(|line| line.starts_with(&format!("| {label} |"))),
                "the shortcut document has no row for {label}"
            );
        }
    }

    #[test]
    fn the_default_bindings_match_what_the_shortcut_document_says() {
        let document = include_str!("../../../../docs/shortcuts.md");
        let map = demosight_playback::ShortcutMap::default();
        for action in ShortcutAction::ALL {
            let label = action.label();
            let binding = map.binding(action).expect("every action has a default");
            let shown = binding.display();
            let row = document
                .lines()
                .find(|line| line.starts_with(&format!("| {label} |")))
                .unwrap_or_else(|| panic!("no row for {label}"));
            let written = row
                .split('|')
                .nth(2)
                .expect("the row has a key column")
                .trim();
            assert_eq!(
                written,
                format!("`{shown}`"),
                "{label}: the document and the program disagree"
            );
        }
    }

    #[test]
    fn the_global_hotkeys_are_documented_with_their_default_keys() {
        let document = include_str!("../../../../docs/shortcuts.md");
        let map = demosight_platform::hotkeys::GlobalHotkeyMap::default();
        for action in demosight_platform::hotkeys::GlobalHotkeyAction::ALL {
            let label = action.label();
            let binding = map
                .binding(action)
                .expect("every global action has a default")
                .display();
            assert!(
                document.lines().any(
                    |line| line.starts_with(&format!("| {label} |")) && line.contains(&binding)
                ),
                "the global hotkey table has no row for {label} with {binding}"
            );
        }
    }

    #[test]
    fn the_fixed_view_key_is_taken_before_the_changeable_cycle_camera_key() {
        // Both the changeable CycleCamera action and the fixed View key say V in the defaults.
        let map = demosight_playback::ShortcutMap::default();
        assert_eq!(
            map.binding(ShortcutAction::CycleCamera).unwrap().display(),
            "V"
        );
        // A plain V press goes to the fixed key first: it switches the layout, not the camera.
        assert_eq!(ReviewKey::for_key(egui::Key::V), Some(ReviewKey::View));
        let mut events = vec![press(egui::Key::V, egui::Modifiers::NONE)];
        let own = ReviewKey::take(&mut events);
        assert_eq!(own, [ReviewKey::View]);
        assert!(
            events.is_empty(),
            "the V event is gone before the changeable map sees it"
        );
        // A fixed key that is not V is left for the changeable map.
        let mut events = vec![press(egui::Key::F, egui::Modifiers::NONE)];
        assert!(ReviewKey::take(&mut events).is_empty());
        let actions = crate::shortcuts::dispatch_shortcuts_in_events(&mut events, &map);
        assert_eq!(actions, [ShortcutAction::FollowPlayer]);
    }

    #[test]
    fn only_an_unmodified_fixed_key_is_shadowed() {
        use demosight_playback::ShortcutBinding;
        // Plain fixed keys are shadowed for changeable actions.
        for fixed in ReviewKey::ALL {
            let binding = ShortcutBinding::plain(crate::shortcuts::key_name(fixed.key()));
            assert_eq!(ReviewKey::fixed_key_for(&binding), Some(fixed));
        }
        // With a modifier the fixed key is never taken, so binding it is not shadowed.
        assert_eq!(ReviewKey::fixed_key_for(&ShortcutBinding::shift("V")), None);
        assert_eq!(ReviewKey::fixed_key_for(&ShortcutBinding::ctrl("R")), None);
        assert_eq!(ReviewKey::fixed_key_for(&ShortcutBinding::plain("F")), None);
        let mut map = demosight_playback::ShortcutMap::default();
        assert_eq!(
            map.rebind(ShortcutAction::CycleCamera, ShortcutBinding::shift("V")),
            demosight_playback::RebindResult::Applied
        );
        assert_eq!(
            map.binding(ShortcutAction::CycleCamera).unwrap().display(),
            "Shift+V"
        );
        let mut events = vec![press(egui::Key::V, egui::Modifiers::SHIFT)];
        assert!(ReviewKey::take(&mut events).is_empty());
        assert_eq!(
            crate::shortcuts::dispatch_shortcuts_in_events(&mut events, &map),
            [ShortcutAction::CycleCamera]
        );
    }
}
