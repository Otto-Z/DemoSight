//! What is kept of one match.

use demosight_domain::{Team, WorldPoint};
use demosight_review::data::ThrowKind;
use serde::{Deserialize, Serialize};

/// Raise this when a field gets a new meaning or a new one is needed. Records with another number
/// are not used, and their demos have to be read again.
pub const RECORD_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchRecord {
    pub version: u32,
    /// BLAKE3 of the demo file, as the notes use it.
    pub key: String,
    /// The number the match has on its platform, when the demo says so.
    pub match_id: Option<String>,
    /// The same for two recordings of one match.
    pub fingerprint: String,
    pub file: FileFacts,
    pub played: Played,
    /// Build number of the game. It only ever goes up, so it puts matches in order where the times
    /// of their files do not.
    pub build: Option<i32>,
    /// Raw map name, such as `de_mirage`.
    pub map: String,
    pub tick_rate: f32,
    pub teams: [TeamRecord; 2],
    pub players: Vec<PlayerRecord>,
    pub rounds: Vec<RoundRecord>,
    pub deaths: Vec<DeathRecord>,
    pub throws: Vec<ThrowRecord>,
}

/// The demo file a record was made from, to find it again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileFacts {
    pub path: String,
    pub size: u64,
    pub modified_unix_secs: Option<i64>,
}

/// When the match was played. A demo does not say, so this starts out as the time of its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Played {
    pub unix_secs: i64,
    /// Set by the user rather than taken from the file.
    pub confirmed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamRecord {
    pub name: String,
    pub score: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerRecord {
    /// None for a bot. Bots are not followed from one match to the next.
    pub steam_id: Option<u64>,
    pub name: String,
    pub team: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Side {
    T,
    #[serde(rename = "CT")]
    Ct,
}

impl Side {
    pub fn of(team: Team) -> Option<Self> {
        match team {
            Team::Terrorist => Some(Self::T),
            Team::CounterTerrorist => Some(Self::Ct),
            Team::Spectator | Team::Unknown => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoundRecord {
    pub number: i32,
    /// By team.
    pub sides: [Side; 2],
    /// The team that won.
    pub winner: Option<usize>,
    /// By player. None for someone who was not in this round.
    pub lines: Vec<Option<RoundLine>>,
    /// Against one opponent both players have one.
    pub clutches: Vec<ClutchRecord>,
}

/// What one player did in one round.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundLine {
    pub damage: u32,
    pub utility_damage: u32,
    /// Got a kill or an assist, survived, or was traded.
    pub took_part: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClutchRecord {
    pub player: usize,
    pub opponents: usize,
    pub won: bool,
}

/// One death. Players are indices into `MatchRecord::players`, rounds into `MatchRecord::rounds`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeathRecord {
    pub round: usize,
    pub tick: i32,
    /// Seconds after the round went live.
    pub seconds: f32,
    pub victim: usize,
    pub attacker: Option<usize>,
    pub assister: Option<usize>,
    /// Killed by an opponent, not by a teammate, a fall or the bomb.
    pub by_opponent: bool,
    pub weapon: String,
    pub headshot: bool,
    /// The first kill of an opponent in the round.
    pub opening: bool,
    /// This kill traded a teammate.
    pub trade: bool,
    /// The victim was traded afterwards.
    pub traded: bool,
    pub victim_blind: bool,
    pub at: Option<WorldPoint>,
    /// Raw place names, such as `BombsiteA`.
    pub place: Option<String>,
    pub attacker_place: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Utility {
    Smoke,
    Flash,
    He,
    Fire,
    Decoy,
}

impl From<ThrowKind> for Utility {
    fn from(kind: ThrowKind) -> Self {
        match kind {
            ThrowKind::Smoke => Self::Smoke,
            ThrowKind::Flash => Self::Flash,
            ThrowKind::He => Self::He,
            ThrowKind::Fire => Self::Fire,
            ThrowKind::Decoy => Self::Decoy,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThrowRecord {
    pub round: usize,
    pub tick: i32,
    pub kind: Utility,
    pub player: usize,
    pub from: Option<String>,
    pub to: Option<String>,
    pub at: WorldPoint,
    pub hits: Vec<HitRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HitRecord {
    pub player: usize,
    /// Seconds for a flash, health for a grenade or fire.
    pub amount: f32,
    /// Killed by the thrower's team while still blind from this flash.
    pub killed_blind: bool,
}

impl MatchRecord {
    /// The index of a player by Steam number.
    pub fn player(&self, steam_id: u64) -> Option<usize> {
        self.players
            .iter()
            .position(|player| player.steam_id == Some(steam_id))
    }

    pub fn same_team(&self, a: usize, b: usize) -> bool {
        self.players[a].team == self.players[b].team
    }

    /// The side `player` was on in a round.
    pub fn side(&self, round: usize, player: usize) -> Side {
        self.rounds[round].sides[self.players[player].team]
    }

    /// Whether every number that points into another list has something to point at. A file that
    /// was edited or damaged is caught here instead of in the middle of a screen.
    pub fn is_sound(&self) -> bool {
        let (players, rounds) = (self.players.len(), self.rounds.len());
        let player = |index: usize| index < players;
        let maybe = |index: Option<usize>| index.is_none_or(player);
        !self.key.is_empty()
            && self.tick_rate.is_finite()
            && self.tick_rate > 0.0
            && self.players.iter().all(|p| p.team < 2)
            && self.rounds.iter().all(|round| {
                round.lines.len() == players
                    && round.winner.is_none_or(|team| team < 2)
                    && round.clutches.iter().all(|clutch| player(clutch.player))
            })
            && self.deaths.iter().all(|death| {
                death.round < rounds
                    && player(death.victim)
                    && maybe(death.attacker)
                    && maybe(death.assister)
            })
            && self.throws.iter().all(|throw| {
                throw.round < rounds
                    && player(throw.player)
                    && throw.hits.iter().all(|hit| player(hit.player))
            })
    }
}
