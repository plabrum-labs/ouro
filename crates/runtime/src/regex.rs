//! A small whole-string regex engine for the `checks` library.
//!
//! Syntax: literals, `.`, `[...]` and `[^...]` (ranges, `\d \w \s`), `\d \w
//! \s`, `\` before ASCII punctuation, postfix `* + ?`, groups and `|`.
//! Everything else is an invalid pattern. `\d \w \s` are ASCII-only; all
//! other matching works on chars (code points).
//!
//! A pattern is parsed into a tree, compiled to a tiny program, and run by
//! tracking the set of live states, so matching never backtracks and takes
//! time proportional to `len(s) * len(pattern)`.

use crate::Str;

// ----- syntax tree -----------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum ClassItem {
    Range(char, char),
    Digit,
    Word,
    Space,
}

impl ClassItem {
    fn contains(self, c: char) -> bool {
        match self {
            ClassItem::Range(lo, hi) => lo <= c && c <= hi,
            ClassItem::Digit => c.is_ascii_digit(),
            ClassItem::Word => c.is_ascii_alphanumeric() || c == '_',
            ClassItem::Space => matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c'),
        }
    }
}

#[derive(Debug)]
enum Node {
    Empty,
    Char(char),
    Any,
    Class {
        items: Vec<ClassItem>,
        negated: bool,
    },
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Star(Box<Node>),
    Plus(Box<Node>),
    Opt(Box<Node>),
}

// ----- parser ----------------------------------------------------------------

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn alt(&mut self) -> Result<Node, String> {
        let mut branches = vec![self.concat()?];
        while self.peek() == Some('|') {
            self.pos += 1;
            branches.push(self.concat()?);
        }
        Ok(if branches.len() == 1 {
            branches.remove(0)
        } else {
            Node::Alt(branches)
        })
    }

    fn concat(&mut self) -> Result<Node, String> {
        let mut parts = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            parts.push(self.repeated()?);
        }
        Ok(match parts.len() {
            0 => Node::Empty,
            1 => parts.remove(0),
            _ => Node::Concat(parts),
        })
    }

    fn repeated(&mut self) -> Result<Node, String> {
        let atom = self.atom()?;
        let Some(q) = self.peek().filter(|c| matches!(c, '*' | '+' | '?')) else {
            return Ok(atom);
        };
        self.pos += 1;
        match self.peek() {
            Some('?') => return Err("lazy quantifiers are not supported".into()),
            Some('*' | '+') => return Err("nothing to repeat".into()),
            _ => {}
        }
        let inner = Box::new(atom);
        Ok(match q {
            '*' => Node::Star(inner),
            '+' => Node::Plus(inner),
            _ => Node::Opt(inner),
        })
    }

    fn atom(&mut self) -> Result<Node, String> {
        let c = self.peek().ok_or("unexpected end of pattern")?;
        self.pos += 1;
        match c {
            '*' | '+' | '?' => Err("nothing to repeat".into()),
            '{' | '}' => Err("`{` and `}` are not supported".into()),
            '^' | '$' => Err(format!(
                "`{c}` is not supported (matching is always whole-string)"
            )),
            '.' => Ok(Node::Any),
            '(' => {
                let inner = self.alt()?;
                if self.peek() != Some(')') {
                    return Err("unbalanced `(`".into());
                }
                self.pos += 1;
                Ok(inner)
            }
            ')' => Err("unbalanced `)`".into()),
            '[' => self.class(),
            '\\' => match self.escape()? {
                Escaped::Literal(c) => Ok(Node::Char(c)),
                Escaped::Class(item) => Ok(Node::Class {
                    items: vec![item],
                    negated: false,
                }),
            },
            c => Ok(Node::Char(c)),
        }
    }

    /// After a `\`: a class escape or an escaped punctuation character.
    fn escape(&mut self) -> Result<Escaped, String> {
        let c = self.peek().ok_or("pattern ends with `\\`")?;
        self.pos += 1;
        match c {
            'd' => Ok(Escaped::Class(ClassItem::Digit)),
            'w' => Ok(Escaped::Class(ClassItem::Word)),
            's' => Ok(Escaped::Class(ClassItem::Space)),
            c if c.is_ascii_punctuation() => Ok(Escaped::Literal(c)),
            c => Err(format!("unsupported escape `\\{c}`")),
        }
    }

    /// After a `[`.
    fn class(&mut self) -> Result<Node, String> {
        let negated = self.peek() == Some('^');
        if negated {
            self.pos += 1;
        }
        let mut items = Vec::new();
        loop {
            let c = self.peek().ok_or("unbalanced `[`")?;
            self.pos += 1;
            if c == ']' {
                break;
            }
            let lo = match c {
                '^' | '$' => {
                    return Err(format!(
                        "`{c}` is not supported (matching is always whole-string)"
                    ));
                }
                '\\' => match self.escape()? {
                    Escaped::Class(item) => {
                        if self.peek() == Some('-') && self.chars.get(self.pos + 1) != Some(&']') {
                            return Err("bad range".into());
                        }
                        items.push(item);
                        continue;
                    }
                    Escaped::Literal(c) => c,
                },
                c => c,
            };
            let is_range =
                self.peek() == Some('-') && self.chars.get(self.pos + 1).is_some_and(|&n| n != ']');
            if !is_range {
                items.push(ClassItem::Range(lo, lo));
                continue;
            }
            self.pos += 1; // the `-`
            let hi = match self.peek() {
                Some('\\') => {
                    self.pos += 1;
                    match self.escape()? {
                        Escaped::Literal(c) => c,
                        Escaped::Class(_) => return Err("bad range".into()),
                    }
                }
                Some(c) => {
                    self.pos += 1;
                    c
                }
                None => return Err("unbalanced `[`".into()),
            };
            if hi < lo {
                return Err(format!("bad range `{lo}-{hi}`"));
            }
            items.push(ClassItem::Range(lo, hi));
        }
        if items.is_empty() {
            return Err("empty character class".into());
        }
        Ok(Node::Class { items, negated })
    }
}

enum Escaped {
    Literal(char),
    Class(ClassItem),
}

fn parse(pattern: &str) -> Result<Node, String> {
    let mut p = Parser {
        chars: pattern.chars().collect(),
        pos: 0,
    };
    let node = p.alt()?;
    if p.peek().is_some() {
        // `alt` only stops early at a `)` that has no opening `(`.
        return Err("unbalanced `)`".into());
    }
    Ok(node)
}

// ----- program ---------------------------------------------------------------

enum Inst {
    Char(char),
    Any,
    Class(Vec<ClassItem>, bool),
    Split(usize, usize),
    Jmp(usize),
    Match,
}

fn emit(node: &Node, prog: &mut Vec<Inst>) {
    match node {
        Node::Empty => {}
        Node::Char(c) => prog.push(Inst::Char(*c)),
        Node::Any => prog.push(Inst::Any),
        Node::Class { items, negated } => prog.push(Inst::Class(items.clone(), *negated)),
        Node::Concat(parts) => parts.iter().for_each(|n| emit(n, prog)),
        Node::Alt(branches) => {
            let mut jumps = Vec::new();
            for (i, b) in branches.iter().enumerate() {
                if i + 1 < branches.len() {
                    let split = prog.len();
                    prog.push(Inst::Split(split + 1, 0));
                    emit(b, prog);
                    jumps.push(prog.len());
                    prog.push(Inst::Jmp(0));
                    let next = prog.len();
                    prog[split] = Inst::Split(split + 1, next);
                } else {
                    emit(b, prog);
                }
            }
            let end = prog.len();
            for j in jumps {
                prog[j] = Inst::Jmp(end);
            }
        }
        Node::Star(inner) => {
            let split = prog.len();
            prog.push(Inst::Split(split + 1, 0));
            emit(inner, prog);
            prog.push(Inst::Jmp(split));
            prog[split] = Inst::Split(split + 1, prog.len());
        }
        Node::Plus(inner) => {
            let start = prog.len();
            emit(inner, prog);
            prog.push(Inst::Split(start, prog.len() + 1));
        }
        Node::Opt(inner) => {
            let split = prog.len();
            prog.push(Inst::Split(split + 1, 0));
            emit(inner, prog);
            prog[split] = Inst::Split(split + 1, prog.len());
        }
    }
}

/// Add `pc` and everything reachable from it without consuming a char.
fn add_state(prog: &[Inst], pc: usize, set: &mut Vec<usize>, seen: &mut [bool]) {
    if seen[pc] {
        return;
    }
    seen[pc] = true;
    match prog[pc] {
        Inst::Jmp(t) => add_state(prog, t, set, seen),
        Inst::Split(a, b) => {
            add_state(prog, a, set, seen);
            add_state(prog, b, set, seen);
        }
        _ => set.push(pc),
    }
}

/// Whether the whole of `s` matches `pattern`; `Err` holds the reason the
/// pattern is invalid.
pub fn try_full_match(s: &str, pattern: &str) -> Result<bool, String> {
    let tree = parse(pattern)?;
    let mut prog = Vec::new();
    emit(&tree, &mut prog);
    prog.push(Inst::Match);

    let mut current: Vec<usize> = Vec::new();
    let mut seen = vec![false; prog.len()];
    add_state(&prog, 0, &mut current, &mut seen);
    for c in s.chars() {
        let mut next: Vec<usize> = Vec::new();
        seen.fill(false);
        for &pc in &current {
            let ok = match &prog[pc] {
                Inst::Char(x) => *x == c,
                Inst::Any => true,
                Inst::Class(items, negated) => items.iter().any(|i| i.contains(c)) != *negated,
                _ => false,
            };
            if ok {
                add_state(&prog, pc + 1, &mut next, &mut seen);
            }
        }
        current = next;
        if current.is_empty() {
            return Ok(false);
        }
    }
    Ok(current.iter().any(|&pc| matches!(prog[pc], Inst::Match)))
}

/// The message for an invalid pattern.
pub fn invalid_pattern_message(pattern: &str, reason: &str) -> String {
    format!("invalid pattern \"{pattern}\": {reason}")
}

/// `None` when `pattern` is invalid.
pub fn try_match(s: Str, pattern: Str) -> Option<bool> {
    try_full_match(&s, &pattern).ok()
}

/// The message of `InvalidPattern` for an invalid `pattern`; empty for a valid one.
pub fn pattern_problem(pattern: Str) -> Str {
    match try_full_match("", &pattern) {
        Err(reason) => Str::from(invalid_pattern_message(&pattern, &reason)),
        Ok(_) => Str::from(""),
    }
}
