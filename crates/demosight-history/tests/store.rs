//! Keeping records on disk, with made-up matches.

mod sample;

use demosight_history::record::RECORD_VERSION;
use demosight_history::{Added, DemoFile, HistoryStore};
use sample::{DAY, busy_match, key, quiet_match};
use std::fs;
use std::path::PathBuf;

fn folder() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("history");
    (temp, dir)
}

#[test]
fn matches_come_back_as_they_were_saved() {
    let (_temp, dir) = folder();
    let mut store = HistoryStore::open(&dir).unwrap();
    assert!(store.matches().is_empty());
    let games: Vec<_> = (1..=5).map(|number| busy_match(number, 50)).collect();
    for game in &games {
        assert_eq!(store.add(game.clone()).unwrap(), Added::New);
    }
    let again = HistoryStore::open(&dir).unwrap();
    assert_eq!(again.matches(), games);
    assert!(again.outdated().is_empty() && again.unreadable().is_empty());
    assert!(again.knows(&games[2].file));
    let mut changed = games[2].file.clone();
    changed.size += 1;
    assert!(!again.knows(&changed));
}

#[test]
fn the_same_demo_is_counted_once_and_keeps_the_date_the_user_set() {
    let (_temp, dir) = folder();
    let mut store = HistoryStore::open(&dir).unwrap();
    store.add(busy_match(1, 50)).unwrap();
    assert!(store.set_played(&key(1), 77 * DAY).unwrap());
    assert!(!store.set_played(&key(2), DAY).unwrap());
    assert_eq!(store.add(busy_match(1, 50)).unwrap(), Added::Updated);
    for store in [&store, &HistoryStore::open(&dir).unwrap()] {
        assert_eq!(store.matches().len(), 1);
        assert_eq!(store.matches()[0].played.unix_secs, 77 * DAY);
        assert!(store.matches()[0].played.confirmed);
    }
}

#[test]
fn a_demo_that_was_moved_is_recognised_without_reading_it_again() {
    let (_temp, dir) = folder();
    let mut store = HistoryStore::open(&dir).unwrap();
    let game = busy_match(1, 50);
    store.add(game.clone()).unwrap();
    let mut demo = DemoFile {
        key: key(1),
        facts: game.file.clone(),
    };
    demo.facts.path = "another folder/test-1.dem".to_string();
    assert!(!store.knows(&demo.facts));
    assert!(store.recognise(&demo).unwrap());
    assert!(HistoryStore::open(&dir).unwrap().knows(&demo.facts));
    demo.key = key(2);
    assert!(!store.recognise(&demo).unwrap());
    assert_eq!(store.matches().len(), 1);
}

#[test]
fn another_recording_of_a_match_is_not_a_second_match() {
    let (_temp, dir) = folder();
    let mut store = HistoryStore::open(&dir).unwrap();
    let game = busy_match(1, 50);
    store.add(game.clone()).unwrap();
    let mut other_file = game.clone();
    other_file.key = key(2);
    assert_eq!(
        store.add(other_file).unwrap(),
        Added::SameMatch { key: key(1) }
    );
    assert_eq!(HistoryStore::open(&dir).unwrap().matches(), [game]);
}

#[test]
fn the_longer_recording_of_a_match_wins() {
    let (_temp, dir) = folder();
    let mut store = HistoryStore::open(&dir).unwrap();
    let [mut half, mut whole] = [(1, 12), (2, 24)].map(|(number, rounds)| {
        let mut game = quiet_match(number, "de_mirage", rounds);
        game.match_id = Some("1-made-up".to_string());
        game
    });
    half.played.unix_secs = 9 * DAY;
    whole.played.unix_secs = 3 * DAY;
    store.add(half.clone()).unwrap();
    store.set_played(&key(1), 5 * DAY).unwrap();
    assert_eq!(store.add(whole).unwrap(), Added::Replaced { key: key(1) });
    let again = HistoryStore::open(&dir).unwrap();
    assert_eq!(again.matches().len(), 1);
    assert_eq!(again.matches()[0].rounds.len(), 24);
    assert_eq!(again.matches()[0].played.unix_secs, 5 * DAY);
    assert_eq!(store.add(half).unwrap(), Added::SameMatch { key: key(2) });
}

#[test]
fn records_of_another_version_wait_to_be_read_again() {
    let (_temp, dir) = folder();
    fs::create_dir_all(&dir).unwrap();
    let write = |number: usize, version: u32| {
        let mut old = busy_match(number, 50);
        old.played.unix_secs = 50 * DAY;
        old.played.confirmed = true;
        let mut old = serde_json::to_value(old).unwrap();
        old["version"] = version.into();
        // Another version need not have the same fields.
        old.as_object_mut().unwrap().remove("throws");
        fs::write(dir.join(format!("{}.json", key(number))), old.to_string()).unwrap();
    };
    write(1, RECORD_VERSION - 1);
    write(2, RECORD_VERSION + 1);
    let mut store = HistoryStore::open(&dir).unwrap();
    assert!(store.matches().is_empty() && store.unreadable().is_empty());
    assert_eq!(store.outdated().len(), 2);
    assert_eq!(store.outdated()[0].file.path, "test-1.dem");
    assert!(!store.outdated()[0].newer && store.outdated()[1].newer);

    store.add(busy_match(1, 50)).unwrap();
    assert_eq!(store.matches()[0].played.unix_secs, 50 * DAY);
    let newer = fs::read(dir.join(format!("{}.json", key(2)))).unwrap();
    assert!(store.add(busy_match(2, 50)).is_err());
    assert_eq!(
        fs::read(dir.join(format!("{}.json", key(2)))).unwrap(),
        newer
    );
    assert_eq!(store.outdated().len(), 1);
}

#[test]
fn damaged_files_are_reported_and_left_alone() {
    let (_temp, dir) = folder();
    let mut store = HistoryStore::open(&dir).unwrap();
    store.add(busy_match(1, 50)).unwrap();
    let mut broken = busy_match(2, 50);
    broken.deaths[0].victim = 99;
    assert!(store.add(broken.clone()).is_err());
    fs::write(
        dir.join(format!("{}.json", key(2))),
        serde_json::to_vec(&broken).unwrap(),
    )
    .unwrap();
    let whole = serde_json::to_vec(&busy_match(3, 50)).unwrap();
    fs::write(
        dir.join(format!("{}.json", key(3))),
        &whole[..whole.len() / 2],
    )
    .unwrap();
    fs::write(dir.join("renamed.json"), &whole).unwrap();
    fs::write(dir.join("notes.txt"), "not a record").unwrap();
    let store = HistoryStore::open(&dir).unwrap();
    assert_eq!(store.matches().len(), 1);
    assert_eq!(store.unreadable().len(), 3);
    for unreadable in store.unreadable() {
        assert!(unreadable.path.exists());
    }
}

#[test]
fn removing_a_match_removes_its_record_only() {
    let (temp, dir) = folder();
    let outside = temp.path().join("outside.json");
    fs::write(&outside, "keep me").unwrap();
    let mut store = HistoryStore::open(&dir).unwrap();
    store.add(busy_match(1, 50)).unwrap();
    store.add(busy_match(2, 50)).unwrap();
    assert!(store.remove(&key(1)).unwrap());
    assert!(!store.remove(&key(1)).unwrap());
    assert!(!store.remove("../outside").unwrap());
    assert!(outside.exists());
    let again = HistoryStore::open(&dir).unwrap();
    assert_eq!(again.matches().len(), 1);
    assert_eq!(again.matches()[0].key, key(2));

    let mut escaping = busy_match(3, 50);
    escaping.key = "../outside".to_string();
    assert!(store.add(escaping).is_err());
    assert_eq!(fs::read_to_string(outside).unwrap(), "keep me");
}

/// Five ways a record on disk can be broken. Each one must be reported or kept as a record
/// of another version, never take the program down and never be rewritten.
#[test]
fn five_kinds_of_damage_are_reported_and_left_as_they_were() {
    let (_temp, dir) = folder();
    fs::create_dir_all(&dir).unwrap();
    // A record is only accepted from a file named after its own key, so each damaged record
    // gets its own key and its own file name.
    let whole_of = |number: usize| {
        let mut record = busy_match(number, 50);
        record.played.unix_secs = 50 * DAY;
        record.played.confirmed = true;
        serde_json::to_vec(&record).unwrap()
    };
    let good = busy_match(1, 50);
    let whole = whole_of(1);

    let mut middle = whole_of(4);
    let middle_at = middle.len() / 2;
    for byte in &mut middle[middle_at..middle_at + 16] {
        *byte ^= 0xFF;
    }
    let version_text = "\"version\":2";
    let future_whole = whole_of(5);
    let at = String::from_utf8_lossy(&future_whole)
        .find(version_text)
        .expect("version is written");
    let mut future = future_whole;
    future.splice(at..at + version_text.len(), "\"version\":9999".bytes());

    let half_whole = whole_of(3);
    let empty_name = format!("{}.json", key(2));
    let half_name = format!("{}.json", key(3));
    let middle_name = format!("{}.json", key(4));
    let future_name = format!("{}.json", key(5));
    let good_name = format!("{}.json", key(1));
    let damaged: [(&str, Vec<u8>); 5] = [
        (empty_name.as_str(), Vec::new()),
        (
            half_name.as_str(),
            half_whole[..half_whole.len() / 2].to_vec(),
        ),
        (middle_name.as_str(), middle),
        (future_name.as_str(), future),
        (
            "random.json",
            "这不是比赛记录，只是一段随便写的文字 with some ascii"
                .as_bytes()
                .to_vec(),
        ),
    ];
    let mut names: Vec<&str> = damaged.iter().map(|(name, _)| *name).collect();
    names.push(good_name.as_str());
    names.sort();
    for (name, bytes) in &damaged {
        fs::write(dir.join(name), bytes).unwrap();
    }
    fs::write(dir.join(&good_name), &whole).unwrap();
    let before: Vec<Vec<u8>> = names
        .iter()
        .map(|name| fs::read(dir.join(name)).unwrap())
        .collect();

    let store = HistoryStore::open(&dir).unwrap();
    assert_eq!(store.matches().len(), 1, "only the good record is counted");
    assert_eq!(store.matches()[0].key, good.key);
    assert_eq!(store.outdated().len(), 1, "the future version waits");
    assert!(store.outdated()[0].newer);
    assert_eq!(store.outdated()[0].key, key(5));
    assert_eq!(store.unreadable().len(), 4, "empty, half, middle, random");
    let mut reported: Vec<String> = store
        .unreadable()
        .iter()
        .map(|u| u.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    reported.sort();
    assert_eq!(
        reported,
        [
            format!("{}.json", key(2)),
            format!("{}.json", key(3)),
            format!("{}.json", key(4)),
            "random.json".to_string(),
        ]
    );
    let after: Vec<Vec<u8>> = names
        .iter()
        .map(|name| fs::read(dir.join(name)).unwrap())
        .collect();
    assert_eq!(after, before, "no damaged or future file is rewritten");

    // Writing another match next to them must not touch any of them either. Match 6 is a new
    // key; writing match 2 would rightly replace the damaged file that carries its key.
    let mut store = store;
    assert_eq!(store.add(busy_match(6, 50)).unwrap(), Added::New);
    let after_add: Vec<Vec<u8>> = names
        .iter()
        .map(|name| fs::read(dir.join(name)).unwrap())
        .collect();
    assert_eq!(
        after_add, before,
        "adding a match leaves the damaged files alone"
    );
    assert!(
        fs::read_to_string(dir.join("random.json"))
            .unwrap()
            .contains("随便写")
    );
}
