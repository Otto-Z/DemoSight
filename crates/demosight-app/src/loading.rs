//! Session identity, cancellation tokens and the pure loading-state reducer.
//!
//! Every open/retry gets a monotonically increasing `SessionId`. Background work only
//! communicates through messages carrying that identity; the reducer accepts results
//! exclusively for the current live session, so late or cancelled results are discarded.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Monotonically increasing identifier for one open-demo attempt (including retries).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(pub u64);

/// Cancellation flag shared with a background worker. `CancellationToken::cancel` is
/// idempotent and safe to call from any thread.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// Request handed to the parse worker.
#[derive(Debug, Clone)]
pub struct LoadRequest {
    pub session_id: SessionId,
    pub demo_path: PathBuf,
}

/// Stable map identity: display name plus source package/resource identity and a
/// content hash so two maps sharing a display name cannot reuse each other's cache.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MapIdentity {
    pub map_name: String,
    pub resource_id: String,
    pub content_hash: u64,
}

impl MapIdentity {
    pub fn new(
        map_name: impl Into<String>,
        resource_id: impl Into<String>,
        content_hash: u64,
    ) -> Self {
        Self {
            map_name: map_name.into(),
            resource_id: resource_id.into(),
            content_hash,
        }
    }

    pub fn for_demo(map_name: &str, demo_bytes: u64, demo_path: &std::path::Path) -> Self {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for byte in map_name
            .as_bytes()
            .iter()
            .chain(demo_path.to_string_lossy().as_bytes())
        {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= demo_bytes.rotate_left(17);
        Self {
            map_name: map_name.to_string(),
            resource_id: format!("maps/{map_name}.vpk"),
            content_hash: hash,
        }
    }
}

pub const MAX_SESSION_CACHE_ENTRIES: usize = 8;

/// State machine: Idle -> Parsing -> LoadingMap -> Ready | Failed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LoadState {
    #[default]
    Idle,
    Parsing {
        session_id: SessionId,
    },
    LoadingMap {
        session_id: SessionId,
        map_identity: MapIdentity,
    },
    Ready {
        session_id: SessionId,
        map_identity: MapIdentity,
    },
    Failed {
        session_id: SessionId,
        error: crate::errors::LoadError,
        retryable: bool,
    },
}

impl LoadState {
    pub fn session_id(&self) -> Option<SessionId> {
        match self {
            Self::Idle => None,
            Self::Parsing { session_id }
            | Self::LoadingMap { session_id, .. }
            | Self::Ready { session_id, .. }
            | Self::Failed { session_id, .. } => Some(*session_id),
        }
    }

    pub fn active_map(&self) -> Option<&MapIdentity> {
        match self {
            Self::LoadingMap { map_identity, .. } | Self::Ready { map_identity, .. } => {
                Some(map_identity)
            }
            _ => None,
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Parsing { .. } | Self::LoadingMap { .. })
    }

    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }

    pub fn is_failed(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }

    pub fn label_zh(&self) -> &'static str {
        match self {
            Self::Idle => "空闲",
            Self::Parsing { .. } => "解析中",
            Self::LoadingMap { .. } => "地图加载中",
            Self::Ready { .. } => "就绪",
            Self::Failed { .. } => "失败",
        }
    }

    /// Pure reducer: only events carrying the current live session id are accepted.
    pub fn apply(&mut self, event: LoadEvent) -> Reduction {
        if !Self::accepts(self, &event) {
            return Reduction::IgnoredStale;
        }
        match event {
            LoadEvent::StartDemo { session_id } => {
                *self = Self::Parsing { session_id };
            }
            LoadEvent::DemoParsed {
                session_id,
                map_identity,
            } => {
                *self = Self::LoadingMap {
                    session_id,
                    map_identity,
                };
            }
            LoadEvent::MapLoaded {
                session_id,
                map_identity,
            } => {
                *self = Self::Ready {
                    session_id,
                    map_identity,
                };
            }
            LoadEvent::DemoFailed {
                session_id,
                error,
                retryable,
            }
            | LoadEvent::MapFailed {
                session_id,
                error,
                retryable,
            } => {
                *self = Self::Failed {
                    session_id,
                    error,
                    retryable,
                };
            }
            LoadEvent::RetryRequested { .. } | LoadEvent::Reset => {}
        }
        Reduction::Applied
    }

    fn accepts(state: &LoadState, event: &LoadEvent) -> bool {
        match (state, event) {
            (_, LoadEvent::StartDemo { .. }) => true,
            (_, LoadEvent::Reset) => true,
            (
                LoadState::Parsing { session_id },
                LoadEvent::DemoParsed {
                    session_id: event_id,
                    ..
                }
                | LoadEvent::DemoFailed {
                    session_id: event_id,
                    ..
                },
            ) => event_id == session_id,
            (
                LoadState::LoadingMap { session_id, .. },
                LoadEvent::MapLoaded {
                    session_id: event_id,
                    ..
                }
                | LoadEvent::MapFailed {
                    session_id: event_id,
                    ..
                },
            ) => event_id == session_id,
            (
                LoadState::Failed { session_id, .. },
                LoadEvent::RetryRequested {
                    session_id: event_id,
                },
            ) => event_id == session_id,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadEvent {
    StartDemo {
        session_id: SessionId,
    },
    DemoParsed {
        session_id: SessionId,
        map_identity: MapIdentity,
    },
    MapLoaded {
        session_id: SessionId,
        map_identity: MapIdentity,
    },
    DemoFailed {
        session_id: SessionId,
        error: crate::errors::LoadError,
        retryable: bool,
    },
    MapFailed {
        session_id: SessionId,
        error: crate::errors::LoadError,
        retryable: bool,
    },
    RetryRequested {
        session_id: SessionId,
    },
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reduction {
    Applied,
    IgnoredStale,
}

/// Central generator for `SessionId`; ids start at 1 and increase monotonically.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionCounter {
    next: u64,
}

impl SessionCounter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn next_id(&mut self) -> SessionId {
        self.next = self.next.saturating_add(1);
        SessionId(self.next)
    }

    pub fn peek(&self) -> SessionId {
        SessionId(self.next)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MapCacheKey {
    pub session_id: SessionId,
    pub map_identity: MapIdentity,
}

impl MapCacheKey {
    pub fn new(session_id: SessionId, map_identity: MapIdentity) -> Self {
        Self {
            session_id,
            map_identity,
        }
    }
}

/// Tracks in-flight map loads by `(session_id, map_identity)`. There is deliberately no
/// single global "map loading" flag that could suppress a newer request (P1-1).
#[derive(Default, Debug)]
pub struct InFlightMapLoads {
    entries: std::collections::HashSet<MapCacheKey>,
}

impl InFlightMapLoads {
    pub fn begin(&mut self, key: MapCacheKey) -> bool {
        self.entries.insert(key)
    }

    pub fn finish(&mut self, key: &MapCacheKey) -> bool {
        self.entries.remove(key)
    }

    pub fn contains(&self, key: &MapCacheKey) -> bool {
        self.entries.contains(key)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Drop all in-flight keys belonging to sessions older than `current`.
    pub fn retain_current_session(&mut self, current: SessionId) -> usize {
        let before = self.entries.len();
        self.entries.retain(|key| key.session_id >= current);
        before - self.entries.len()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::LoadError;
    use crate::state::LoadingCoordinator;

    fn id(n: u64) -> MapIdentity {
        MapIdentity::new("de_dust2", format!("maps/{n}.vpk"), n)
    }

    #[test]
    fn state_machine_accepts_only_forward_transitions_for_current_session() {
        let mut counter = SessionCounter::new();
        let s1 = counter.next_id();
        let s2 = counter.next_id();
        assert_eq!(s1, SessionId(1));
        assert_eq!(s2, SessionId(2));
        let mut state = LoadState::Idle;
        assert_eq!(
            state.apply(LoadEvent::StartDemo { session_id: s1 }),
            Reduction::Applied
        );
        assert_eq!(
            state.apply(LoadEvent::DemoParsed {
                session_id: s1,
                map_identity: id(1)
            }),
            Reduction::Applied
        );
        assert_eq!(
            state.apply(LoadEvent::MapLoaded {
                session_id: s1,
                map_identity: id(1)
            }),
            Reduction::Applied
        );
        assert!(matches!(
            state,
            LoadState::Ready { session_id, .. } if session_id == s1
        ));
    }

    #[test]
    fn stale_results_from_old_sessions_are_discarded() {
        let mut state = LoadState::Idle;
        let s1 = SessionId(1);
        let s2 = SessionId(2);
        state.apply(LoadEvent::StartDemo { session_id: s1 });
        state.apply(LoadEvent::StartDemo { session_id: s2 });
        let stale = state.apply(LoadEvent::DemoParsed {
            session_id: s1,
            map_identity: id(1),
        });
        assert_eq!(stale, Reduction::IgnoredStale);
        assert!(matches!(state, LoadState::Parsing { session_id } if session_id == s2));
        let stale_late = state.apply(LoadEvent::MapLoaded {
            session_id: s1,
            map_identity: id(1),
        });
        assert_eq!(stale_late, Reduction::IgnoredStale);
        let current = state.apply(LoadEvent::DemoParsed {
            session_id: s2,
            map_identity: id(2),
        });
        assert_eq!(current, Reduction::Applied);
        assert!(matches!(
            state,
            LoadState::LoadingMap { session_id, .. } if session_id == s2
        ));
    }

    #[test]
    fn map_failure_records_retryable_error_and_new_retry_session_succeeds() {
        let mut state = LoadState::Idle;
        let s1 = SessionId(1);
        state.apply(LoadEvent::StartDemo { session_id: s1 });
        state.apply(LoadEvent::DemoParsed {
            session_id: s1,
            map_identity: id(1),
        });
        state.apply(LoadEvent::MapFailed {
            session_id: s1,
            error: LoadError::map_resources_missing("de_dust2"),
            retryable: true,
        });
        assert!(matches!(
            state,
            LoadState::Failed {
                retryable: true,
                ..
            }
        ));
        let s2 = SessionId(2);
        state.apply(LoadEvent::StartDemo { session_id: s2 });
        assert!(matches!(state, LoadState::Parsing { session_id } if session_id == s2));
        state.apply(LoadEvent::DemoParsed {
            session_id: s2,
            map_identity: id(2),
        });
        state.apply(LoadEvent::MapLoaded {
            session_id: s2,
            map_identity: id(2),
        });
        assert!(state.is_ready());
    }

    #[test]
    fn cancellation_token_is_idempotent_and_observable() {
        let token = CancellationToken::new();
        assert!(!token.is_cancelled());
        token.cancel();
        token.cancel();
        assert!(token.is_cancelled());
    }

    #[test]
    fn p1_1_old_map_in_flight_does_not_block_new_map_request() {
        let mut in_flight = InFlightMapLoads::default();
        let old = MapCacheKey::new(SessionId(1), id(1));
        let new = MapCacheKey::new(SessionId(2), id(2));
        assert!(in_flight.begin(old.clone()));
        assert!(in_flight.contains(&old));
        // Opening a new demo/map while the old load is still active must begin a new load.
        assert!(in_flight.begin(new.clone()));
        assert_eq!(in_flight.len(), 2);
        assert_eq!(in_flight.retain_current_session(SessionId(2)), 1);
        assert!(!in_flight.contains(&old));
        assert!(in_flight.contains(&new));
        assert!(in_flight.finish(&new));
        assert!(in_flight.is_empty());
    }

    #[test]
    fn twenty_consecutive_opens_and_mid_load_switches_never_cross_maps() {
        // A5-1: 20 distinct demo/map identities with mid-load switches. Every open gets a
        // fresh session; old results must be dropped and the final map identity must be unique.
        let maps = [
            "de_dust2",
            "de_mirage",
            "de_anubis",
            "de_inferno",
            "de_ancient",
            "de_nuke",
            "de_overpass",
            "de_vertigo",
            "de_train",
            "de_cache",
            "de_cobblestone",
            "de_tuscan",
            "de_season",
            "de_office",
            "de_italy",
            "de_assault",
            "de_aztec",
            "de_shorttrain",
            "de_lake",
            "de_bank",
        ];
        let mut coordinator = LoadingCoordinator::new();
        let mut old_sessions = Vec::new();
        for (index, map) in maps.iter().enumerate() {
            let (request, token) = coordinator.begin_demo(PathBuf::from(format!("{map}.dem")));
            assert_eq!(
                coordinator.demo_parsed(
                    request.session_id,
                    MapIdentity::new(*map, format!("maps/{map}.vpk"), index as u64 + 1),
                ),
                Reduction::Applied
            );
            if index % 2 == 0 {
                // Leave every second session in LoadingMap; the next iteration must still
                // begin a brand-new session and cancel this token (P1-1).
                old_sessions.push(request.session_id);
                assert!(!token.is_cancelled());
            } else {
                assert!(!token.is_cancelled());
                assert_eq!(
                    coordinator.map_loaded(
                        request.session_id,
                        MapIdentity::new(*map, format!("maps/{map}.vpk"), index as u64 + 1),
                    ),
                    Reduction::Applied
                );
            }
        }
        let final_session = coordinator.current_session().expect("final session");
        // The 20th (odd) open completed, so the final session must be ready on de_bank.
        assert!(coordinator.state().is_ready());
        assert_eq!(
            coordinator
                .state()
                .active_map()
                .expect("active map")
                .map_name,
            "de_bank"
        );
        for old in &old_sessions {
            if *old == final_session {
                continue;
            }
            assert_eq!(coordinator.map_loaded(*old, id(1)), Reduction::IgnoredStale);
        }
        // A late result for an older session cannot overwrite the final ready map.
        assert!(coordinator.state().is_ready());
        assert_eq!(
            coordinator
                .state()
                .active_map()
                .expect("active map")
                .map_name,
            "de_bank"
        );
    }

    #[test]
    fn map_cache_key_distinguishes_session_even_for_same_map() {
        let k1 = MapCacheKey::new(SessionId(1), id(1));
        let k2 = MapCacheKey::new(SessionId(2), id(1));
        assert_ne!(k1, k2);
    }
}
