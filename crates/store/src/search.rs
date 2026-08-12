//! Fuzzy ranking over history, for the `ctrl+r` overlay and the `search_history` agent tool.
//!
//! SQLite narrows by profile and recency; the scoring happens here over
//! [`snorlax_core::HistoryEntry::haystack`] (prompt and SQL concatenated), so a query matches
//! either half.

use snorlax_core::{HistoryEntry, HistoryMatch};

/// Rank `entries` against `needle`, best first.
///
/// An empty needle returns everything in input order with score 0, which is what the overlay shows
/// before the user types.
#[must_use]
pub fn rank(entries: Vec<HistoryEntry>, needle: &str, limit: usize) -> Vec<HistoryMatch> {
    let _ = (entries, needle, limit);
    todo!("SkimMatcherV2::fuzzy_indices over each haystack, sort by score desc, truncate")
}

/// Score one entry. `None` when it does not match at all.
#[must_use]
pub fn score(entry: &HistoryEntry, needle: &str) -> Option<(i64, Vec<usize>)> {
    let _ = (entry, needle);
    todo!("fuzzy_indices against entry.haystack()")
}
