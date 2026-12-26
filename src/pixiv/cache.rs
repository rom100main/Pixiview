//! Small bounded, short-TTL in-memory cache for frequently revisited read endpoints.
use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

struct CacheEntry<V> {
    inserted_at: Instant,
    value: V,
}

/// Fixed-capacity in-memory cache that expires entries after `ttl` and evicts the oldest
/// entry when inserting past `max_entries`.
pub struct TtlCache<K, V> {
    entries: HashMap<K, CacheEntry<V>>,
    max_entries: usize,
    ttl: Duration,
}

impl<K: Eq + Hash + Clone, V> TtlCache<K, V> {
    #[must_use]
    pub fn new(max_entries: usize, ttl: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            max_entries: max_entries.max(1),
            ttl,
        }
    }

    #[must_use]
    pub fn get(&self, key: &K) -> Option<&V> {
        self.get_at(key, Instant::now())
    }

    #[must_use]
    pub fn get_at(&self, key: &K, now: Instant) -> Option<&V> {
        let entry = self.entries.get(key)?;
        now.checked_duration_since(entry.inserted_at)
            .is_some_and(|age| age < self.ttl)
            .then_some(&entry.value)
    }

    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        let now = Instant::now();
        let entry = self.entries.get_mut(key)?;
        now.checked_duration_since(entry.inserted_at)
            .is_some_and(|age| age < self.ttl)
            .then_some(&mut entry.value)
    }

    pub fn insert(&mut self, key: K, value: V) {
        self.insert_at(key, value, Instant::now());
    }

    pub fn insert_at(&mut self, key: K, value: V, now: Instant) {
        if !self.entries.contains_key(&key) && self.entries.len() >= self.max_entries {
            self.entries.retain(|_, entry| {
                now.checked_duration_since(entry.inserted_at)
                    .is_some_and(|age| age < self.ttl)
            });
            if self.entries.len() >= self.max_entries
                && let Some(oldest_key) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.inserted_at)
                    .map(|(k, _)| k.clone())
            {
                self.entries.remove(&oldest_key);
            }
        }
        self.entries.insert(
            key,
            CacheEntry {
                inserted_at: now,
                value,
            },
        );
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::TtlCache;

    #[test]
    fn ttl_cache_expires_stale_entries_and_evicts_oldest_at_capacity() {
        let base = Instant::now();
        let mut cache = TtlCache::new(2, Duration::from_secs(60));

        cache.insert_at("a", 1, base);
        cache.insert_at("b", 2, base + Duration::from_secs(10));
        assert_eq!(cache.get_at(&"a", base + Duration::from_secs(30)), Some(&1));

        // Capacity hit evicts oldest ("a")
        cache.insert_at("c", 3, base + Duration::from_secs(20));
        assert_eq!(cache.get_at(&"a", base + Duration::from_secs(25)), None);
        assert_eq!(cache.get_at(&"b", base + Duration::from_secs(25)), Some(&2));
        assert_eq!(cache.get_at(&"c", base + Duration::from_secs(25)), Some(&3));

        // Past TTL expires "b" (inserted at +10s, ttl 60s -> expired at +70s)
        assert_eq!(cache.get_at(&"b", base + Duration::from_secs(70)), None);
        assert_eq!(cache.get_at(&"c", base + Duration::from_secs(70)), Some(&3));
    }
}
