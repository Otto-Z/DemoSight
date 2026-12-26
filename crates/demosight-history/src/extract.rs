//! From an opened demo to what is kept of it.

use crate::record::{
    ClutchRecord, DeathRecord, FileFacts, HitRecord, MatchRecord, Played, PlayerRecord,
    RECORD_VERSION, RoundLine, RoundRecord, Side, TeamRecord, ThrowRecord,
};
use demosight_demo::cache::CacheOptions;
use demosight_demo::places::PlaceMap;
use demosight_demo::{DemoDocument, OpenOptions};
use demosight_domain::Team;
use demosight_review::data::{Kill, ReviewMatch, ReviewRound, Throw, ThrowHit, ThrowKind};
use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ReadError {
    #[error("无法读取文件：{0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Demo(#[from] demosight_demo::DemoError),
    #[error("这个 demo 里没有完整的回合")]
    NoRounds,
}

/// A demo file, looked at but not read as a demo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoFile {
    pub key: String,
    pub facts: FileFacts,
}

impl DemoFile {
    pub fn look_at(path: &Path) -> std::io::Result<Self> {
        let facts = file_facts(path)?;
        let mut file = std::fs::File::open(path)?;
        let mut hasher = blake3::Hasher::new();
        let mut buffer = vec![0u8; 1024 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        Ok(Self {
            key: hasher.finalize().to_hex().to_string(),
            facts,
        })
    }
}

pub fn file_facts(path: &Path) -> std::io::Result<FileFacts> {
    let meta = std::fs::metadata(path)?;
    let modified = meta.modified().ok();
    Ok(FileFacts {
        path: path.display().to_string(),
        size: meta.len(),
        modified_unix_secs: modified
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .and_then(|since| i64::try_from(since.as_secs()).ok()),
    })
}

/// Read a demo that is not open anywhere. Leaves no playback cache behind: going through a folder
/// of old demos would otherwise fill the disk.
pub fn read_demo(path: &Path) -> Result<MatchRecord, ReadError> {
    let file = DemoFile::look_at(path)?;
    let doc =
        DemoDocument::open_with_options(path, OpenOptions::with_cache(CacheOptions::disabled()))?;
    let places = PlaceMap::read(doc.parser())?;
    record_match(&doc, &ReviewMatch::build(&doc), &places, file)
}

/// Take what is kept out of a demo that is already open.
pub fn record_match(
    doc: &DemoDocument,
    review: &ReviewMatch,
    places: &PlaceMap,
    file: DemoFile,
) -> Result<MatchRecord, ReadError> {
    let reader = Reader {
        doc,
        review,
        places,
    };
    let rounds: Vec<RoundRecord> = (0..review.rounds.len()).map(|i| reader.round(i)).collect();
    if rounds.is_empty() {
        return Err(ReadError::NoRounds);
    }
    let score = review.rounds.last().map_or([0, 0], |round| round.score);
    let deaths = review.rounds.iter().enumerate().flat_map(|(index, round)| {
        round
            .kills
            .iter()
            .map(move |kill| reader.death(index, round, kill))
    });
    let mut record = MatchRecord {
        version: RECORD_VERSION,
        key: file.key,
        match_id: platform_match_id(&doc.parser().convars().unwrap_or_default()),
        fingerprint: String::new(),
        played: Played {
            unix_secs: file.facts.modified_unix_secs.unwrap_or(0),
            confirmed: false,
        },
        file: file.facts,
        build: Some(doc.summary().build_num).filter(|build| *build > 0),
        map: doc.summary().map_name.clone(),
        tick_rate: review.tick_rate,
        teams: [0, 1].map(|team| TeamRecord {
            name: review.team_names[team].clone(),
            score: score[team],
        }),
        players: review
            .players
            .iter()
            .map(|player| PlayerRecord {
                steam_id: player.id.steam_id,
                name: player.name.clone(),
                team: player.team,
            })
            .collect(),
        deaths: deaths.collect(),
        rounds,
        throws: review
            .throws
            .iter()
            .filter_map(|t| reader.throw(t))
            .collect(),
    };
    record.fingerprint = fingerprint(&record);
    Ok(record)
}

#[derive(Clone, Copy)]
struct Reader<'a> {
    doc: &'a DemoDocument,
    review: &'a ReviewMatch,
    places: &'a PlaceMap,
}

impl Reader<'_> {
    fn round(&self, index: usize) -> RoundRecord {
        let round = &self.review.rounds[index];
        let stats = self.review.stats(Some(index));
        let lines = (0..self.review.players.len())
            .map(|player| {
                round.key_of(player).map(|_| RoundLine {
                    damage: round.damage[player],
                    utility_damage: round.utility_damage[player],
                    // Over one round this is all or nothing.
                    took_part: stats[player].taking_part_percent > 0,
                })
            })
            .collect();
        let side = |team: Team| Side::of(team).unwrap_or(Side::T);
        RoundRecord {
            number: round.number,
            sides: round.sides.map(side),
            winner: round.winner,
            lines,
            clutches: round
                .clutches
                .iter()
                .map(|clutch| ClutchRecord {
                    player: clutch.player,
                    opponents: clutch.opponents,
                    won: clutch.won,
                })
                .collect(),
        }
    }

    fn death(&self, index: usize, round: &ReviewRound, kill: &Kill) -> DeathRecord {
        let victim = &self.review.players[kill.victim].id;
        // The last moment alive. After it the body may already be sliding away.
        let stood = (1..=8).find_map(|back| {
            self.doc
                .tick_store()
                .player_row(victim, kill.tick - back)
                .filter(|row| row.alive)
                .and_then(|row| row.position)
        });
        let place = |player: usize| {
            self.places
                .of_player(&self.review.players[player].id, kill.tick)
                .map(String::from)
        };
        DeathRecord {
            round: index,
            tick: kill.tick,
            seconds: (kill.tick - round.live) as f32 / self.review.tick_rate,
            victim: kill.victim,
            attacker: kill.attacker,
            assister: kill.assister,
            by_opponent: kill.by_opponent,
            weapon: kill.weapon.clone(),
            headshot: kill.headshot,
            opening: kill.opening,
            trade: kill.trade,
            traded: kill.traded,
            victim_blind: kill.victim_blind,
            at: stood,
            place: place(kill.victim),
            attacker_place: kill.attacker.and_then(place),
        }
    }

    fn throw(&self, throw: &Throw) -> Option<ThrowRecord> {
        let player = throw.player?;
        let hits = throw.hits.iter().map(|hit| HitRecord {
            player: hit.player,
            amount: hit.amount,
            killed_blind: throw.kind == ThrowKind::Flash && self.killed_blind(throw, player, hit),
        });
        Some(ThrowRecord {
            round: throw.round,
            tick: throw.start,
            kind: throw.kind.into(),
            player,
            from: self
                .places
                .of_player(&self.review.players[player].id, throw.start)
                .map(String::from),
            to: self.places.near(throw.at).map(String::from),
            at: throw.at,
            hits: hits.collect(),
        })
    }

    /// Whether the thrower's team killed someone this flash still blinded.
    fn killed_blind(&self, throw: &Throw, thrower: usize, hit: &ThrowHit) -> bool {
        let team = |player: usize| self.review.players[player].team;
        let blind_until = throw.land as f32 + hit.amount * self.review.tick_rate;
        team(thrower) != team(hit.player)
            && self.review.rounds[throw.round].kills.iter().any(|kill| {
                kill.victim == hit.player
                    && kill.attacker.is_some_and(|by| team(by) == team(thrower))
                    && kill.tick >= throw.land
                    && (kill.tick as f32) < blind_until
            })
    }
}

/// FACEIT servers put the number of the match into one of the server's settings, for example
/// `1-89f414e0-4d9c-41bf-8a86-08abe76a6742-1-1`. The last part tells the demos of a match apart
/// when a server was restarted.
fn platform_match_id(settings: &[(String, String)]) -> Option<String> {
    settings
        .iter()
        .map(|(_, value)| value.trim())
        .find(|value| is_faceit_id(value))
        .map(String::from)
}

fn is_faceit_id(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let hex = |part: &str, length: usize| {
        part.len() == length && part.bytes().all(|b| b.is_ascii_hexdigit())
    };
    parts.len() == 8
        && digits(parts[0])
        && [(1, 8), (2, 4), (3, 4), (4, 4), (5, 12)]
            .iter()
            .all(|(index, length)| hex(parts[*index], *length))
        && digits(parts[6])
        && digits(parts[7])
}

/// Who killed whom in what order on which map. Ticks are left out: two recordings of one match do
/// not start at the same moment.
pub fn fingerprint(record: &MatchRecord) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(record.map.as_bytes());
    let id = |player: usize| record.players[player].steam_id.unwrap_or(0).to_le_bytes();
    for (index, round) in record.rounds.iter().enumerate() {
        hasher.update(&[255, round.winner.map_or(2, |team| team as u8)]);
        for death in record.deaths.iter().filter(|death| death.round == index) {
            hasher.update(&id(death.victim));
            hasher.update(&death.attacker.map_or([0; 8], id));
        }
    }
    hasher.finalize().to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_faceit_match_number_is_found_among_the_server_settings() {
        let settings = [
            ("mp_roundtime", "1.92"),
            ("sv_tags", "1-2-3"),
            ("some_setting", "1-89f414e0-4d9c-41bf-8a86-08abe76a6742-1-1"),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()));
        assert_eq!(
            platform_match_id(&settings).as_deref(),
            Some("1-89f414e0-4d9c-41bf-8a86-08abe76a6742-1-1")
        );
        assert_eq!(platform_match_id(&settings[..2]), None);
        assert!(!is_faceit_id("1-89f414e0-4d9c-41bf-8a86-08abe76a6742"));
        assert!(!is_faceit_id("1-89f414e0-4d9c-41bf-8a86-08abe76a674z-1-1"));
    }
}
