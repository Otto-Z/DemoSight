//! Application-level session coordinator and bounded runtime map cache.
//!
//! The UI/worker boundary is deliberately message-based. Workers never mutate UI state;
//! they return results tagged with a `SessionId` and the coordinator drops stale results.

use crate::errors::LoadError;
use crate::loading::{
    CancellationToken, LoadEvent, LoadRequest, LoadState, MAX_SESSION_CACHE_ENTRIES, MapCacheKey,
    MapIdentity, Reduction, SessionCounter, SessionId,
};
use std::collections::VecDeque;
use std::path::PathBuf;

/// Small runtime cache of completed map payloads keyed by both session and map identity.
/// Session switches evict older entries immediately so large map data can drop back.
#[derive(Debug, Default)]
pub struct MapPayloadCache<T> {
    entries: VecDeque<(MapCacheKey, T)>,
    capacity: usize,
}

impl<T> MapPayloadCache<T> {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    pub fn insert(&mut self, key: MapCacheKey, value: T) {
        if let Some(position) = self.entries.iter().position(|(k, _)| k == &key) {
            self.entries.remove(position);
        }
        self.entries.push_back((key, value));
        while self.entries.len() > self.capacity {
            self.entries.pop_front();
        }
    }

    pub fn get(&self, key: &MapCacheKey) -> Option<&T> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn take(&mut self, key: &MapCacheKey) -> Option<T> {
        if let Some(position) = self.entries.iter().position(|(k, _)| k == key) {
            self.entries.remove(position).map(|(_, value)| value)
        } else {
            None
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Remove all entries from sessions other than `current`; return the evicted count.
    pub fn retain_current_session(&mut self, current: SessionId) -> usize {
        let before = self.entries.len();
        self.entries.retain(|(key, _)| key.session_id == current);
        before - self.entries.len()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

impl<T> From<VecDeque<(MapCacheKey, T)>> for MapPayloadCache<T> {
    fn from(value: VecDeque<(MapCacheKey, T)>) -> Self {
        Self {
            entries: value,
            capacity: MAX_SESSION_CACHE_ENTRIES,
        }
    }
}

/// Coordinates session generation, cancellation and pure state reduction for one app.
#[derive(Debug)]
pub struct LoadingCoordinator {
    state: LoadState,
    counter: SessionCounter,
    cancelled: Vec<CancellationToken>,
    last_request: Option<LoadRequest>,
    last_retry_path: Option<PathBuf>,
}

impl Default for LoadingCoordinator {
    fn default() -> Self {
        Self {
            state: LoadState::Idle,
            counter: SessionCounter::new(),
            cancelled: Vec::new(),
            last_request: None,
            last_retry_path: None,
        }
    }
}

impl LoadingCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn state(&self) -> &LoadState {
        &self.state
    }

    pub fn current_session(&self) -> Option<SessionId> {
        self.state.session_id()
    }

    /// Cancel every background task associated with a previous session.
    pub fn cancel_all(&mut self) {
        for token in self.cancelled.drain(..) {
            token.cancel();
        }
    }

    /// Begin a brand-new session, cancelling prior work. An in-progress load never causes
    /// the new request to be skipped (this is the P1-1 race fix).
    pub fn begin_demo(&mut self, demo_path: PathBuf) -> (LoadRequest, CancellationToken) {
        self.cancel_all();
        let session_id = self.counter.next_id();
        let request = LoadRequest {
            session_id,
            demo_path: demo_path.clone(),
        };
        let token = CancellationToken::new();
        self.cancelled.push(token.clone());
        self.last_retry_path = Some(demo_path);
        self.last_request = Some(request.clone());
        self.state.apply(LoadEvent::StartDemo { session_id });
        (request, token)
    }

    /// Retry creates a fresh session for the last requested path rather than reusing
    /// the failed session or its token.
    pub fn retry(&mut self) -> Option<(LoadRequest, CancellationToken)> {
        if let LoadState::Failed {
            session_id,
            retryable,
            ..
        } = &self.state
        {
            let current = *session_id;
            let retryable = *retryable;
            if !retryable {
                return None;
            }
            self.state.apply(LoadEvent::RetryRequested {
                session_id: current,
            });
        }
        let path = self.last_retry_path.clone()?;
        Some(self.begin_demo(path))
    }

    pub fn demo_parsed(&mut self, session_id: SessionId, map_identity: MapIdentity) -> Reduction {
        self.state.apply(LoadEvent::DemoParsed {
            session_id,
            map_identity,
        })
    }

    pub fn map_loaded(&mut self, session_id: SessionId, map_identity: MapIdentity) -> Reduction {
        self.state.apply(LoadEvent::MapLoaded {
            session_id,
            map_identity,
        })
    }

    pub fn demo_failed(
        &mut self,
        session_id: SessionId,
        error: LoadError,
        retryable: bool,
    ) -> Reduction {
        self.state.apply(LoadEvent::DemoFailed {
            session_id,
            error,
            retryable,
        })
    }

    pub fn map_failed(
        &mut self,
        session_id: SessionId,
        error: LoadError,
        retryable: bool,
    ) -> Reduction {
        self.state.apply(LoadEvent::MapFailed {
            session_id,
            error,
            retryable,
        })
    }

    pub fn reset(&mut self) {
        self.cancel_all();
        self.state.apply(LoadEvent::Reset);
        self.last_request = None;
        self.last_retry_path = None;
    }

    /// Return the current session's cancellation token, if one has been issued.
    pub fn token_for(&self, session_id: SessionId) -> Option<CancellationToken> {
        if self.current_session() == Some(session_id) {
            self.cancelled.last().cloned()
        } else {
            None
        }
    }

    pub fn last_request(&self) -> Option<&LoadRequest> {
        self.last_request.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ident(n: u64) -> MapIdentity {
        MapIdentity::new("de_mirage", format!("maps/{n}.vpk"), n)
    }

    #[test]
    fn rapid_open_cancels_old_token_and_never_skips_new_session() {
        let mut c = LoadingCoordinator::new();
        let (req1, tok1) = c.begin_demo(PathBuf::from("a.dem"));
        c.demo_parsed(req1.session_id, ident(1));
        // Still LoadingMap: opening b.dem must not be suppressed by the old load.
        let (req2, tok2) = c.begin_demo(PathBuf::from("b.dem"));
        assert_ne!(req1.session_id, req2.session_id);
        assert!(tok1.is_cancelled());
        assert!(!tok2.is_cancelled());
        assert_eq!(
            c.demo_parsed(req1.session_id, ident(1)),
            Reduction::IgnoredStale
        );
        assert_eq!(
            c.map_loaded(req1.session_id, ident(1)),
            Reduction::IgnoredStale
        );
        assert_eq!(c.demo_parsed(req2.session_id, ident(2)), Reduction::Applied);
        assert_eq!(c.map_loaded(req2.session_id, ident(2)), Reduction::Applied);
        assert!(matches!(
            c.state(),
            LoadState::Ready { session_id, .. } if *session_id == req2.session_id
        ));
    }

    #[test]
    fn late_old_result_never_overwrites_newer_ready_map() {
        let mut c = LoadingCoordinator::new();
        let (a, _) = c.begin_demo(PathBuf::from("a.dem"));
        c.demo_parsed(a.session_id, ident(1));
        let (b, _) = c.begin_demo(PathBuf::from("b.dem"));
        c.demo_parsed(b.session_id, ident(2));
        c.map_loaded(b.session_id, ident(2));
        assert_eq!(
            c.map_loaded(a.session_id, ident(1)),
            Reduction::IgnoredStale
        );
        assert!(matches!(
            c.state(),
            LoadState::Ready { session_id, map_identity } if *session_id == b.session_id && map_identity == &ident(2)
        ));
    }

    #[test]
    fn retry_uses_new_session_after_failure_and_not_after_non_retryable() {
        let mut c = LoadingCoordinator::new();
        let (a, _) = c.begin_demo(PathBuf::from("a.dem"));
        c.demo_failed(
            a.session_id,
            LoadError::from_parse_string("invalid demo"),
            false,
        );
        assert!(c.retry().is_none());
        let mut c = LoadingCoordinator::new();
        let (a, _) = c.begin_demo(PathBuf::from("a.dem"));
        c.map_failed(
            a.session_id,
            LoadError::map_resources_missing("de_dust2"),
            true,
        );
        let (retry, _) = c.retry().expect("retry allowed");
        assert!(retry.session_id > a.session_id);
        assert!(
            matches!(c.state(), LoadState::Parsing { session_id } if *session_id == retry.session_id)
        );
    }

    #[test]
    fn cache_is_bounded_and_evicts_old_sessions() {
        let mut cache = MapPayloadCache::new(2);
        let k1 = MapCacheKey::new(SessionId(1), ident(1));
        let k2 = MapCacheKey::new(SessionId(2), ident(2));
        let k3 = MapCacheKey::new(SessionId(2), ident(3));
        cache.insert(k1.clone(), vec![1u8; 128]);
        cache.insert(k2.clone(), vec![2u8; 128]);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.retain_current_session(SessionId(2)), 1);
        assert!(cache.get(&k1).is_none());
        assert!(cache.get(&k2).is_some());
        cache.insert(k3.clone(), vec![3u8; 128]);
        cache.insert(MapCacheKey::new(SessionId(3), ident(4)), vec![4u8; 128]);
        assert_eq!(cache.len(), 2);
        assert!(cache.get(&k2).is_none());
        assert!(cache.get(&k3).is_some());
    }
}
