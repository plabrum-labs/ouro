use crate::{List, Nullable};
use std::collections::HashMap;
use std::rc::Rc;

/// Ouro's `dict[K, V]`: an immutable, insertion-ordered map. Copying is an
/// `Rc` increment; `set`, `without` and `merge` build a new dict. Lookup goes
/// through a hash index over [`Nullable::dict_hash`] and then `PartialEq`, so
/// a key type that doesn't hash (a record) still works, by scanning one
/// bucket.
pub struct Dict<K, V> {
    inner: Rc<Inner<K, V>>,
}

struct Inner<K, V> {
    entries: Vec<(K, V)>,
    index: HashMap<u64, Vec<u32>>,
}

impl<K, V> Clone for Dict<K, V> {
    fn clone(&self) -> Self {
        Dict {
            inner: self.inner.clone(),
        }
    }
}

impl<K: PartialEq + Nullable, V: PartialEq> PartialEq for Dict<K, V> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self.inner.entries.iter().all(|(k, v)| {
                other
                    .find(k)
                    .is_some_and(|i| other.inner.entries[i].1 == *v)
            })
    }
}

impl<K: std::fmt::Debug, V: std::fmt::Debug> std::fmt::Debug for Dict<K, V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map()
            .entries(self.inner.entries.iter().map(|(k, v)| (k, v)))
            .finish()
    }
}

fn hash_of<K: Nullable>(k: &K) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    k.dict_hash(&mut h);
    h.finish()
}

impl<K, V> Dict<K, V> {
    pub fn entries(&self) -> &[(K, V)] {
        &self.inner.entries
    }

    pub fn len(&self) -> i64 {
        self.inner.entries.len() as i64
    }

    pub fn is_empty(&self) -> bool {
        self.inner.entries.is_empty()
    }

    pub fn map<K2: PartialEq + Nullable + Clone, V2: Clone>(
        &self,
        mut f: impl FnMut(K, V) -> (K2, V2),
    ) -> Dict<K2, V2>
    where
        K: Clone,
        V: Clone,
    {
        Dict::from_vec(
            self.inner
                .entries
                .iter()
                .cloned()
                .map(|(k, v)| f(k, v))
                .collect(),
        )
    }

    /// The entries that dropping this dict will free (none when shared).
    pub fn freed_on_drop(&self) -> &[(K, V)] {
        if Rc::strong_count(&self.inner) == 1 {
            &self.inner.entries
        } else {
            &[]
        }
    }
}

impl<K: PartialEq + Nullable, V> Dict<K, V> {
    fn find(&self, k: &K) -> Option<usize> {
        self.inner
            .index
            .get(&hash_of(k))?
            .iter()
            .map(|&i| i as usize)
            .find(|&i| self.inner.entries[i].0 == *k)
    }

    pub fn contains(&self, k: &K) -> bool {
        self.find(k).is_some()
    }
}

impl<K: PartialEq + Nullable + Clone, V: Clone> Dict<K, V> {
    /// Entries in order; a repeated key keeps its first position and its last
    /// value.
    pub fn from_vec(items: Vec<(K, V)>) -> Dict<K, V> {
        let mut entries: Vec<(K, V)> = Vec::with_capacity(items.len());
        let mut index: HashMap<u64, Vec<u32>> = HashMap::new();
        for (k, v) in items {
            let bucket = index.entry(hash_of(&k)).or_default();
            match bucket.iter().find(|&&i| entries[i as usize].0 == k) {
                Some(&i) => entries[i as usize].1 = v,
                None => {
                    bucket.push(entries.len() as u32);
                    entries.push((k, v));
                }
            }
        }
        Dict {
            inner: Rc::new(Inner { entries, index }),
        }
    }

    pub fn from_list(items: &List<(K, V)>) -> Dict<K, V> {
        Dict::from_vec(items.as_slice().to_vec())
    }

    /// `d.get(k)` and `d[k]`.
    pub fn get(&self, k: &K) -> Option<V> {
        self.find(k).map(|i| self.inner.entries[i].1.clone())
    }

    pub fn set(&self, k: K, v: V) -> Dict<K, V> {
        let mut items = self.inner.entries.clone();
        match self.find(&k) {
            Some(i) => items[i].1 = v,
            None => items.push((k, v)),
        }
        Dict::from_vec(items)
    }

    pub fn without(&self, k: &K) -> Dict<K, V> {
        match self.find(k) {
            None => self.clone(),
            Some(i) => {
                let mut items = self.inner.entries.clone();
                items.remove(i);
                Dict::from_vec(items)
            }
        }
    }

    /// `d | other`: `other`'s values win.
    pub fn merge(&self, other: &Dict<K, V>) -> Dict<K, V> {
        if other.is_empty() {
            return self.clone();
        }
        let items = self.inner.entries.iter().chain(&other.inner.entries);
        Dict::from_vec(items.cloned().collect())
    }

    pub fn keys(&self) -> List<K> {
        self.inner.entries.iter().map(|(k, _)| k.clone()).collect()
    }

    pub fn values(&self) -> List<V> {
        self.inner.entries.iter().map(|(_, v)| v.clone()).collect()
    }

    pub fn items(&self) -> List<(K, V)> {
        self.inner.entries.iter().cloned().collect()
    }

    pub fn as_slice(&self) -> &[(K, V)] {
        &self.inner.entries
    }
}
