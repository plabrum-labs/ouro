use crate::{overflow, trap, Loc};

// ----- int arithmetic -------------------------------------------------------

#[inline]
pub fn add(a: i64, b: i64, loc: &Loc) -> i64 {
    a.checked_add(b).unwrap_or_else(|| overflow(loc))
}

#[inline]
pub fn sub(a: i64, b: i64, loc: &Loc) -> i64 {
    a.checked_sub(b).unwrap_or_else(|| overflow(loc))
}

#[inline]
pub fn mul(a: i64, b: i64, loc: &Loc) -> i64 {
    a.checked_mul(b).unwrap_or_else(|| overflow(loc))
}

#[inline]
pub fn neg(a: i64, loc: &Loc) -> i64 {
    a.checked_neg().unwrap_or_else(|| overflow(loc))
}

/// Floor division, as in Python. `None` on a zero divisor or overflow.
pub(crate) fn floor_div(a: i64, b: i64) -> Option<i64> {
    let q = a.checked_div(b)?;
    if a % b != 0 && ((a < 0) != (b < 0)) {
        Some(q - 1)
    } else {
        Some(q)
    }
}

/// `a // b`: floor division; traps on a zero divisor or overflow
/// (`-9223372036854775808 // -1`).
#[inline]
pub fn floordiv(a: i64, b: i64, loc: &Loc) -> i64 {
    if b == 0 {
        trap("division by zero", loc);
    }
    floor_div(a, b).unwrap_or_else(|| overflow(loc))
}

/// `a % b`: the remainder has the sign of the divisor, as in Python; traps
/// on a zero divisor.
#[inline]
pub fn modulo(a: i64, b: i64, loc: &Loc) -> i64 {
    if b == 0 {
        trap("modulo by zero", loc);
    }
    floor_mod(a, b)
}

/// Floor remainder for a non-zero `b`; never overflows (`MIN % -1 == 0`).
pub(crate) fn floor_mod(a: i64, b: i64) -> i64 {
    if b == -1 {
        return 0;
    }
    let r = a % b;
    if r != 0 && ((r < 0) != (b < 0)) {
        r + b
    } else {
        r
    }
}

/// `a ** b` on `int`: traps on a negative exponent or overflow.
pub fn pow(a: i64, b: i64, loc: &Loc) -> i64 {
    if b < 0 {
        trap("negative exponent in `**` on `int`", loc);
    }
    match a {
        0 => i64::from(b == 0),
        1 => 1,
        -1 => {
            if b % 2 == 0 {
                1
            } else {
                -1
            }
        }
        _ => u32::try_from(b)
            .ok()
            .and_then(|e| a.checked_pow(e))
            .unwrap_or_else(|| overflow(loc)),
    }
}

pub fn checked_add(a: i64, b: i64) -> Option<i64> {
    a.checked_add(b)
}

pub fn checked_sub(a: i64, b: i64) -> Option<i64> {
    a.checked_sub(b)
}

pub fn checked_mul(a: i64, b: i64) -> Option<i64> {
    a.checked_mul(b)
}

/// Floor division like `//`, but `None` instead of a trap.
pub fn checked_div(a: i64, b: i64) -> Option<i64> {
    floor_div(a, b)
}

/// `%` like the operator, but `None` on a zero divisor instead of a trap.
pub fn checked_mod(a: i64, b: i64) -> Option<i64> {
    if b == 0 {
        None
    } else {
        Some(floor_mod(a, b))
    }
}

/// `**` on `int`, but `None` on a negative exponent or overflow.
pub fn checked_pow(base: i64, exp: i64) -> Option<i64> {
    if exp < 0 {
        return None;
    }
    match base {
        0 => Some(i64::from(exp == 0)),
        1 => Some(1),
        -1 => Some(if exp % 2 == 0 { 1 } else { -1 }),
        _ => u32::try_from(exp).ok().and_then(|e| base.checked_pow(e)),
    }
}

// ----- conversions -----------------------------------------------------------

/// `int(x)` on a `float`: truncates toward zero, as in Python. Traps on
/// `nan` and on values outside the `int` range (an overflow).
pub fn float_to_int(x: f64, loc: &Loc) -> i64 {
    if x.is_nan() {
        trap("can't convert `nan` to `int`", loc);
    }
    let t = x.trunc();
    // -2^63 is exactly representable; 2^63 is the first value too large.
    if !(-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&t) {
        overflow(loc);
    }
    t as i64
}
