//! Numbers over several matches, with made-up matches whose answers are known.

mod sample;

use demosight_history::record::{DeathRecord, MatchRecord, RoundLine, Utility};
use demosight_history::stats::{Ratio, Verdict};
use demosight_history::{Filter, History, Metric, Side};
use sample::{busy_match, death, opening, quiet_match, steam, throw};

/// `won` of ten opening duels for player 0 in one match of twenty rounds.
fn duels(number: usize, won: usize) -> MatchRecord {
    let mut game = quiet_match(number, "de_mirage", 20);
    for round in 0..10 {
        game.deaths.push(if round < won {
            opening(round, 0, 5, ["Middle", "Connector"])
        } else {
            opening(round, 5, 0, ["Connector", "TopofMid"])
        });
    }
    game
}

/// The last match against the one before it, as (won, taken) opening duels.
fn verdict_of_shares(games: &[(usize, usize)]) -> Option<Verdict> {
    let games: Vec<_> = games
        .iter()
        .enumerate()
        .map(|(number, (won, taken))| {
            let mut game = quiet_match(number + 1, "de_mirage", 60);
            game.deaths = (0..*taken)
                .map(|round| {
                    let (by, dead) = if round < *won { (0, 5) } else { (5, 0) };
                    opening(round, by, dead, ["Middle", "Middle"])
                })
                .collect();
            game
        })
        .collect();
    let history = History::new(&games);
    let change = history.change(&Filter::player(steam(0)), Metric::OpeningSuccess, 1);
    change.map(|change| change.verdict)
}

#[test]
fn an_improvement_shows_and_luck_does_not() {
    let me = Filter::player(steam(0));
    let verdict = |won: &[usize], recent: usize| {
        let games: Vec<_> = won
            .iter()
            .enumerate()
            .map(|(i, w)| duels(i + 1, *w))
            .collect();
        History::new(&games)
            .change(&me, Metric::OpeningSuccess, recent)
            .map(|change| change.verdict)
    };
    assert_eq!(verdict(&[3, 3, 3, 3, 7, 7, 7, 7], 4), Some(Verdict::Better));
    assert_eq!(verdict(&[7, 7, 7, 7, 3, 3, 3, 3], 4), Some(Verdict::Worse));
    assert_eq!(
        verdict(&[5, 4, 6, 5, 5, 6, 4, 6], 4),
        Some(Verdict::Unclear)
    );
    // 30% against 60%, but from ten duels each.
    assert_eq!(verdict(&[3, 6], 1), Some(Verdict::Unclear));
    // None of six against four of six looks like a lot, and is still six duels.
    assert_eq!(verdict_of_shares(&[(0, 6), (4, 6)]), Some(Verdict::Unclear));
    assert_eq!(
        verdict_of_shares(&[(0, 60), (40, 60)]),
        Some(Verdict::Better)
    );
    // Nothing to compare with.
    assert_eq!(verdict(&[3, 6], 2), None);
    assert_eq!(verdict(&[3, 6], 3), None);
}

#[test]
fn amounts_need_several_steady_matches_to_differ() {
    let me = Filter::player(steam(0));
    let with_damage = |number: usize, each: u32| {
        let mut game = quiet_match(number, "de_mirage", 20);
        for round in &mut game.rounds {
            round.lines[0] = Some(RoundLine {
                damage: each,
                ..RoundLine::default()
            });
        }
        game
    };
    let verdict = |damage: &[u32], recent: usize| {
        let games: Vec<_> = damage
            .iter()
            .enumerate()
            .map(|(i, each)| with_damage(i + 1, *each))
            .collect();
        let change = History::new(&games).change(&me, Metric::Damage, recent);
        change.unwrap().verdict
    };
    assert_eq!(
        verdict(&[60, 64, 62, 58, 90, 95, 88, 92], 4),
        Verdict::Better
    );
    assert_eq!(
        verdict(&[60, 120, 40, 90, 70, 130, 55, 85], 4),
        Verdict::Unclear
    );
    assert_eq!(verdict(&[60, 60, 90, 90], 2), Verdict::Unclear);
}

#[test]
fn matches_are_in_the_order_they_were_played_and_the_last_ones_can_be_picked() {
    let mut games = [duels(3, 9), duels(1, 1), duels(2, 5)];
    games[1].map = "de_nuke".to_string();
    let history = History::new(&games);
    let me = Filter::player(steam(0));
    let won = |filter: &Filter| -> Vec<f64> {
        let trend = history.trend(filter, Metric::OpeningSuccess);
        trend.iter().map(|point| point.ratio.amount).collect()
    };
    assert_eq!(won(&me), [1.0, 5.0, 9.0]);
    assert_eq!(won(&me.clone().last(2)), [5.0, 9.0]);
    assert_eq!(won(&me.clone().last(9)), [1.0, 5.0, 9.0]);
    assert_eq!(won(&me.clone().since(2 * sample::DAY)), [5.0, 9.0]);
    assert_eq!(won(&me.clone().on_map("de_nuke")), [1.0]);
    // The last two on this map, not those of the last two that are on it.
    assert_eq!(won(&me.clone().on_map("de_mirage").last(2)), [5.0, 9.0]);
    assert_eq!(history.maps(steam(0)), [("de_mirage", 2), ("de_nuke", 1)]);
    assert!(won(&Filter::player(1)).is_empty());
}

#[test]
fn the_build_of_the_game_corrects_the_order_of_files() {
    // Three matches fetched in one evening, the newest first.
    let mut games = [duels(1, 9), duels(2, 5), duels(3, 1)];
    let won = |games: &[MatchRecord]| -> Vec<f64> {
        let trend = History::new(games).trend(&Filter::player(steam(0)), Metric::OpeningSuccess);
        trend.iter().map(|point| point.ratio.amount).collect()
    };
    for (game, build) in games.iter_mut().zip([10_640, 10_640, 10_620]) {
        game.build = Some(build);
    }
    assert_eq!(won(&games), [1.0, 9.0, 5.0]);
    // One demo that does not say leaves only the dates to go by.
    games[1].build = None;
    assert_eq!(won(&games), [9.0, 5.0, 1.0]);
}

#[test]
fn places_say_where_one_dies_and_whether_one_only_dies_there() {
    let mut game = quiet_match(1, "de_mirage", 20);
    for round in 0..4 {
        let mut lost = death(round, 6, 0, ["SnipersNest", "TopofMid"]);
        lost.opening = round == 0;
        lost.traded = round == 1;
        lost.victim_blind = round == 2;
        lost.seconds = 10.0 * (round + 1) as f32;
        game.deaths.push(lost);
    }
    game.deaths.push(death(12, 7, 0, ["Jungle", "BombsiteA"]));
    for round in 13..16 {
        game.deaths
            .push(death(round, 0, 7, ["BombsiteA", "Jungle"]));
    }
    // A teammate's bullet and a fall are not places one gets killed at.
    game.deaths.push(death(17, 1, 0, ["TSpawn", "TSpawn"]));
    let mut fall = death(18, 1, 0, ["TSpawn", "TSpawn"]);
    fall.attacker = None;
    fall.by_opponent = false;
    game.deaths.push(fall);

    let games = [game];
    let history = History::new(&games);
    let me = Filter::player(steam(0));
    let deaths = history.deaths(&me);
    assert_eq!((deaths.rounds, deaths.all.len()), (20, 5));
    let top = &deaths.places[0];
    assert_eq!(top.place.name.as_deref(), Some("TopofMid"));
    assert_eq!(
        (
            top.deaths,
            top.kills,
            top.opening,
            top.untraded,
            top.blind,
            top.as_t
        ),
        (4, 0, 1, 3, 1, 4)
    );
    assert!((top.seconds - 25.0).abs() < 1e-3);
    assert_eq!(top.killers, [(Some("SnipersNest".to_string()), 4)]);
    let site = &deaths.places[1];
    assert_eq!((site.deaths, site.kills, site.as_t), (1, 3, 0));
    assert_eq!(deaths.places.len(), 2);

    let as_ct = history.deaths(&me.as_side(Side::Ct));
    assert_eq!((as_ct.rounds, as_ct.all.len()), (10, 1));
}

#[test]
fn dying_less_in_a_place_counts_as_better_however_many_rounds_were_played() {
    let dying = |number: usize, rounds: usize, there: usize| {
        let mut game = quiet_match(number, "de_mirage", rounds);
        game.deaths = (0..there)
            .map(|round| death(round, 5, 0, ["Jungle", "BombsiteA"]))
            .collect();
        game
    };
    let mut nuke = dying(9, 20, 20);
    nuke.map = "de_nuke".to_string();
    let me = Filter::player(steam(0));
    let verdict = |games: [MatchRecord; 5]| {
        let history = History::new(&games);
        let place = history.deaths(&me).places[0].place.clone();
        let change = history.place_change(&me, &place, 2).unwrap();
        (change.before, change.after, change.verdict)
    };
    let steady = [
        dying(1, 30, 9),
        dying(2, 30, 9),
        dying(3, 20, 6),
        dying(4, 20, 6),
    ];
    let [a, b, c, d] = steady.clone();
    assert_eq!(
        verdict([a, b, c, d, nuke.clone()]),
        (Ratio::new(18, 60), Ratio::new(12, 40), Verdict::Unclear)
    );
    let [a, b, ..] = steady;
    let (.., less) = verdict([a, b, dying(3, 30, 1), dying(4, 30, 2), nuke]);
    assert_eq!(less, Verdict::Better);
}

#[test]
fn utility_counts_opponents_and_keeps_teammates_apart() {
    let mut game = quiet_match(1, "de_mirage", 20);
    // Two opponents, one of them only for a blink, a teammate and the thrower.
    game.throws.push(throw(
        0,
        0,
        Utility::Flash,
        &[(5, 2.0), (6, 0.6), (1, 3.0), (0, 2.0)],
    ));
    game.throws[0].hits[0].killed_blind = true;
    game.throws.push(throw(1, 0, Utility::Flash, &[(6, 0.9)]));
    game.throws.push(throw(2, 0, Utility::Flash, &[]));
    game.throws
        .push(throw(3, 0, Utility::He, &[(5, 30.0), (6, 11.0), (2, 20.0)]));
    game.throws.push(throw(4, 0, Utility::Fire, &[]));
    game.throws.push(throw(5, 0, Utility::Smoke, &[]));
    game.throws.push(throw(6, 1, Utility::Flash, &[(5, 4.0)]));
    let games = [game];
    let history = History::new(&games);
    let me = Filter::player(steam(0));
    let used = history.utility(&me);
    let flashes = &used.flashes;
    assert_eq!(
        (
            flashes.thrown,
            flashes.useful,
            flashes.opponents,
            flashes.teammates
        ),
        (3, 1, 1, 1)
    );
    assert_eq!((flashes.amount, flashes.killed_blind), (2.0, 1));
    assert_eq!(flashes.success(), Ratio::new(1, 3));
    let grenades = &used.grenades;
    assert_eq!(
        (grenades.thrown, grenades.opponents, grenades.teammates),
        (1, 2, 1)
    );
    assert_eq!(grenades.amount, 41.0);
    assert_eq!((used.smokes.thrown, used.smokes.useful), (1, 0));
    assert_eq!((used.fires.thrown, used.fires.useful), (1, 0));
    assert_eq!(
        history.total(&me, Metric::FlashedPerFlash),
        Ratio::new(1, 3)
    );
    assert_eq!(history.total(&me, Metric::HeDamage), Ratio::new(41, 1));
    // No fire thrown as CT: nothing to divide by, not zero.
    let as_ct = me.as_side(Side::Ct);
    assert_eq!(history.total(&as_ct, Metric::FireDamage).value(), None);
}

#[test]
fn people_are_known_by_their_number_and_bots_are_not_followed() {
    let mut games = [
        quiet_match(1, "de_mirage", 20),
        quiet_match(2, "de_mirage", 20),
    ];
    games[1].players[0].name = "测试选手 新名字".to_string();
    games[1].players[3].steam_id = None;
    // Player 9 changes teams with player 1.
    games[1].players[1].team = 1;
    games[1].players[9].team = 0;
    let history = History::new(&games);
    let players = history.players();
    assert_eq!(players.len(), 10);
    let me = players.iter().find(|p| p.steam_id == steam(0)).unwrap();
    assert_eq!((me.name.as_str(), me.matches), ("测试选手 新名字", 2));
    assert_eq!(players.last().unwrap().steam_id, steam(3));
    let teammates = history.teammates(steam(0));
    assert_eq!(teammates[..2], [(steam(2), 2), (steam(4), 2)]);
    assert_eq!(
        teammates[2..],
        [(steam(1), 1), (steam(3), 1), (steam(9), 1)]
    );
}

/// Counts everything a second time, the long way round, and compares.
#[test]
fn totals_agree_with_counting_by_hand() {
    let games: Vec<MatchRecord> = (1..=30).map(|number| busy_match(number, 40)).collect();
    let history = History::new(&games);
    let mut checked = 0;
    for player in 0..10 {
        for map in [None, Some("de_mirage"), Some("de_nuke")] {
            for side in [None, Some(Side::T), Some(Side::Ct)] {
                let mut filter = Filter::player(steam(player));
                filter.map = map.map(String::from);
                filter.side = side;
                compare(&history, &filter, &games, player);
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 90);
}

fn compare(history: &History<'_>, filter: &Filter, games: &[MatchRecord], player: usize) {
    let team = player / 5;
    let (mut rounds, mut damage, mut part) = (0, 0, 0);
    let (mut won, mut lost, mut deaths, mut traded, mut kills) = (0, 0, 0, 0, 0);
    let (mut flashes, mut good, mut blinded, mut he, mut he_damage) = (0, 0, 0, 0, 0.0f64);
    for game in games {
        if filter.map.as_ref().is_some_and(|map| *map != game.map) {
            continue;
        }
        for (index, round) in game.rounds.iter().enumerate() {
            if filter.side.is_some_and(|side| round.sides[team] != side) {
                continue;
            }
            if let Some(line) = round.lines[player] {
                rounds += 1;
                damage += line.damage;
                part += u32::from(line.took_part);
            }
            for d in game.deaths.iter().filter(|d| d.round == index) {
                let Some(attacker) = d.attacker.filter(|a| a / 5 != d.victim / 5) else {
                    continue;
                };
                if d.victim == player {
                    deaths += 1;
                    traded += u32::from(d.traded);
                    lost += u32::from(d.opening);
                }
                if attacker == player {
                    kills += 1;
                    won += u32::from(d.opening);
                }
            }
            for t in game
                .throws
                .iter()
                .filter(|t| t.round == index && t.player == player)
            {
                let on_them = t.hits.iter().filter(|h| h.player / 5 != team);
                if t.kind == Utility::Flash {
                    let long = on_them.filter(|h| h.amount >= 1.0).count();
                    flashes += 1;
                    blinded += long as u32;
                    good += u32::from(long > 0);
                } else if t.kind == Utility::He {
                    he += 1;
                    he_damage += on_them.map(|h| f64::from(h.amount)).sum::<f64>();
                }
            }
        }
    }
    let total = |metric| history.total(filter, metric);
    assert_eq!(total(Metric::OpeningSuccess), Ratio::new(won, won + lost));
    assert_eq!(total(Metric::OpeningTaken), Ratio::new(won + lost, rounds));
    assert_eq!(total(Metric::TradedDeaths), Ratio::new(traded, deaths));
    assert_eq!(total(Metric::Damage), Ratio::new(damage, rounds));
    assert_eq!(total(Metric::TakingPart), Ratio::new(part, rounds));
    assert_eq!(total(Metric::FlashSuccess), Ratio::new(good, flashes));
    assert_eq!(total(Metric::FlashedPerFlash), Ratio::new(blinded, flashes));
    let grenades = total(Metric::HeDamage);
    assert_eq!(grenades.of, f64::from(he));
    assert!((grenades.amount - he_damage).abs() < 1e-6);

    let openings = history.openings(filter);
    assert_eq!((openings.won, openings.lost), (won as usize, lost as usize));
    let by_place: usize = openings.places.iter().map(|p| p.won + p.lost).sum();
    assert_eq!(by_place, openings.won + openings.lost);
    let spots = history.deaths(filter);
    assert_eq!(spots.all.len(), deaths as usize);
    assert_eq!(
        spots.places.iter().map(|p| p.deaths).sum::<usize>(),
        spots.all.len()
    );
    assert!(spots.places.iter().map(|p| p.kills).sum::<usize>() <= kills);
    let used = history.utility(filter);
    assert_eq!(used.flashes.thrown, flashes as usize);
    assert_eq!(
        used.flashes.places.iter().map(|p| p.thrown).sum::<usize>(),
        flashes as usize
    );
}

#[test]
fn kills_per_round_and_headshot_rate_sum_counts_and_skip_team_kills() {
    let mut g1 = quiet_match(1, "de_mirage", 2);
    g1.deaths.push(DeathRecord {
        round: 0,
        tick: 10,
        seconds: 10.0,
        victim: 5,
        attacker: Some(0),
        assister: None,
        by_opponent: true,
        weapon: "AK-47".into(),
        headshot: true,
        opening: false,
        trade: false,
        traded: false,
        victim_blind: false,
        at: None,
        place: None,
        attacker_place: None,
    });
    // Team kill must be ignored by both metrics.
    g1.deaths.push(DeathRecord {
        round: 0,
        tick: 20,
        seconds: 12.0,
        victim: 1,
        attacker: Some(0),
        assister: None,
        by_opponent: false,
        weapon: "AK-47".into(),
        headshot: true,
        opening: false,
        trade: false,
        traded: false,
        victim_blind: false,
        at: None,
        place: None,
        attacker_place: None,
    });
    let mut g2 = quiet_match(2, "de_dust2", 2);
    g2.deaths.push(DeathRecord {
        round: 0,
        tick: 10,
        seconds: 10.0,
        victim: 5,
        attacker: Some(0),
        assister: None,
        by_opponent: true,
        weapon: "AK-47".into(),
        headshot: false,
        opening: false,
        trade: false,
        traded: false,
        victim_blind: false,
        at: None,
        place: None,
        attacker_place: None,
    });
    g2.deaths.push(DeathRecord {
        round: 1,
        tick: 50,
        seconds: 10.0,
        victim: 5,
        attacker: Some(0),
        assister: None,
        by_opponent: true,
        weapon: "AK-47".into(),
        headshot: false,
        opening: false,
        trade: false,
        traded: false,
        victim_blind: false,
        at: None,
        place: None,
        attacker_place: None,
    });

    let games = [g1, g2];
    let history = History::new(&games);
    let me = Filter::player(steam(0));
    let kpr = history.total(&me, Metric::KillsPerRound);
    let hs = history.total(&me, Metric::HeadshotRate);
    assert_eq!(kpr, Ratio::new(3, 4));
    assert_eq!(hs, Ratio::new(1, 3));

    // Player with zero kills has no headshot rate.
    let quiet = Filter::player(steam(2));
    assert_eq!(
        history.total(&quiet, Metric::KillsPerRound),
        Ratio::new(0, 4)
    );
    assert_eq!(history.total(&quiet, Metric::HeadshotRate).value(), None);

    // T + CT and per-map totals match overall total.
    let as_t = me.clone().as_side(Side::T);
    let as_ct = me.clone().as_side(Side::Ct);
    for metric in [Metric::KillsPerRound, Metric::HeadshotRate] {
        let t = history.total(&as_t, metric);
        let ct = history.total(&as_ct, metric);
        let total = history.total(&me, metric);
        assert_eq!(t.amount + ct.amount, total.amount);
        assert_eq!(t.of + ct.of, total.of);
        let m1 = history.total(&me.clone().on_map("de_mirage"), metric);
        let m2 = history.total(&me.clone().on_map("de_dust2"), metric);
        assert_eq!(m1.amount + m2.amount, total.amount);
        assert_eq!(m1.of + m2.of, total.of);
    }
}
