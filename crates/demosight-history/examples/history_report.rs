//! Read demos into a history folder and print what it says about their players.
//!
//! `history_report <folder for the records> [demo.dem ...]`

use demosight_history::stats::{History, Place, Ratio, Thrown, Unit};
use demosight_history::{DemoFile, Filter, HistoryStore, Metric, Side, extract, read_demo};
use demosight_review::names::{map_label, place_label};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn place(place: &Place) -> String {
    let name = place.name.as_deref().unwrap_or("未命名位置");
    format!(
        "{} {}",
        map_label(&place.map),
        place_label(name).unwrap_or(name)
    )
}

fn thrown(label: &str, t: &Thrown) {
    let top: Vec<String> = t
        .places
        .iter()
        .take(3)
        .map(|at| format!("{}×{}", place(&at.place), at.thrown))
        .collect();
    println!(
        "    {label}: 丢 {}，有效 {}，对手 {} 人次，合计 {:.1}，队友 {} 人次，闪住时被击杀 {}；{}",
        t.thrown,
        t.useful,
        t.opponents,
        t.amount,
        t.teammates,
        t.killed_blind,
        top.join("、")
    );
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("history_report <folder> [demo ...]");
    let paths: Vec<PathBuf> = args.map(PathBuf::from).collect();
    let mut store = HistoryStore::open(&dir).expect("open the folder");
    for demo in &paths {
        let demo = demo.display().to_string();
        let path = Path::new(&demo);
        if extract::file_facts(path).is_ok_and(|facts| store.knows(&facts)) {
            println!("{demo}: 已读过");
            continue;
        }
        if DemoFile::look_at(path).is_ok_and(|file| store.recognise(&file).is_ok_and(|known| known))
        {
            println!("{demo}: 已读过，换了位置");
            continue;
        }
        let started = Instant::now();
        match read_demo(path) {
            Ok(record) => {
                let read = started.elapsed();
                let added = store.add(record).expect("save the record");
                println!("{demo}: {added:?}，用时 {:.1} 秒", read.as_secs_f32());
            }
            Err(error) => println!("{demo}: {error}"),
        }
    }
    let started = Instant::now();
    let store = HistoryStore::open(&dir).expect("open the folder");
    println!(
        "{} 场，载入 {:.1} 毫秒",
        store.matches().len(),
        started.elapsed().as_secs_f32() * 1000.0
    );
    let history = store.history();
    for game in history.matches() {
        println!(
            "{} {}:{} {:?} 死亡 {} 投掷 {}",
            map_label(&game.map),
            game.teams[0].score,
            game.teams[1].score,
            game.match_id,
            game.deaths.len(),
            game.throws.len()
        );
    }
    for player in history.players().iter().take(10) {
        let all = Filter::player(player.steam_id);
        println!("\n{}（{} 场）", player.name, player.matches);
        for metric in Metric::ALL {
            let total = history.total(&all, metric);
            let shown = match (total.value(), metric.unit()) {
                (None, _) => "无".to_string(),
                (Some(value), Unit::Share) => format!("{:.0}%", value * 100.0),
                (Some(value), Unit::Each) => format!("{value:.1}"),
            };
            print!(
                "  {} {shown}（{}/{}）",
                metric.label(),
                total.amount,
                total.of
            );
        }
        println!();
        let openings = history.openings(&all);
        println!(
            "  首杀对决 赢 {} 输 {}；赢后拿下回合 {}，输后拿下回合 {}",
            openings.won, openings.lost, openings.round_after_won, openings.round_after_lost
        );
        for side in [Side::T, Side::Ct] {
            let openings = history.openings(&all.clone().as_side(side));
            println!(
                "    {side:?}: 赢 {} 输 {} / {} 回合",
                openings.won, openings.lost, openings.rounds
            );
        }
        let deaths = history.deaths(&all);
        println!("  被对手击杀 {} 次", deaths.all.len());
        for at in deaths.places.iter().take(4) {
            println!(
                "    {}: 阵亡 {}（首死 {}，没人补 {}，被闪 {}，T 方 {}），在此击杀 {}，平均第 {:.0} 秒",
                place(&at.place),
                at.deaths,
                at.opening,
                at.untraded,
                at.blind,
                at.as_t,
                at.kills,
                at.seconds
            );
        }
        let utility = history.utility(&all);
        println!("  道具伤害 {}", utility.damage);
        thrown("烟", &utility.smokes);
        thrown("闪", &utility.flashes);
        thrown("雷", &utility.grenades);
        thrown("火", &utility.fires);
    }
    cross_checks(&history, &paths);
    drop(history);
    let mut store = HistoryStore::open(&dir).expect("open the folder");
    reread_checks(&mut store, &paths);
}

/// Check 1 to 4 over everything in the history. Prints only "第 N 人", never a name.
fn cross_checks(history: &History<'_>, paths: &[PathBuf]) {
    let players = history.players();
    let metrics = Metric::ALL;
    println!(
        "\n跨场统计核对：{} 场，{} 名选手；给了 {} 个录像文件",
        history.matches().len(),
        players.len(),
        paths.len()
    );
    let mut per_match_failures = 0usize;
    let mut side_failures = 0usize;
    let mut map_failures = 0usize;
    let mut share_out_of_range = 0usize;
    let mut share_checked = 0usize;
    let (mut share_min, mut share_max) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut amount_bad = 0usize;
    let mut kda_lines = Vec::new();
    let mut place_kills_differ = 0usize;
    let mut place_kills_gap = 0usize;
    let mut death_records_total = 0usize;
    let mut death_records_opponent = 0usize;
    let mut all_deaths_differ = 0usize;
    let mut opponent_deaths_differ = 0usize;
    let mut assist_by_team = [0usize; 2];
    let mut first_metric_gaps: Vec<String> = Vec::new();

    for (index, player) in players.iter().enumerate() {
        let who = format!("第 {} 人", index + 1);
        let all = Filter::player(player.steam_id);
        let games = history.selected(&all);

        // K/D/A per match straight from the records.
        let (mut kills, mut deaths, mut assists) = (0usize, 0usize, 0usize);
        let (mut all_deaths, mut opponent_deaths) = (0usize, 0usize);
        for game in &games {
            let Some(p) = game.player(player.steam_id) else {
                continue;
            };
            for death in &game.deaths {
                if death.victim == p {
                    all_deaths += 1;
                    opponent_deaths += usize::from(death.by_opponent);
                }
                if death.by_opponent && death.attacker == Some(p) {
                    kills += 1;
                }
                if death.by_opponent && death.victim == p {
                    deaths += 1;
                }
                if death.assister == Some(p) && death.by_opponent {
                    assists += 1;
                    assist_by_team[game.players[p].team] += 1;
                }
            }
        }
        let own_deaths = history.deaths(&all);
        let history_deaths = own_deaths.all.len();
        let history_kills: usize = own_deaths.places.iter().map(|place| place.kills).sum();
        death_records_total += all_deaths;
        death_records_opponent += opponent_deaths;
        all_deaths_differ += usize::from(all_deaths != history_deaths);
        opponent_deaths_differ += usize::from(opponent_deaths != history_deaths);

        // 1. Per-match totals added up against the total over all matches, through History.
        let mut sums = vec![Ratio::default(); metrics.len()];
        let (mut sum_kills, mut sum_deaths) = (0usize, 0usize);
        for game in &games {
            let one = History::new(std::iter::once(*game));
            for (slot, metric) in metrics.into_iter().enumerate() {
                let part = one.total(&all, metric);
                sums[slot].amount += part.amount;
                sums[slot].of += part.of;
            }
            let one_deaths = one.deaths(&all);
            sum_deaths += one_deaths.all.len();
            sum_kills += one_deaths
                .places
                .iter()
                .map(|place| place.kills)
                .sum::<usize>();
        }
        let mut this_failed = Vec::new();
        for (slot, metric) in metrics.into_iter().enumerate() {
            let total = history.total(&all, metric);
            let da = (total.amount - sums[slot].amount).abs();
            let dof = (total.of - sums[slot].of).abs();
            if da > 1e-9 || dof > 1e-9 {
                this_failed.push(format!(
                    "{}：总 {}/{}，各场相加 {}/{}，差 {da}/{dof}",
                    metric.label(),
                    total.amount,
                    total.of,
                    sums[slot].amount,
                    sums[slot].of
                ));
            }
        }
        if !this_failed.is_empty() {
            per_match_failures += 1;
            if first_metric_gaps.len() < 6 {
                first_metric_gaps.push(format!("{who}：{}", this_failed.join("；")));
            }
        }
        if kills != history_kills || sum_kills != history_kills {
            place_kills_differ += 1;
            place_kills_gap += kills.abs_diff(history_kills);
        }
        kda_lines.push(format!(
            "{who}（{} 场）：击杀 {}（记录各场相加），死亡 {}（记录里所有死法 {}，其中被对手杀 {}；跨场统计 {}，各场相加 {}），助攻 {}（记录各场相加）{}",
            games.len(),
            kills,
            deaths,
            all_deaths,
            opponent_deaths,
            history_deaths,
            sum_deaths,
            assists,
            if this_failed.is_empty() {
                String::new()
            } else {
                format!("；数值不一致：{}", this_failed.join("；"))
            }
        ));

        // 2. As T plus as CT equals the total.
        for metric in metrics {
            let total = history.total(&all, metric);
            let t = history.total(&all.clone().as_side(Side::T), metric);
            let ct = history.total(&all.clone().as_side(Side::Ct), metric);
            let da = (total.amount - (t.amount + ct.amount)).abs();
            let dof = (total.of - (t.of + ct.of)).abs();
            if da > 1e-9 || dof > 1e-9 {
                side_failures += 1;
                println!(
                    "{who} {}：T+CT 与总计差 {da}/{dof}（总计 {}/{}，T {}/{}，CT {}/{}）",
                    metric.label(),
                    total.amount,
                    total.of,
                    t.amount,
                    t.of,
                    ct.amount,
                    ct.of
                );
            }
        }
        let deaths_t = history.deaths(&all.clone().as_side(Side::T)).all.len();
        let deaths_ct = history.deaths(&all.clone().as_side(Side::Ct)).all.len();
        if deaths_t + deaths_ct != history_deaths {
            side_failures += 1;
            println!("{who} 被对手击杀：T {deaths_t} + CT {deaths_ct} ≠ 总计 {history_deaths}");
        }

        // 3. Each map added up equals the total.
        let mut by_map = vec![Ratio::default(); metrics.len()];
        for (map, _) in history.maps(player.steam_id) {
            let on_map = all.clone().on_map(map);
            for (slot, metric) in metrics.into_iter().enumerate() {
                let part = history.total(&on_map, metric);
                by_map[slot].amount += part.amount;
                by_map[slot].of += part.of;
            }
        }
        for (slot, metric) in metrics.into_iter().enumerate() {
            let total = history.total(&all, metric);
            let da = (total.amount - by_map[slot].amount).abs();
            let dof = (total.of - by_map[slot].of).abs();
            if da > 1e-9 || dof > 1e-9 {
                map_failures += 1;
                println!(
                    "{who} {}：各图相加与总计差 {da}/{dof}（总计 {}/{}，各图相加 {}/{}）",
                    metric.label(),
                    total.amount,
                    total.of,
                    by_map[slot].amount,
                    by_map[slot].of
                );
            }
        }

        // 4. Shares stay between 0 and 100 percent; amounts are finite and not negative.
        for metric in metrics {
            let total = history.total(&all, metric);
            match metric.unit() {
                Unit::Share => {
                    if let Some(value) = total.value() {
                        share_checked += 1;
                        let percent = value * 100.0;
                        share_min = share_min.min(percent);
                        share_max = share_max.max(percent);
                        if !(0.0..=100.0).contains(&percent) {
                            share_out_of_range += 1;
                            println!("{who} {}：{percent:.2}% 不在 0–100", metric.label());
                        }
                    }
                }
                Unit::Each => {
                    if !total.amount.is_finite() || !total.of.is_finite() || total.amount < 0.0 {
                        amount_bad += 1;
                        println!(
                            "{who} {}：数值不对 {}/{}",
                            metric.label(),
                            total.amount,
                            total.of
                        );
                    }
                }
            }
        }
        let openings = history.openings(&all);
        if let Some(value) = openings.success().value() {
            share_checked += 1;
            let percent = value * 100.0;
            share_min = share_min.min(percent);
            share_max = share_max.max(percent);
            if !(0.0..=100.0).contains(&percent) {
                share_out_of_range += 1;
                println!("{who} 首杀成功率：{percent:.2}% 不在 0–100");
            }
        }
    }

    println!("\n逐场 K/D/A：");
    for line in &kda_lines {
        println!("  {line}");
    }
    println!(
        "\n1 逐场相加 = 总计（History 的 {} 个指标）：{}（{} 人里不一致 {} 人）",
        Metric::ALL.len(),
        if per_match_failures == 0 {
            "对"
        } else {
            "不对"
        },
        players.len(),
        per_match_failures
    );
    for gap in &first_metric_gaps {
        println!("    {gap}");
    }
    println!(
        "  记录里的 K/D/A 各场相加与跨场统计对照：死亡记录共 {} 条（{} 条是被对手击杀，含自杀、队友、炸弹等 {} 条，跨场统计只数被对手击杀的）；{} 人的“所有死法”与跨场统计不同（差的就是这些非对手击杀），{} 人的“被对手杀”与跨场统计不同；击杀按地点分的合计比记录少 {} 个（{} 人不同）；助攻没有跨场总计可比（按记录，队伍 0 的助攻 {} 次，队伍 1 的 {} 次）",
        death_records_total,
        death_records_opponent,
        death_records_total - death_records_opponent,
        all_deaths_differ,
        opponent_deaths_differ,
        place_kills_gap,
        place_kills_differ,
        assist_by_team[0],
        assist_by_team[1]
    );
    println!(
        "2 作为 T + 作为 CT = 总计：{}（不一致 {} 处）",
        if side_failures == 0 { "对" } else { "不对" },
        side_failures
    );
    println!(
        "3 各地图相加 = 总计：{}（不一致 {} 处）",
        if map_failures == 0 { "对" } else { "不对" },
        map_failures
    );
    println!(
        "4 比率在 0–100 之间：{}（检查了 {} 个比率，最小 {:.2}%，最大 {:.2}%，超出 {} 个；非比率指标为负或非有限 {} 个）",
        if share_out_of_range == 0 && amount_bad == 0 {
            "对"
        } else {
            "不对"
        },
        share_checked,
        share_min,
        share_max,
        share_out_of_range,
        amount_bad
    );
    println!(
        "  说明：跨场统计已包含爆头率、每回合击杀、首杀成功率、参与首杀对决、阵亡后被补枪、参与率（KAST）、闪光有效率等；暂未统计子弹命中率"
    );
}

/// 5. Reading the same demos a second time changes nothing. Reads them again without a cache.
fn reread_checks(store: &mut HistoryStore, paths: &[PathBuf]) {
    let before = store.matches().len();
    let (mut same_records, mut same_totals, mut tried) = (0usize, 0usize, 0usize);
    let mut failures = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        let name = format!("第 {} 场", index + 1);
        let stored = store
            .matches()
            .iter()
            .find(|record| record.file.path == path.display().to_string())
            .cloned();
        let Some(stored) = stored else {
            println!("{name}：不在记录里，没有重读");
            continue;
        };
        tried += 1;
        let started = Instant::now();
        let again = match read_demo(path) {
            Ok(again) => again,
            Err(error) => {
                failures.push(format!("{name} 重读失败：{error}"));
                println!("{name}：重读失败 {error}");
                continue;
            }
        };
        let same = again == stored;
        if same {
            same_records += 1;
        } else {
            failures.push(format!("{name} 重读内容不同"));
        }
        let old = History::new(std::iter::once(&stored));
        let new = History::new(std::iter::once(&again));
        let mut totals_same = true;
        for player in &stored.players {
            let Some(id) = player.steam_id else {
                continue;
            };
            let filter = Filter::player(id);
            for metric in Metric::ALL {
                if old.total(&filter, metric) != new.total(&filter, metric) {
                    totals_same = false;
                }
            }
        }
        if totals_same {
            same_totals += 1;
        } else {
            failures.push(format!("{name} 总数不同"));
        }
        let added = store.add(again);
        let after = store.matches().len();
        println!(
            "{name}：重读用时 {:.1} 秒；和存的内容一样 {}；所有人数值一样 {}；再存一次 {added:?}；场数 {before} → {after}",
            started.elapsed().as_secs_f32(),
            if same { "对" } else { "不对" },
            if totals_same { "对" } else { "不对" }
        );
    }
    println!(
        "5 同一场读两遍总数不变：{}（重读 {tried} 场，内容一样 {same_records} 场，数值一样 {same_totals} 场，问题 {} 条，最后仍是 {before} 场）",
        if failures.is_empty() && tried > 0 && tried == paths.len() {
            "对"
        } else {
            "不对"
        },
        failures.len()
    );
    for failure in &failures {
        println!("  {failure}");
    }
}
