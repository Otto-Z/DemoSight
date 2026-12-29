//! What the review screens show about a match, worked out once when a demo is opened.
//!
//! The timeline, the lists of moments and the summary table all read this one model, so they
//! cannot disagree. What the numbers mean:
//! - Opening kill: the first kill of an opponent in a round.
//! - Trade: killing the opponent who killed a teammate within the last 5 seconds.
//! - Clutch: the last living player of a team against at least one opponent.
//! - Damage: health actually lost by opponents while the round counts.
//! - Taking part (KAST): rounds with a kill, an assist, a survival, or a death that was traded.

use super::names::weapon_label;
use demosight_demo::DemoDocument;
use demosight_demo::tickstore::TickStore;
use demosight_domain::{
    DemoEvent, EventKind, FireRecord, Flame, GrenadeSample, PlayerId, RoundInfo, SmokeRecord, Team,
    WorldPoint, flames_of,
};
use std::collections::BTreeMap;

/// Player keys 1 to 9 and 0: five of the first team, then five of the second.
pub const LINEUP: usize = 10;
pub const TEAM_SIZE: usize = 5;

const TRADE_SECONDS: f32 = 5.0;
/// A flash shorter than this does not stop anyone from fighting.
pub const USEFUL_FLASH_SECONDS: f32 = 1.0;
/// Blinks shorter than this are not worth listing at all.
const SHOWN_FLASH_SECONDS: f32 = 0.4;
/// The timeline starts this long before a round goes live, not at the start of the buy time.
const LEAD_IN_SECONDS: f32 = 5.0;
/// How long the last round is shown after it ends when the demo does not say.
const LAST_ROUND_TAIL_SECONDS: f32 = 3.0;
/// Hammer units to metres.
const METRES_PER_UNIT: f32 = 0.0254;
pub const REPLAY_BEFORE_SECONDS: f32 = 10.0;
pub const REPLAY_AFTER_SECONDS: f32 = 1.0;
/// Equipment value of a whole team at the end of the buy time, and what that buy is called.
/// The boundaries are the ones written in the night task list: under 5000 is an eco, 5000 to
/// 9999 a half buy, 10000 to 19999 a force buy, 20000 and more a full buy.
pub const ECO_BELOW: u32 = 5_000;
pub const HALF_BELOW: u32 = 10_000;
pub const FORCE_BELOW: u32 = 20_000;
/// How long a planted bomb takes.
pub const BOMB_SECONDS: f32 = 41.0;
/// How long a round lasts where the demo does not say.
const ROUND_SECONDS: f32 = 115.0;

#[derive(Debug, Clone, PartialEq)]
pub struct ReviewPlayer {
    pub id: PlayerId,
    pub name: String,
    /// 0 for the team that starts as T, 1 for the other one.
    pub team: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Kill {
    pub tick: i32,
    /// Nobody for a fall or the bomb.
    pub attacker: Option<usize>,
    pub victim: usize,
    pub assister: Option<usize>,
    pub weapon: String,
    pub headshot: bool,
    pub tags: Vec<&'static str>,
    pub opening: bool,
    /// This kill traded a teammate.
    pub trade: bool,
    /// The victim was traded afterwards.
    pub traded: bool,
    pub metres: Option<f32>,
    /// What the victim did to the killer in the last ten seconds.
    pub damage_back: u32,
    pub victim_blind: bool,
    /// Killed by an opponent, not by a teammate, a fall or the bomb.
    pub by_opponent: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BombEvent {
    Planted,
    Defused,
    Exploded,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BombMoment {
    pub tick: i32,
    pub event: BombEvent,
    pub player: Option<usize>,
    pub position: Option<WorldPoint>,
    pub site: Option<char>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clutch {
    pub tick: i32,
    pub player: usize,
    pub opponents: usize,
    pub won: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReviewRound {
    pub number: i32,
    /// First tick of the buy time.
    pub opened: i32,
    /// First tick on the timeline.
    pub start: i32,
    /// First tick players can move.
    pub live: i32,
    pub end: i32,
    /// How long it can last without a bomb.
    pub seconds: f32,
    /// Last tick before the next round's buy time.
    pub off: i32,
    pub sides: [Team; 2],
    pub winner: Option<usize>,
    /// The score after this round.
    pub score: [u32; 2],
    pub lineup: [Option<usize>; LINEUP],
    pub kills: Vec<Kill>,
    pub bombs: Vec<BombMoment>,
    /// The first to be the last of their team comes first. Against one opponent both have one.
    pub clutches: Vec<Clutch>,
    /// By player.
    pub damage: Vec<u32>,
    pub utility_damage: Vec<u32>,
    /// What each team's five players had at the end of the buy time, by team.
    pub equipment: [u32; 2],
    /// The team is on the first buy of a half: the first round and the first after the switch.
    pub pistol: bool,
}

/// What a team's buy is called, from what its five players had at the end of the buy time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuyKind {
    /// 手枪局
    Pistol,
    /// 经济局: less than 5000
    Eco,
    /// 半经济: 5000 to 9999
    Half,
    /// 强起: 10000 to 19999
    Force,
    /// 全起: 20000 and more
    Full,
}

impl BuyKind {
    pub fn of(value: u32, pistol: bool) -> Self {
        if pistol {
            Self::Pistol
        } else if value < ECO_BELOW {
            Self::Eco
        } else if value < HALF_BELOW {
            Self::Half
        } else if value < FORCE_BELOW {
            Self::Force
        } else {
            Self::Full
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pistol => "手枪局",
            Self::Eco => "经济局",
            Self::Half => "半经济",
            Self::Force => "强起",
            Self::Full => "全起",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ThrowKind {
    Smoke,
    Flash,
    He,
    Fire,
    Decoy,
}

impl ThrowKind {
    /// The kinds the utility review shows, in the order of its filters.
    pub const SHOWN: [Self; 4] = [Self::Smoke, Self::Flash, Self::He, Self::Fire];

    fn from_demo(name: &str) -> Option<Self> {
        Some(match name {
            "smoke" => Self::Smoke,
            "flashbang" => Self::Flash,
            "he" | "hegrenade" => Self::He,
            "molotov" | "incendiary" | "incgrenade" => Self::Fire,
            "decoy" => Self::Decoy,
            _ => return None,
        })
    }

    pub fn short(self) -> &'static str {
        match self {
            Self::Smoke => "烟",
            Self::Flash => "闪",
            Self::He => "雷",
            Self::Fire => "火",
            Self::Decoy => "饵",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Smoke => "烟雾弹",
            Self::Flash => "闪光弹",
            Self::He => "手雷",
            Self::Fire => "燃烧弹",
            Self::Decoy => "诱饵弹",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThrowHit {
    pub player: usize,
    /// Seconds for a flash, health for a grenade or fire.
    pub amount: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Throw {
    pub kind: ThrowKind,
    pub player: Option<usize>,
    /// Index into `ReviewMatch::rounds`.
    pub round: usize,
    pub start: i32,
    pub land: i32,
    /// When its smoke or fire is gone; `land` for the others.
    pub end: i32,
    pub path: Vec<(i32, WorldPoint)>,
    pub at: WorldPoint,
    /// Where a molotov burns, as far as the demo tells.
    pub flames: Vec<Flame>,
    pub hits: Vec<ThrowHit>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Blinded {
    pub tick: i32,
    pub player: usize,
    pub by: Option<usize>,
    pub seconds: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReviewMatch {
    pub tick_rate: f32,
    pub team_names: [String; 2],
    pub players: Vec<ReviewPlayer>,
    pub rounds: Vec<ReviewRound>,
    pub throws: Vec<Throw>,
    pub blinds: Vec<Blinded>,
}

/// One thing worth jumping to in a round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    Kill(usize),
    Bomb(usize),
    Clutch(usize),
}

/// One kill in the match: its round and its place in that round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KillRef {
    pub round: usize,
    pub kill: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatMoment {
    Kill(KillRef),
    Clutch(usize),
    Throw(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    Kills,
    Deaths,
    Assists,
    Damage,
    TakingPart,
    OpeningKills,
    OpeningDeaths,
    Trades,
    Traded,
    Clutches,
    UtilityDamage,
    Flashed,
    FlashedTeammates,
}

impl Metric {
    pub const ALL: [Self; 13] = [
        Self::Kills,
        Self::Deaths,
        Self::Assists,
        Self::Damage,
        Self::TakingPart,
        Self::OpeningKills,
        Self::OpeningDeaths,
        Self::Trades,
        Self::Traded,
        Self::Clutches,
        Self::UtilityDamage,
        Self::Flashed,
        Self::FlashedTeammates,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Kills => "击杀",
            Self::Deaths => "阵亡",
            Self::Assists => "助攻",
            Self::Damage => "场均伤害",
            Self::TakingPart => "参与率",
            Self::OpeningKills => "首杀",
            Self::OpeningDeaths => "首死",
            Self::Trades => "补枪",
            Self::Traded => "被补",
            Self::Clutches => "残局",
            Self::UtilityDamage => "道具伤害",
            Self::Flashed => "闪到对手",
            Self::FlashedTeammates => "闪到队友",
        }
    }

    /// Whether the highest value deserves emphasis.
    pub fn more_is_better(self) -> bool {
        !matches!(
            self,
            Self::Deaths | Self::OpeningDeaths | Self::FlashedTeammates
        )
    }

    /// The metric whose moments are listed for this one. A rate has no moments of its own.
    pub fn listed(self) -> Self {
        match self {
            Self::Damage | Self::TakingPart => Self::Kills,
            other => other,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayerStats {
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub damage_per_round: u32,
    pub taking_part_percent: u32,
    pub opening_kills: u32,
    pub opening_deaths: u32,
    pub trades: u32,
    pub traded: u32,
    pub clutches: u32,
    pub clutches_won: u32,
    pub utility_damage: u32,
    pub flashed: u32,
    pub flash_seconds: f32,
    /// Teammates other than the thrower blinded by the player's flashes.
    pub flashed_teammates: u32,
    pub flash_teammate_seconds: f32,
}

impl PlayerStats {
    /// The number the table compares players by.
    pub fn value(&self, metric: Metric) -> u32 {
        match metric {
            Metric::Kills => self.kills,
            Metric::Deaths => self.deaths,
            Metric::Assists => self.assists,
            Metric::Damage => self.damage_per_round,
            Metric::TakingPart => self.taking_part_percent,
            Metric::OpeningKills => self.opening_kills,
            Metric::OpeningDeaths => self.opening_deaths,
            Metric::Trades => self.trades,
            Metric::Traded => self.traded,
            Metric::Clutches => self.clutches_won,
            Metric::UtilityDamage => self.utility_damage,
            Metric::Flashed => self.flashed,
            Metric::FlashedTeammates => self.flashed_teammates,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundClock {
    pub text: String,
    pub bomb: bool,
}

impl ReviewRound {
    /// The side a player is on in this round.
    pub fn side_of(&self, game: &ReviewMatch, player: usize) -> Team {
        self.sides[game.players[player].team]
    }

    pub fn moments(&self) -> Vec<(i32, Moment)> {
        let mut out: Vec<(i32, Moment)> = Vec::new();
        out.extend((0..self.kills.len()).map(|i| (self.kills[i].tick, Moment::Kill(i))));
        out.extend((0..self.bombs.len()).map(|i| (self.bombs[i].tick, Moment::Bomb(i))));
        // After the kill that started it.
        let clutches = self.clutches.iter().enumerate();
        out.extend(clutches.map(|(i, clutch)| (clutch.tick + 1, Moment::Clutch(i))));
        out.sort_by_key(|(tick, _)| *tick);
        out
    }

    pub fn clutch_of(&self, player: usize) -> Option<&Clutch> {
        self.clutches.iter().find(|clutch| clutch.player == player)
    }

    pub fn planted(&self) -> Option<&BombMoment> {
        self.bombs.iter().find(|b| b.event == BombEvent::Planted)
    }

    /// Players of each team in this round.
    pub fn team_sizes(&self) -> [usize; 2] {
        let count = |keys: &[Option<usize>]| keys.iter().flatten().count();
        [
            count(&self.lineup[..TEAM_SIZE]),
            count(&self.lineup[TEAM_SIZE..]),
        ]
    }

    /// The key (0 for `1`, 9 for `0`) a player is on in this round.
    pub fn key_of(&self, player: usize) -> Option<usize> {
        self.lineup.iter().position(|slot| *slot == Some(player))
    }

    /// What the clock of the game shows at `tick`: the time left for the round or, once the bomb
    /// is planted, until it goes off.
    pub fn clock(&self, tick: i32, tick_rate: f32) -> RoundClock {
        let left = |seconds: f32| minutes(seconds.max(0.0).ceil() as i32);
        let plain = |text: String| RoundClock { text, bomb: false };
        if tick < self.live {
            return plain(left((self.live - tick) as f32 / tick_rate));
        }
        if tick > self.end {
            return plain("结束".to_string());
        }
        if let Some(planted) = self.planted().filter(|bomb| tick >= bomb.tick) {
            let gone = (tick - planted.tick) as f32 / tick_rate;
            return RoundClock {
                text: left(BOMB_SECONDS - gone),
                bomb: true,
            };
        }
        plain(left(self.seconds - (tick - self.live) as f32 / tick_rate))
    }
}

fn minutes(seconds: i32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub fn key_label(key: usize) -> usize {
    (key + 1) % 10
}

fn ticks(seconds: f32, tick_rate: f32) -> i32 {
    (seconds * tick_rate).round() as i32
}

/// Active flashbang state for a player at one tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlindState {
    /// White-screen strength from 0.0 to 1.0 before user opacity scaling.
    pub intensity: f32,
    /// Remaining blind duration in seconds.
    pub remaining: f32,
    /// Total duration of the strongest active flash in seconds.
    pub total: f32,
}

impl ReviewMatch {
    pub fn build(doc: &DemoDocument) -> Self {
        let store = doc.tick_store();
        let tick_rate = if store.tick_rate.is_finite() && store.tick_rate > 0.0 {
            store.tick_rate
        } else {
            64.0
        };
        let counted: Vec<&RoundInfo> = doc.rounds().iter().filter(|r| !r.is_knife_round).collect();
        let (players, team_names) = rosters(doc, &counted);
        let mut out = Self {
            tick_rate,
            team_names,
            players,
            rounds: Vec::new(),
            throws: Vec::new(),
            blinds: Vec::new(),
        };
        out.blinds = doc
            .blinds()
            .iter()
            .filter_map(|event| {
                let seconds = event.extra.get("duration")?.as_f64()? as f32;
                Some(Blinded {
                    tick: event.tick.get(),
                    player: out.player_of(event.target.as_ref()?)?,
                    by: event.actor.as_ref().and_then(|id| out.player_of(id)),
                    seconds,
                })
            })
            .filter(|blind| blind.seconds >= SHOWN_FLASH_SECONDS)
            .collect();
        let mut hurts: Vec<Hurt> = doc
            .damages()
            .iter()
            .filter_map(|event| Hurt::read(event, &out))
            .collect();
        hurts.sort_by_key(|hurt| hurt.tick);
        count_health_lost(&mut hurts, &counted);
        let mut score = [0, 0];
        let mut previous_sides: Option<[Team; 2]> = None;
        for (index, info) in counted.iter().enumerate() {
            let next = counted.get(index + 1).copied();
            let mut round = out.frame_round(info, next, store);
            // The first round of a half, and the first round after the teams changed sides,
            // are the pistol rounds.
            round.pistol = previous_sides.is_none_or(|before| before != round.sides);
            previous_sides = Some(round.sides);
            round.equipment = out.equipment_at(&round, store);
            if let Some(winner) = round.winner {
                score[winner] += 1;
            }
            round.score = score;
            out.fill_round(&mut round, doc, &hurts);
            out.rounds.push(round);
        }
        out.throws = out.read_throws(doc, &hurts);
        out
    }

    pub fn player_of(&self, id: &PlayerId) -> Option<usize> {
        self.players.iter().position(|player| &player.id == id)
    }

    fn same_team(&self, a: usize, b: usize) -> bool {
        self.players[a].team == self.players[b].team
    }

    /// The round shown at `tick`: the last one that has opened.
    pub fn round_at(&self, tick: i32) -> usize {
        self.rounds
            .partition_point(|round| round.opened <= tick)
            .saturating_sub(1)
    }

    fn frame_round(
        &self,
        info: &RoundInfo,
        next: Option<&RoundInfo>,
        store: &TickStore,
    ) -> ReviewRound {
        let live = info.freeze_end_tick.unwrap_or(info.first_tick()).get();
        let lead_in = live - ticks(LEAD_IN_SECONDS, self.tick_rate);
        let opened = info.start_tick.map_or(lead_in, |tick| tick.get());
        let end = info.end_tick.get();
        let off = match next.map(|next| next.first_tick().get()) {
            Some(next) if next > end => next - 1,
            _ => (end + ticks(LAST_ROUND_TAIL_SECONDS, self.tick_rate)).min(store.last_tick),
        };
        let teams_at = |tick: i32| -> Vec<Option<Team>> {
            self.players
                .iter()
                .map(|player| store.player_row(&player.id, tick))
                .map(|row| row.filter(|row| row.alive).map(|row| row.team))
                .collect()
        };
        let teams = teams_at(live + 1);
        let first_side = side_of_first_team(&self.players, &teams).unwrap_or(Team::Terrorist);
        let sides = match first_side {
            Team::CounterTerrorist => [Team::CounterTerrorist, Team::Terrorist],
            _ => [Team::Terrorist, Team::CounterTerrorist],
        };
        let mut lineup = [None; LINEUP];
        for team in 0..2 {
            let here = (0..self.players.len())
                .filter(|&p| self.players[p].team == team && teams[p].is_some())
                .take(TEAM_SIZE);
            for (slot, player) in here.enumerate() {
                lineup[team * TEAM_SIZE + slot] = Some(player);
            }
        }
        ReviewRound {
            number: info.number,
            opened: opened.min(live),
            start: lead_in.max(opened).min(live),
            live,
            end,
            seconds: ROUND_SECONDS,
            off: off.max(end),
            sides,
            winner: sides.iter().position(|side| *side == info.winner_team),
            score: [0, 0],
            lineup,
            kills: Vec::new(),
            bombs: Vec::new(),
            clutches: Vec::new(),
            damage: vec![0; self.players.len()],
            utility_damage: vec![0; self.players.len()],
            equipment: [0, 0],
            pistol: false,
        }
    }

    /// What each team's five players had when the buy time ended. The round's lineup says who
    /// stood for each team; their equipment value comes from the TickStore at the live tick.
    fn equipment_at(&self, round: &ReviewRound, store: &TickStore) -> [u32; 2] {
        let team_total = |team: usize| -> u32 {
            let start = team * TEAM_SIZE;
            let mut total = 0u32;
            for slot in start..(start + TEAM_SIZE).min(LINEUP) {
                let Some(player) = round.lineup[slot] else {
                    continue;
                };
                let Some(id) = self.players.get(player).map(|player| &player.id) else {
                    continue;
                };
                let Some(row) = store.player_row(id, round.live) else {
                    continue;
                };
                total += u32::try_from(row.equipment_value.max(0)).unwrap_or(0);
            }
            total
        };
        [team_total(0), team_total(1)]
    }

    fn fill_round(&self, round: &mut ReviewRound, doc: &DemoDocument, hurts: &[Hurt]) {
        let limit = doc.match_clock_at(round.live);
        if let Some(limit) = limit.and_then(|clock| clock.round_time_remaining_ticks) {
            round.seconds = f32::from(limit) / self.tick_rate;
        }
        let inside = |tick: i32| tick >= round.live && tick <= round.off;
        for hurt in hurts.iter().filter(|hurt| inside(hurt.tick)) {
            let Some(attacker) = hurt.attacker else {
                continue;
            };
            if self.same_team(attacker, hurt.victim) {
                continue;
            }
            round.damage[attacker] += hurt.health;
            if hurt.utility {
                round.utility_damage[attacker] += hurt.health;
            }
        }
        let deaths = doc.kills().iter().filter(|kill| inside(kill.tick.get()));
        for event in deaths {
            if let Some(kill) = self.read_kill(event, round, doc.tick_store(), hurts) {
                round.kills.push(kill);
            }
        }
        round.kills.sort_by_key(|kill| kill.tick);
        mark_openings_and_trades(
            &mut round.kills,
            &self.players,
            ticks(TRADE_SECONDS, self.tick_rate),
        );
        round.clutches = find_clutches(round, &self.players);
        round.bombs = doc
            .bombs()
            .iter()
            .chain(
                doc.events()
                    .iter()
                    .filter(|event| event.kind == EventKind::BombExplode),
            )
            .filter(|event| inside(event.tick.get()))
            .filter_map(|event| self.read_bomb(event))
            .collect();
        round.bombs.sort_by_key(|bomb| bomb.tick);
        round.bombs.dedup_by_key(|bomb| (bomb.tick, bomb.event));
    }

    fn read_bomb(&self, event: &DemoEvent) -> Option<BombMoment> {
        let kind = match event.kind {
            EventKind::BombPlanted => BombEvent::Planted,
            EventKind::BombDefuse if event.raw_name == "bomb_defuse" => BombEvent::Defused,
            EventKind::BombExplode => BombEvent::Exploded,
            _ => return None,
        };
        let site = event.extra.get("bombsite").and_then(|site| site.as_str());
        Some(BombMoment {
            tick: event.tick.get(),
            event: kind,
            player: event.actor.as_ref().and_then(|id| self.player_of(id)),
            position: event.position,
            site: site.and_then(|site| site.chars().last()),
        })
    }

    fn read_kill(
        &self,
        event: &DemoEvent,
        round: &ReviewRound,
        store: &TickStore,
        hurts: &[Hurt],
    ) -> Option<Kill> {
        let tick = event.tick.get();
        let victim = self.player_of(event.target.as_ref()?)?;
        let attacker = event
            .actor
            .as_ref()
            .and_then(|id| self.player_of(id))
            .filter(|attacker| *attacker != victim);
        let by_opponent = attacker.is_some_and(|attacker| !self.same_team(attacker, victim));
        let flag = |name: &str| {
            event.extra.get(name).is_some_and(|value| {
                value.as_bool().unwrap_or(false) || value.as_i64().is_some_and(|n| n > 0)
            })
        };
        let headshot = flag("headshot");
        let tags = [
            (headshot, "爆头"),
            (flag("thrusmoke"), "穿烟"),
            (flag("penetrated"), "穿墙"),
            (flag("attacker_blind"), "盲杀"),
            (flag("assist_flash"), "闪光助攻"),
            (flag("noscope"), "盲狙"),
        ]
        .into_iter()
        .filter_map(|(set, tag)| set.then_some(tag))
        .collect();
        let assister = event
            .extra
            .get("assister")
            .and_then(|id| id.as_u64())
            .and_then(|id| self.player_of(&PlayerId::canonical(Some(id), None)))
            .filter(|&assister| {
                let same_victim_side = matches!(
                    (
                        event.extra.get("assister_side").and_then(|v| v.as_str()),
                        event.extra.get("victim_side").and_then(|v| v.as_str()),
                    ),
                    (Some(a), Some(v)) if !a.is_empty() && !v.is_empty() && a == v
                );
                assister != victim
                    && Some(assister) != attacker
                    && !self.same_team(assister, victim)
                    && !same_victim_side
            });
        let place = |player: usize| {
            store
                .player_row(&self.players[player].id, tick - 4)
                .and_then(|row| row.position)
                .or_else(|| {
                    store
                        .player_row(&self.players[player].id, tick)
                        .and_then(|row| row.position)
                })
        };
        let metres = attacker.and_then(|attacker| {
            let from = place(attacker).or(event.position)?;
            let to = place(victim).or(event.target_position)?;
            Some(from.distance(to) * METRES_PER_UNIT)
        });
        let since = (tick - ticks(REPLAY_BEFORE_SECONDS, self.tick_rate)).max(round.live);
        let damage_back = hurts
            .iter()
            .filter(|h| h.attacker == Some(victim) && Some(h.victim) == attacker)
            .filter(|h| h.tick >= since && h.tick <= tick)
            .map(|h| h.health)
            .sum();
        let victim_blind = self.blinds.iter().any(|blind| {
            blind.player == victim
                && blind.tick <= tick
                && blind.tick as f32 + blind.seconds * self.tick_rate > tick as f32
        });
        Some(Kill {
            tick,
            attacker,
            victim,
            assister,
            weapon: weapon_label(event.weapon.as_deref().unwrap_or("")).to_string(),
            headshot,
            tags,
            opening: false,
            trade: false,
            traded: false,
            metres,
            damage_back,
            victim_blind,
            by_opponent,
        })
    }

    fn read_throws(&self, doc: &DemoDocument, hurts: &[Hurt]) -> Vec<Throw> {
        // Entity numbers are used again, so a grenade is known by its number and its life.
        let mut flights: BTreeMap<(i32, i32, u32), Vec<&GrenadeSample>> = BTreeMap::new();
        for sample in doc.grenades() {
            let life = (
                sample.start_tick.get(),
                sample.entity_id,
                sample.entity_serial,
            );
            flights.entry(life).or_default().push(sample);
        }
        let went_off: Vec<(i32, ThrowKind)> = doc
            .events()
            .iter()
            .filter_map(|event| {
                let kind = match event.raw_name.as_str() {
                    "hegrenade_detonate" => ThrowKind::He,
                    "flashbang_detonate" => ThrowKind::Flash,
                    _ => return None,
                };
                Some((event.tick.get(), kind))
            })
            .collect();
        flights
            .into_values()
            .filter_map(|mut flight| {
                flight.sort_by_key(|sample| sample.tick);
                let mut throw =
                    self.read_throw(&flight, doc.smokes(), doc.fires(), &went_off, hurts)?;
                if throw.kind == ThrowKind::Fire {
                    throw.flames = flames_of_throw(doc, &throw).to_vec();
                }
                Some(throw)
            })
            .collect()
    }

    fn read_throw(
        &self,
        flight: &[&GrenadeSample],
        smokes: &[SmokeRecord],
        fires: &[FireRecord],
        went_off: &[(i32, ThrowKind)],
        hurts: &[Hurt],
    ) -> Option<Throw> {
        let (first, last) = (flight.first()?, flight.last()?);
        let kind = ThrowKind::from_demo(&first.grenade_type)?;
        let start = first.tick.get();
        let round = self.round_at(start);
        if self
            .rounds
            .get(round)
            .is_none_or(|r| start < r.opened || start > r.off)
        {
            return None;
        }
        let player = first
            .thrower_steam_id
            .and_then(|id| self.player_of(&PlayerId::canonical(Some(id), None)))
            .or_else(|| {
                let name = first.thrower.as_deref()?;
                self.players.iter().position(|player| player.name == name)
            });
        let flown = last.tick.get();
        let (land, end, at) = match kind {
            ThrowKind::Smoke => smokes
                .iter()
                .find(|smoke| {
                    smoke.entity_id == first.entity_id
                        && smoke.start_tick.get() >= start
                        && smoke.start_tick.get() <= flown.max(first.end_tick.get())
                })
                .map(|smoke| (smoke.start_tick.get(), smoke.end_tick.get(), smoke.position)),
            ThrowKind::Fire => fires
                .iter()
                .filter(|fire| fire.thrower == first.thrower)
                .find(|fire| {
                    let tick = fire.start_tick.get();
                    tick >= start
                        && tick <= flown + 30
                        && fire.position.distance(last.position) < 200.0
                })
                .map(|fire| (fire.start_tick.get(), fire.end_tick.get(), fire.position)),
            _ => None,
        }
        .unwrap_or_else(|| {
            let land = went_off
                .iter()
                .filter(|(tick, went)| *went == kind && *tick >= start)
                .map(|(tick, _)| *tick)
                .min_by_key(|tick| (tick - flown).abs())
                .filter(|tick| (tick - flown).abs() <= 8)
                .unwrap_or(flown);
            (land, land, last.position)
        });
        let hits = player
            .map(|player| self.throw_hits(kind, player, start, land, end, hurts))
            .unwrap_or_default();
        Some(Throw {
            kind,
            player,
            round,
            start,
            land,
            end,
            path: thin_path(flight, land, at),
            at,
            flames: Vec::new(),
            hits,
        })
    }

    fn throw_hits(
        &self,
        kind: ThrowKind,
        thrower: usize,
        start: i32,
        land: i32,
        end: i32,
        hurts: &[Hurt],
    ) -> Vec<ThrowHit> {
        if kind == ThrowKind::Flash {
            return self
                .blinds
                .iter()
                .filter(|blind| blind.by == Some(thrower) && (blind.tick - land).abs() <= 2)
                .map(|blind| ThrowHit {
                    player: blind.player,
                    amount: blind.seconds,
                })
                .collect();
        }
        let (weapon, span) = match kind {
            ThrowKind::He => ("hegrenade", start..=land + 2),
            ThrowKind::Fire => ("inferno", land - 1..=end),
            _ => return Vec::new(),
        };
        let mut lost: BTreeMap<usize, u32> = BTreeMap::new();
        for hurt in hurts {
            if hurt.attacker == Some(thrower) && hurt.weapon == weapon && span.contains(&hurt.tick)
            {
                *lost.entry(hurt.victim).or_default() += hurt.health;
            }
        }
        lost.into_iter()
            .filter(|(_, health)| *health > 0)
            .map(|(player, health)| ThrowHit {
                player,
                amount: health as f32,
            })
            .collect()
    }

    /// Every time an opponent killed `player`, in order.
    pub fn deaths_of(&self, player: usize) -> Vec<KillRef> {
        self.kills()
            .filter(|(_, kill)| kill.victim == player && kill.by_opponent)
            .map(|(at, _)| at)
            .collect()
    }

    fn kills(&self) -> impl Iterator<Item = (KillRef, &Kill)> {
        self.rounds.iter().enumerate().flat_map(|(round, r)| {
            r.kills
                .iter()
                .enumerate()
                .map(move |(kill, k)| (KillRef { round, kill }, k))
        })
    }

    pub fn kill(&self, at: KillRef) -> Option<&Kill> {
        self.rounds.get(at.round)?.kills.get(at.kill)
    }

    /// First and last tick of the replay of a death.
    pub fn replay_window(&self, at: KillRef) -> Option<(i32, i32)> {
        let round = self.rounds.get(at.round)?;
        let tick = self.kill(at)?.tick;
        let from = tick - ticks(REPLAY_BEFORE_SECONDS, self.tick_rate);
        let to = tick + ticks(REPLAY_AFTER_SECONDS, self.tick_rate);
        Some((from.max(round.start), to.min(round.off.max(tick + 1))))
    }

    /// Whether `player` had a part in a moment.
    pub fn involves(&self, round: &ReviewRound, moment: Moment, player: usize) -> bool {
        match moment {
            Moment::Kill(index) => {
                let kill = &round.kills[index];
                kill.attacker == Some(player)
                    || kill.victim == player
                    || kill.assister == Some(player)
            }
            Moment::Bomb(index) => round.bombs[index].player == Some(player),
            Moment::Clutch(index) => round.clutches[index].player == player,
        }
    }

    /// How blind `player` is at `tick`: 1 is a white screen.
    pub fn blind_at(&self, player: usize, tick: f64) -> f32 {
        self.blind_state_at(player, tick)
            .map_or(0.0, |state| state.intensity)
    }

    /// Detailed active flashbang state (`intensity`, `remaining` seconds, `total` seconds).
    pub fn blind_state_at(&self, player: usize, tick: f64) -> Option<BlindState> {
        self.blinds
            .iter()
            .filter(|blind| blind.player == player && f64::from(blind.tick) <= tick)
            .filter_map(|blind| {
                let since = (tick - f64::from(blind.tick)) as f32 / self.tick_rate;
                let remaining = (blind.seconds - since).max(0.0);
                let intensity = ((blind.seconds - since) / blind.seconds.min(1.6)).clamp(0.0, 1.0);
                (intensity > 0.0 || remaining > 0.0).then_some(BlindState {
                    intensity,
                    remaining,
                    total: blind.seconds,
                })
            })
            .max_by(|a, b| a.intensity.total_cmp(&b.intensity))
    }

    fn rounds_in(&self, only: Option<usize>) -> impl Iterator<Item = (usize, &ReviewRound)> {
        self.rounds
            .iter()
            .enumerate()
            .filter(move |(index, _)| only.is_none_or(|only| only == *index))
    }

    /// Numbers of every player for one round, or for the whole match.
    pub fn stats(&self, only: Option<usize>) -> Vec<PlayerStats> {
        (0..self.players.len())
            .map(|player| self.stats_of(player, only))
            .collect()
    }

    fn stats_of(&self, player: usize, only: Option<usize>) -> PlayerStats {
        let count = |metric: Metric| self.moments_of(player, metric, only).len() as u32;
        let mut out = PlayerStats {
            kills: count(Metric::Kills),
            deaths: count(Metric::Deaths),
            assists: count(Metric::Assists),
            opening_kills: count(Metric::OpeningKills),
            opening_deaths: count(Metric::OpeningDeaths),
            trades: count(Metric::Trades),
            traded: count(Metric::Traded),
            ..PlayerStats::default()
        };
        let (mut rounds, mut damage, mut took_part) = (0u32, 0u32, 0u32);
        for (_, round) in self.rounds_in(only) {
            rounds += 1;
            damage += round.damage[player];
            out.utility_damage += round.utility_damage[player];
            if let Some(clutch) = round.clutch_of(player) {
                out.clutches += 1;
                out.clutches_won += u32::from(clutch.won);
            }
            let died = round.kills.iter().any(|kill| kill.victim == player);
            let helped = round.kills.iter().any(|kill| {
                (kill.by_opponent && kill.attacker == Some(player))
                    || self.assisted(kill, player)
                    || (kill.victim == player && kill.traded)
            });
            let present = round.key_of(player).is_some();
            took_part += u32::from(present && (helped || !died));
        }
        if rounds > 0 {
            out.damage_per_round = (damage as f32 / rounds as f32).round() as u32;
            out.taking_part_percent = (took_part as f32 * 100.0 / rounds as f32).round() as u32;
        }
        for throw in &self.throws {
            if throw.kind == ThrowKind::Flash
                && throw.player == Some(player)
                && only.is_none_or(|only| only == throw.round)
            {
                for hit in self.useful_hits(throw) {
                    out.flashed += 1;
                    out.flash_seconds += hit.amount;
                }
                for hit in self.useful_teammate_hits(throw) {
                    out.flashed_teammates += 1;
                    out.flash_teammate_seconds += hit.amount;
                }
            }
        }
        out
    }

    fn assisted(&self, kill: &Kill, player: usize) -> bool {
        kill.assister == Some(player)
            && Some(player) != kill.attacker
            && player != kill.victim
            && !self.same_team(player, kill.victim)
    }

    /// Opponents a throw hurt, or blinded for long enough to matter.
    pub fn useful_hits<'a>(&'a self, throw: &'a Throw) -> impl Iterator<Item = &'a ThrowHit> {
        throw.hits.iter().filter(move |hit| {
            throw
                .player
                .is_some_and(|thrower| !self.same_team(thrower, hit.player))
                && (throw.kind != ThrowKind::Flash || hit.amount >= USEFUL_FLASH_SECONDS)
        })
    }

    /// Teammates other than the thrower for whom the throw was a real flash.
    pub fn useful_teammate_hits<'a>(
        &'a self,
        throw: &'a Throw,
    ) -> impl Iterator<Item = &'a ThrowHit> {
        throw.hits.iter().filter(move |hit| {
            throw.kind == ThrowKind::Flash
                && hit.amount >= USEFUL_FLASH_SECONDS
                && throw.player.is_some_and(|thrower| {
                    thrower != hit.player && self.same_team(thrower, hit.player)
                })
        })
    }

    /// The moments behind a number in the summary table.
    pub fn moments_of(
        &self,
        player: usize,
        metric: Metric,
        only: Option<usize>,
    ) -> Vec<StatMoment> {
        let kills = |wanted: &dyn Fn(&Kill) -> bool| {
            self.kills()
                .filter(|(at, kill)| only.is_none_or(|only| only == at.round) && wanted(kill))
                .map(|(at, _)| StatMoment::Kill(at))
                .collect::<Vec<_>>()
        };
        let mine = |kill: &Kill| kill.by_opponent && kill.attacker == Some(player);
        let lost = |kill: &Kill| kill.victim == player;
        let throws = |wanted: &dyn Fn(ThrowKind) -> bool| {
            (0..self.throws.len())
                .filter(|&index| {
                    let throw = &self.throws[index];
                    throw.player == Some(player)
                        && wanted(throw.kind)
                        && only.is_none_or(|only| only == throw.round)
                        && self.useful_hits(throw).next().is_some()
                })
                .map(StatMoment::Throw)
                .collect::<Vec<_>>()
        };
        let teammate_throws = || {
            (0..self.throws.len())
                .filter(|&index| {
                    let throw = &self.throws[index];
                    throw.player == Some(player)
                        && only.is_none_or(|only| only == throw.round)
                        && self.useful_teammate_hits(throw).next().is_some()
                })
                .map(StatMoment::Throw)
                .collect::<Vec<_>>()
        };
        match metric.listed() {
            Metric::Kills | Metric::Damage | Metric::TakingPart => kills(&mine),
            Metric::Deaths => kills(&lost),
            Metric::Assists => kills(&|kill| self.assisted(kill, player)),
            Metric::OpeningKills => kills(&|kill| mine(kill) && kill.opening),
            Metric::OpeningDeaths => kills(&|kill| lost(kill) && kill.opening),
            Metric::Trades => kills(&|kill| mine(kill) && kill.trade),
            Metric::Traded => kills(&|kill| lost(kill) && kill.traded),
            Metric::Clutches => self
                .rounds_in(only)
                .filter(|(_, round)| round.clutch_of(player).is_some())
                .map(|(index, _)| StatMoment::Clutch(index))
                .collect(),
            Metric::UtilityDamage => throws(&|kind| kind != ThrowKind::Flash),
            Metric::Flashed => throws(&|kind| kind == ThrowKind::Flash),
            Metric::FlashedTeammates => teammate_throws(),
        }
    }
}

/// One time a player was hurt.
struct Hurt {
    tick: i32,
    attacker: Option<usize>,
    victim: usize,
    weapon: String,
    /// What the hit was worth, and what the victim had left.
    hit: u32,
    left: Option<u32>,
    /// Health actually lost. A hit for 150 on someone with 5 health left only takes 5.
    health: u32,
    utility: bool,
}

impl Hurt {
    fn read(event: &DemoEvent, review: &ReviewMatch) -> Option<Self> {
        let number = |name: &str| {
            let value = event.extra.get(name)?.as_i64()?;
            u32::try_from(value).ok()
        };
        let weapon = event.weapon.clone().unwrap_or_default();
        let hit = number("dmg_health")?;
        Some(Self {
            tick: event.tick.get(),
            attacker: event.actor.as_ref().and_then(|id| review.player_of(id)),
            victim: review.player_of(event.target.as_ref()?)?,
            utility: weapon == "hegrenade" || weapon == "inferno",
            weapon,
            hit,
            left: number("health_post"),
            health: hit,
        })
    }
}

/// Work out the health each hit took. `hurts` are in tick order; same-tick hits are ordered
/// by remaining health descending so causal damage decay is preserved.
fn count_health_lost(hurts: &mut [Hurt], rounds: &[&RoundInfo]) {
    const FULL_HEALTH: u32 = 100;
    hurts.sort_by_key(|h| (h.tick, std::cmp::Reverse(h.left)));
    let mut health: BTreeMap<usize, u32> = BTreeMap::new();
    let mut round = 0;
    for hurt in hurts {
        while rounds
            .get(round)
            .is_some_and(|info| info.first_tick().get() <= hurt.tick)
        {
            round += 1;
            health.clear();
        }
        let before = health.get(&hurt.victim).copied().unwrap_or(FULL_HEALTH);
        let left = hurt.left.unwrap_or(before.saturating_sub(hurt.hit));
        hurt.health = if left <= before {
            (before - left).min(hurt.hit)
        } else {
            hurt.hit
        };
        health.insert(hurt.victim, left);
    }
}

/// Both teams in key order, and their names. Team 0 starts as T.
fn rosters(doc: &DemoDocument, rounds: &[&RoundInfo]) -> (Vec<ReviewPlayer>, [String; 2]) {
    let store = doc.tick_store();
    let mut players: Vec<ReviewPlayer> = Vec::new();
    // The tick store lists players in the order the server does, as the game's own keys do.
    for columns in &store.players {
        let side = rounds.iter().find_map(|round| {
            let live = round.freeze_end_tick.unwrap_or(round.first_tick()).get() + 1;
            let row = store.player_row(&columns.id, live)?;
            row.alive.then_some((live, row.team))
        });
        let Some((tick, side)) = side else {
            continue;
        };
        // Someone who joined later belongs to the team that is on their side at that time.
        let sides: Vec<Option<Team>> = players
            .iter()
            .map(|player| store.player_row(&player.id, tick).map(|row| row.team))
            .collect();
        let first_side = side_of_first_team(&players, &sides).unwrap_or(Team::Terrorist);
        let name = doc
            .players()
            .iter()
            .find(|player| player.id == columns.id)
            .map(|player| player.name.clone())
            .unwrap_or_else(|| "未知选手".to_string());
        players.push(ReviewPlayer {
            id: columns.id.clone(),
            name,
            team: usize::from(side != first_side),
        });
    }
    let clan = |team: usize| -> Option<String> {
        players
            .iter()
            .filter(|player| player.team == team)
            .find_map(|player| {
                doc.players()
                    .iter()
                    .find(|info| info.id == player.id)
                    .and_then(|info| info.team_clan_name.clone())
                    .filter(|name| !name.trim().is_empty())
            })
    };
    let clans = [clan(0), clan(1)];
    // FACEIT names a team after its captain, who then takes the first key.
    players.sort_by_key(|player| {
        let captain = clans[player.team]
            .as_deref()
            .and_then(|clan| clan.strip_prefix("team_"))
            == Some(player.name.as_str());
        (player.team, !captain)
    });
    let names = [
        team_name(clans[0].as_deref(), 0),
        team_name(clans[1].as_deref(), 1),
    ];
    (players, names)
}

fn team_name(clan: Option<&str>, team: usize) -> String {
    match clan {
        Some(clan) => match clan.strip_prefix("team_") {
            Some(captain) => format!("{captain} 队"),
            None => clan.to_string(),
        },
        None => ["A 队", "B 队"][team].to_string(),
    }
}

/// The side most of team 0 is on, given everyone's side.
fn side_of_first_team(players: &[ReviewPlayer], sides: &[Option<Team>]) -> Option<Team> {
    let mut balance = 0i32;
    for (player, side) in players.iter().zip(sides) {
        let as_first_team = match (side, player.team) {
            (Some(Team::Terrorist), 0) | (Some(Team::CounterTerrorist), 1) => 1,
            (Some(Team::CounterTerrorist), 0) | (Some(Team::Terrorist), 1) => -1,
            _ => 0,
        };
        balance += as_first_team;
    }
    match balance {
        0 => None,
        1.. => Some(Team::Terrorist),
        _ => Some(Team::CounterTerrorist),
    }
}

fn mark_openings_and_trades(kills: &mut [Kill], players: &[ReviewPlayer], trade_ticks: i32) {
    if let Some(first) = kills.iter_mut().find(|kill| kill.by_opponent) {
        first.opening = true;
        first.tags.insert(0, "首杀");
    }
    for index in 0..kills.len() {
        let (before, rest) = kills.split_at_mut(index);
        let kill = &mut rest[0];
        let Some(attacker) = kill.attacker.filter(|_| kill.by_opponent) else {
            continue;
        };
        for avenged in before.iter_mut() {
            if avenged.attacker == Some(kill.victim)
                && players[avenged.victim].team == players[attacker].team
                && avenged.tick >= kill.tick - trade_ticks
            {
                avenged.traded = true;
                kill.trade = true;
            }
        }
        if kill.trade {
            kill.tags.insert(0, "补枪");
        }
    }
}

fn find_clutches(round: &ReviewRound, players: &[ReviewPlayer]) -> Vec<Clutch> {
    let mut out: Vec<Clutch> = Vec::new();
    let mut alive: Vec<usize> = round.lineup.iter().flatten().copied().collect();
    for kill in round.kills.iter().filter(|kill| kill.tick <= round.end) {
        alive.retain(|player| *player != kill.victim);
        // Only the team that has just lost somebody can be down to one player.
        let team = players[kill.victim].team;
        let mut own = alive.iter().filter(|p| players[**p].team == team);
        let (Some(&last), None) = (own.next(), own.next()) else {
            continue;
        };
        let opponents = alive.len() - 1;
        if opponents > 0 {
            out.push(Clutch {
                tick: kill.tick,
                player: last,
                opponents,
                won: round.winner == Some(team),
            });
        }
    }
    out
}

fn flames_of_throw<'a>(doc: &'a DemoDocument, throw: &Throw) -> &'a [Flame] {
    let is_its =
        |fire: &&FireRecord| fire.start_tick.get() == throw.land && fire.position == throw.at;
    let Some(fire) = doc.fires().iter().find(is_its) else {
        return &[];
    };
    flames_of(
        &doc.hud_store().fires,
        fire.entity_id,
        throw.land..throw.end,
    )
}

/// Keep a point every few ticks up to where the grenade came to rest.
fn thin_path(flight: &[&GrenadeSample], land: i32, at: WorldPoint) -> Vec<(i32, WorldPoint)> {
    let mut path: Vec<(i32, WorldPoint)> = Vec::new();
    for sample in flight.iter().filter(|sample| sample.tick.get() < land) {
        let tick = sample.tick.get();
        if path
            .last()
            .is_none_or(|(last, point)| tick - last >= 6 && point.distance(sample.position) > 0.5)
        {
            path.push((tick, sample.position));
        }
    }
    path.push((land, at));
    path
}

#[cfg(test)]
mod tests;
