//! Byte-budgeted LRU cache, used for GPU tile residency (Requirement 9.3).

use std::collections::HashMap;
use std::hash::Hash;

struct Entry<V> {
    value: V,
    size: usize,
    tick: u64,
}

/// LRU cache bounded by total entry size in bytes.
pub struct LruCache<K, V> {
    map: HashMap<K, Entry<V>>,
    budget: usize,
    used: usize,
    tick: u64,
}

impl<K: Hash + Eq + Clone, V> LruCache<K, V> {
    pub fn new(budget: usize) -> Self {
        Self { map: HashMap::new(), budget, used: 0, tick: 0 }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn used(&self) -> usize {
        self.used
    }

    pub fn budget(&self) -> usize {
        self.budget
    }

    pub fn contains(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    /// Looks up a value and marks it most recently used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        self.tick += 1;
        let tick = self.tick;
        self.map.get_mut(key).map(|e| {
            e.tick = tick;
            &e.value
        })
    }

    /// Inserts (or replaces) an entry and evicts least recently used entries until the total
    /// size is within budget. Returns the evicted entries, oldest first. An entry larger than
    /// the whole budget is itself evicted, so `used() <= budget()` always holds.
    pub fn insert(&mut self, key: K, value: V, size: usize) -> Vec<(K, V)> {
        self.tick += 1;
        let mut evicted = Vec::new();
        if let Some(old) = self.map.insert(key.clone(), Entry { value, size, tick: self.tick }) {
            self.used -= old.size;
        }
        self.used += size;
        while self.used > self.budget {
            let Some(victim) = self.map.iter().min_by_key(|(_, e)| e.tick).map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(e) = self.map.remove(&victim) {
                self.used -= e.size;
                evicted.push((victim, e.value));
            }
        }
        evicted
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        self.map.remove(key).map(|e| {
            self.used -= e.size;
            e.value
        })
    }

    /// Changes the budget and evicts as needed.
    pub fn set_budget(&mut self, budget: usize) -> Vec<(K, V)> {
        self.budget = budget;
        let mut evicted = Vec::new();
        while self.used > self.budget {
            let Some(victim) = self.map.iter().min_by_key(|(_, e)| e.tick).map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(e) = self.map.remove(&victim) {
                self.used -= e.size;
                evicted.push((victim, e.value));
            }
        }
        evicted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_least_recently_used() {
        let mut c = LruCache::new(100);
        c.insert("a", 1, 40);
        c.insert("b", 2, 40);
        assert_eq!(c.get(&"a"), Some(&1)); // a is now newer than b
        let ev = c.insert("c", 3, 40);
        assert_eq!(ev, vec![("b", 2)]);
        assert!(c.used() <= c.budget());
        assert!(c.contains(&"a") && c.contains(&"c"));
    }

    #[test]
    fn oversized_entry_is_not_retained() {
        let mut c = LruCache::new(10);
        let ev = c.insert("big", 0, 50);
        assert_eq!(ev.len(), 1);
        assert_eq!(c.used(), 0);
    }

    #[test]
    fn replace_adjusts_size_and_budget_shrink_evicts() {
        let mut c = LruCache::new(100);
        c.insert("a", 1, 60);
        c.insert("a", 2, 30);
        assert_eq!(c.used(), 30);
        c.insert("b", 3, 50);
        let ev = c.set_budget(60);
        assert_eq!(ev, vec![("a", 2)]);
        assert_eq!(c.used(), 50);
    }
}
