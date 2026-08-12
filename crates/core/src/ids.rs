//! Monotonic ids used to correlate async work with the state machine.

use std::sync::atomic::{AtomicU64, Ordering};

/// Correlates an [`crate::AppCommand`] with the [`crate::AppEvent`]s it produces.
///
/// The Elm loop drops events whose `RequestId` is stale (a superseded prompt, a cancelled query),
/// which is how cancellation is implemented without touching the worker tasks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct RequestId(pub u64);

impl RequestId {
    /// The id used before anything has been requested; never matches a live request.
    pub const NONE: RequestId = RequestId(0);

    /// True when this id is the sentinel.
    #[must_use]
    pub fn is_none(self) -> bool {
        self.0 == 0
    }
}

impl std::fmt::Display for RequestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// Thread-safe source of [`RequestId`]s. One per app, shared with worker tasks.
#[derive(Debug, Default)]
pub struct RequestIdGen(AtomicU64);

impl RequestIdGen {
    /// Create a generator whose first id is `1`.
    #[must_use]
    pub fn new() -> Self {
        Self(AtomicU64::new(1))
    }

    /// Hand out the next id.
    pub fn next(&self) -> RequestId {
        RequestId(self.0.fetch_add(1, Ordering::Relaxed))
    }
}
