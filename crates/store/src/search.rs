//! Fuzzy ranking over history, for the `ctrl+r` overlay and the `search_history` agent tool.
//!
//! SQLite narrows by profile and recency; the scoring happens here over
//! [`snorlax_core::HistoryEntry::haystack`] (prompt and SQL concatenated), so a query matches
//! either half.

use fuzzy_matcher::FuzzyMatcher;
use fuzzy_matcher::skim::SkimMatcherV2;

use snorlax_core::{HistoryEntry, HistoryMatch};

/// Rank `entries` against `needle`, best first.
///
/// An empty needle returns everything in input order with score 0, which is what the overlay shows
/// before the user types.
#[must_use]
pub fn rank(entries: Vec<HistoryEntry>, needle: &str, limit: usize) -> Vec<HistoryMatch> {
    if needle.is_empty() {
        return entries
            .into_iter()
            .take(limit)
            .map(|entry| HistoryMatch {
                entry,
                score: 0,
                indices: Vec::new(),
            })
            .collect();
    }

    let matcher = SkimMatcherV2::default();
    let mut matches: Vec<HistoryMatch> = entries
        .into_iter()
        .filter_map(|entry| {
            let (score, indices) = matcher.fuzzy_indices(&entry.haystack(), needle)?;
            Some(HistoryMatch {
                entry,
                score,
                indices,
            })
        })
        .collect();

    // Descending score; ties keep their relative (recency) order from the input, since
    // `sort_by_key` is stable.
    matches.sort_by_key(|m| std::cmp::Reverse(m.score));
    matches.truncate(limit);
    matches
}

/// Score one entry. `None` when it does not match at all.
#[must_use]
pub fn score(entry: &HistoryEntry, needle: &str) -> Option<(i64, Vec<usize>)> {
    SkimMatcherV2::default().fuzzy_indices(&entry.haystack(), needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use snorlax_core::{Classification, HistoryOutcome};

    fn entry(id: i64, prompt: &str, sql: &str) -> HistoryEntry {
        HistoryEntry {
            id,
            profile: "dev".to_string(),
            session_id: "s1".to_string(),
            created_at: id,
            prompt: Some(prompt.to_string()),
            sql: Some(sql.to_string()),
            classification: Classification::Read,
            outcome: HistoryOutcome::Ok {
                rows: 1,
                duration_ms: 1,
            },
        }
    }

    #[test]
    fn empty_needle_returns_everything_unranked() {
        let entries = vec![
            entry(1, "first", "SELECT 1"),
            entry(2, "second", "SELECT 2"),
        ];
        let matches = rank(entries, "", 10);
        assert_eq!(matches.len(), 2);
        assert!(matches.iter().all(|m| m.score == 0));
        assert_eq!(matches[0].entry.id, 1);
        assert_eq!(matches[1].entry.id, 2);
    }

    #[test]
    fn ranks_closer_matches_above_looser_ones() {
        let entries = vec![
            entry(1, "list every dead org from last week", "SELECT 1"),
            entry(2, "dead orgs", "SELECT 2"),
            entry(3, "totally unrelated users query", "SELECT 3"),
        ];

        let matches = rank(entries, "dead orgs", 10);

        // The unrelated entry has no subsequence match for "dead orgs" and is dropped.
        assert_eq!(matches.len(), 2);
        // An exact-ish match should outrank one where the same characters are spread out.
        assert_eq!(matches[0].entry.id, 2);
        assert!(matches[0].score >= matches[1].score);
    }

    #[test]
    fn respects_the_limit() {
        let entries = (0..10).map(|i| entry(i, "dead orgs", "SELECT 1")).collect();
        let matches = rank(entries, "dead", 3);
        assert_eq!(matches.len(), 3);
    }

    #[test]
    fn matches_against_sql_when_prompt_does_not_match() {
        let entries = vec![entry(
            1,
            "no natural language here",
            "SELECT * FROM organizations",
        )];
        let matches = rank(entries, "organizations", 10);
        assert_eq!(matches.len(), 1);
    }

    #[test]
    fn score_agrees_with_rank() {
        let e = entry(1, "dead orgs", "SELECT 1");
        assert!(score(&e, "dead orgs").is_some());
        assert!(score(&e, "zzz_no_match_zzz").is_none());
    }
}
