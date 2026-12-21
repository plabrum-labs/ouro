use crate::{out_of_memory, Date, DateTime, Dict, List, Str};
use std::fmt::Write as _;
use std::io::Write as _;

// ----- formatting ------------------------------------------------------------

/// Python-style text for a value, as `print`, `str(...)` and f-strings show
/// it.
pub trait Show {
    fn show(&self, out: &mut String);

    /// The text inside a container: like `show`, but strings are quoted.
    fn repr(&self, out: &mut String) {
        self.show(out);
    }
}

impl Show for i64 {
    fn show(&self, out: &mut String) {
        let _ = write!(out, "{self}");
    }
}

impl Show for bool {
    fn show(&self, out: &mut String) {
        out.push_str(if *self { "True" } else { "False" });
    }
}

impl Show for f64 {
    fn show(&self, out: &mut String) {
        format_float(*self, out);
    }
}

impl Show for Str {
    fn show(&self, out: &mut String) {
        out.push_str(self);
    }

    fn repr(&self, out: &mut String) {
        let quote = if self.contains('\'') && !self.contains('"') {
            '"'
        } else {
            '\''
        };
        out.push(quote);
        for c in self.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if c == quote => {
                    out.push('\\');
                    out.push(c);
                }
                c if c < ' ' || c == '\x7f' => {
                    let _ = write!(out, "\\x{:02x}", c as u32);
                }
                c => out.push(c),
            }
        }
        out.push(quote);
    }
}

impl Show for () {
    fn show(&self, out: &mut String) {
        out.push_str("None");
    }
}

impl<T: Show> Show for Option<T> {
    fn show(&self, out: &mut String) {
        match self {
            Some(v) => v.show(out),
            None => out.push_str("None"),
        }
    }

    fn repr(&self, out: &mut String) {
        match self {
            Some(v) => v.repr(out),
            None => out.push_str("None"),
        }
    }
}

impl<T: Show> Show for List<T> {
    fn show(&self, out: &mut String) {
        out.push('[');
        for (i, x) in self.as_slice().iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            x.repr(out);
        }
        out.push(']');
    }
}

impl<K: Show, V: Show> Show for Dict<K, V> {
    fn show(&self, out: &mut String) {
        out.push('{');
        for (i, (k, v)) in self.entries().iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            k.repr(out);
            out.push_str(": ");
            v.repr(out);
        }
        out.push('}');
    }
}

macro_rules! show_tuples {
    ($(($($t:ident $i:tt),+))+) => {
        $(impl<$($t: Show),+> Show for ($($t,)+) {
            fn show(&self, out: &mut String) {
                out.push('(');
                let mut first = true;
                $(
                    if !std::mem::take(&mut first) {
                        out.push_str(", ");
                    }
                    self.$i.repr(out);
                )+
                out.push(')');
            }
        })+
    };
}
show_tuples! {
    (A 0)
    (A 0, B 1)
    (A 0, B 1, C 2)
    (A 0, B 1, C 2, D 3)
    (A 0, B 1, C 2, D 3, E 4)
    (A 0, B 1, C 2, D 3, E 4, F 5)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7)
}

impl Show for Date {
    fn show(&self, out: &mut String) {
        let _ = write!(out, "{:04}-{:02}-{:02}", self.year, self.month, self.day);
    }
}

impl Show for DateTime {
    fn show(&self, out: &mut String) {
        out.push_str(&self.iso());
    }
}

/// A checked f-string format spec `[<|>][0][width][,]`. The
/// compiler has already resolved the default alignment and rejected every
/// combination Python would format differently.
pub struct Spec {
    /// Pad on the right (left-align) instead of on the left.
    pub left: bool,
    /// Pad with zeros between the sign and the digits.
    pub zero: bool,
    /// The minimum width in Unicode code points.
    pub width: u64,
    /// A comma every three digits (the value's text is an `int`'s).
    pub grouping: bool,
    /// Digits after the decimal point, used by [`show_spec_fixed`] (`.Nf`).
    pub precision: u32,
}

/// `{x:.Nf}`: a float rounded to `precision` decimals from its exact binary
/// value (ties to even), as Python does. `nan`/`inf` are lowercase.
pub fn show_spec_fixed(x: &f64, spec: &Spec, out: &mut String) {
    let text = if x.is_nan() {
        "nan".to_string()
    } else if x.is_infinite() {
        if *x < 0.0 { "-inf" } else { "inf" }.to_string()
    } else {
        format!("{:.*}", spec.precision as usize, x)
    };
    let len = text.chars().count() as u64;
    let pad = usize::try_from(spec.width.saturating_sub(len)).unwrap_or(usize::MAX);
    if out.try_reserve(pad.saturating_add(text.len())).is_err() {
        out_of_memory();
    }
    if !spec.left {
        out.extend(std::iter::repeat_n(' ', pad));
    }
    out.push_str(&text);
    if spec.left {
        out.extend(std::iter::repeat_n(' ', pad));
    }
}

/// `{x:spec}`: the value's text, grouped and padded exactly as Python's
/// `format(x, spec)` does for the subset [`Spec`] allows.
pub fn show_spec<T: Show + ?Sized>(x: &T, spec: &Spec, out: &mut String) {
    let mut text = String::new();
    x.show(&mut text);
    let (sign, digits) = match text.strip_prefix('-') {
        Some(d) => ("-", d),
        None => ("", text.as_str()),
    };
    let body = if spec.grouping {
        group_thousands(digits)
    } else {
        digits.to_string()
    };
    let len = (sign.len() + body.chars().count()) as u64;
    let pad = usize::try_from(spec.width.saturating_sub(len)).unwrap_or(usize::MAX);
    if out.try_reserve(pad.saturating_add(text.len() + 1)).is_err() {
        out_of_memory();
    }
    if spec.zero {
        out.push_str(sign);
        out.extend(std::iter::repeat_n('0', pad));
        out.push_str(&body);
    } else {
        if !spec.left {
            out.extend(std::iter::repeat_n(' ', pad));
        }
        out.push_str(sign);
        out.push_str(&body);
        if spec.left {
            out.extend(std::iter::repeat_n(' ', pad));
        }
    }
}

/// `"1234567"` -> `"1,234,567"`.
fn group_thousands(digits: &str) -> String {
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A float the way Python's `repr` writes it: the shortest digits that read
/// back as the same value, in fixed notation when the decimal exponent is in
/// `-4..16` (`0.0001`, `1e+16`, `1.5e-05`), always with a `.0` or exponent.
pub fn format_float(x: f64, out: &mut String) {
    if x.is_nan() {
        out.push_str("nan");
        return;
    }
    if x.is_infinite() {
        out.push_str(if x < 0.0 { "-inf" } else { "inf" });
        return;
    }
    // Rust's `{:e}` gives the shortest round-trip digits: `-1.2345e4`.
    let sci = format!("{x:e}");
    let (mantissa, exp) = sci.split_once('e').expect("`{:e}` has an exponent");
    let exp: i32 = exp.parse().expect("exponent is an integer");
    let (neg, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => (true, m),
        None => (false, mantissa),
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    if neg {
        out.push('-');
    }
    if (-4..16).contains(&exp) {
        let point = exp + 1; // digits before the decimal point
        if point <= 0 {
            out.push_str("0.");
            out.extend(std::iter::repeat_n('0', (-point) as usize));
            out.push_str(&digits);
        } else {
            let point = point as usize;
            if digits.len() <= point {
                out.push_str(&digits);
                out.extend(std::iter::repeat_n('0', point - digits.len()));
                out.push_str(".0");
            } else {
                out.push_str(&digits[..point]);
                out.push('.');
                out.push_str(&digits[point..]);
            }
        }
    } else {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        let _ = write!(
            out,
            "e{}{:02}",
            if exp < 0 { '-' } else { '+' },
            exp.unsigned_abs()
        );
    }
}

/// `str(x)`.
pub fn to_str<T: Show>(x: &T) -> Str {
    let mut s = String::new();
    x.show(&mut s);
    Str::from(s)
}

/// `print(a, b, ...)`: the values separated by spaces, then a newline.
pub fn print(args: &[&dyn Show]) {
    let mut s = String::new();
    for (i, a) in args.iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        a.show(&mut s);
    }
    s.push('\n');
    // A closed pipe (`ouro run prog | head`) isn't the program's error.
    if crate::stdout_reserved() {
        let _ = std::io::stderr().lock().write_all(s.as_bytes());
    } else {
        let _ = std::io::stdout().lock().write_all(s.as_bytes());
    }
}
