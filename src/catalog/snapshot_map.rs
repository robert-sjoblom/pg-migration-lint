//! A hash map whose clone costs what changed since the last clone, not its
//! size.
//!
//! The pipeline copies the catalog for every linted unit, and several rules
//! copy it again to replay the unit statement by statement. Copying a
//! `HashMap` of every table made linting a whole history quadratic in its
//! length. A [`SnapshotMap`] keeps its entries in a map that clones share,
//! and the changes made while a clone shares it in a second, small map.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;

/// A map with the part of `HashMap`'s interface the catalog uses.
///
/// Clones share `settled` and copy only `changes`. A write goes straight to
/// `settled` while no clone shares it, and to `changes` otherwise, so a clone
/// never sees a later write to the map it was cloned from, or the other way
/// around. [`SnapshotMap::settle`] moves `changes` into `settled` once the
/// clones are gone, which keeps the next clone cheap.
#[derive(Debug, Clone)]
pub(crate) struct SnapshotMap<K, V> {
    settled: Arc<HashMap<K, V>>,
    /// Writes made while a clone shared `settled`. They win over `settled`;
    /// `None` is a removed key.
    changes: HashMap<K, Option<V>>,
}

impl<K, V> Default for SnapshotMap<K, V> {
    fn default() -> Self {
        Self {
            settled: Arc::new(HashMap::new()),
            changes: HashMap::new(),
        }
    }
}

impl<K: Eq + Hash + Clone, V: Clone> SnapshotMap<K, V> {
    pub(crate) fn get(&self, key: &K) -> Option<&V> {
        match self.changes.get(key) {
            Some(change) => change.as_ref(),
            None => self.settled.get(key),
        }
    }

    pub(crate) fn contains_key(&self, key: &K) -> bool {
        self.get(key).is_some()
    }

    /// A value shared with a clone is copied into this map's own changes
    /// first, so the clone keeps the value it had.
    pub(crate) fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        if self.settle() {
            return Arc::get_mut(&mut self.settled)?.get_mut(key);
        }
        if !self.changes.contains_key(key) {
            let shared_value = self.settled.get(key)?.clone();
            self.changes.insert(key.clone(), Some(shared_value));
        }
        self.changes.get_mut(key)?.as_mut()
    }

    pub(crate) fn insert(&mut self, key: K, value: V) {
        match Arc::get_mut(&mut self.settled) {
            Some(settled) if self.changes.is_empty() => {
                settled.insert(key, value);
            }
            _ => {
                self.changes.insert(key, Some(value));
            }
        }
    }

    pub(crate) fn remove(&mut self, key: &K) -> Option<V> {
        if self.settle() {
            return Arc::get_mut(&mut self.settled)?.remove(key);
        }
        let removed = self.get(key)?.clone();
        if self.settled.contains_key(key) {
            self.changes.insert(key.clone(), None);
        } else {
            self.changes.remove(key);
        }
        Some(removed)
    }

    /// Every entry, in no order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        let unchanged = self
            .settled
            .iter()
            .filter(|(key, _)| !self.changes.contains_key(*key));
        let changed = self
            .changes
            .iter()
            .filter_map(|(key, change)| Some((key, change.as_ref()?)));
        unchanged.chain(changed)
    }

    pub(crate) fn keys(&self) -> impl Iterator<Item = &K> {
        self.iter().map(|(key, _)| key)
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &V> {
        self.iter().map(|(_, value)| value)
    }

    /// Move the changes into the settled entries, when no clone shares them.
    /// Returns whether it did: `false` means a clone is still alive and the
    /// changes stay where they are.
    pub(crate) fn settle(&mut self) -> bool {
        let Some(settled) = Arc::get_mut(&mut self.settled) else {
            return false;
        };
        for (key, change) in self.changes.drain() {
            match change {
                Some(value) => settled.insert(key, value),
                None => settled.remove(&key),
            };
        }
        true
    }

    /// How many writes a clone of this map would copy.
    #[cfg(test)]
    fn unsettled_changes(&self) -> usize {
        self.changes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map_of(entries: &[(&'static str, i32)]) -> SnapshotMap<&'static str, i32> {
        let mut map = SnapshotMap::default();
        for (key, value) in entries {
            map.insert(*key, *value);
        }
        map
    }

    fn sorted_entries(map: &SnapshotMap<&'static str, i32>) -> Vec<(&'static str, i32)> {
        let mut entries: Vec<_> = map.iter().map(|(key, value)| (*key, *value)).collect();
        entries.sort();
        entries
    }

    #[test]
    fn a_clone_keeps_its_entries_when_the_original_is_written() {
        let mut original = map_of(&[("a", 1), ("b", 2), ("c", 3)]);
        let clone = original.clone();

        original.insert("d", 4);
        original.insert("a", 10);
        original.remove(&"b");
        *original.get_mut(&"c").expect("c is in the map") += 30;

        assert_eq!(sorted_entries(&clone), [("a", 1), ("b", 2), ("c", 3)]);
        assert_eq!(sorted_entries(&original), [("a", 10), ("c", 33), ("d", 4)]);
    }

    #[test]
    fn the_original_keeps_its_entries_when_a_clone_is_written() {
        let original = map_of(&[("a", 1), ("b", 2)]);
        let mut clone = original.clone();

        clone.insert("c", 3);
        clone.remove(&"a");
        *clone.get_mut(&"b").expect("b is in the map") = 20;

        assert_eq!(sorted_entries(&original), [("a", 1), ("b", 2)]);
        assert_eq!(sorted_entries(&clone), [("b", 20), ("c", 3)]);
    }

    #[test]
    fn a_clone_of_a_written_clone_carries_the_writes() {
        let original = map_of(&[("a", 1), ("b", 2)]);
        let mut clone = original.clone();
        clone.insert("c", 3);
        clone.remove(&"a");

        let mut second_clone = clone.clone();
        second_clone.insert("a", 100);

        assert_eq!(sorted_entries(&clone), [("b", 2), ("c", 3)]);
        assert_eq!(
            sorted_entries(&second_clone),
            [("a", 100), ("b", 2), ("c", 3)]
        );
    }

    #[test]
    fn lookups_see_writes_made_while_a_clone_is_alive() {
        let mut map = map_of(&[("a", 1), ("b", 2)]);
        let _clone = map.clone();

        map.insert("c", 3);
        map.remove(&"a");

        assert_eq!(map.get(&"a"), None);
        assert!(!map.contains_key(&"a"));
        assert_eq!(map.get(&"b"), Some(&2));
        assert_eq!(map.get(&"c"), Some(&3));
        assert_eq!(map.get_mut(&"a"), None);
        assert_eq!(map.get_mut(&"missing"), None);
        let mut keys: Vec<_> = map.keys().copied().collect();
        keys.sort();
        assert_eq!(keys, ["b", "c"]);
        let mut values: Vec<_> = map.values().copied().collect();
        values.sort();
        assert_eq!(values, [2, 3]);
    }

    #[test]
    fn remove_returns_the_value_whether_or_not_a_clone_is_alive() {
        let mut map = map_of(&[("a", 1), ("b", 2)]);
        assert_eq!(map.remove(&"a"), Some(1));
        assert_eq!(map.remove(&"a"), None);

        let clone = map.clone();
        assert_eq!(map.remove(&"b"), Some(2));
        assert_eq!(map.remove(&"b"), None);
        map.insert("c", 3);
        assert_eq!(map.remove(&"c"), Some(3));
        assert_eq!(map.remove(&"c"), None);

        assert_eq!(sorted_entries(&map), []);
        assert_eq!(sorted_entries(&clone), [("b", 2)]);
    }

    #[test]
    fn a_key_removed_and_inserted_again_while_a_clone_is_alive_is_present() {
        let mut map = map_of(&[("a", 1)]);
        let clone = map.clone();

        map.remove(&"a");
        map.insert("a", 2);

        assert_eq!(sorted_entries(&map), [("a", 2)]);
        assert_eq!(sorted_entries(&clone), [("a", 1)]);
    }

    #[test]
    fn writes_leave_nothing_for_a_clone_to_copy_while_no_clone_is_alive() {
        let mut map = map_of(&[("a", 1), ("b", 2)]);
        map.remove(&"a");
        *map.get_mut(&"b").expect("b is in the map") = 20;

        assert_eq!(map.unsettled_changes(), 0);
        assert_eq!(sorted_entries(&map), [("b", 20)]);
    }

    #[test]
    fn settle_does_nothing_while_a_clone_is_alive() {
        let mut map = map_of(&[("a", 1)]);
        let clone = map.clone();
        map.insert("b", 2);

        assert!(!map.settle());

        assert_eq!(map.unsettled_changes(), 1);
        assert_eq!(sorted_entries(&map), [("a", 1), ("b", 2)]);
        assert_eq!(sorted_entries(&clone), [("a", 1)]);
    }

    #[test]
    fn settle_moves_the_changes_once_the_clone_is_dropped() {
        let mut map = map_of(&[("a", 1), ("b", 2)]);
        let clone = map.clone();
        map.insert("c", 3);
        map.remove(&"a");
        drop(clone);

        assert!(map.settle());

        assert_eq!(map.unsettled_changes(), 0);
        assert_eq!(sorted_entries(&map), [("b", 2), ("c", 3)]);
    }

    #[test]
    fn the_first_write_after_the_clone_is_dropped_settles_earlier_changes() {
        let mut map = map_of(&[("a", 1), ("b", 2)]);
        let clone = map.clone();
        map.insert("c", 3);
        map.remove(&"a");
        drop(clone);

        *map.get_mut(&"b").expect("b is in the map") = 20;

        assert_eq!(map.unsettled_changes(), 0);
        assert_eq!(sorted_entries(&map), [("b", 20), ("c", 3)]);
    }
}
