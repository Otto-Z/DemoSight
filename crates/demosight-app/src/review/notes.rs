//! Notes on a match: adding them, and handing them to a teammate who has the same demo.

use super::data::ReviewMatch;
use super::names::map_label;
use crate::app::DemoSightApp;
use crate::notes::{Bookmark, NotesFile, now_unix_ms};
use demosight_domain::Tick;
use std::path::Path;

impl DemoSightApp {
    /// Put the whole match's notes on the clipboard as plain text, ready to paste to teammates.
    pub fn copy_all_notes(&mut self) {
        let Some(game) = self.game() else {
            self.review.say("还没有打开比赛，没有笔记可复制");
            return;
        };
        let map = self
            .demo
            .as_ref()
            .map(|demo| demo.map_name.clone())
            .unwrap_or_else(|| self.notes.map_name.clone());
        let text = notes_text(&game, &map, &self.notes);
        match demosight_platform::copy_text(&text) {
            Ok(()) => self
                .review
                .say(format!("已复制全部 {} 条笔记", self.notes.bookmarks.len())),
            Err(error) => self.review.say(format!("笔记没有复制：{error}")),
        }
    }

    /// Keep a note about `tick` with the player who was being watched.
    pub fn add_note(
        &mut self,
        tick: i32,
        words: &str,
        tags: &[String],
        player: Option<String>,
    ) -> Result<(), String> {
        let Some(hash) = self.notes_hash.clone() else {
            return Err("还在读取这份 demo，请稍等几秒再试".to_string());
        };
        let now = now_unix_ms();
        let id = format!("{now}-{}", self.notes.bookmarks.len() + 1);
        let seconds = demosight_domain::tick_to_seconds(
            Tick(tick),
            self.clock.first_tick(),
            self.clock.tick_rate(),
        );
        let index = self
            .notes
            .add_bookmark(id, tick, seconds, words, tags, now)
            .map_err(|error| error.to_string())?;
        self.notes.bookmarks[index].player = player;
        self.notes.demo_hash = hash;
        if let Some(demo) = &self.demo {
            self.notes.path_hint = demo.doc.path().to_string_lossy().to_string();
            self.notes.map_name = demo.map_name.clone();
        }
        self.save_notes();
        match &self.notes_diag {
            Some(problem) => Err(problem.clone()),
            None => Ok(()),
        }
    }

    /// Write the notes of this match to a file for a teammate.
    pub fn export_notes(&mut self, path: &Path) {
        let written = serde_json::to_vec_pretty(&for_a_teammate(&self.notes))
            .map_err(|error| error.to_string())
            .and_then(|bytes| std::fs::write(path, bytes).map_err(|error| error.to_string()));
        let words = match written {
            Ok(()) => format!(
                "已导出 {} 条笔记。队友打开同一场 demo 后可以导入",
                self.notes.bookmarks.len()
            ),
            Err(error) => format!("笔记没有导出：{error}"),
        };
        self.review.say(words);
    }

    /// Add the notes a teammate made about the same match.
    pub fn import_notes(&mut self, path: &Path) {
        let Some(hash) = self.notes_hash.clone() else {
            self.review.say("还在读取这份 demo，请稍等几秒再试");
            return;
        };
        let read = std::fs::read(path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                serde_json::from_slice::<NotesFile>(&bytes)
                    .map_err(|_| "这不是笔记文件".to_string())
            });
        let theirs = match read {
            Ok(notes) => notes,
            Err(error) => {
                self.review.say(format!("笔记没有导入：{error}"));
                return;
            }
        };
        if theirs.demo_hash != hash {
            self.review.say("这份笔记是另一场 demo 的，没有导入");
            return;
        }
        let added = merge(&mut self.notes.bookmarks, theirs.bookmarks);
        if added == 0 {
            self.review.say("这些笔记都已经有了");
            return;
        }
        self.notes.demo_hash = hash;
        self.save_notes();
        let words = match &self.notes_diag {
            Some(problem) => format!("笔记没有存下来：{problem}"),
            None => format!("已导入 {added} 条笔记"),
        };
        self.review.say(words);
    }
}

/// The whole match's notes as plain text. The first line is the map and the score; then one
/// line per note in the order of the match, each with its round, the time left on the round
/// clock the way the screen writes it, the player it was about and the words of the note.
/// Line breaks inside a note become spaces so that every note stays on one line.
pub fn notes_text(game: &ReviewMatch, map: &str, notes: &NotesFile) -> String {
    let score = game.rounds.last().map_or([0, 0], |round| round.score);
    let mut lines = vec![format!("{} {}:{}", map_label(map), score[0], score[1])];
    for note in notes.bookmarks_sorted_by_tick() {
        let round = game.rounds.get(game.round_at(note.tick));
        let when = match round {
            Some(round) => {
                let stamp = round.clock(note.tick, game.tick_rate).text;
                format!("第 {} 回合 {stamp}", round.number)
            }
            None => format!("第 ? 回合 {}", note.time_seconds.max(0.0)),
        };
        let who = note
            .player
            .as_ref()
            .and_then(|key| {
                game.players
                    .iter()
                    .find(|player| &player.id.display_key() == key)
            })
            .map(|player| player.name.clone())
            .unwrap_or_default();
        let words = note
            .text
            .replace("\r\n", " ")
            .replace(['\r', '\n'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let mut parts = vec![when];
        if !who.is_empty() {
            parts.push(who);
        }
        if !words.is_empty() {
            parts.push(words);
        }
        lines.push(parts.join("  "));
    }
    lines.join("\n")
}

/// The notes without where the demo is on this computer.
fn for_a_teammate(notes: &NotesFile) -> NotesFile {
    NotesFile {
        path_hint: String::new(),
        ..notes.clone()
    }
}

/// Add the notes that are not there yet. Returns how many that were.
fn merge(own: &mut Vec<Bookmark>, theirs: Vec<Bookmark>) -> usize {
    let before = own.len();
    for note in theirs {
        if own.iter().all(|have| have.id != note.id) {
            own.push(note);
        }
    }
    own.len() - before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes(ids: &[&str]) -> NotesFile {
        let mut out = NotesFile::new("a".repeat(64));
        out.path_hint = r"C:\Users\someone\demo.dem".to_string();
        for id in ids {
            out.add_bookmark(*id, 100, 1.0, "等闪再出去", &[], 1)
                .expect("a valid note");
        }
        out
    }

    #[test]
    fn a_note_is_only_added_once() {
        let mut own = notes(&["a", "b"]).bookmarks;
        assert_eq!(merge(&mut own, notes(&["b", "c"]).bookmarks), 1);
        let ids: Vec<&str> = own.iter().map(|note| note.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c"]);
    }

    #[test]
    fn exported_notes_do_not_say_where_the_demo_is() {
        let shared = for_a_teammate(&notes(&["a"]));
        assert!(shared.path_hint.is_empty());
        assert_eq!(shared.bookmarks.len(), 1);
        assert_eq!(shared.demo_hash, "a".repeat(64));
    }

    #[test]
    fn notes_of_older_versions_have_no_player() {
        let old = r#"{"id":"1","tick":5,"time_seconds":0.1,"text":"x",
            "created_at_unix_ms":1,"updated_at_unix_ms":1}"#;
        let note: Bookmark = serde_json::from_str(old).expect("still readable");
        assert_eq!(note.player, None);
    }

    fn game() -> ReviewMatch {
        use super::super::data::{LINEUP, ReviewPlayer, ReviewRound, TEAM_SIZE};
        use demosight_domain::{PlayerId, Team};
        let players = (0..LINEUP)
            .map(|index| ReviewPlayer {
                id: PlayerId::canonical(Some(1000 + index as u64), None),
                name: format!("选手{}", index + 1),
                team: index / TEAM_SIZE,
            })
            .collect();
        let round = |number: i32, live: i32, score: [u32; 2]| ReviewRound {
            number,
            opened: live - 960,
            start: live - 320,
            live,
            end: live + 7360,
            seconds: 115.0,
            off: live + 7360 + 400,
            sides: [Team::Terrorist, Team::CounterTerrorist],
            winner: Some(0),
            score,
            lineup: std::array::from_fn(Some),
            kills: Vec::new(),
            bombs: Vec::new(),
            clutches: Vec::new(),
            damage: vec![0; LINEUP],
            utility_damage: vec![0; LINEUP],
            equipment: [0, 0],
            pistol: false,
        };
        ReviewMatch {
            tick_rate: 64.0,
            team_names: ["甲队".into(), "乙队".into()],
            players,
            rounds: vec![
                round(1, 2000, [1, 0]),
                round(12, 2000 + 11 * 10_000, [7, 5]),
            ],
            throws: Vec::new(),
            blinds: Vec::new(),
        }
    }

    #[test]
    fn no_notes_gives_only_the_map_and_score() {
        let game = game();
        let empty = NotesFile::new("a".repeat(64));
        let text = notes_text(&game, "de_mirage", &empty);
        assert_eq!(text, "Mirage 7:5");
    }

    #[test]
    fn notes_come_out_in_time_order_one_line_each_with_round_clock_player_and_words() {
        let game = game();
        let mut notes = NotesFile::new("a".repeat(64));
        let first_player = game.players[2].id.display_key();
        let second_player = game.players[6].id.display_key();
        // Added out of order: the second round's note first, then the first round's.
        let mut later = Bookmark {
            id: "b".into(),
            tick: 2000 + 11 * 10_000 + 64 * 5,
            time_seconds: 0.0,
            text: "等闪再出去".into(),
            tags: Vec::new(),
            player: Some(second_player),
            created_at_unix_ms: 1,
            updated_at_unix_ms: 1,
        };
        let mut earlier = Bookmark {
            id: "a".into(),
            tick: 2000 + 64 * 3,
            time_seconds: 0.0,
            text: "先架中路".into(),
            tags: Vec::new(),
            player: Some(first_player),
            created_at_unix_ms: 2,
            updated_at_unix_ms: 2,
        };
        notes.bookmarks.push(later.clone());
        notes.bookmarks.push(earlier.clone());
        let text = notes_text(&game, "de_mirage", &notes);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "the heading and one line per note");
        assert_eq!(lines[0], "Mirage 7:5");
        // Round 1 starts live at tick 2000; 3 seconds later the clock shows 1:52 left.
        assert_eq!(lines[1], "第 1 回合 1:52  选手3  先架中路");
        // Round 12 starts live at tick 112000; 5 seconds later 1:50 left.
        assert_eq!(lines[2], "第 12 回合 1:50  选手7  等闪再出去");
        // Sorting is by tick, not by the order they were added or their ids.
        later.tick = 100;
        earlier.tick = 50_000;
        notes.bookmarks = vec![later, earlier];
        let again = notes_text(&game, "de_mirage", &notes);
        assert!(again.lines().nth(1).unwrap().contains("选手7"));
    }

    #[test]
    fn line_breaks_inside_a_note_become_spaces() {
        let game = game();
        let mut notes = NotesFile::new("a".repeat(64));
        notes
            .add_bookmark("a", 2000 + 64 * 3, 3.0, "第一行\n第二行\r\n第三行", &[], 1)
            .unwrap();
        notes.bookmarks[0].player = Some(game.players[0].id.display_key());
        let text = notes_text(&game, "de_mirage", &notes);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "the note stays on one line");
        assert_eq!(lines[1], "第 1 回合 1:52  选手1  第一行 第二行 第三行");
        assert!(!lines[1].contains('\n') && !lines[1].contains('\r'));
    }
}
