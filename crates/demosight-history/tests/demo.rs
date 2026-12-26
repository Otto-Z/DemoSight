//! A real demo, for whoever has one: `DEMOSIGHT_SAMPLE_DEMO=<file> cargo test -p demosight-history -- --ignored`

use demosight_demo::cache::CacheOptions;
use demosight_demo::places::PlaceMap;
use demosight_demo::{DemoDocument, OpenOptions};
use demosight_history::{DemoFile, Filter, HistoryStore, Metric, record_match};
use demosight_review::data::ReviewMatch;
use std::path::PathBuf;

#[test]
#[ignore = "needs a demo in DEMOSIGHT_SAMPLE_DEMO"]
fn one_match_says_the_same_as_the_screens_for_one_match() {
    let path = PathBuf::from(
        std::env::var_os("DEMOSIGHT_SAMPLE_DEMO")
            .or_else(|| std::env::var_os("OTTO_SAMPLE_DEMO"))
            .expect("DEMOSIGHT_SAMPLE_DEMO"),
    );
    let options = OpenOptions::with_cache(CacheOptions::disabled());
    let doc = DemoDocument::open_with_options(&path, options).unwrap();
    let review = ReviewMatch::build(&doc);
    let places = PlaceMap::read(doc.parser()).unwrap();
    assert!(!places.is_empty());
    let file = DemoFile::look_at(&path).unwrap();
    let record = record_match(&doc, &review, &places, file).unwrap();

    let named = record.deaths.iter().filter(|death| death.place.is_some());
    assert!(named.count() * 10 >= record.deaths.len() * 9);

    let temp = tempfile::tempdir().unwrap();
    let mut store = HistoryStore::open(temp.path()).unwrap();
    store.add(record.clone()).unwrap();
    let store = HistoryStore::open(temp.path()).unwrap();
    assert_eq!(store.matches(), [record]);

    let history = store.history();
    for (player, stats) in review.players.iter().zip(review.stats(None)) {
        let Some(steam_id) = player.id.steam_id else {
            continue;
        };
        let me = Filter::player(steam_id);
        let openings = history.openings(&me);
        assert_eq!(openings.won as u32, stats.opening_kills, "{}", player.name);
        assert_eq!(
            openings.lost as u32, stats.opening_deaths,
            "{}",
            player.name
        );
        let share = |metric| history.total(&me, metric).value().unwrap_or(0.0);
        assert_eq!(share(Metric::Damage).round() as u32, stats.damage_per_round);
        assert_eq!(
            (share(Metric::TakingPart) * 100.0).round() as u32,
            stats.taking_part_percent
        );
        assert_eq!(
            history.total(&me, Metric::TradedDeaths).amount as u32,
            stats.traded
        );
        let used = history.utility(&me);
        assert_eq!(used.damage, stats.utility_damage);
        assert_eq!(used.flashes.opponents as u32, stats.flashed);
        assert_eq!(used.flashes.teammates as u32, stats.flashed_teammates);
    }
}
