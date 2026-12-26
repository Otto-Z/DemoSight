//! Made-up matches for the tests. None of this is from a real demo: there was only one real demo
//! when this was written, and every player here is called 测试选手.
#![allow(dead_code)]

use demosight_domain::WorldPoint;
use demosight_history::record::{
    DeathRecord, FileFacts, HitRecord, MatchRecord, Played, PlayerRecord, RECORD_VERSION,
    RoundLine, RoundRecord, Side, TeamRecord, ThrowRecord, Utility,
};

pub const DAY: i64 = 24 * 60 * 60;
/// Steam number of the player at `index`.
pub fn steam(index: usize) -> u64 {
    76_561_190_000_000_000 + index as u64
}

pub fn key(number: usize) -> String {
    format!("{number:064x}")
}

/// Ten players, `rounds` rounds, team 0 as T in the first half, and nothing happened yet.
pub fn quiet_match(number: usize, map: &str, rounds: usize) -> MatchRecord {
    let half = rounds.div_ceil(2);
    let line = Some(RoundLine::default());
    MatchRecord {
        version: RECORD_VERSION,
        key: key(number),
        match_id: None,
        fingerprint: format!("made-up match {number}"),
        file: FileFacts {
            path: format!("test-{number}.dem"),
            size: 1000 + number as u64,
            modified_unix_secs: Some(number as i64 * DAY),
        },
        played: Played {
            unix_secs: number as i64 * DAY,
            confirmed: false,
        },
        build: None,
        map: map.to_string(),
        tick_rate: 64.0,
        teams: ["测试一队", "测试二队"].map(|name| TeamRecord {
            name: name.to_string(),
            score: 0,
        }),
        players: (0..10)
            .map(|index| PlayerRecord {
                steam_id: Some(steam(index)),
                name: format!("测试选手 {index}"),
                team: index / 5,
            })
            .collect(),
        rounds: (0..rounds)
            .map(|round| RoundRecord {
                number: round as i32 + 1,
                sides: if round < half {
                    [Side::T, Side::Ct]
                } else {
                    [Side::Ct, Side::T]
                },
                winner: Some(round % 2),
                lines: vec![line; 10],
                clutches: Vec::new(),
            })
            .collect(),
        deaths: Vec::new(),
        throws: Vec::new(),
    }
}

/// An opponent kills `victim`; both stand in named places.
pub fn death(round: usize, attacker: usize, victim: usize, places: [&str; 2]) -> DeathRecord {
    let [attacker_place, place] = places.map(|name| Some(name.to_string()));
    DeathRecord {
        round,
        tick: round as i32 * 6400 + 640,
        seconds: 10.0,
        victim,
        attacker: Some(attacker),
        assister: None,
        by_opponent: attacker / 5 != victim / 5,
        weapon: "AK-47".to_string(),
        headshot: false,
        opening: false,
        trade: false,
        traded: false,
        victim_blind: false,
        at: Some(WorldPoint::new(100.0, 200.0, 0.0)),
        place,
        attacker_place,
    }
}

pub fn opening(round: usize, attacker: usize, victim: usize, places: [&str; 2]) -> DeathRecord {
    DeathRecord {
        opening: true,
        ..death(round, attacker, victim, places)
    }
}

pub fn throw(round: usize, player: usize, kind: Utility, hits: &[(usize, f32)]) -> ThrowRecord {
    ThrowRecord {
        round,
        tick: round as i32 * 6400 + 320,
        kind,
        player,
        from: Some("TSpawn".to_string()),
        to: Some("Middle".to_string()),
        at: WorldPoint::ZERO,
        hits: hits
            .iter()
            .map(|&(player, amount)| HitRecord {
                player,
                amount,
                killed_blind: false,
            })
            .collect(),
    }
}

/// The same numbers on every run and every machine.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % limit
    }

    pub fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

pub const MAPS: [&str; 3] = ["de_mirage", "de_inferno", "de_nuke"];
const PLACES: [&str; 6] = [
    "BombsiteA",
    "BombsiteB",
    "Middle",
    "Connector",
    "Ramp",
    "TSpawn",
];

/// A match in which everything happens at random. `success` is how often, in percent, player 0
/// wins an opening duel.
pub fn busy_match(number: usize, success: usize) -> MatchRecord {
    let mut dice = Dice::new(number as u64 + 1);
    let map = MAPS[dice.below(MAPS.len())];
    let rounds = 16 + dice.below(15);
    let mut game = quiet_match(number, map, rounds);
    for round in 0..rounds {
        let spot = |dice: &mut Dice| PLACES[dice.below(PLACES.len())];
        let places = [spot(&mut dice), spot(&mut dice)];
        // Player 0 or 5 is in most opening duels.
        let (own, other) = (
            if dice.chance(60) { 0 } else { dice.below(5) },
            5 + dice.below(5),
        );
        let first = if own == 0 && dice.chance(success) || own != 0 && dice.chance(50) {
            opening(round, own, other, places)
        } else {
            opening(round, other, own, places)
        };
        let mut dead = vec![first.victim];
        game.deaths.push(first);
        for _ in 0..dice.below(7) {
            let (attacker, victim) = (dice.below(10), dice.below(10));
            if attacker == victim || dead.contains(&attacker) || dead.contains(&victim) {
                continue;
            }
            let mut next = death(round, attacker, victim, [spot(&mut dice), spot(&mut dice)]);
            next.traded = dice.chance(30);
            next.victim_blind = dice.chance(10);
            next.seconds = dice.below(100) as f32;
            dead.push(victim);
            game.deaths.push(next);
        }
        for line in game.rounds[round].lines.iter_mut() {
            *line = dice.chance(97).then(|| RoundLine {
                damage: dice.below(200) as u32,
                utility_damage: dice.below(30) as u32,
                took_part: dice.chance(70),
            });
        }
        let kinds = [
            Utility::Smoke,
            Utility::Flash,
            Utility::He,
            Utility::Fire,
            Utility::Decoy,
        ];
        for _ in 0..dice.below(9) {
            let kind = kinds[dice.below(kinds.len())];
            let mut hits = Vec::new();
            if !matches!(kind, Utility::Smoke | Utility::Decoy) {
                for player in 0..10 {
                    if dice.chance(15) {
                        hits.push((player, (1 + dice.below(40)) as f32 / 10.0));
                    }
                }
            }
            let mut thrown = throw(round, dice.below(10), kind, &hits);
            thrown.to = dice.chance(90).then(|| spot(&mut dice).to_string());
            game.throws.push(thrown);
        }
    }
    game
}
