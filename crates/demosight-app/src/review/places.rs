//! Where on the map things happened, in words.

use super::data::ReviewMatch;
use super::names::place_label;
use demosight_demo::DemoDocument;
use demosight_demo::places::PlaceMap;
use demosight_domain::PlayerId;

/// The named parts of the map that players and throws of one match were in.
#[derive(Debug, Default)]
pub struct Places {
    map: PlaceMap,
    /// For every throw of the match: where it was thrown, and where it landed.
    throws: Vec<[Option<&'static str>; 2]>,
}

impl Places {
    /// Reads the demo once more, which takes a second or two. A demo without names gives none.
    pub fn read(doc: &DemoDocument, game: &ReviewMatch) -> Self {
        let map = PlaceMap::read(doc.parser()).unwrap_or_else(|error| {
            tracing::warn!(%error, "the names of places could not be read");
            PlaceMap::default()
        });
        let throws = game
            .throws
            .iter()
            .map(|throw| {
                let from = throw
                    .player
                    .and_then(|player| map.of_player(&game.players[player].id, throw.start));
                [from, map.near(throw.at)].map(|name| name.and_then(place_label))
            })
            .collect();
        Self { map, throws }
    }

    /// Where a player was, or where they fell.
    pub fn of(&self, player: &PlayerId, tick: i32) -> Option<&'static str> {
        self.map.of_player(player, tick).and_then(place_label)
    }

    pub fn throw_words(&self, index: usize) -> Option<String> {
        way_words(*self.throws.get(index)?)
    }
}

fn way_words(way: [Option<&str>; 2]) -> Option<String> {
    Some(match way {
        [Some(from), Some(to)] if from == to => format!("在{}", spaced(to)),
        [Some(from), Some(to)] => format!("从{}扔到{}", between(from), spaced(to)),
        [Some(from), None] => format!("从{}扔出", between(from)),
        [None, Some(to)] => format!("落在{}", spaced(to)),
        [None, None] => return None,
    })
}

/// Latin letters are set apart from the Chinese around them.
pub fn spaced(name: &str) -> String {
    match name.chars().next() {
        Some(first) if first.is_ascii() => format!(" {name}"),
        _ => name.to_string(),
    }
}

fn between(name: &str) -> String {
    let mut words = spaced(name);
    if name.ends_with(|last: char| last.is_ascii()) {
        words.push(' ');
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_throw_says_where_it_came_from_and_went_to() {
        let words = |from, to| way_words([from, to]);
        assert_eq!(
            words(Some("T 出生点"), Some("中路")).as_deref(),
            Some("从 T 出生点扔到中路")
        );
        assert_eq!(words(Some("中路"), Some("中路")).as_deref(), Some("在中路"));
        assert_eq!(words(None, Some("A 点")).as_deref(), Some("落在 A 点"));
        assert_eq!(words(Some("宫殿"), None).as_deref(), Some("从宫殿扔出"));
        assert_eq!(words(None, None), None);
    }
}
