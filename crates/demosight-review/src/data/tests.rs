use super::*;
use demosight_domain::Tick;

const RATE: f32 = 64.0;
/// The first tick of the made-up round in which players can move.
const LIVE: i32 = 2_000;
const END: i32 = 8_000;

fn player_id(index: usize) -> PlayerId {
    PlayerId::canonical(Some(76_561_190_000_000_000 + index as u64), None)
}

/// Seconds after the round went live.
fn at(seconds: f32) -> i32 {
    LIVE + ticks(seconds, RATE)
}

fn kill(seconds: f32, attacker: usize, victim: usize) -> Kill {
    Kill {
        tick: at(seconds),
        attacker: Some(attacker),
        victim,
        assister: None,
        weapon: "AK-47".to_string(),
        headshot: false,
        tags: Vec::new(),
        opening: false,
        trade: false,
        traded: false,
        metres: None,
        damage_back: 0,
        victim_blind: false,
        by_opponent: attacker / TEAM_SIZE != victim / TEAM_SIZE,
    }
}

fn players() -> Vec<ReviewPlayer> {
    (0..LINEUP)
        .map(|index| ReviewPlayer {
            id: player_id(index),
            name: format!("测试选手 {index}"),
            team: index / TEAM_SIZE,
        })
        .collect()
}

/// Five against five; team 0 is T. Openings, trades and the clutch come from the same code as
/// for a real demo.
fn round(kills: Vec<Kill>, winner: usize) -> ReviewRound {
    let mut round = ReviewRound {
        number: 1,
        opened: LIVE - 960,
        start: LIVE - 320,
        live: LIVE,
        end: END,
        seconds: ROUND_SECONDS,
        off: END + 440,
        sides: [Team::Terrorist, Team::CounterTerrorist],
        winner: Some(winner),
        score: [u32::from(winner == 0), u32::from(winner == 1)],
        lineup: std::array::from_fn(Some),
        kills,
        bombs: Vec::new(),
        clutches: Vec::new(),
        damage: vec![0; LINEUP],
        utility_damage: vec![0; LINEUP],
        equipment: [0, 0],
        pistol: false,
    };
    mark_openings_and_trades(&mut round.kills, &players(), ticks(TRADE_SECONDS, RATE));
    round.clutches = find_clutches(&round, &players());
    round
}

fn game(rounds: Vec<ReviewRound>) -> ReviewMatch {
    ReviewMatch {
        tick_rate: RATE,
        team_names: ["测试一队".to_string(), "测试二队".to_string()],
        players: players(),
        rounds,
        throws: Vec::new(),
        blinds: Vec::new(),
    }
}

/// The same round again, `count` rounds later.
fn later(mut round: ReviewRound, count: i32) -> ReviewRound {
    let by = count * 10_000;
    round.number += count;
    for tick in [
        &mut round.opened,
        &mut round.start,
        &mut round.live,
        &mut round.end,
        &mut round.off,
    ] {
        *tick += by;
    }
    for kill in &mut round.kills {
        kill.tick += by;
    }
    round
}

fn hurt(tick: i32, victim: usize, hit: u32, left: Option<u32>) -> Hurt {
    Hurt {
        tick,
        attacker: Some(0),
        victim,
        weapon: "ak47".to_string(),
        hit,
        left,
        health: hit,
        utility: false,
    }
}

fn round_info(number: i32, start: i32) -> RoundInfo {
    RoundInfo {
        number,
        start_tick: Some(Tick(start)),
        freeze_end_tick: Some(Tick(start + 960)),
        end_tick: Tick(start + 6_000),
        official_end_tick: None,
        winner_team: Team::Terrorist,
        reason: String::new(),
        is_knife_round: false,
    }
}

fn flash(player: usize, round: usize, hits: &[(usize, f32)]) -> Throw {
    Throw {
        kind: ThrowKind::Flash,
        player: Some(player),
        round,
        start: at(5.0),
        land: at(6.5),
        end: at(6.5),
        path: Vec::new(),
        at: WorldPoint::new(0.0, 0.0, 0.0),
        flames: Vec::new(),
        hits: hits
            .iter()
            .map(|&(player, amount)| ThrowHit { player, amount })
            .collect(),
    }
}

#[test]
fn the_opening_kill_is_the_first_one_of_an_opponent() {
    // 1 shoots their own teammate first.
    let round = round(vec![kill(8.0, 1, 2), kill(12.0, 6, 1), kill(20.0, 0, 7)], 0);
    let openings: Vec<bool> = round.kills.iter().map(|kill| kill.opening).collect();
    assert_eq!(openings, [false, true, false]);
    assert_eq!(round.kills[1].tags, ["首杀"]);
}

#[test]
fn a_trade_avenges_a_teammate_within_five_seconds() {
    let kills = vec![
        kill(10.0, 6, 1),
        // Within five seconds: 1 is traded, and 0 made the trade.
        kill(15.0, 0, 6),
        kill(20.0, 7, 2),
        // Too late.
        kill(25.1, 3, 7),
        // Too late for 7 as well.
        kill(31.0, 8, 3),
        // In time, but 9 was not the one who killed 3.
        kill(32.0, 4, 9),
    ];
    let round = round(kills, 0);
    let trades: Vec<bool> = round.kills.iter().map(|kill| kill.trade).collect();
    let traded: Vec<bool> = round.kills.iter().map(|kill| kill.traded).collect();
    assert_eq!(trades, [false, true, false, false, false, false]);
    assert_eq!(traded, [true, false, false, false, false, false]);
}

#[test]
fn one_kill_can_trade_two_teammates() {
    let round = round(
        vec![kill(10.0, 6, 1), kill(11.0, 6, 2), kill(12.0, 0, 6)],
        0,
    );
    assert!(round.kills[0].traded && round.kills[1].traded);
    assert_eq!(round.kills[2].tags, ["补枪"]);
}

#[test]
fn killing_a_teammate_is_neither_a_kill_nor_a_trade() {
    let mut fall = kill(30.0, 0, 9);
    fall.attacker = None;
    fall.by_opponent = false;
    let game = game(vec![round(
        vec![kill(10.0, 6, 1), kill(11.0, 7, 6), kill(12.0, 0, 2), fall],
        0,
    )]);
    let stats = game.stats(None);
    assert_eq!((stats[7].kills, stats[7].trades), (0, 0));
    assert_eq!(stats[0].kills, 0);
    // They still died.
    assert_eq!((stats[2].deaths, stats[9].deaths), (1, 1));
    assert!(!game.rounds[0].kills[0].traded);
    // There is nothing to replay when no opponent did it.
    assert!(game.deaths_of(2).is_empty() && game.deaths_of(9).is_empty());
}

#[test]
fn a_clutch_starts_when_one_player_is_left() {
    let kills = vec![
        kill(10.0, 5, 0),
        kill(12.0, 5, 1),
        kill(14.0, 4, 5),
        kill(16.0, 6, 2),
        kill(18.0, 6, 3),
        kill(30.0, 4, 6),
    ];
    let won = round(kills.clone(), 0);
    assert_eq!(
        won.clutches,
        [Clutch {
            tick: at(18.0),
            player: 4,
            opponents: 4,
            won: true,
        }]
    );
    assert!(!round(kills.clone(), 1).clutches[0].won);
    // The clutch is listed right after the kill that started it.
    let moments: Vec<Moment> = won
        .moments()
        .into_iter()
        .map(|(_, moment)| moment)
        .collect();
    assert_eq!(moments[4..6], [Moment::Kill(4), Moment::Clutch(0)]);

    let game = game(vec![round(kills.clone(), 0), later(round(kills, 1), 1)]);
    let stats = &game.stats(None)[4];
    assert_eq!((stats.clutches, stats.clutches_won), (2, 1));
    assert_eq!(
        game.moments_of(4, Metric::Clutches, None),
        [StatMoment::Clutch(0), StatMoment::Clutch(1)]
    );
}

#[test]
fn one_against_one_is_a_clutch_for_both() {
    let mut kills: Vec<Kill> = (0..4)
        .map(|index| kill(10.0 + index as f32, 5, index))
        .collect();
    kills.extend((5..9).map(|index| kill(15.0 + index as f32, 4, index)));
    kills.push(kill(40.0, 9, 4));
    let round = round(kills, 1);
    let found: Vec<_> = round
        .clutches
        .iter()
        .map(|clutch| (clutch.tick, clutch.player, clutch.opponents, clutch.won))
        .collect();
    assert_eq!(found, [(at(13.0), 4, 5, false), (at(23.0), 9, 1, true)]);
    assert_eq!(round.clutch_of(9), round.clutches.last());
    assert_eq!(round.clutch_of(5), None);
}

#[test]
fn there_is_no_clutch_without_opponents_or_after_the_round() {
    // The last kill of the round ends the other team with one player left standing.
    let mut duel = round(Vec::new(), 0);
    duel.lineup = [None; LINEUP];
    duel.lineup[0] = Some(0);
    duel.lineup[5] = Some(5);
    duel.kills = vec![kill(20.0, 0, 5)];
    assert!(find_clutches(&duel, &players()).is_empty());

    let mut kills: Vec<Kill> = (0..4)
        .map(|index| kill(10.0 + index as f32, 5, index))
        .collect();
    kills[3].tick = END + 30;
    assert!(round(kills, 1).clutches.is_empty());
}

#[test]
fn damage_is_health_lost_not_what_the_hit_was_worth() {
    let rounds = [round_info(1, 1_000), round_info(2, 11_000)];
    let rounds: Vec<&RoundInfo> = rounds.iter().collect();
    let mut hurts = vec![
        hurt(3_000, 5, 80, Some(20)),
        // A headshot worth 140 on someone with 20 left takes 20.
        hurt(3_100, 5, 140, Some(0)),
        // Health is full again in the next round, also when the demo does not say what was left.
        hurt(13_000, 5, 27, None),
        hurt(13_100, 5, 100, None),
        hurt(13_200, 6, 30, Some(70)),
    ];
    count_health_lost(&mut hurts, &rounds);
    let lost: Vec<u32> = hurts.iter().map(|hurt| hurt.health).collect();
    assert_eq!(lost, [80, 20, 27, 73, 30]);
}

#[test]
fn same_tick_crossfire_preserves_causal_hp_decay() {
    let rounds = [round_info(1, 1_000)];
    let rounds: Vec<&RoundInfo> = rounds.iter().collect();
    // Finisher (left=0, hit=30) arrives before earlier hit (left=20, hit=80).
    let mut hurts = vec![hurt(3_000, 5, 30, Some(0)), hurt(3_000, 5, 80, Some(20))];
    count_health_lost(&mut hurts, &rounds);
    let total: u32 = hurts.iter().map(|h| h.health).sum();
    assert_eq!(total, 100);
    assert_eq!(hurts[0].health, 80);
    assert_eq!(hurts[1].health, 20);
}

#[test]
fn taking_part_counts_kills_assists_survival_and_traded_deaths() {
    let mut helped = kill(16.0, 0, 6);
    helped.assister = Some(2);
    let kills = vec![
        kill(15.0, 6, 1),
        helped,
        kill(17.0, 7, 2),
        kill(40.0, 8, 3),
        kill(50.0, 8, 0),
    ];
    let mut first = round(kills, 1);
    first.damage[0] = 101;
    let mut second = later(round(vec![kill(5.0, 9, 3)], 1), 1);
    second.damage[0] = 50;
    // 4 did not play the second round.
    second.lineup[4] = None;
    let game = game(vec![first, second]);
    let part: Vec<u32> = game
        .stats(None)
        .iter()
        .map(|stats| stats.taking_part_percent)
        .collect();
    // 0 killed, 1 was traded, 2 assisted, 3 died alone twice, 4 survived once.
    assert_eq!(part[..5], [100, 100, 100, 0, 50]);
    let stats = game.stats(None);
    assert_eq!(stats[2].assists, 1);
    assert_eq!(stats[0].damage_per_round, 76);
    assert_eq!(game.stats(Some(1))[0].damage_per_round, 50);
    assert_eq!(game.stats(Some(1))[0].deaths, 0);
}

#[test]
fn read_kill_filters_invalid_and_same_team_assists() {
    let g = game(vec![round(Vec::new(), 0)]);
    let store = demosight_demo::tickstore::TickStoreBuilder::new(0, END, RATE)
        .finish(std::time::Instant::now())
        .store;
    let make_event = |attacker: usize,
                      victim: usize,
                      assister: Option<usize>,
                      assister_side: Option<&str>,
                      victim_side: Option<&str>| DemoEvent {
        tick: Tick(LIVE + 64),
        kind: EventKind::Kill,
        raw_name: "player_death".to_string(),
        actor: Some(player_id(attacker)),
        target: Some(player_id(victim)),
        weapon: Some("ak47".to_string()),
        extra: serde_json::json!({
            "assister": assister.and_then(|i| player_id(i).steam_id),
            "assister_side": assister_side,
            "victim_side": victim_side,
        }),
        ..DemoEvent::default()
    };

    // Valid opponent assister (player 1 on team 0 assists player 0 killing player 6 on team 1).
    let valid = g
        .read_kill(
            &make_event(0, 6, Some(1), Some("terrorist"), Some("counter-terrorist")),
            &g.rounds[0],
            &store,
            &[],
        )
        .unwrap();
    assert_eq!(valid.assister, Some(1));

    // Victim recorded as assister: filtered out.
    let self_victim = g
        .read_kill(
            &make_event(
                0,
                6,
                Some(6),
                Some("counter-terrorist"),
                Some("counter-terrorist"),
            ),
            &g.rounds[0],
            &store,
            &[],
        )
        .unwrap();
    assert_eq!(self_victim.assister, None);

    // Attacker recorded as assister: filtered out.
    let self_attacker = g
        .read_kill(
            &make_event(0, 6, Some(0), Some("terrorist"), Some("counter-terrorist")),
            &g.rounds[0],
            &store,
            &[],
        )
        .unwrap();
    assert_eq!(self_attacker.assister, None);

    // Teammate of victim recorded as assister (same team in ReviewMatch): filtered out.
    let same_team = g
        .read_kill(
            &make_event(0, 6, Some(7), None, None),
            &g.rounds[0],
            &store,
            &[],
        )
        .unwrap();
    assert_eq!(same_team.assister, None);

    // Event side tags mark assister and victim as same side: filtered out even if team differs.
    let same_side = g
        .read_kill(
            &make_event(
                0,
                6,
                Some(1),
                Some("counter-terrorist"),
                Some("counter-terrorist"),
            ),
            &g.rounds[0],
            &store,
            &[],
        )
        .unwrap();
    assert_eq!(same_side.assister, None);

    // assisted() also rejects attacker/victim self-assist even if injected directly.
    let mut bad_kill = kill(10.0, 0, 6);
    bad_kill.assister = Some(0);
    assert!(!g.assisted(&bad_kill, 0));
    bad_kill.assister = Some(6);
    assert!(!g.assisted(&bad_kill, 6));
    bad_kill.assister = Some(7);
    assert!(!g.assisted(&bad_kill, 7));
    bad_kill.assister = Some(1);
    assert!(g.assisted(&bad_kill, 1));
}

#[test]
fn every_number_in_the_table_leads_to_as_many_moments() {
    let kills = vec![
        kill(10.0, 6, 1),
        kill(12.0, 0, 6),
        kill(13.0, 7, 0),
        kill(14.0, 2, 7),
        kill(20.0, 8, 2),
        kill(21.0, 8, 3),
    ];
    let game = game(vec![round(kills.clone(), 1), later(round(kills, 0), 1)]);
    let counted = [
        Metric::Kills,
        Metric::Deaths,
        Metric::Assists,
        Metric::OpeningKills,
        Metric::OpeningDeaths,
        Metric::Trades,
        Metric::Traded,
    ];
    for only in [None, Some(0), Some(1)] {
        for (player, stats) in game.stats(only).iter().enumerate() {
            for metric in counted {
                let moments = game.moments_of(player, metric, only);
                assert_eq!(moments.len(), stats.value(metric) as usize, "{metric:?}");
            }
        }
    }
    // A rate leads to the kills behind it.
    assert_eq!(
        game.moments_of(0, Metric::Damage, None),
        game.moments_of(0, Metric::Kills, None)
    );
}

#[test]
fn a_flash_counts_when_it_blinds_an_opponent_for_a_second() {
    let mut game = game(vec![round(Vec::new(), 0)]);
    game.throws = vec![
        // 1 is a teammate, 6 only blinked.
        flash(0, 0, &[(1, 3.0), (5, 2.5), (6, 0.7), (7, 1.0)]),
        flash(0, 0, &[(1, 4.0)]),
    ];
    let stats = &game.stats(None)[0];
    assert_eq!(stats.flashed, 2);
    assert!((stats.flash_seconds - 3.5).abs() < 1e-4);
    assert_eq!(
        game.moments_of(0, Metric::Flashed, None),
        [StatMoment::Throw(0)]
    );
    assert!(game.moments_of(0, Metric::UtilityDamage, None).is_empty());
}

#[test]
fn a_teammate_flash_is_counted_apart_from_opponents_and_self() {
    let mut game = game(vec![round(Vec::new(), 0), later(round(Vec::new(), 0), 1)]);
    let mut second_round = flash(0, 1, &[(2, 2.0)]);
    second_round.start += 10_000;
    second_round.land += 10_000;
    second_round.end += 10_000;
    game.throws = vec![
        // Two teammates blinded for long enough, one only blinked, an opponent and the thrower.
        flash(0, 0, &[(1, 3.0), (2, 1.0), (3, 0.7), (5, 2.5), (0, 4.0)]),
        flash(0, 0, &[(1, 0.9), (0, 1.2)]),
        flash(0, 0, &[(5, 3.0)]),
        second_round,
    ];
    let stats = &game.stats(None)[0];
    assert_eq!((stats.flashed, stats.flashed_teammates), (2, 3));
    assert!((stats.flash_seconds - 5.5).abs() < 1e-4);
    assert!((stats.flash_teammate_seconds - 6.0).abs() < 1e-4);
    assert_eq!(
        game.moments_of(0, Metric::FlashedTeammates, None),
        [StatMoment::Throw(0), StatMoment::Throw(3)]
    );
    assert_eq!(
        game.moments_of(0, Metric::FlashedTeammates, Some(0)),
        [StatMoment::Throw(0)]
    );
    assert_eq!(game.stats(Some(0))[0].flashed_teammates, 2);
    assert_eq!(game.stats(Some(1))[0].flashed_teammates, 1);
    assert_eq!(game.stats(Some(0))[0].flashed, 2);
    // Nobody threw at player 1's own side except the flashes above.
    assert_eq!(game.stats(None)[1].flashed_teammates, 0);
    assert_eq!(game.stats(None)[6].flashed, 0);
    assert!(!Metric::FlashedTeammates.more_is_better());
    assert!(Metric::Flashed.more_is_better());

    // A flash with no known thrower and a grenade cannot blind a teammate.
    let mut orphan = flash(0, 0, &[(1, 2.0)]);
    orphan.player = None;
    let mut grenade = flash(0, 0, &[(1, 2.0)]);
    grenade.kind = ThrowKind::He;
    game.throws = vec![orphan, grenade];
    let stats = &game.stats(None)[0];
    assert_eq!((stats.flashed, stats.flashed_teammates), (0, 0));
    assert!(
        game.moments_of(0, Metric::FlashedTeammates, None)
            .is_empty()
    );
}

#[test]
fn a_replay_stays_inside_its_round() {
    let game = game(vec![round(vec![kill(3.0, 5, 0), kill(60.0, 6, 1)], 1)]);
    let early = game.replay_window(KillRef { round: 0, kill: 0 });
    // Ten seconds earlier would be the buy time.
    assert_eq!(early, Some((LIVE - 320, at(4.0))));
    let late = game.replay_window(KillRef { round: 0, kill: 1 });
    assert_eq!(late, Some((at(50.0), at(61.0))));
    assert_eq!(game.replay_window(KillRef { round: 0, kill: 9 }), None);
    assert_eq!(game.replay_window(KillRef { round: 3, kill: 0 }), None);
}

#[test]
fn a_tick_belongs_to_the_last_round_that_opened() {
    let game = game(vec![
        round(Vec::new(), 0),
        later(round(Vec::new(), 1), 1),
        later(round(Vec::new(), 0), 2),
    ]);
    let second = game.rounds[1].opened;
    assert_eq!(game.round_at(0), 0);
    assert_eq!(game.round_at(second - 1), 0);
    assert_eq!(game.round_at(second), 1);
    assert_eq!(game.round_at(i32::MAX), 2);
}

#[test]
fn the_clock_counts_down_and_switches_to_the_bomb() {
    let mut planted = round(Vec::new(), 0);
    planted.bombs.push(BombMoment {
        tick: at(40.0),
        event: BombEvent::Planted,
        player: Some(3),
        position: None,
        site: Some('A'),
    });
    let game = game(vec![planted]);
    let round = &game.rounds[0];
    let clock = |tick: i32| {
        let clock = round.clock(tick, RATE);
        (clock.text, clock.bomb)
    };
    assert_eq!(clock(at(-5.0)), ("0:05".to_string(), false));
    assert_eq!(clock(at(0.0)), ("1:55".to_string(), false));
    assert_eq!(clock(at(30.0)), ("1:25".to_string(), false));
    assert_eq!(clock(at(41.0)), ("0:40".to_string(), true));
    assert_eq!(clock(END + 1), ("结束".to_string(), false));
}

#[test]
fn blindness_fades() {
    let mut game = game(vec![round(Vec::new(), 0)]);
    game.blinds.push(Blinded {
        tick: at(10.0),
        player: 5,
        by: Some(0),
        seconds: 3.0,
    });
    let blind = |player: usize, seconds: f32| game.blind_at(player, f64::from(at(seconds)));
    assert_eq!(blind(5, 9.9), 0.0);
    assert_eq!(blind(5, 10.0), 1.0);
    let detail = game.blind_state_at(5, f64::from(at(10.5))).unwrap();
    assert!(detail.intensity > 0.0 && detail.remaining > 2.4 && detail.total == 3.0);
    let fading = blind(5, 12.5);
    assert!(fading > 0.0 && fading < 1.0, "{fading}");
    assert_eq!(blind(5, 13.0), 0.0);
    assert_eq!(blind(4, 10.0), 0.0);
}

#[test]
fn the_sides_follow_the_majority_after_the_swap() {
    let players = players();
    let mut sides: Vec<Option<Team>> = (0..LINEUP)
        .map(|index| {
            Some(if index < TEAM_SIZE {
                Team::CounterTerrorist
            } else {
                Team::Terrorist
            })
        })
        .collect();
    assert_eq!(
        side_of_first_team(&players, &sides),
        Some(Team::CounterTerrorist)
    );
    // A player who left says nothing about the others.
    sides[2] = None;
    assert_eq!(
        side_of_first_team(&players, &sides),
        Some(Team::CounterTerrorist)
    );
    assert_eq!(side_of_first_team(&players, &[None; LINEUP]), None);
}

#[test]
fn keys_run_from_one_to_zero() {
    let labels: Vec<usize> = (0..LINEUP).map(key_label).collect();
    assert_eq!(labels, [1, 2, 3, 4, 5, 6, 7, 8, 9, 0]);
    let mut round = round(Vec::new(), 0);
    round.lineup[1] = None;
    assert_eq!(round.key_of(9), Some(9));
    assert_eq!(round.key_of(1), None);
    assert_eq!(round.team_sizes(), [4, 5]);
}

#[test]
fn a_team_is_named_after_its_captain() {
    assert_eq!(team_name(Some("team_captain"), 0), "captain 队");
    assert_eq!(team_name(Some("测试一队"), 1), "测试一队");
    assert_eq!(team_name(None, 1), "B 队");
}

#[test]
fn a_flight_keeps_few_points_and_ends_where_the_grenade_landed() {
    let samples: Vec<GrenadeSample> = (0..40)
        .map(|tick| GrenadeSample {
            tick: Tick(tick),
            // It lies still from tick 20.
            position: WorldPoint::new(tick.min(20) as f32 * 10.0, 0.0, 0.0),
            grenade_type: "smoke".to_string(),
            entity_id: 1,
            entity_serial: 1,
            thrower: None,
            thrower_steam_id: None,
            thrower_side: None,
            start_tick: Tick(0),
            end_tick: Tick(39),
        })
        .collect();
    let flight: Vec<&GrenadeSample> = samples.iter().collect();
    let rest = WorldPoint::new(200.0, 0.0, 0.0);
    let path = thin_path(&flight, 38, rest);
    let kept: Vec<i32> = path.iter().map(|(tick, _)| *tick).collect();
    assert_eq!(kept, [0, 6, 12, 18, 24, 38]);
    assert_eq!(path.last(), Some(&(38, rest)));
}

/// Kills, deaths and assists as the game itself counted them until the end of demo21, sorted. They
/// were read with demoparser2 from `m_iKills`, `m_iDeaths` and `m_iAssists` of the players.
const DEMO21_BOARD: [(u32, u32, u32); LINEUP] = [
    (11, 15, 6),
    (12, 16, 5),
    (13, 16, 4),
    (13, 16, 4),
    (13, 18, 5),
    (13, 18, 8),
    (16, 18, 3),
    (20, 15, 1),
    (24, 15, 5),
    (27, 16, 3),
];

/// `DEMOSIGHT_SAMPLE_DEMO=<file> cargo test -p demosight-review -- --ignored`
#[test]
#[ignore = "needs a demo in DEMOSIGHT_SAMPLE_DEMO"]
fn a_real_match_agrees_with_what_the_game_counted() {
    use demosight_demo::OpenOptions;
    use demosight_demo::cache::CacheOptions;

    let path = std::env::var_os("DEMOSIGHT_SAMPLE_DEMO")
        .or_else(|| std::env::var_os("OTTO_SAMPLE_DEMO"))
        .expect("DEMOSIGHT_SAMPLE_DEMO");
    let options = OpenOptions::with_cache(CacheOptions::disabled());
    let doc = DemoDocument::open_with_options(&path, options).unwrap();
    let game = ReviewMatch::build(&doc);
    assert_eq!(game.players.len(), LINEUP);
    let stats = game.stats(None);
    let last = game.rounds.last().expect("a match has rounds");
    for (player, stats) in game.players.iter().zip(&stats) {
        // Whoever leaves the server when the match is over dies on the scoreboard of the demo.
        let after = doc
            .kills()
            .iter()
            .filter(|kill| kill.tick.0 > last.off && kill.target.as_ref() == Some(&player.id))
            .count() as u32;
        let board = doc
            .scoreboard()
            .iter()
            .find(|board| board.player == player.id)
            .expect("every player is on the scoreboard");
        assert_eq!(
            (stats.kills, stats.deaths),
            (board.kills, board.deaths - after),
            "{}",
            player.name
        );
        // That scoreboard gives a kill two assists where one teammate hit the victim and another
        // had blinded them. The game gives it one.
        assert!(stats.assists <= board.assists, "{}", player.name);
    }
    if path.to_string_lossy().ends_with("demo21.dem") {
        let mut counted: Vec<_> = stats
            .iter()
            .map(|stats| (stats.kills, stats.deaths, stats.assists))
            .collect();
        counted.sort_unstable();
        assert_eq!(counted, DEMO21_BOARD);
    }
    let total = |metric: Metric| stats.iter().map(|stats| stats.value(metric)).sum::<u32>();
    assert_eq!(total(Metric::OpeningKills), total(Metric::OpeningDeaths));
    assert_eq!(last.score[0] + last.score[1], game.rounds.len() as u32);
    for pair in game.rounds.windows(2) {
        assert!(pair[0].off < pair[1].opened, "round {}", pair[1].number);
    }
}
#[test]
fn buy_kind_boundaries_are_exactly_where_the_task_says() {
    // Under 5000 is an eco, 5000 to 9999 a half buy, 10000 to 19999 a force, 20000 and up full.
    for (value, expected) in [
        (0, BuyKind::Eco),
        (1, BuyKind::Eco),
        (4999, BuyKind::Eco),
        (5000, BuyKind::Half),
        (9999, BuyKind::Half),
        (10000, BuyKind::Force),
        (19999, BuyKind::Force),
        (20000, BuyKind::Full),
        (1_000_000, BuyKind::Full),
    ] {
        assert_eq!(BuyKind::of(value, false), expected, "value {value}");
    }
    // The first round of each half is always the pistol round, whatever the equipment is worth.
    for value in [0, 4999, 5000, 9999, 10000, 19999, 20000, 50_000] {
        assert_eq!(BuyKind::of(value, true), BuyKind::Pistol, "pistol {value}");
    }
    assert_eq!(BuyKind::Pistol.label(), "手枪局");
    assert_eq!(BuyKind::Eco.label(), "经济局");
    assert_eq!(BuyKind::Half.label(), "半经济");
    assert_eq!(BuyKind::Force.label(), "强起");
    assert_eq!(BuyKind::Full.label(), "全起");
}
