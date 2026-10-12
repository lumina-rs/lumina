//! Eviction for the caches text keeps between frames: what a frame used
//! stays, and what it did not is held to a budget in bytes.
//!
//! A count of entries cannot be the bound. Runs differ in size by orders of
//! magnitude (a one-word label, a page of prose), and a frame that draws more
//! runs than the count would evict runs it is drawing and remake them every
//! frame. Entries the frame used are never evicted however many there are;
//! the budget bounds only what is kept for text that may come back.

use std::collections::HashMap;
use std::hash::Hash;

/// The most glyphs one screen shows: a 3840 × 2160 display at scale 1 filled
/// with 12 px text, whose advance averages 7 px and whose lines are 16 px
/// apart, holds 548 columns of 135 lines.
///
/// The text caches keep this many glyphs' worth of runs the frame no longer
/// draws, so a screen of text that leaves (a page scrolled past, a closed
/// panel, the route navigated away from) draws again without being remade.
pub(crate) const SCREEN_GLYPHS: usize = (3840 / 7) * (2160 / 16);

/// A cache entry stamped with the last frame that used it.
pub(crate) trait FrameStamped {
    /// The last frame that used the entry.
    fn last_used(&self) -> u64;

    /// The memory the entry holds, in bytes.
    fn bytes(&self) -> usize;
}

/// Evicts entries `frame` did not use, least recently used first, until the
/// bytes of those left fit `budget`. Entries `frame` used are never evicted.
/// Returns how many were.
pub(crate) fn evict_unused<K, E>(entries: &mut HashMap<K, E>, frame: u64, budget: usize) -> usize
where
    K: Clone + Eq + Hash,
    E: FrameStamped,
{
    let unused_bytes: usize = entries
        .values()
        .filter(|entry| entry.last_used() < frame)
        .map(E::bytes)
        .sum();
    if unused_bytes <= budget {
        return 0;
    }
    let mut excess = unused_bytes - budget;
    let mut unused: Vec<(u64, K)> = entries
        .iter()
        .filter(|(_, entry)| entry.last_used() < frame)
        .map(|(key, entry)| (entry.last_used(), key.clone()))
        .collect();
    unused.sort_unstable_by_key(|&(last_used, _)| last_used);
    let mut evicted = 0;
    for (_, key) in unused {
        if excess == 0 {
            break;
        }
        if let Some(entry) = entries.remove(&key) {
            excess = excess.saturating_sub(entry.bytes());
            evicted += 1;
        }
    }
    evicted
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Entry {
        last_used: u64,
        bytes: usize,
    }

    impl FrameStamped for Entry {
        fn last_used(&self) -> u64 {
            self.last_used
        }

        fn bytes(&self) -> usize {
            self.bytes
        }
    }

    fn cache(entries: &[(u32, u64, usize)]) -> HashMap<u32, Entry> {
        entries
            .iter()
            .map(|&(key, last_used, bytes)| (key, Entry { last_used, bytes }))
            .collect()
    }

    #[test]
    fn entries_the_frame_used_are_kept_past_any_budget() {
        let mut entries = cache(&[(1, 5, 1000), (2, 5, 1000), (3, 4, 10)]);
        let evicted = evict_unused(&mut entries, 5, 0);
        assert_eq!(evicted, 1);
        assert!(entries.contains_key(&1) && entries.contains_key(&2));
        assert!(!entries.contains_key(&3));
    }

    #[test]
    fn unused_entries_go_least_recently_used_first_until_they_fit() {
        let mut entries = cache(&[(1, 1, 100), (2, 3, 100), (3, 2, 100), (4, 4, 100)]);
        let evicted = evict_unused(&mut entries, 5, 150);
        assert_eq!(evicted, 3);
        assert_eq!(entries.keys().copied().collect::<Vec<_>>(), vec![4]);
    }

    #[test]
    fn unused_entries_within_the_budget_are_all_kept() {
        let mut entries = cache(&[(1, 1, 100), (2, 2, 100)]);
        assert_eq!(evict_unused(&mut entries, 5, 200), 0);
        assert_eq!(entries.len(), 2);
    }
}
