use super::*;

impl<'a> Lexer<'a> {
    pub(super) fn number_from_dot(&mut self) {
        let start = self.pos;
        self.bump();
        self.digits(10);
        self.exponent();
        self.error(
            start,
            self.pos,
            "a float literal needs a digit before the `.`, as in `0.5`",
        );
        self.push(TokenKind::Error, start, self.pos);
    }

    /// Consume digits (and `_` separators) in `radix`; returns whether any
    /// digit was consumed.
    pub(super) fn digits(&mut self, radix: u32) -> bool {
        let mut any = false;
        while let Some(c) = self.peek() {
            if c.is_digit(radix) {
                any = true;
            } else if c != '_' {
                break;
            }
            self.bump();
        }
        any
    }

    pub(super) fn exponent(&mut self) -> bool {
        if matches!(self.peek(), Some('e' | 'E')) {
            let sign = matches!(self.peek_at(1), Some('+' | '-'));
            let digit_at = if sign { 2 } else { 1 };
            if self.peek_at(digit_at).is_some_and(|c| c.is_ascii_digit()) {
                self.bump();
                if sign {
                    self.bump();
                }
                self.digits(10);
                return true;
            }
        }
        false
    }

    pub(super) fn number(&mut self) {
        let start = self.pos;
        let radix = match (self.peek(), self.peek_at(1)) {
            (Some('0'), Some('x' | 'X')) => 16,
            (Some('0'), Some('o' | 'O')) => 8,
            (Some('0'), Some('b' | 'B')) => 2,
            _ => 10,
        };
        let mut is_float = false;
        if radix != 10 {
            self.bump();
            self.bump();
            if !self.digits(radix) {
                self.error(start, self.pos, "this number literal has no digits");
                self.push(TokenKind::Error, start, self.pos);
                return;
            }
        } else {
            self.digits(10);
            if self.peek() == Some('.') && self.peek_at(1).is_some_and(|c| c.is_ascii_digit()) {
                is_float = true;
                self.bump();
                self.digits(10);
            }
            is_float |= self.exponent();
        }
        // A name glued to a number (`12abc`) is one malformed token.
        if self.peek().is_some_and(|c| c == '_' || c.is_alphanumeric()) {
            while self.peek().is_some_and(|c| c == '_' || c.is_alphanumeric()) {
                self.bump();
            }
            let text = &self.src[start..self.pos];
            self.error(start, self.pos, format!("invalid number literal `{text}`"));
            self.push(TokenKind::Error, start, self.pos);
            return;
        }
        let raw = &self.src[start..self.pos];
        if let Some(message) = literal_mistake(raw, radix, is_float) {
            let d = Diagnostic::error(self.span(start, self.pos), message);
            let d = if message == LEADING_ZEROS {
                d
            } else {
                d.with_note("a `_` in a number goes between two digits, as in `1_000`")
            };
            self.report(d);
            self.push(TokenKind::Error, start, self.pos);
            return;
        }
        let text: String = raw.chars().filter(|&c| c != '_').collect();
        if is_float {
            match text.parse::<f64>() {
                Ok(v) if v.is_finite() => self.push(TokenKind::Float(v), start, self.pos),
                _ => {
                    self.error(
                        start,
                        self.pos,
                        "this float literal is too large for a 64-bit `float`",
                    );
                    self.push(TokenKind::Error, start, self.pos);
                }
            }
            return;
        }
        let digits = if radix == 10 { &text[..] } else { &text[2..] };
        match i64::from_str_radix(digits, radix) {
            Ok(v) => self.push(TokenKind::Int(v), start, self.pos),
            Err(_) if radix == 10 && digits == "9223372036854775808" => {
                self.push(TokenKind::IntMinMagnitude, start, self.pos)
            }
            Err(_) => {
                self.report(
                    Diagnostic::error(self.span(start, self.pos), INT_TOO_LARGE)
                        .with_note(int_too_large_note()),
                );
                self.push(TokenKind::Error, start, self.pos);
            }
        }
    }
}

/// The message for an integer literal that doesn't fit in an `int`.
pub(crate) const INT_TOO_LARGE: &str = "this integer literal is too large for a 64-bit `int`";

const LEADING_ZEROS: &str = "leading zeros in decimal integer literals are not permitted; use an 0o prefix for octal integers";

/// What is wrong with the number literal `raw` (in `radix`, already lexed
/// as one token), by Python's rules: a `_` must sit between two digits (or
/// right after a `0x`/`0o`/`0b` prefix), and a decimal integer other than
/// zero can't start with `0`.
fn literal_mistake(raw: &str, radix: u32, is_float: bool) -> Option<&'static str> {
    let b = raw.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if c != b'_' {
            continue;
        }
        let digit = |j: usize| b.get(j).is_some_and(|&d| (d as char).is_digit(radix));
        let after_prefix = radix != 10 && i == 2;
        if !(i > 0 && (digit(i - 1) || after_prefix) && digit(i + 1)) {
            return Some(match radix {
                16 => "invalid hexadecimal literal",
                8 => "invalid octal literal",
                2 => "invalid binary literal",
                _ => "invalid decimal literal",
            });
        }
    }
    if radix == 10 && !is_float && b[0] == b'0' && b.iter().any(|&c| matches!(c, b'1'..=b'9')) {
        return Some(LEADING_ZEROS);
    }
    None
}

pub(crate) fn int_too_large_note() -> String {
    format!("the largest `int` is {}", i64::MAX)
}
