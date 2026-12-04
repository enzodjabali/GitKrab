use std::cell::Cell;
use std::collections::HashMap;
use std::hash::Hash;

struct Remembered<V> {
    value: V,
    weight: usize,
    used: Cell<u64>,
}

pub struct RecentlyUsed<K, V> {
    entries: HashMap<K, Remembered<V>>,
    budget: usize,
    weight: usize,
    clock: Cell<u64>,
}

impl<K: Clone + Eq + Hash, V> RecentlyUsed<K, V> {
    pub fn new(budget: usize) -> Self {
        Self {
            entries: HashMap::new(),
            budget,
            weight: 0,
            clock: Cell::new(0),
        }
    }

    pub fn get(&self, key: &K) -> Option<&V> {
        let remembered = self.entries.get(key)?;
        remembered.used.set(self.tick());
        Some(&remembered.value)
    }

    pub fn insert(&mut self, key: K, value: V, weight: usize) -> Vec<V> {
        let used = Cell::new(self.tick());
        let mut forgotten = Vec::new();
        self.weight += weight;
        let remembered = Remembered {
            value,
            weight,
            used,
        };
        if let Some(replaced) = self.entries.insert(key, remembered) {
            self.weight -= replaced.weight;
            forgotten.push(replaced.value);
        }
        while self.weight > self.budget && self.entries.len() > 1 {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, remembered)| remembered.used.get())
                .map(|(key, _)| key.clone());
            forgotten.extend(oldest.and_then(|oldest| self.remove(&oldest)));
        }
        forgotten
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        let remembered = self.entries.remove(key)?;
        self.weight -= remembered.weight;
        Some(remembered.value)
    }

    pub fn drain(&mut self) -> impl Iterator<Item = V> + '_ {
        self.weight = 0;
        self.entries.drain().map(|(_, remembered)| remembered.value)
    }

    fn tick(&self) -> u64 {
        let now = self.clock.get() + 1;
        self.clock.set(now);
        now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forgets_the_least_recently_used_entries_beyond_its_budget() {
        let mut recent = RecentlyUsed::new(4);
        assert!(recent.insert("ada", 1, 2).is_empty());
        assert!(recent.insert("bob", 2, 2).is_empty());
        assert_eq!(recent.get(&"ada"), Some(&1));

        assert_eq!(recent.insert("carol", 3, 2), [2]);
        assert_eq!(recent.get(&"bob"), None);
        assert_eq!(recent.get(&"carol"), Some(&3));

        assert_eq!(recent.insert("dan", 4, 1), [1]);
        assert_eq!(recent.get(&"ada"), None);
        assert!(recent.insert("eve", 5, 1).is_empty());
    }

    #[test]
    fn makes_room_for_a_heavy_entry_and_keeps_it_even_beyond_the_budget() {
        let mut recent = RecentlyUsed::new(4);
        for (key, value) in [("ada", 1), ("bob", 2), ("carol", 3), ("dan", 4)] {
            recent.insert(key, value, 1);
        }
        recent.get(&"ada");

        let mut forgotten = recent.insert("eve", 5, 3);
        forgotten.sort();
        assert_eq!(forgotten, [2, 3, 4]);
        assert_eq!(recent.get(&"ada"), Some(&1));

        let mut forgotten = recent.insert("fay", 6, 9);
        forgotten.sort();
        assert_eq!(forgotten, [1, 5]);
        assert_eq!(recent.get(&"fay"), Some(&6));
    }

    #[test]
    fn replacing_an_entry_hands_back_the_previous_value_and_keeps_the_others() {
        let mut recent = RecentlyUsed::new(2);
        recent.insert("ada", 1, 1);
        recent.insert("bob", 2, 1);

        assert_eq!(recent.insert("ada", 10, 1), [1]);
        assert_eq!(recent.get(&"bob"), Some(&2));
        assert_eq!(recent.insert("carol", 3, 1), [10]);
        assert_eq!(recent.remove(&"bob"), Some(2));
        assert_eq!(recent.remove(&"bob"), None);
        assert!(recent.insert("dan", 4, 1).is_empty());
    }

    #[test]
    fn hands_back_every_value_when_drained_and_starts_again_from_an_empty_budget() {
        let mut recent = RecentlyUsed::new(3);
        for (key, value) in [("ada", 1), ("bob", 2), ("carol", 3)] {
            recent.insert(key, value, 1);
        }

        let mut drained: Vec<_> = recent.drain().collect();
        drained.sort();
        assert_eq!(drained, [1, 2, 3]);
        assert_eq!(recent.get(&"ada"), None);

        for (key, value) in [("dan", 4), ("eve", 5), ("fay", 6)] {
            assert!(recent.insert(key, value, 1).is_empty());
        }
    }
}
