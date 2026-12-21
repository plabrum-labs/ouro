//! The functions `core.ouro` declares with `extern def`.

use crate::iter::Iter;
use crate::{Dict, Func, Key, List, Nullable};

pub use crate::arith::*;
pub use crate::strings::*;

/// `enumerate(xs)`: each element with its index.
pub fn enumerate<T: Clone>(xs: List<T>) -> List<(i64, T)> {
    xs.as_slice()
        .iter()
        .enumerate()
        .map(|(i, x)| (i as i64, x.clone()))
        .collect()
}

/// `zip(xs, ys)`: pairs up to the length of the shorter list.
pub fn zip<A: Clone, B: Clone>(xs: List<A>, ys: List<B>) -> List<(A, B)> {
    xs.as_slice()
        .iter()
        .cloned()
        .zip(ys.as_slice().iter().cloned())
        .collect()
}

/// `str(b)` for a `bool`.
pub fn bool_to_str(a: bool) -> crate::Str {
    show_str(&a)
}

/// `str(n)` for an `int`.
pub fn int_to_str(a: i64) -> crate::Str {
    show_str(&a)
}

/// `str(x)` for a `float`.
pub fn float_to_str(a: f64) -> crate::Str {
    show_str(&a)
}

fn show_str<T: crate::Show>(x: &T) -> crate::Str {
    let mut out = String::new();
    x.show(&mut out);
    crate::Str::from(out)
}

/// `xs + ys`.
pub fn list_concat<T: Clone>(a: List<T>, b: List<T>) -> List<T> {
    List::concat(&a, &b)
}

/// `xs[i]`; the generic element type is flattened by the caller.
pub fn list_nth<T: Clone>(xs: List<T>, i: i64) -> Option<T> {
    xs.get(i)
}

pub fn list_slice<T>(xs: List<T>, lo: Option<i64>, hi: Option<i64>) -> List<T> {
    crate::lists::list_slice(&xs, lo, hi)
}

pub fn list_iter<T: Clone + 'static>(xs: List<T>) -> Iter<T> {
    Iter::of_list(xs)
}

pub fn list_len<T>(xs: List<T>) -> i64 {
    xs.len()
}

/// `item in xs`.
pub fn list_contains<T: PartialEq>(xs: List<T>, item: T) -> bool {
    crate::lists::member(&item, &xs)
}

pub fn list_sorted<T: Clone + Key>(xs: List<T>) -> List<T> {
    crate::lists::list_sorted(&xs)
}

pub fn list_map<T: Clone, U, E>(
    xs: List<T>,
    f: Func<dyn Fn(T) -> Result<U, E>>,
) -> Result<List<U>, E> {
    crate::lists::list_map(&xs, &*f.0)
}

pub fn list_filter<T: Clone, E>(
    xs: List<T>,
    keep: Func<dyn Fn(T) -> Result<bool, E>>,
) -> Result<List<T>, E> {
    crate::lists::list_filter(&xs, &*keep.0)
}

pub fn list_fold<T: Clone, A, E>(
    xs: List<T>,
    start: A,
    f: Func<dyn Fn(A, T) -> Result<A, E>>,
) -> Result<A, E> {
    crate::lists::list_fold(&xs, start, &*f.0)
}

pub fn list_any<T: Clone, E>(
    xs: List<T>,
    test: Func<dyn Fn(T) -> Result<bool, E>>,
) -> Result<bool, E> {
    crate::lists::list_any(&xs, &*test.0)
}

pub fn list_all<T: Clone, E>(
    xs: List<T>,
    test: Func<dyn Fn(T) -> Result<bool, E>>,
) -> Result<bool, E> {
    crate::lists::list_all(&xs, &*test.0)
}

pub fn list_find<T: Clone, E>(
    xs: List<T>,
    test: Func<dyn Fn(T) -> Result<bool, E>>,
) -> Result<Option<T>, E> {
    crate::lists::list_find(&xs, &*test.0)
}

pub fn list_sorted_by<T: Clone, K: Key, E>(
    xs: List<T>,
    key: Func<dyn Fn(T) -> Result<K, E>>,
) -> Result<List<T>, E> {
    crate::lists::list_sorted_by(&xs, &*key.0)
}

/// `d | other`.
pub fn dict_merge<K: PartialEq + Nullable + Clone, V: Clone>(
    a: Dict<K, V>,
    b: Dict<K, V>,
) -> Dict<K, V> {
    a.merge(&b)
}

/// `d[k]` and `d.get(k)`; the generic value type is flattened by the caller.
pub fn dict_get<K: PartialEq + Nullable + Clone, V: Clone>(d: Dict<K, V>, k: K) -> Option<V> {
    d.get(&k)
}

pub fn dict_has<K: PartialEq + Nullable, V>(d: Dict<K, V>, k: K) -> bool {
    d.contains(&k)
}

pub fn dict_len<K, V>(d: Dict<K, V>) -> i64 {
    d.len()
}

pub fn dict_set<K: PartialEq + Nullable + Clone, V: Clone>(
    d: Dict<K, V>,
    k: K,
    v: V,
) -> Dict<K, V> {
    d.set(k, v)
}

pub fn dict_without<K: PartialEq + Nullable + Clone, V: Clone>(d: Dict<K, V>, k: K) -> Dict<K, V> {
    d.without(&k)
}

pub fn dict_keys<K: PartialEq + Nullable + Clone, V: Clone>(d: Dict<K, V>) -> List<K> {
    d.keys()
}

pub fn dict_values<K: PartialEq + Nullable + Clone, V: Clone>(d: Dict<K, V>) -> List<V> {
    d.values()
}

pub fn dict_items<K: PartialEq + Nullable + Clone, V: Clone>(d: Dict<K, V>) -> List<(K, V)> {
    d.items()
}

pub fn dict_keys_iter<K: PartialEq + Nullable + Clone + 'static, V: Clone>(
    d: Dict<K, V>,
) -> Iter<K> {
    Iter::of_list(d.keys())
}

/// `print(x)`: the value's text, then a newline.
pub fn show_line<T: crate::Show>(x: T) {
    crate::print(&[&x]);
}

/// `print(xs)` on a list: `[1, 'a']`.
pub fn list_text<T: crate::Show>(xs: List<T>) -> crate::Str {
    crate::to_str(&xs)
}

pub fn dict_text<K: crate::Show, V: crate::Show>(d: Dict<K, V>) -> crate::Str {
    crate::to_str(&d)
}

/// `sum(xs)` on `list[int]`: `0` for an empty list; traps on overflow.
pub fn int_sum_at(xs: List<i64>, loc: &crate::Loc) -> i64 {
    crate::lists::sum_int(&xs, loc)
}

/// `sum(xs)` on `list[float]`.
pub fn float_sum(xs: List<f64>) -> f64 {
    crate::lists::sum_float(&xs)
}

/// `max(xs)`: `None` for an empty list. Like Python, the first element that
/// no later one is greater than (`>`), so `nan` behaves as it does there.
pub fn list_max<T: Clone + PartialOrd>(xs: List<T>) -> Option<T> {
    let mut it = xs.as_slice().iter();
    let mut best = it.next()?;
    for x in it {
        if x > best {
            best = x;
        }
    }
    Some(best.clone())
}

/// `min(xs)`: `None` for an empty list; see [`list_max`].
pub fn list_min<T: Clone + PartialOrd>(xs: List<T>) -> Option<T> {
    let mut it = xs.as_slice().iter();
    let mut best = it.next()?;
    for x in it {
        if x < best {
            best = x;
        }
    }
    Some(best.clone())
}

/// `[start, ..., stop - 1]`, empty when `stop <= start`.
pub fn list_range(start: i64, stop: i64) -> List<i64> {
    crate::lists::range(start, stop)
}
