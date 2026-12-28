//! Statistics over several matches: reading demos into the history, and the numbers of one
//! player that `history_page` shows.
//!
//! To take this feature out again, delete this file, `history_page.rs` and what the compiler
//! then complains about.

use super::data::KillRef;
use super::names::{map_label, place_label};
use crate::app::DemoSightApp;
use crate::demo_library::DemoLibraryEntry;
use demosight_history::record::FileFacts;
use demosight_history::stats::{Change, Unit};
use demosight_history::stats::{Openings, Place, PlaceDeaths, PlayerSummary, Ratio, UtilityUse};
use demosight_history::{Added, DemoFile, Filter, History, HistoryStore, Metric, Side, read_demo};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

/// The last matches that are held against the ones before.
pub const RECENT: usize = 5;
/// Demos are read with deep recursion in places.
const READER_STACK: usize = 16 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum List {
    #[default]
    Deaths,
    Openings,
    Utility,
}

#[derive(Default)]
pub struct HistoryUi {
    pub open: bool,
    store: Option<HistoryStore>,
    /// Why the folder with the records could not be used.
    pub problem: Option<String>,
    reading: Option<Reading>,
    /// Demos that were read without becoming a match of their own, and why.
    passed_over: Vec<(PathBuf, String)>,
    pub list: List,
    choice: Choice,
    report: Option<Arc<Report>>,
    /// The death to show once its demo is open.
    wanted: Option<Wanted>,
}

/// Whose matches to count, and which.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    pub player: Option<u64>,
    pub map: Option<String>,
    pub side: Option<Side>,
    pub last: Option<usize>,
    /// The place whose deaths are listed.
    pub place: Option<Place>,
}

struct Wanted {
    path: PathBuf,
    tick: i32,
    victim: u64,
}

/// Demos being read in a thread of their own.
struct Reading {
    news: Receiver<News>,
    stop: Arc<AtomicBool>,
    done: usize,
    total: usize,
}

pub struct Progress {
    pub done: usize,
    pub total: usize,
    pub stopping: bool,
}

enum News {
    Read,
    PassedOver(PathBuf, String),
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Everything the page shows about one choice.
pub struct Report {
    pub players: Vec<PlayerSummary>,
    pub name: String,
    pub choice: Choice,
    /// Maps the player was on, most often first.
    pub maps: Vec<(String, usize)>,
    pub matches: usize,
    pub rounds: usize,
    pub last_played: i64,
    pub rows: Vec<Row>,
    pub deaths: Vec<PlaceDeaths>,
    /// The deaths at the chosen place, the latest first.
    pub chosen_deaths: Vec<DeathLine>,
    pub openings: Openings,
    pub utility: UtilityUse,
}

/// One number, and how it was in every match.
pub struct Row {
    pub metric: Metric,
    pub total: Ratio,
    pub points: Vec<(String, Ratio)>,
    pub change: Option<Change>,
}

pub struct DeathLine {
    pub path: PathBuf,
    pub tick: i32,
    pub title: String,
    pub about: String,
}

impl Report {
    /// `likely` is chosen when nobody was yet and they were in as many matches as anyone.
    fn new(history: &History<'_>, choice: &Choice, likely: Option<u64>) -> Option<Self> {
        let players = history.players();
        let most = players.first()?.matches;
        let known = |id: &u64| players.iter().any(|player| player.steam_id == *id);
        let likely = likely.filter(|id| {
            players
                .iter()
                .any(|player| player.steam_id == *id && player.matches == most)
        });
        let steam_id = choice
            .player
            .filter(known)
            .or(likely)
            .unwrap_or(players[0].steam_id);
        let player = players.iter().find(|player| player.steam_id == steam_id)?;
        let maps: Vec<_> = history
            .maps(steam_id)
            .into_iter()
            .map(|(map, matches)| (map.to_string(), matches))
            .collect();
        let choice = Choice {
            player: Some(steam_id),
            map: choice
                .map
                .clone()
                .filter(|map| maps.iter().any(|(known, _)| known == map)),
            ..choice.clone()
        };
        let filter = Filter {
            player: steam_id,
            map: choice.map.clone(),
            side: choice.side,
            since: None,
            last: choice.last,
        };
        let deaths = history.deaths(&filter);
        let chosen_deaths = deaths
            .all
            .iter()
            .rev()
            .filter(|death| {
                choice.place.as_ref().is_some_and(|place| {
                    place.map == death.game.map && place.name == death.death.place
                })
            })
            .map(DeathLine::new)
            .collect();
        let rows = Metric::ALL
            .map(|metric| Row {
                metric,
                total: history.total(&filter, metric),
                points: history
                    .trend(&filter, metric)
                    .into_iter()
                    .map(|point| (match_words(point.game, steam_id), point.ratio))
                    .collect(),
                change: history.change(&filter, metric, RECENT),
            })
            .into();
        let games = history.selected(&filter);
        Some(Self {
            name: player.name.clone(),
            matches: games.len(),
            rounds: deaths.rounds,
            last_played: games.last().map_or(0, |game| game.played.unix_secs),
            maps,
            choice,
            rows,
            deaths: deaths.places,
            chosen_deaths,
            openings: history.openings(&filter),
            utility: history.utility(&filter),
            players,
        })
    }
}

/// "Mirage 13 : 11", the player's own team first.
fn match_words(game: &demosight_history::MatchRecord, steam_id: u64) -> String {
    let own = game
        .player(steam_id)
        .map_or(0, |player| game.players[player].team);
    let score = [own, 1 - own].map(|team| game.teams[team].score);
    format!("{} {} : {}", map_label(&game.map), score[0], score[1])
}

impl DeathLine {
    fn new(death: &demosight_history::stats::Death<'_>) -> Self {
        let (game, death) = (death.game, death.death);
        let victim = game.players[death.victim].steam_id.unwrap_or(0);
        let from = death.attacker_place.as_deref().and_then(place_label);
        let from = from.map(|place| beside("从", place)).unwrap_or_default();
        let remarks = [
            (death.opening, "首死"),
            (death.victim_blind, "被闪着"),
            (!death.traded, "没人补枪"),
        ];
        let remarks: String = remarks
            .iter()
            .filter(|(true_here, _)| *true_here)
            .map(|(_, words)| format!("，{words}"))
            .collect();
        let about = if let Some(player) = death.attacker {
            let killer = game.players[player].name.as_str();
            format!("{killer} {from}用 {} 击杀{remarks}", death.weapon)
        } else {
            format!("死于 {}{remarks}", death.weapon)
        };
        Self {
            path: PathBuf::from(&game.file.path),
            tick: death.tick,
            title: format!(
                "{}，第 {} 回合",
                match_words(game, victim),
                game.rounds[death.round].number
            ),
            about,
        }
    }
}

/// Chinese and Latin letters have a space between them.
fn beside(word: &str, next: &str) -> String {
    let latin = next.starts_with(|letter: char| letter.is_ascii());
    format!("{word}{}{next}", if latin { " " } else { "" })
}

/// What a place is called, with its map when several are counted together.
pub fn place_words(place: &Place, with_map: bool) -> String {
    let name = match place.name.as_deref() {
        Some(raw) => place_label(raw).unwrap_or(raw),
        None => "没有名字的位置",
    };
    if with_map {
        format!("{} {name}", map_label(&place.map))
    } else {
        name.to_string()
    }
}

/// A number the way the page writes it. Nothing to count gives no number.
pub fn number(metric: Metric, ratio: Ratio) -> Option<String> {
    let value = ratio.value()?;
    Some(match (metric.unit(), metric) {
        (Unit::Share, _) => format!("{:.0}%", value * 100.0),
        (Unit::Each, Metric::FlashedPerFlash | Metric::KillsPerRound) => format!("{value:.2}"),
        (Unit::Each, _) => format!("{value:.1}"),
    })
}

/// What a number was counted from.
pub fn basis(metric: Metric, ratio: Ratio) -> String {
    let (some, all) = (ratio.amount.round(), ratio.of.round());
    match metric {
        Metric::OpeningSuccess => format!("{all} 次对决赢了 {some} 次"),
        Metric::OpeningTaken => format!("{all} 回合里有 {some} 次"),
        Metric::TradedDeaths => format!("{all} 次阵亡里有 {some} 次"),
        Metric::TakingPart => format!("{all} 回合里有 {some} 回合"),
        Metric::KillsPerRound => format!("{all} 回合共 {some} 杀"),
        Metric::HeadshotRate => format!("{all} 次击杀里有 {some} 次爆头"),
        Metric::Damage | Metric::UtilityDamage => format!("{all} 回合共 {some}"),
        Metric::FlashSuccess => format!("{all} 颗里有 {some} 颗"),
        Metric::FlashedPerFlash => format!("{all} 颗闪到 {some} 人次"),
        Metric::HeDamage | Metric::FireDamage => format!("{all} 颗共 {some}"),
    }
}

fn history_dir() -> PathBuf {
    demosight_platform::app_data_dir().join("history")
}

/// The facts of a demo that the scan of the folders found out already.
fn facts_of(entry: &DemoLibraryEntry) -> FileFacts {
    FileFacts {
        path: entry.path.display().to_string(),
        size: entry.size_bytes,
        modified_unix_secs: entry
            .modified_unix_secs
            .and_then(|seconds| i64::try_from(seconds).ok()),
    }
}

/// Read demos one after the other. The records are written as they come, so stopping keeps what
/// is done.
fn read_all(paths: Vec<PathBuf>, stop: &AtomicBool, news: &Sender<News>) {
    let mut store = HistoryStore::open(history_dir()).map_err(|error| error.to_string());
    for path in paths {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let outcome = match &mut store {
            Ok(store) => read_one(store, &path),
            Err(why) => Err(why.clone()),
        };
        let told = match outcome {
            Ok(()) => News::Read,
            Err(why) => {
                tracing::warn!("a demo was not added to the history: {why}");
                News::PassedOver(path, why)
            }
        };
        if news.send(told).is_err() {
            return;
        }
    }
}

fn read_one(store: &mut HistoryStore, path: &Path) -> Result<(), String> {
    let words = |error: std::io::Error| error.to_string();
    let file = DemoFile::look_at(path).map_err(words)?;
    if store.recognise(&file).map_err(words)? {
        return Ok(());
    }
    let record = read_demo(path).map_err(|error| error.to_string())?;
    match store.add(record).map_err(words)? {
        Added::SameMatch { .. } => Err("和另一个 demo 是同一场".into()),
        Added::New | Added::Updated | Added::Replaced { .. } => Ok(()),
    }
}

impl HistoryUi {
    /// How far the reading of demos is.
    pub fn progress(&self) -> Option<Progress> {
        self.reading.as_ref().map(|reading| Progress {
            done: reading.done,
            total: reading.total,
            stopping: reading.stop.load(Ordering::Relaxed),
        })
    }

    /// Stop after the demo that is being read right now.
    pub fn stop_reading(&self) {
        if let Some(reading) = &self.reading {
            reading.stop.store(true, Ordering::Relaxed);
        }
    }

    pub fn passed_over(&self) -> &[(PathBuf, String)] {
        &self.passed_over
    }

    /// Count other matches or sides. Nobody chooses a player by that: the matches read next may
    /// have a likelier one than the report on the page.
    pub fn choose(&mut self, choice: Choice) {
        let player = self.choice.player;
        self.choice = Choice { player, ..choice };
        self.report = None;
    }

    pub fn choose_player(&mut self, player: u64) {
        let shown = self.report.as_ref().and_then(|report| report.choice.player);
        if shown != Some(player) {
            self.choice.place = None;
        }
        self.choice.player = Some(player);
        self.report = None;
    }

    fn reopen(&mut self) {
        match HistoryStore::open(history_dir()) {
            Ok(store) => {
                self.store = Some(store);
                self.problem = None;
            }
            Err(error) => self.problem = Some(format!("对局记录打不开：{error}")),
        }
        self.report = None;
    }

    fn follow_reading(&mut self) {
        let Some(reading) = &mut self.reading else {
            return;
        };
        let mut news = false;
        let ended = loop {
            match reading.news.try_recv() {
                Ok(News::Read) => reading.done += 1,
                Ok(News::PassedOver(path, why)) => {
                    reading.done += 1;
                    self.passed_over.push((path, why));
                }
                Err(TryRecvError::Empty) => break false,
                Err(TryRecvError::Disconnected) => break true,
            }
            news = true;
        };
        if ended {
            self.reading = None;
        }
        if news || ended {
            self.reopen();
        }
    }
}

impl DemoSightApp {
    pub fn open_history(&mut self) {
        self.review.history.open = true;
        // Someone else may have been selected since.
        self.review.history.report = None;
        if self.review.history.store.is_none() {
            self.review.history.reopen();
        }
    }

    /// Demos of the list that the history does not have yet.
    pub fn unread_demos(&self) -> Vec<PathBuf> {
        let history = &self.review.history;
        let Some(store) = &history.store else {
            return Vec::new();
        };
        let passed: BTreeSet<&Path> = history
            .passed_over
            .iter()
            .map(|(path, _)| path.as_path())
            .collect();
        self.library_entries
            .iter()
            .filter(|entry| entry.diagnostic.is_none() && !passed.contains(&*entry.path))
            .filter(|entry| !store.knows(&facts_of(entry)))
            .map(|entry| entry.path.clone())
            .collect()
    }

    pub fn read_into_history(&mut self, paths: Vec<PathBuf>) {
        if self.review.history.reading.is_some() || paths.is_empty() {
            return;
        }
        let (sender, news) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (total, stopped) = (paths.len(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("history".into())
            .stack_size(READER_STACK)
            .spawn(move || read_all(paths, &stopped, &sender));
        match thread {
            Ok(_) => {
                self.review.history.reading = Some(Reading {
                    news,
                    stop,
                    done: 0,
                    total,
                });
            }
            Err(error) => self.review.say(format!("没能开始读：{error}")),
        }
    }

    /// The numbers for the page. They are only counted again when something changed.
    pub fn history_report(&mut self) -> Option<Arc<Report>> {
        self.review.history.follow_reading();
        if self.review.history.report.is_none() {
            let likely = self
                .selected_player
                .as_ref()
                .and_then(|player| player.steam_id);
            let history = &mut self.review.history;
            let store = history.store.as_ref()?;
            let report = Report::new(&store.history(), &history.choice, likely)?;
            history.report = Some(Arc::new(report));
        }
        self.review.history.report.clone()
    }

    /// Open the match of a death and replay it.
    pub fn show_death_of(&mut self, death: &DeathLine, victim: u64) {
        if !death.path.exists() {
            self.review
                .say("这场的 demo 已经不在原来的文件夹里，打不开");
            return;
        }
        let open = self
            .demo
            .as_ref()
            .is_some_and(|demo| demo.doc.path() == death.path && self.review.game.is_some());
        if !open {
            self.open_match(death.path.clone());
        }
        self.review.history.wanted = Some(Wanted {
            path: death.path.clone(),
            tick: death.tick,
            victim,
        });
        if open {
            self.review.library = false;
            self.show_wanted_death();
        }
    }

    /// Go to the death that the match was opened for, if it was opened for one.
    pub fn show_wanted_death(&mut self) {
        let Some(wanted) = self.review.history.wanted.take() else {
            return;
        };
        let here = self
            .demo
            .as_ref()
            .is_some_and(|demo| demo.doc.path() == wanted.path);
        let Some(game) = self.game().filter(|_| here) else {
            return;
        };
        let found = game.rounds.iter().enumerate().find_map(|(round, played)| {
            let kill = played.kills.iter().position(|kill| {
                kill.tick == wanted.tick
                    && game.players[kill.victim].id.steam_id == Some(wanted.victim)
            })?;
            Some(KillRef { round, kill })
        });
        if let Some(at) = found {
            self.start_replay(at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use demosight_history::MatchRecord;
    use demosight_history::RECORD_VERSION;
    use demosight_history::record::TeamRecord;
    use demosight_history::record::{DeathRecord, Played, PlayerRecord, RoundLine, RoundRecord};

    const FIRST: u64 = 11;
    const SECOND: u64 = 22;

    /// One round in which the second player kills the first.
    fn game(map: &str, day: i64) -> MatchRecord {
        let player = |steam_id, name: &str, team| PlayerRecord {
            steam_id: Some(steam_id),
            name: name.into(),
            team,
        };
        let team = |name: &str, score| TeamRecord {
            name: name.into(),
            score,
        };
        MatchRecord {
            version: RECORD_VERSION,
            key: format!("{day:064x}"),
            match_id: None,
            fingerprint: day.to_string(),
            file: FileFacts {
                path: format!("{day}.dem"),
                ..FileFacts::default()
            },
            played: Played {
                unix_secs: day * 86_400,
                confirmed: false,
            },
            build: None,
            map: map.into(),
            tick_rate: 64.0,
            teams: [team("甲", 4), team("乙", 13)],
            players: vec![player(FIRST, "测试一", 0), player(SECOND, "测试二", 1)],
            rounds: vec![RoundRecord {
                number: 3,
                sides: [Side::T, Side::Ct],
                winner: Some(1),
                lines: vec![Some(RoundLine::default()); 2],
                clutches: Vec::new(),
            }],
            deaths: vec![DeathRecord {
                round: 0,
                tick: 640,
                seconds: 10.0,
                victim: 0,
                attacker: Some(1),
                assister: None,
                by_opponent: true,
                weapon: "AK-47".into(),
                headshot: false,
                opening: true,
                trade: false,
                traded: false,
                victim_blind: false,
                at: None,
                place: Some("BombsiteA".into()),
                attacker_place: Some("Middle".into()),
            }],
            throws: Vec::new(),
        }
    }

    #[test]
    fn a_report_is_about_the_likely_player_until_one_is_chosen() {
        let games = [game("de_mirage", 1), game("de_nuke", 2)];
        let history = History::new(&games);
        let choice = Choice::default();
        let report = |choice: &Choice, likely| Report::new(&history, choice, likely).unwrap();
        assert_eq!(report(&choice, Some(SECOND)).name, "测试二");
        assert_eq!(report(&choice, Some(99)).choice.player, Some(FIRST));
        let chosen = Choice {
            player: Some(FIRST),
            map: Some("de_unknown".into()),
            ..choice
        };
        let report = report(&chosen, Some(SECOND));
        assert_eq!(report.name, "测试一");
        // Someone who was never on a map is shown on all of them.
        assert_eq!((report.choice.map, report.matches), (None, 2));
        assert!(Report::new(&History::new(&[]), &chosen, None).is_none());
    }

    #[test]
    fn choosing_a_map_does_not_choose_the_player_who_happens_to_be_shown() {
        let first = [game("de_mirage", 1)];
        let shown = |choice: &Choice, likely| {
            let report = Report::new(&History::new(&first), choice, likely).unwrap();
            Some(Arc::new(report))
        };
        let mut page = HistoryUi {
            report: shown(&Choice::default(), None),
            ..HistoryUi::default()
        };
        let on_page = page.report.as_ref().unwrap().choice.clone();
        assert_eq!(on_page.player, Some(FIRST));
        page.choose(Choice {
            map: Some("de_mirage".into()),
            ..on_page
        });
        assert_eq!(page.choice.player, None);
        assert_eq!(page.choice.map.as_deref(), Some("de_mirage"));
        page.report = shown(&page.choice, Some(SECOND));
        assert_eq!(page.report.as_ref().unwrap().name, "测试二");

        // Choosing them when they are already on the page is a choice too.
        page.choose_player(SECOND);
        assert_eq!(page.choice.player, Some(SECOND));
        assert_eq!(page.choice.map.as_deref(), Some("de_mirage"));
    }

    #[test]
    fn the_deaths_of_a_place_say_where_they_are_found() {
        let games = [
            game("de_mirage", 1),
            game("de_nuke", 2),
            game("de_mirage", 3),
        ];
        let choice = Choice {
            player: Some(FIRST),
            place: Some(Place {
                map: "de_mirage".into(),
                name: Some("BombsiteA".into()),
            }),
            ..Choice::default()
        };
        let report = Report::new(&History::new(&games), &choice, None).unwrap();
        let paths: Vec<_> = report
            .chosen_deaths
            .iter()
            .map(|death| &death.path)
            .collect();
        assert_eq!(paths, [Path::new("3.dem"), Path::new("1.dem")]);
        let death = &report.chosen_deaths[0];
        assert_eq!(death.title, "Mirage 4 : 13，第 3 回合");
        assert_eq!(death.about, "测试二 从中路用 AK-47 击杀，首死，没人补枪");
        assert_eq!(place_words(&report.deaths[0].place, false), "A 点");
        assert_eq!(place_words(&report.deaths[0].place, true), "Mirage A 点");
    }

    #[test]
    fn numbers_say_what_they_were_counted_from() {
        let ratio = Ratio::new(3u32, 8u32);
        let metric = Metric::OpeningSuccess;
        assert_eq!(number(metric, ratio).as_deref(), Some("38%"));
        assert_eq!(basis(metric, ratio), "8 次对决赢了 3 次");
        assert_eq!(number(Metric::Damage, ratio).as_deref(), Some("0.4"));
        assert_eq!(number(metric, Ratio::default()), None);
        assert_eq!(beside("从", "B 点"), "从 B 点");
        assert_eq!(beside("从", "中路"), "从中路");
    }
}
