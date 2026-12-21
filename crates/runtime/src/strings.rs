use crate::iter::Iter;
use crate::{out_of_memory, List, Loc, Str};

pub fn str_concat(a: Str, b: Str) -> Str {
    let mut s = String::with_capacity(a.len() + b.len());
    s.push_str(&a);
    s.push_str(&b);
    Str::from(s)
}

/// `s * n`: `s` repeated `n` times; `n <= 0` or an empty `s` gives `""`. A
/// result that overflows or can't be allocated traps at `loc`.
pub fn str_repeat_at(s: Str, n: i64, loc: &Loc) -> Str {
    if n <= 0 || s.is_empty() {
        return Str::from(String::new());
    }
    let Some(total) = s.len().checked_mul(n as usize) else {
        crate::trap("out of memory", loc);
    };
    let mut out = String::new();
    if out.try_reserve_exact(total).is_err() {
        out_of_memory();
    }
    for _ in 0..n {
        out.push_str(&s);
    }
    Str::from(out)
}

/// `join(parts, sep)`: one allocation, no recursion.
pub fn str_join(parts: List<Str>, sep: Str) -> Str {
    let mut len = 0usize;
    for p in parts.as_slice().iter() {
        len += p.len();
    }
    len += sep.len() * parts.as_slice().len().saturating_sub(1);
    let mut out = String::with_capacity(len);
    for (i, p) in parts.as_slice().iter().enumerate() {
        if i > 0 {
            out.push_str(&sep);
        }
        out.push_str(p);
    }
    Str::from(out)
}

/// `chars(s)`: one single-code-point string per code point.
pub fn str_chars(s: Str) -> List<Str> {
    s.chars().map(|c| Str::from(c.to_string())).collect()
}

/// `split(s, sep)`: Python's `s.split(sep)`; an empty `sep` gives `chars(s)`.
pub fn str_split(s: Str, sep: Str) -> List<Str> {
    if sep.is_empty() {
        return str_chars(s);
    }
    s.split(&*sep).map(Str::from).collect()
}

/// `parse_int(s)`: optional sign, then ASCII digits only. `None` if it isn't
/// one or doesn't fit in an `int`.
pub fn parse_int(s: Str) -> Option<i64> {
    let digits = s.strip_prefix(['-', '+']).unwrap_or(&s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i64>().ok()
}

/// `strip(s)`: removes leading and trailing Unicode `White_Space`. Unlike
/// Python it keeps the ASCII separators U+001C..U+001F.
pub fn str_strip(s: Str) -> Str {
    Str::from(s.trim())
}

/// `s.contains(needle)`: true if `needle` occurs in `s`; an empty needle always does.
pub fn str_contains(s: Str, needle: Str) -> bool {
    s.contains(&*needle)
}

/// `s.startswith(prefix)`: an empty prefix always matches.
pub fn str_startswith(s: Str, prefix: Str) -> bool {
    s.starts_with(&*prefix)
}

/// `s.endswith(suffix)`: an empty suffix always matches.
pub fn str_endswith(s: Str, suffix: Str) -> bool {
    s.ends_with(&*suffix)
}

/// `s.lower()`: full Unicode lowercase.
pub fn str_lower(s: Str) -> Str {
    Str::from(s.to_lowercase())
}

/// `len(s)`: the number of Unicode code points, as in Python.
pub fn str_len(s: Str) -> i64 {
    s.chars().count() as i64
}

/// `s.upper()`: full Unicode uppercase.
pub fn str_upper(s: Str) -> Str {
    Str::from(s.to_uppercase())
}

/// `s.replace(old, new)`: every occurrence; an empty `old` goes between every
/// character, as in Python.
pub fn str_replace(s: Str, old: Str, new: Str) -> Str {
    Str::from(s.replace(&*old, &new))
}

/// `s.removeprefix(prefix)`.
pub fn str_removeprefix(s: Str, prefix: Str) -> Str {
    Str::from(s.strip_prefix(&*prefix).unwrap_or(&s))
}

/// `s.removesuffix(suffix)`.
pub fn str_removesuffix(s: Str, suffix: Str) -> Str {
    Str::from(s.strip_suffix(&*suffix).unwrap_or(&s))
}

/// `s.find(x)`: the code point index of the first occurrence, `None` if absent.
pub fn str_find(s: Str, x: Str) -> Option<i64> {
    let at = s.find(&*x)?;
    Some(s[..at].chars().count() as i64)
}

/// `s[lo:hi]` by code point.
pub fn str_slice(s: Str, lo: Option<i64>, hi: Option<i64>) -> Str {
    let (lo, hi) = crate::lists::clamp_bounds(s.chars().count(), lo, hi);
    s.chars().skip(lo).take(hi - lo).collect::<String>().into()
}

/// `s[i]`: the one-character string at code point `i`, `None` outside the string.
pub fn str_nth(s: Str, i: i64) -> Option<Str> {
    let i = usize::try_from(i).ok()?;
    s.chars().nth(i).map(|c| Str::from(c.to_string()))
}

/// `Iterable.items` of a string: one string per code point, restartable.
pub fn str_items(s: Str) -> Iter<Str> {
    Iter::of_list(str_chars(s))
}
