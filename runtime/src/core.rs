//! The functions `core.ouro` declares with `extern def`.

use crate::List;

pub use crate::arith::*;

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
