//! The folder the records are kept in: one JSON file per match, named after the demo.
//!
//! Deleting a file takes that match out of the statistics and nothing else. The demos themselves
//! are never touched.

use crate::extract::DemoFile;
use crate::record::{FileFacts, MatchRecord, Played, RECORD_VERSION};
use crate::stats::History;
use serde::Deserialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// What became of a match that was added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Added {
    New,
    /// The demo was known; its record was made again.
    Updated,
    /// Another demo of the same match is there already and has at least as many rounds.
    SameMatch {
        key: String,
    },
    /// This demo has more of the match than the one that was there, and took its place.
    Replaced {
        key: String,
    },
}

/// A record made by another version of the program. Its demo has to be read again to be counted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outdated {
    pub key: String,
    pub file: FileFacts,
    pub played: Played,
    /// Made by a newer version, so this one must not write over it.
    pub newer: bool,
}

/// A file in the folder that cannot be used. It is left where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug)]
pub struct HistoryStore {
    dir: PathBuf,
    matches: Vec<MatchRecord>,
    outdated: Vec<Outdated>,
    unreadable: Vec<Unreadable>,
}

/// The part of a record every version has.
#[derive(Deserialize)]
struct Head {
    version: u32,
    key: String,
    file: FileFacts,
    played: Played,
}

enum Read {
    Current(Box<MatchRecord>),
    Outdated(Outdated),
}

impl HistoryStore {
    /// Open the folder. One that does not exist yet is an empty history.
    pub fn open(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let mut store = Self {
            dir: dir.into(),
            matches: Vec::new(),
            outdated: Vec::new(),
            unreadable: Vec::new(),
        };
        let entries = match fs::read_dir(&store.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(store),
            Err(error) => return Err(error),
        };
        let mut paths = entries
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<io::Result<Vec<_>>>()?;
        paths.retain(|path| path.extension().is_some_and(|ending| ending == "json"));
        paths.sort();
        for path in paths {
            match read_record(&path) {
                Ok(Read::Current(record)) => store.matches.push(*record),
                Ok(Read::Outdated(outdated)) => store.outdated.push(outdated),
                Err(reason) => store.unreadable.push(Unreadable { path, reason }),
            }
        }
        Ok(store)
    }

    pub fn matches(&self) -> &[MatchRecord] {
        &self.matches
    }

    pub fn history(&self) -> History<'_> {
        History::new(&self.matches)
    }

    pub fn outdated(&self) -> &[Outdated] {
        &self.outdated
    }

    pub fn unreadable(&self) -> &[Unreadable] {
        &self.unreadable
    }

    /// Whether this file was read before and has not changed since. Looks at the name, size and
    /// time only, so a folder full of demos can be gone through quickly.
    pub fn knows(&self, file: &FileFacts) -> bool {
        self.matches.iter().any(|record| record.file == *file)
    }

    /// Whether this demo is in the history, going by its content. One that was moved or renamed is
    /// remembered under its new path, so there is no need to read it again.
    pub fn recognise(&mut self, demo: &DemoFile) -> io::Result<bool> {
        let Some(index) = self.matches.iter().position(|old| old.key == demo.key) else {
            return Ok(false);
        };
        if self.matches[index].file != demo.facts {
            let mut moved = self.matches[index].clone();
            moved.file = demo.facts.clone();
            self.write(&moved)?;
            self.matches[index] = moved;
        }
        Ok(true)
    }

    pub fn add(&mut self, mut record: MatchRecord) -> io::Result<Added> {
        if !is_key(&record.key) || !record.is_sound() {
            return Err(invalid("the record does not hold together"));
        }
        if self.outdated.iter().any(|o| o.newer && o.key == record.key) {
            return Err(invalid("a newer version of the program made this record"));
        }
        let known = self.matches.iter().position(|old| old.key == record.key);
        let twin = self
            .matches
            .iter()
            .position(|old| old.key != record.key && same_match(old, &record));
        let earlier = self.outdated.iter().find(|old| old.key == record.key);
        if let Some(twin) = twin {
            let old = &self.matches[twin];
            if old.rounds.len() >= record.rounds.len() {
                return Ok(Added::SameMatch {
                    key: old.key.clone(),
                });
            }
        }
        // A date the user set stays, whichever demo it was set on.
        let dates = [
            known.map(|index| self.matches[index].played),
            earlier.map(|old| old.played),
            twin.map(|index| self.matches[index].played),
        ];
        if let Some(date) = dates.into_iter().flatten().find(|played| played.confirmed)
            && !record.played.confirmed
        {
            record.played = date;
        }
        self.write(&record)?;
        let key = record.key.clone();
        self.outdated.retain(|old| old.key != key);
        if let Some(index) = known {
            self.matches[index] = record;
            return Ok(Added::Updated);
        }
        self.matches.push(record);
        let Some(twin) = twin else {
            return Ok(Added::New);
        };
        let key = self.matches[twin].key.clone();
        self.remove(&key)?;
        Ok(Added::Replaced { key })
    }

    /// Say when a match was played. False when there is no such match.
    pub fn set_played(&mut self, key: &str, unix_secs: i64) -> io::Result<bool> {
        let Some(index) = self.matches.iter().position(|record| record.key == key) else {
            return Ok(false);
        };
        let mut changed = self.matches[index].clone();
        changed.played = Played {
            unix_secs,
            confirmed: true,
        };
        self.write(&changed)?;
        self.matches[index] = changed;
        Ok(true)
    }

    /// Take a match out of the statistics. The demo stays where it is.
    pub fn remove(&mut self, key: &str) -> io::Result<bool> {
        let there = self.matches.iter().any(|record| record.key == key)
            || self.outdated.iter().any(|old| old.key == key);
        if !there {
            return Ok(false);
        }
        match fs::remove_file(self.path_of(key)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        self.matches.retain(|record| record.key != key);
        self.outdated.retain(|old| old.key != key);
        Ok(true)
    }

    fn path_of(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.json"))
    }

    /// Write next to the old file and swap, so a crash never leaves half a record.
    fn write(&self, record: &MatchRecord) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let path = self.path_of(&record.key);
        let half_done = path.with_extension("tmp");
        fs::write(&half_done, serde_json::to_vec(record)?)?;
        fs::rename(&half_done, &path)
    }
}

fn read_record(path: &Path) -> Result<Read, String> {
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    let head: Head = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if !is_key(&head.key)
        || path
            .file_stem()
            .is_none_or(|stem| stem != head.key.as_str())
    {
        return Err("the file is not named after its demo".to_string());
    }
    if head.version != RECORD_VERSION {
        return Ok(Read::Outdated(Outdated {
            key: head.key,
            file: head.file,
            played: head.played,
            newer: head.version > RECORD_VERSION,
        }));
    }
    let record: MatchRecord = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if !record.is_sound() {
        return Err("the record does not hold together".to_string());
    }
    Ok(Read::Current(Box::new(record)))
}

/// Keys become file names, so nothing but a hash is taken for one.
fn is_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn same_match(a: &MatchRecord, b: &MatchRecord) -> bool {
    a.fingerprint == b.fingerprint || (a.match_id.is_some() && a.match_id == b.match_id)
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
