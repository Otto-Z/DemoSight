//! Statistics over several matches.
//!
//! A demo takes seconds to read and hundreds of megabytes to keep, so what the statistics need is
//! taken out of it once and kept in a small file of its own:
//!
//! 1. [`read_demo`] or [`record_match`] turns one match into a [`MatchRecord`].
//! 2. [`HistoryStore`] keeps the records in a folder, one file per match, and knows when two demos
//!    are the same match.
//! 3. [`History`] answers questions about any player over any choice of matches.
//!
//! A record holds what happened, not finished numbers, so new statistics need no new reading.
//! What counts as an opening kill, a trade or a useful flash is decided by `demosight-review`, the same
//! code the screens for one match use.

pub mod extract;
pub mod record;
pub mod stats;
pub mod store;

pub use extract::{DemoFile, ReadError, read_demo, record_match};
pub use record::{MatchRecord, RECORD_VERSION, Side};
pub use stats::{Filter, History, Metric};
pub use store::{Added, HistoryStore};
