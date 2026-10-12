//! Eviction for the caches that keep what they drew past the frame that drew
//! it: what a frame used stays, and what it did not is held to a budget in
//! bytes.
//!
//! A count of entries cannot be the bound. Entries differ in size by orders of
//! magnitude (a one-word label and a page of prose, an icon and a photo), and
//! a frame that uses more than a count allows would evict what it is drawing
//! and remake it every frame. Nor can the budget cover what the frame uses:
//! then a frame that draws a lot keeps nothing it stopped drawing, and the
//! same budget keeps more or less depending on what is on screen. So entries
//! the frame used are never evicted, however many there are, and the budget
//! bounds only what is kept for content that may come back.
//!
//! The text caches stamp entries with frames, the image caches with resolve
//! passes; both run once per frame.

use std::collections::HashMap;
use std::hash::Hash;

/// A cache entry stamped with the last frame or pass that used it.
pub(crate) trait Stamped {
    /// The last frame or pass that used the entry.
    fn last_used(&self) -> u64;

    /// The memory the entry holds, in bytes.
    fn bytes(&self) -> u64;
}

/// Evicts entries `current` did not use, least recently used first, until the
/// bytes of those left fit `budget`. Entries `current` used are never evicted.
/// Returns the evicted entries, for a caller whose entries own resources.
pub(crate) fn evict_unused<K, E>(entries: &mut HashMap<K, E>, current: u64, budget: u64) -> Vec<E>
where
    K: Clone + Eq + Hash,
    E: Stamped,
{
    let unused_bytes: u64 = entries
        .values()
        .filter(|entry| entry.last_used() < current)
        .map(E::bytes)
        .sum();
    if unused_bytes <= budget {
        return Vec::new();
    }
    let mut excess = unused_bytes - budget;
    let mut unused: Vec<(u64, K)> = entries
        .iter()
        .filter(|(_, entry)| entry.last_used() < current)
        .map(|(key, entry)| (entry.last_used(), key.clone()))
        .collect();
    unused.sort_unstable_by_key(|&(last_used, _)| last_used);
    let mut evicted = Vec::new();
    for (_, key) in unused {
        if excess == 0 {
            break;
        }
        if let Some(entry) = entries.remove(&key) {
            excess = excess.saturating_sub(entry.bytes());
            evicted.push(entry);
        }
    }
    evicted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    struct Entry {
        last_used: u64,
        bytes: u64,
    }

    impl Stamped for Entry {
        fn last_used(&self) -> u64 {
            self.last_used
        }

        fn bytes(&self) -> u64 {
            self.bytes
        }
    }

    fn cache(entries: &[(u32, u64, u64)]) -> HashMap<u32, Entry> {
        entries
            .iter()
            .map(|&(key, last_used, bytes)| (key, Entry { last_used, bytes }))
            .collect()
    }

    #[test]
    fn entries_the_frame_used_are_kept_past_any_budget() {
        let mut entries = cache(&[(1, 5, 1000), (2, 5, 1000), (3, 4, 10)]);
        let evicted = evict_unused(&mut entries, 5, 0);
        assert_eq!(
            evicted,
            vec![Entry {
                last_used: 4,
                bytes: 10
            }]
        );
        assert!(entries.contains_key(&1) && entries.contains_key(&2));
    }

    #[test]
    fn unused_entries_go_least_recently_used_first_until_they_fit() {
        let mut entries = cache(&[(1, 1, 100), (2, 3, 100), (3, 2, 100), (4, 4, 100)]);
        let evicted = evict_unused(&mut entries, 5, 150);
        let order: Vec<u64> = evicted.iter().map(|entry| entry.last_used).collect();
        assert_eq!(order, vec![1, 2, 3]);
        assert_eq!(entries.keys().copied().collect::<Vec<_>>(), vec![4]);
    }

    /// The budget counts only what the frame did not use: entries in use past
    /// it leave the unused ones their whole budget.
    #[test]
    fn unused_entries_within_the_budget_are_kept_whatever_is_in_use() {
        let mut entries = cache(&[(1, 1, 100), (2, 2, 100), (3, 5, 10_000)]);
        assert!(evict_unused(&mut entries, 5, 200).is_empty());
        assert_eq!(entries.len(), 3);
    }
}
