//! Prints each round's equipment value from the TickStore next to awpy's round_economy.
//! Temporary check for the night task N11; reads without a cache.

use demosight_demo::DemoDocument;
use demosight_demo::cache::CacheOptions;
use demosight_review::data::{BuyKind, ReviewMatch};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("economy_check <demo>")?;
    let doc = DemoDocument::open_with_options(
        &path,
        demosight_demo::OpenOptions::with_cache(CacheOptions::disabled()),
    )?;
    let game = ReviewMatch::build(&doc);
    let economy = doc.round_economy().map_err(|e| format!("awpy: {e}"))?;
    println!(
        "回合数 {}，awpy 记录 {} 条",
        game.rounds.len(),
        economy.len()
    );
    for round in &game.rounds {
        let sides = round.sides;
        let team0 = format!(
            "{} {} {}",
            if sides[0] == demosight_domain::Team::Terrorist {
                "T"
            } else {
                "CT"
            },
            BuyKind::of(round.equipment[0], round.pistol).label(),
            round.equipment[0]
        );
        let team1 = format!(
            "{} {} {}",
            if sides[1] == demosight_domain::Team::Terrorist {
                "T"
            } else {
                "CT"
            },
            BuyKind::of(round.equipment[1], round.pistol).label(),
            round.equipment[1]
        );
        let awpy_rows: Vec<String> = economy
            .iter()
            .filter(|row| row.round_num == round.number)
            .map(|row| {
                format!(
                    "{:?} {} {} ({})",
                    row.side, row.equipment_value, row.raw_buy_type, row.n_players
                )
            })
            .collect();
        println!(
            "第 {:>2} 回合 live={} pistol={} | 队伍0: {} | 队伍1: {} || awpy: {}",
            round.number,
            round.live,
            round.pistol,
            team0,
            team1,
            awpy_rows.join("; ")
        );
    }
    Ok(())
}
