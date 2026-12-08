use crate::{add, out_of_memory, Key, Loc};
use std::rc::Rc;

// ----- lists -------------------------------------------------------------------

/// Ouro's `list[T]`: an immutable view (shared buffer, start offset, length)
/// onto a reference-counted array. Copying a list is an `Rc` increment, and
/// `rest` (the tail after the first element) is an `Rc` increment plus an
/// offset bump, so `case [x, *rest]` recursion is linear. There is no
/// mutation, so a view never needs to be materialized; building a new list
/// copies the elements it keeps.
pub struct List<T> {
    buf: Rc<[T]>,
    start: usize,
    len: usize,
}

impl<T> Clone for List<T> {
    fn clone(&self) -> Self {
        List {
            buf: self.buf.clone(),
            start: self.start,
            len: self.len,
        }
    }
}

impl<T: PartialEq> PartialEq for List<T> {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for List<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.as_slice().iter()).finish()
    }
}

impl<T> List<T> {
    fn from_rc(buf: Rc<[T]>) -> List<T> {
        let len = buf.len();
        List { buf, start: 0, len }
    }

    pub fn from_vec(v: Vec<T>) -> List<T> {
        List::from_rc(Rc::from(v))
    }

    /// `len(xs)`.
    pub fn len(&self) -> i64 {
        self.len as i64
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_slice(&self) -> &[T] {
        &self.buf[self.start..self.start + self.len]
    }

    /// Everything after the first `n` elements, sharing the buffer (empty
    /// when `n` is at least the length).
    pub fn skip(&self, n: usize) -> List<T> {
        let n = n.min(self.len);
        List {
            buf: self.buf.clone(),
            start: self.start + n,
            len: self.len - n,
        }
    }

    /// Everything after the first element, sharing the buffer.
    pub fn rest(&self) -> List<T> {
        self.skip(1)
    }

    /// The elements that dropping this list will free: the whole buffer
    /// (including any a `rest` view has skipped) when this is its last
    /// reference, and nothing when the buffer is shared. `Link::release`
    /// walks these so deep structures are freed without recursion.
    pub fn freed_on_drop(&self) -> &[T] {
        if Rc::strong_count(&self.buf) == 1 {
            &self.buf
        } else {
            &[]
        }
    }
}

impl<T: Clone> List<T> {
    /// `xs[i]`: `None` for a negative or too-large index (no Python-style
    /// negative indexing).
    pub fn get(&self, i: i64) -> Option<T> {
        usize::try_from(i)
            .ok()
            .and_then(|i| self.as_slice().get(i))
            .cloned()
    }

    /// `xs + ys`.
    pub fn concat(a: &List<T>, b: &List<T>) -> List<T> {
        if a.is_empty() {
            return b.clone();
        }
        if b.is_empty() {
            return a.clone();
        }
        a.as_slice()
            .iter()
            .chain(b.as_slice().iter())
            .cloned()
            .collect()
    }

    /// A new list of `f` applied to each element (the compiler's covariant
    /// coercions, such as `list[int]` to `list[int | None]`).
    pub fn map<U>(&self, f: impl FnMut(T) -> U) -> List<U> {
        self.as_slice().iter().cloned().map(f).collect()
    }
}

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

impl<T> FromIterator<T> for List<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> List<T> {
        List::from_rc(iter.into_iter().collect())
    }
}

/// Goes through a list by value, cloning each element (an `Rc` increment
/// at most).
pub struct ListIter<T> {
    list: List<T>,
    next: usize,
}

impl<T: Clone> Iterator for ListIter<T> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        let x = self.list.as_slice().get(self.next)?.clone();
        self.next += 1;
        Some(x)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.list.len - self.next;
        (n, Some(n))
    }
}

impl<T: Clone> IntoIterator for List<T> {
    type Item = T;
    type IntoIter = ListIter<T>;

    fn into_iter(self) -> ListIter<T> {
        ListIter {
            list: self,
            next: 0,
        }
    }
}

/// `sum(xs)` on `list[int]`: `0` for an empty list; traps on overflow.
pub fn sum_int(xs: &List<i64>, loc: &Loc) -> i64 {
    xs.as_slice().iter().fold(0, |acc, &x| add(acc, x, loc))
}

/// `sum(xs)` on `list[float]`: `0.0` for an empty list. Uses the same
/// compensated (Neumaier) summation as Python 3.12's `sum`, so results
/// match Python's: `sum([0.1] * 10)` is `1.0`.
pub fn sum_float(xs: &List<f64>) -> f64 {
    let mut total = 0.0f64;
    let mut c = 0.0f64;
    for &x in xs.as_slice().iter() {
        let t = total + x;
        if total.abs() >= x.abs() {
            c += (total - t) + x;
        } else {
            c += (x - t) + total;
        }
        total = t;
    }
    // Keep the sign of a negative zero, and don't turn an infinite or
    // overflowed sum into `nan`.
    if c != 0.0 && c.is_finite() {
        total += c;
    }
    total
}

/// `x in xs`: the first element equal to `x` (`==`), in order. Never fails.
pub fn member<T: PartialEq>(x: &T, xs: &List<T>) -> bool {
    xs.as_slice().iter().any(|y| y == x)
}

/// `max(xs)`: `None` for an empty list. Like Python, the first element that
/// no later one is greater than (`>`), so `nan` behaves as it does there.
pub fn max<T: PartialOrd + Clone>(xs: &List<T>) -> Option<T> {
    let mut it = xs.as_slice().iter();
    let mut best = it.next()?;
    for x in it {
        if x > best {
            best = x;
        }
    }
    Some(best.clone())
}

/// `min(xs)`: `None` for an empty list; see [`max`].
pub fn min<T: PartialOrd + Clone>(xs: &List<T>) -> Option<T> {
    let mut it = xs.as_slice().iter();
    let mut best = it.next()?;
    for x in it {
        if x < best {
            best = x;
        }
    }
    Some(best.clone())
}

/// `max(a, b)`: `b` if `b > a`, else `a` (so a `nan` in either place keeps `a`).
pub fn max2<T: PartialOrd>(a: T, b: T) -> T {
    if b > a {
        b
    } else {
        a
    }
}

/// `min(a, b)`: `b` if `b < a`, else `a`; see [`max2`].
pub fn min2<T: PartialOrd>(a: T, b: T) -> T {
    if b < a {
        b
    } else {
        a
    }
}

/// `range(start, stop)`: `[start, start + 1, ..., stop - 1]`, empty when
/// `stop <= start`. A list too large for memory is an out-of-memory error.
pub fn range(start: i64, stop: i64) -> List<i64> {
    let len = (i128::from(stop) - i128::from(start)).max(0);
    if len > (isize::MAX as i128) / 8 {
        out_of_memory();
    }
    (start..stop).collect()
}

/// `xs.map(f)`: `f` runs on each element in order; its first error stops the
/// method.
pub fn list_map<T: Clone, U, E>(xs: &List<T>, f: &dyn Fn(T) -> Result<U, E>) -> Result<List<U>, E> {
    let mut out = Vec::with_capacity(xs.as_slice().len());
    for x in xs.as_slice() {
        out.push(f(x.clone())?);
    }
    Ok(List::from_vec(out))
}

/// `xs.filter(f)`. A list that keeps every element is shared, not copied.
pub fn list_filter<T: Clone, E>(
    xs: &List<T>,
    f: &dyn Fn(T) -> Result<bool, E>,
) -> Result<List<T>, E> {
    let mut out = Vec::new();
    for x in xs.as_slice() {
        if f(x.clone())? {
            out.push(x.clone());
        }
    }
    if out.len() == xs.as_slice().len() {
        return Ok(xs.clone());
    }
    Ok(List::from_vec(out))
}

/// `xs.fold(init, f)`: `f(acc, x)` for each element in order.
pub fn list_fold<T: Clone, A, E>(
    xs: &List<T>,
    init: A,
    f: &dyn Fn(A, T) -> Result<A, E>,
) -> Result<A, E> {
    let mut acc = init;
    for x in xs.as_slice() {
        acc = f(acc, x.clone())?;
    }
    Ok(acc)
}

/// `xs.any(f)`: stops at the first element `f` accepts.
pub fn list_any<T: Clone, E>(xs: &List<T>, f: &dyn Fn(T) -> Result<bool, E>) -> Result<bool, E> {
    for x in xs.as_slice() {
        if f(x.clone())? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `xs.all(f)`: stops at the first element `f` rejects.
pub fn list_all<T: Clone, E>(xs: &List<T>, f: &dyn Fn(T) -> Result<bool, E>) -> Result<bool, E> {
    for x in xs.as_slice() {
        if !f(x.clone())? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `xs.find(f)`: the first element `f` accepts.
pub fn list_find<T: Clone, E>(
    xs: &List<T>,
    f: &dyn Fn(T) -> Result<bool, E>,
) -> Result<Option<T>, E> {
    for x in xs.as_slice() {
        if f(x.clone())? {
            return Ok(Some(x.clone()));
        }
    }
    Ok(None)
}

/// `xs.sorted()`: a stable sort of the elements themselves.
pub fn list_sorted<T: Clone + Key>(xs: &List<T>) -> List<T> {
    let mut v: Vec<T> = xs.as_slice().to_vec();
    v.sort_by(|a, b| a.key_cmp(b));
    List::from_vec(v)
}

/// `xs.sorted(key=f)`: `f` runs once per element, in order, before the
/// stable sort.
pub fn list_sorted_by<T: Clone, K: Key, E>(
    xs: &List<T>,
    key: &dyn Fn(T) -> Result<K, E>,
) -> Result<List<T>, E> {
    let mut keyed: Vec<(K, T)> = Vec::with_capacity(xs.as_slice().len());
    for x in xs.as_slice() {
        keyed.push((key(x.clone())?, x.clone()));
    }
    keyed.sort_by(|a, b| a.0.key_cmp(&b.0));
    Ok(keyed.into_iter().map(|(_, x)| x).collect())
}

/// The `[lo, hi)` part of a length-`len` sequence: bounds outside it clamp
/// to it (a negative one to 0), and `hi < lo` is empty.
pub(crate) fn clamp_bounds(len: usize, lo: Option<i64>, hi: Option<i64>) -> (usize, usize) {
    let clamp = |x: i64| usize::try_from(x).unwrap_or(0).min(len);
    let lo = lo.map_or(0, clamp);
    let hi = hi.map_or(len, clamp);
    (lo, hi.max(lo))
}

/// `xs[lo:hi]`: shares the buffer, so it costs nothing.
pub fn list_slice<T>(xs: &List<T>, lo: Option<i64>, hi: Option<i64>) -> List<T> {
    let (lo, hi) = clamp_bounds(xs.len, lo, hi);
    List {
        buf: xs.buf.clone(),
        start: xs.start + lo,
        len: hi - lo,
    }
}
