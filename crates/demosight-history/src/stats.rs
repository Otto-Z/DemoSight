//! Numbers of one player over several matches.
//!
//! Everything is counted in the matches and added up; averages are never averaged. Every number
//! keeps what it was counted from, because three opening duels say much less than thirty.

use crate::record::{DeathRecord, MatchRecord, RoundLine, Side, ThrowRecord, Utility};
use demosight_domain::WorldPoint;
use demosight_review::data::USEFUL_FLASH_SECONDS;
use std::collections::BTreeMap;

/// Which rounds of which matches to count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    /// Steam number.
    pub player: u64,
    pub map: Option<String>,
    pub side: Option<Side>,
    /// Matches played at this time or later.
    pub since: Option<i64>,
    /// Only the last so many of the matches that are left.
    pub last: Option<usize>,
}

impl Filter {
    pub fn player(player: u64) -> Self {
        Self {
            player,
            map: None,
            side: None,
            since: None,
            last: None,
        }
    }

    pub fn on_map(mut self, map: impl Into<String>) -> Self {
        self.map = Some(map.into());
        self
    }

    pub fn as_side(mut self, side: Side) -> Self {
        self.side = Some(side);
        self
    }

    pub fn since(mut self, unix_secs: i64) -> Self {
        self.since = Some(unix_secs);
        self
    }

    pub fn last(mut self, matches: usize) -> Self {
        self.last = Some(matches);
        self
    }
}

/// So much out of, or for each of, so many.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Ratio {
    pub amount: f64,
    pub of: f64,
}

impl Ratio {
    pub fn new(amount: impl Into<f64>, of: impl Into<f64>) -> Self {
        Self {
            amount: amount.into(),
            of: of.into(),
        }
    }

    /// None when there is nothing to divide by.
    pub fn value(self) -> Option<f64> {
        (self.of > 0.0).then(|| self.amount / self.of)
    }

    fn plus(self, other: Self) -> Self {
        Self {
            amount: self.amount + other.amount,
            of: self.of + other.of,
        }
    }
}

fn count(items: usize) -> f64 {
    items as f64
}

/// A number that can be followed from match to match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Metric {
    /// Opening duels won, of those taken.
    OpeningSuccess,
    /// Rounds in which the player was in the opening duel.
    OpeningTaken,
    /// Deaths a teammate traded.
    TradedDeaths,
    TakingPart,
    /// Kills of opponents per round.
    KillsPerRound,
    /// Share of opponent kills that were headshots.
    HeadshotRate,
    /// Damage per round.
    Damage,
    /// Damage with grenades and fire per round.
    UtilityDamage,
    /// Flashes that blinded an opponent for long enough.
    FlashSuccess,
    /// Opponents blinded for long enough per flash.
    FlashedPerFlash,
    /// Damage per grenade.
    HeDamage,
    /// Damage per molotov or incendiary.
    FireDamage,
}

/// Whether a metric is a share of something or an amount for each of something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Share,
    Each,
}

impl Metric {
    pub const ALL: [Self; 12] = [
        Self::OpeningSuccess,
        Self::OpeningTaken,
        Self::TradedDeaths,
        Self::TakingPart,
        Self::KillsPerRound,
        Self::HeadshotRate,
        Self::Damage,
        Self::UtilityDamage,
        Self::FlashSuccess,
        Self::FlashedPerFlash,
        Self::HeDamage,
        Self::FireDamage,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::OpeningSuccess => "首杀成功率",
            Self::OpeningTaken => "参与首杀对决",
            Self::TradedDeaths => "阵亡后被补枪",
            Self::TakingPart => "参与率",
            Self::KillsPerRound => "每回合击杀",
            Self::HeadshotRate => "爆头率",
            Self::Damage => "每回合伤害",
            Self::UtilityDamage => "每回合道具伤害",
            Self::FlashSuccess => "闪光有效率",
            Self::FlashedPerFlash => "每颗闪光闪到",
            Self::HeDamage => "每颗手雷伤害",
            Self::FireDamage => "每颗燃烧弹伤害",
        }
    }

    pub fn unit(self) -> Unit {
        match self {
            Self::OpeningSuccess
            | Self::OpeningTaken
            | Self::TradedDeaths
            | Self::TakingPart
            | Self::HeadshotRate
            | Self::FlashSuccess => Unit::Share,
            Self::KillsPerRound
            | Self::Damage
            | Self::UtilityDamage
            | Self::FlashedPerFlash
            | Self::HeDamage
            | Self::FireDamage => Unit::Each,
        }
    }

    /// None when more is neither better nor worse, only different.
    pub fn more_is_better(self) -> Option<bool> {
        match self {
            Self::OpeningTaken => None,
            _ => Some(true),
        }
    }
}

/// One match in a trend.
#[derive(Debug, Clone, PartialEq)]
pub struct Point<'a> {
    pub game: &'a MatchRecord,
    pub ratio: Ratio,
}

/// The last matches against the ones before them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Change {
    pub before: Ratio,
    pub after: Ratio,
    pub verdict: Verdict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Better,
    Worse,
    /// Clearly different, for a metric that is neither good nor bad.
    Different,
    /// The two could differ this much by chance.
    Unclear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerSummary {
    pub steam_id: u64,
    /// The name in the latest match.
    pub name: String,
    pub matches: usize,
    pub last_played: i64,
}

/// First kills of a round, won and lost.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Openings {
    pub rounds: usize,
    pub won: usize,
    pub lost: usize,
    /// Rounds the team won after the player won or lost the opening duel.
    pub round_after_won: usize,
    pub round_after_lost: usize,
    /// By where the player stood, the most duels first.
    pub places: Vec<OpeningPlace>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpeningPlace {
    pub place: Place,
    pub won: usize,
    pub lost: usize,
}

impl Openings {
    pub fn success(&self) -> Ratio {
        Ratio::new(count(self.won), count(self.won + self.lost))
    }

    pub fn taken(&self) -> Ratio {
        Ratio::new(count(self.won + self.lost), count(self.rounds))
    }
}

/// A part of a map. Raw names: the same word can be on several maps and mean another spot.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Place {
    pub map: String,
    /// None when the demo does not name the place.
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Deaths<'a> {
    pub rounds: usize,
    /// Every time an opponent killed the player, in order.
    pub all: Vec<Death<'a>>,
    /// Most deaths first.
    pub places: Vec<PlaceDeaths>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Death<'a> {
    pub game: &'a MatchRecord,
    pub death: &'a DeathRecord,
    pub side: Side,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaceDeaths {
    pub place: Place,
    pub deaths: usize,
    /// Kills the player made while standing here. Dying a lot where one also kills a lot is a
    /// place one fights in, not a mistake.
    pub kills: usize,
    pub opening: usize,
    /// Nobody traded the player.
    pub untraded: usize,
    /// Blind from a flash when killed.
    pub blind: usize,
    pub as_t: usize,
    /// Average seconds into the round.
    pub seconds: f32,
    /// Where the killers stood, most often first.
    pub killers: Vec<(Option<String>, usize)>,
    /// The middle of the deaths, for a mark on the map.
    pub centre: Option<WorldPoint>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UtilityUse {
    pub rounds: usize,
    pub damage: u32,
    pub smokes: Thrown,
    pub flashes: Thrown,
    pub grenades: Thrown,
    pub fires: Thrown,
}

/// What came of all throws of one kind.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Thrown {
    pub thrown: usize,
    /// Throws that hurt an opponent, or blinded one for long enough. Always 0 for smokes: a demo
    /// shows where a smoke went, not whether it helped.
    pub useful: usize,
    /// Opponents hit, counted again for every throw.
    pub opponents: usize,
    /// Health taken from opponents, or seconds they were blind.
    pub amount: f64,
    /// Teammates hit, not counting the thrower.
    pub teammates: usize,
    /// Opponents killed while still blind from the flash.
    pub killed_blind: usize,
    /// By where it landed, the most throws first.
    pub places: Vec<ThrownAt>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThrownAt {
    pub place: Place,
    pub thrown: usize,
    pub useful: usize,
    pub amount: f64,
}

impl Thrown {
    pub fn success(&self) -> Ratio {
        Ratio::new(count(self.useful), count(self.thrown))
    }

    pub fn amount_each(&self) -> Ratio {
        Ratio::new(self.amount, count(self.thrown))
    }
}

/// Records in the order they were played.
#[derive(Debug, Clone, Default)]
pub struct History<'a> {
    matches: Vec<&'a MatchRecord>,
}

/// One player in one match, with the rounds the filter leaves.
#[derive(Clone, Copy)]
struct Seat<'a> {
    game: &'a MatchRecord,
    player: usize,
    side: Option<Side>,
}

impl<'a> History<'a> {
    pub fn new(matches: impl IntoIterator<Item = &'a MatchRecord>) -> Self {
        let mut matches: Vec<&MatchRecord> = matches.into_iter().collect();
        // The time of a file is when it was downloaded, which may be all at once and in any
        // order. Matches of different builds of the game are put right by the build.
        let builds = matches.iter().all(|game| game.build.is_some());
        matches.sort_by_key(|game| {
            let build = game.build.filter(|_| builds);
            (build, game.played.unix_secs, &game.key)
        });
        Self { matches }
    }

    /// Oldest first.
    pub fn matches(&self) -> &[&'a MatchRecord] {
        &self.matches
    }

    /// Everyone in the matches. Whoever was in the most comes first, so the user and the people
    /// they play with are at the top without being asked who they are.
    pub fn players(&self) -> Vec<PlayerSummary> {
        let mut players: BTreeMap<u64, PlayerSummary> = BTreeMap::new();
        for game in &self.matches {
            for player in &game.players {
                let Some(steam_id) = player.steam_id else {
                    continue;
                };
                let known = players.entry(steam_id).or_insert_with(|| PlayerSummary {
                    steam_id,
                    name: String::new(),
                    matches: 0,
                    last_played: 0,
                });
                known.name.clone_from(&player.name);
                known.matches += 1;
                known.last_played = game.played.unix_secs;
            }
        }
        let mut players: Vec<PlayerSummary> = players.into_values().collect();
        players.sort_by(|a, b| {
            (b.matches, b.last_played, &a.name).cmp(&(a.matches, a.last_played, &b.name))
        });
        players
    }

    /// How many matches others played on the same team as `player`, most first.
    pub fn teammates(&self, player: u64) -> Vec<(u64, usize)> {
        let mut together: BTreeMap<u64, usize> = BTreeMap::new();
        for game in &self.matches {
            let Some(own) = game.player(player) else {
                continue;
            };
            for (index, other) in game.players.iter().enumerate() {
                if index != own
                    && game.same_team(own, index)
                    && let Some(steam_id) = other.steam_id
                {
                    *together.entry(steam_id).or_default() += 1;
                }
            }
        }
        let mut together: Vec<(u64, usize)> = together.into_iter().collect();
        together.sort_by_key(|(steam_id, matches)| (std::cmp::Reverse(*matches), *steam_id));
        together
    }

    /// Maps `player` was on and how often, most first.
    pub fn maps(&self, player: u64) -> Vec<(&'a str, usize)> {
        let games = self
            .matches
            .iter()
            .filter(|game| game.player(player).is_some());
        most_first(games.map(|game| game.map.as_str()))
    }

    /// The matches a filter leaves, oldest first.
    pub fn selected(&self, filter: &Filter) -> Vec<&'a MatchRecord> {
        self.seats(filter).iter().map(|seat| seat.game).collect()
    }

    fn seats(&self, filter: &Filter) -> Vec<Seat<'a>> {
        let mut seats: Vec<Seat<'a>> = self
            .matches
            .iter()
            .filter(|game| filter.map.as_ref().is_none_or(|map| *map == game.map))
            .filter(|game| {
                filter
                    .since
                    .is_none_or(|since| game.played.unix_secs >= since)
            })
            .filter_map(|game| {
                Some(Seat {
                    game,
                    player: game.player(filter.player)?,
                    side: filter.side,
                })
            })
            .collect();
        if let Some(last) = filter.last {
            seats.drain(..seats.len().saturating_sub(last));
        }
        seats
    }

    pub fn openings(&self, filter: &Filter) -> Openings {
        let mut out = Openings::default();
        let mut places: BTreeMap<Place, (usize, usize)> = BTreeMap::new();
        for seat in self.seats(filter) {
            out.rounds += seat.lines().count();
            for (death, won) in seat.openings() {
                let after = seat.game.rounds[death.round].winner == Some(seat.team());
                let stood = if won {
                    out.won += 1;
                    out.round_after_won += usize::from(after);
                    &death.attacker_place
                } else {
                    out.lost += 1;
                    out.round_after_lost += usize::from(after);
                    &death.place
                };
                let tally = places.entry(seat.place(stood)).or_default();
                if won {
                    tally.0 += 1;
                } else {
                    tally.1 += 1;
                }
            }
        }
        out.places = places
            .into_iter()
            .map(|(place, (won, lost))| OpeningPlace { place, won, lost })
            .collect();
        out.places
            .sort_by_key(|place| std::cmp::Reverse(place.won + place.lost));
        out
    }

    pub fn deaths(&self, filter: &Filter) -> Deaths<'a> {
        let mut out = Deaths::default();
        let mut kills: BTreeMap<Place, usize> = BTreeMap::new();
        for seat in self.seats(filter) {
            out.rounds += seat.lines().count();
            out.all.extend(seat.lost().map(|death| Death {
                game: seat.game,
                death,
                side: seat.game.side(death.round, seat.player),
            }));
            for kill in seat.kills() {
                *kills.entry(seat.place(&kill.attacker_place)).or_default() += 1;
            }
        }
        let mut places: BTreeMap<Place, Vec<Death<'a>>> = BTreeMap::new();
        for death in &out.all {
            let place = Place {
                map: death.game.map.clone(),
                name: death.death.place.clone(),
            };
            places.entry(place).or_default().push(*death);
        }
        out.places = places
            .into_iter()
            .map(|(place, deaths)| {
                let kills = kills.get(&place).copied().unwrap_or(0);
                PlaceDeaths::new(place, &deaths, kills)
            })
            .collect();
        out.places
            .sort_by_key(|place| std::cmp::Reverse(place.deaths));
        out
    }

    pub fn utility(&self, filter: &Filter) -> UtilityUse {
        let seats = self.seats(filter);
        let thrown = |kind: Utility| Thrown::new(&seats, kind);
        UtilityUse {
            rounds: seats.iter().map(|seat| seat.lines().count()).sum(),
            damage: seats
                .iter()
                .flat_map(|seat| seat.lines())
                .map(|line| line.utility_damage)
                .sum(),
            smokes: thrown(Utility::Smoke),
            flashes: thrown(Utility::Flash),
            grenades: thrown(Utility::He),
            fires: thrown(Utility::Fire),
        }
    }

    /// A metric match by match, oldest first. A match without anything to count, such as one
    /// without a single flash, is there with nothing to divide by.
    pub fn trend(&self, filter: &Filter, metric: Metric) -> Vec<Point<'a>> {
        self.seats(filter)
            .into_iter()
            .map(|seat| Point {
                game: seat.game,
                ratio: seat.ratio(metric),
            })
            .collect()
    }

    pub fn total(&self, filter: &Filter, metric: Metric) -> Ratio {
        sum(&self.trend(filter, metric))
    }

    /// The last `recent` of the matches a filter leaves against those before them.
    pub fn change(&self, filter: &Filter, metric: Metric, recent: usize) -> Option<Change> {
        let trend = self.trend(filter, metric);
        compare(&trend, recent, metric.unit(), metric.more_is_better())
    }

    /// Whether the player dies in a place more or less often than before, going by the rounds
    /// played on its map.
    pub fn place_change(&self, filter: &Filter, place: &Place, recent: usize) -> Option<Change> {
        let trend: Vec<Point<'a>> = self
            .seats(&filter.clone().on_map(place.map.as_str()))
            .into_iter()
            .map(|seat| {
                let here = seat.lost().filter(|death| death.place == place.name);
                Point {
                    game: seat.game,
                    ratio: Ratio::new(count(here.count()), count(seat.lines().count())),
                }
            })
            .collect();
        compare(&trend, recent, Unit::Share, Some(false))
    }
}

fn compare(
    trend: &[Point<'_>],
    recent: usize,
    unit: Unit,
    more_is_better: Option<bool>,
) -> Option<Change> {
    let (before, after) = trend.split_at(trend.len().checked_sub(recent)?);
    let (old, new) = (sum(before), sum(after));
    let (from, to) = (old.value()?, new.value()?);
    let real = match unit {
        Unit::Share => shares_differ(old, new),
        Unit::Each => amounts_differ(before, after),
    };
    let verdict = match more_is_better {
        _ if !real => Verdict::Unclear,
        None => Verdict::Different,
        Some(more) if (to > from) == more => Verdict::Better,
        Some(_) => Verdict::Worse,
    };
    Some(Change {
        before: old,
        after: new,
        verdict,
    })
}

impl<'a> Seat<'a> {
    fn team(&self) -> usize {
        self.game.players[self.player].team
    }

    fn counts(&self, round: usize) -> bool {
        self.side
            .is_none_or(|side| self.game.side(round, self.player) == side)
    }

    fn lines(self) -> impl Iterator<Item = RoundLine> + 'a {
        let rounds = self.game.rounds.iter().enumerate();
        rounds
            .filter(move |(index, _)| self.counts(*index))
            .filter_map(move |(_, round)| round.lines[self.player])
    }

    /// Deaths of anyone in the rounds that count, by an opponent's hand.
    fn duels(self) -> impl Iterator<Item = &'a DeathRecord> {
        let deaths = self.game.deaths.iter();
        deaths.filter(move |death| death.by_opponent && self.counts(death.round))
    }

    fn lost(self) -> impl Iterator<Item = &'a DeathRecord> {
        self.duels()
            .filter(move |death| death.victim == self.player)
    }

    fn kills(self) -> impl Iterator<Item = &'a DeathRecord> {
        self.duels()
            .filter(move |death| death.attacker == Some(self.player))
    }

    /// Opening duels the player was in, and whether they won them.
    fn openings(self) -> impl Iterator<Item = (&'a DeathRecord, bool)> {
        self.duels()
            .filter(|death| death.opening)
            .filter_map(move |death| {
                let won = death.attacker == Some(self.player);
                (won || death.victim == self.player).then_some((death, won))
            })
    }

    fn throws(self, kind: Utility) -> impl Iterator<Item = &'a ThrowRecord> {
        let throws = self.game.throws.iter();
        throws.filter(move |throw| {
            throw.kind == kind && throw.player == self.player && self.counts(throw.round)
        })
    }

    fn place(&self, name: &Option<String>) -> Place {
        Place {
            map: self.game.map.clone(),
            name: name.clone(),
        }
    }

    /// Opponents a throw hurt, or blinded for long enough, and how much altogether.
    fn effect(&self, throw: &ThrowRecord) -> (usize, f64) {
        let hits = throw.hits.iter().filter(|hit| {
            !self.game.same_team(self.player, hit.player) && is_useful(throw.kind, hit.amount)
        });
        hits.fold((0, 0.0), |(opponents, amount), hit| {
            (opponents + 1, amount + f64::from(hit.amount))
        })
    }

    fn ratio(self, metric: Metric) -> Ratio {
        let rounds = || count(self.lines().count());
        let sum = |value: fn(RoundLine) -> u32| self.lines().map(value).sum::<u32>();
        let effects = |kind: Utility| self.throws(kind).map(move |throw| self.effect(throw));
        let share = |hits: usize, of: usize| Ratio::new(count(hits), count(of));
        match metric {
            Metric::OpeningSuccess => share(
                self.openings().filter(|(_, won)| *won).count(),
                self.openings().count(),
            ),
            Metric::OpeningTaken => Ratio::new(count(self.openings().count()), rounds()),
            Metric::TradedDeaths => share(
                self.lost().filter(|death| death.traded).count(),
                self.lost().count(),
            ),
            Metric::TakingPart => Ratio::new(sum(|line| u32::from(line.took_part)), rounds()),
            Metric::KillsPerRound => Ratio::new(count(self.kills().count()), rounds()),
            Metric::HeadshotRate => share(
                self.kills().filter(|death| death.headshot).count(),
                self.kills().count(),
            ),
            Metric::Damage => Ratio::new(sum(|line| line.damage), rounds()),
            Metric::UtilityDamage => Ratio::new(sum(|line| line.utility_damage), rounds()),
            Metric::FlashSuccess => share(
                effects(Utility::Flash).filter(|(hit, _)| *hit > 0).count(),
                effects(Utility::Flash).count(),
            ),
            Metric::FlashedPerFlash => share(
                effects(Utility::Flash).map(|(hit, _)| hit).sum(),
                effects(Utility::Flash).count(),
            ),
            Metric::HeDamage | Metric::FireDamage => {
                let kind = if metric == Metric::HeDamage {
                    Utility::He
                } else {
                    Utility::Fire
                };
                Ratio::new(
                    effects(kind).map(|(_, amount)| amount).sum::<f64>(),
                    count(effects(kind).count()),
                )
            }
        }
    }
}

impl PlaceDeaths {
    fn new(place: Place, deaths: &[Death<'_>], kills: usize) -> Self {
        let number =
            |wanted: &dyn Fn(&Death<'_>) -> bool| deaths.iter().filter(|d| wanted(d)).count();
        let seconds: f32 = deaths.iter().map(|death| death.death.seconds).sum();
        let points: Vec<WorldPoint> = deaths.iter().filter_map(|death| death.death.at).collect();
        let killers = deaths
            .iter()
            .map(|death| death.death.attacker_place.clone());
        Self {
            place,
            deaths: deaths.len(),
            kills,
            opening: number(&|death| death.death.opening),
            untraded: number(&|death| !death.death.traded),
            blind: number(&|death| death.death.victim_blind),
            as_t: number(&|death| death.side == Side::T),
            seconds: seconds / deaths.len().max(1) as f32,
            killers: most_first(killers),
            centre: middle(&points),
        }
    }
}

impl Thrown {
    fn new(seats: &[Seat<'_>], kind: Utility) -> Self {
        let mut out = Self::default();
        let mut places: BTreeMap<Place, ThrownAt> = BTreeMap::new();
        for seat in seats {
            for throw in seat.throws(kind) {
                let (opponents, amount) = seat.effect(throw);
                out.thrown += 1;
                out.useful += usize::from(opponents > 0);
                out.opponents += opponents;
                out.amount += amount;
                let teammate = |player: usize| {
                    player != seat.player && seat.game.same_team(seat.player, player)
                };
                for hit in &throw.hits {
                    out.killed_blind += usize::from(hit.killed_blind);
                    out.teammates +=
                        usize::from(teammate(hit.player) && is_useful(kind, hit.amount));
                }
                let place = seat.place(&throw.to);
                let at = places.entry(place.clone()).or_insert_with(|| ThrownAt {
                    place,
                    thrown: 0,
                    useful: 0,
                    amount: 0.0,
                });
                at.thrown += 1;
                at.useful += usize::from(opponents > 0);
                at.amount += amount;
            }
        }
        out.places = places.into_values().collect();
        out.places
            .sort_by_key(|place| std::cmp::Reverse(place.thrown));
        out
    }
}

/// The same line the screens for one match draw.
fn is_useful(kind: Utility, amount: f32) -> bool {
    match kind {
        Utility::Flash => amount >= USEFUL_FLASH_SECONDS,
        _ => amount > 0.0,
    }
}

fn most_first<T: Ord>(items: impl Iterator<Item = T>) -> Vec<(T, usize)> {
    let mut counts: BTreeMap<T, usize> = BTreeMap::new();
    for item in items {
        *counts.entry(item).or_default() += 1;
    }
    let mut counts: Vec<(T, usize)> = counts.into_iter().collect();
    counts.sort_by_key(|(_, times)| std::cmp::Reverse(*times));
    counts
}

fn middle(points: &[WorldPoint]) -> Option<WorldPoint> {
    let n = points.len() as f32;
    let sum = points
        .iter()
        .copied()
        .reduce(|a, b| WorldPoint::new(a.x + b.x, a.y + b.y, a.z + b.z))?;
    Some(WorldPoint::new(sum.x / n, sum.y / n, sum.z / n))
}

fn sum(points: &[Point<'_>]) -> Ratio {
    points
        .iter()
        .fold(Ratio::default(), |sum, point| sum.plus(point.ratio))
}

/// Whether two shares differ by more than chance explains in all but one of a hundred comparisons.
/// There are many numbers on one page, so at one in twenty some would always seem to have changed.
fn shares_differ(a: Ratio, b: Ratio) -> bool {
    let both = a.plus(b);
    let Some(share) = both.value() else {
        return false;
    };
    // With fewer than five expected on either side the test says more than the numbers do.
    let enough = [a, b]
        .iter()
        .all(|ratio| ratio.of * share >= 5.0 && ratio.of * (1.0 - share) >= 5.0);
    let (Some(x), Some(y)) = (a.value(), b.value()) else {
        return false;
    };
    let error = (share * (1.0 - share) * (1.0 / a.of + 1.0 / b.of)).sqrt();
    enough && (x - y).abs() > 2.58 * error
}

/// The same for amounts, going by how much they vary from match to match.
fn amounts_differ(a: &[Point<'_>], b: &[Point<'_>]) -> bool {
    let (Some((x, x_error, x_games)), Some((y, y_error, y_games))) = (spread(a), spread(b)) else {
        return false;
    };
    let error = x_error.hypot(y_error);
    (x - y).abs() > doubt(x_games.min(y_games) - 1) * error && error > 0.0
}

/// A ratio over several matches, its standard error, and how many matches had anything to count.
fn spread(points: &[Point<'_>]) -> Option<(f64, f64, usize)> {
    const FEWEST_MATCHES: usize = 3;
    let counted: Vec<Ratio> = points
        .iter()
        .map(|point| point.ratio)
        .filter(|ratio| ratio.of > 0.0)
        .collect();
    let games = counted.len();
    if games < FEWEST_MATCHES {
        return None;
    }
    let total = sum(points);
    let value = total.value()?;
    let off: f64 = counted
        .iter()
        .map(|ratio| (ratio.amount - value * ratio.of).powi(2))
        .sum();
    let error = (count(games) / count(games - 1) * off).sqrt() / total.of;
    Some((value, error, games))
}

/// How many standard errors 99% certainty takes (Student's t). Few matches take more.
fn doubt(degrees: usize) -> f64 {
    const TABLE: [f64; 10] = [63.66, 9.92, 5.84, 4.60, 4.03, 3.71, 3.50, 3.36, 3.25, 3.17];
    match degrees {
        0 => f64::INFINITY,
        1..=10 => TABLE[degrees - 1],
        11..=20 => 3.11,
        21..=60 => 2.83,
        _ => 2.66,
    }
}
