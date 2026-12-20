//! A small pretty-printing document and its printer, in the style of
//! Wadler's "prettier printer" (and Prettier/Ruff's IR).
//!
//! A [`Doc::Group`] is printed flat (every [`Doc::Line`] as a space, every
//! [`Doc::SoftLine`] as nothing) if it fits in the remaining width;
//! otherwise every line break directly inside it is taken. A group that
//! contains a hard line break or a comment can never be flat.

#[derive(Debug)]
pub enum Doc {
    /// Text without newlines.
    Text(String),
    /// Text printed exactly as given: newlines inside get no indentation,
    /// and the column becomes the length of the last line.
    Verbatim(String),
    /// A space when flat, a newline when broken.
    Line,
    /// Nothing when flat, a newline when broken.
    SoftLine,
    /// Always a newline.
    HardLine,
    /// Text printed only when the enclosing group is broken.
    IfBreak(&'static str),
    /// An end-of-line comment: printed (two spaces after the code) just
    /// before the next newline.
    LineSuffix(String),
    /// An own-line comment: starts a new line if the current one has text,
    /// and makes the next text start a new line.
    Comment(String),
    /// Children, indented one level after each newline.
    Indent(Vec<Doc>),
    Group {
        docs: Vec<Doc>,
        /// Contains a forced break, so it can never be flat.
        broken: bool,
    },
    Concat(Vec<Doc>),
}

pub fn text(s: impl Into<String>) -> Doc {
    Doc::Text(s.into())
}

pub fn group(docs: Vec<Doc>) -> Doc {
    let broken = docs.iter().any(forces_break);
    Doc::Group { docs, broken }
}

fn forces_break(doc: &Doc) -> bool {
    match doc {
        Doc::HardLine | Doc::LineSuffix(_) | Doc::Comment(_) => true,
        Doc::Indent(docs) | Doc::Concat(docs) => docs.iter().any(forces_break),
        Doc::Group { broken, .. } => *broken,
        Doc::Verbatim(s) => s.contains('\n'),
        Doc::Text(_) | Doc::Line | Doc::SoftLine | Doc::IfBreak(_) => false,
    }
}

pub const INDENT: usize = 4;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Flat,
    Break,
}

/// Print `doc` with lines at most `width` columns wide where possible.
pub fn print(doc: &Doc, width: usize) -> String {
    let mut p = Printer {
        out: String::new(),
        width,
        col: 0,
        line_has_text: false,
        pending_indent: 0,
        need_newline: false,
        suffixes: Vec::new(),
    };
    p.run(doc);
    p.flush_suffixes();
    p.out
}

struct Printer {
    out: String,
    width: usize,
    pub(crate) col: usize,
    /// Something other than indentation has been written on this line.
    line_has_text: bool,
    /// Indentation to write before the first text on this line.
    pending_indent: usize,
    /// An own-line comment was just written: the next text needs a newline.
    need_newline: bool,
    suffixes: Vec<String>,
}

type Cmd<'d> = (usize, Mode, &'d Doc);

impl Printer {
    fn run(&mut self, doc: &Doc) {
        let mut stack: Vec<Cmd> = vec![(0, Mode::Break, doc)];
        while let Some((indent, mode, doc)) = stack.pop() {
            match doc {
                Doc::Text(s) => self.text(indent, s),
                Doc::Verbatim(s) => self.verbatim(indent, s),
                Doc::Line => match mode {
                    Mode::Flat => {
                        if self.line_has_text && !self.need_newline {
                            self.text(indent, " ");
                        }
                    }
                    Mode::Break => self.newline(indent),
                },
                Doc::SoftLine => {
                    if mode == Mode::Break {
                        self.newline(indent);
                    }
                }
                Doc::HardLine => self.newline(indent),
                Doc::IfBreak(s) => {
                    if mode == Mode::Break {
                        self.text(indent, s);
                    }
                }
                Doc::LineSuffix(s) => self.suffixes.push(s.clone()),
                Doc::Comment(s) => {
                    if self.line_has_text {
                        self.newline(indent);
                    }
                    self.text(indent, s);
                    self.need_newline = true;
                }
                Doc::Indent(docs) => {
                    stack.extend(docs.iter().rev().map(|d| (indent + INDENT, mode, d)));
                }
                Doc::Concat(docs) => {
                    stack.extend(docs.iter().rev().map(|d| (indent, mode, d)));
                }
                Doc::Group { docs, broken } => {
                    // Inside a flat group everything is flat.
                    let flat = mode == Mode::Flat || !broken && self.fits(docs, &stack);
                    let m = if flat { Mode::Flat } else { Mode::Break };
                    stack.extend(docs.iter().rev().map(|d| (indent, m, d)));
                }
            }
        }
    }

    fn text(&mut self, indent: usize, s: &str) {
        if self.need_newline {
            self.newline(indent);
        }
        if !self.line_has_text {
            self.out
                .extend(std::iter::repeat_n(' ', self.pending_indent));
            self.col = self.pending_indent;
            self.line_has_text = true;
        }
        self.out.push_str(s);
        self.col += s.chars().count();
    }

    fn verbatim(&mut self, indent: usize, s: &str) {
        self.text(indent, s);
        if let Some(i) = s.rfind('\n') {
            self.col = s[i + 1..].chars().count();
        }
    }

    fn flush_suffixes(&mut self) {
        for s in std::mem::take(&mut self.suffixes) {
            if self.line_has_text {
                self.out.push_str("  ");
            } else {
                self.out
                    .extend(std::iter::repeat_n(' ', self.pending_indent));
                self.line_has_text = true;
            }
            self.out.push_str(&s);
        }
    }

    fn newline(&mut self, indent: usize) {
        self.flush_suffixes();
        self.out.push('\n');
        self.line_has_text = false;
        self.need_newline = false;
        self.pending_indent = indent;
        self.col = indent;
    }

    /// Would `docs`, printed flat, fit on the rest of the line, together
    /// with whatever follows them up to the next possible line break?
    fn fits(&self, docs: &[Doc], rest: &[Cmd]) -> bool {
        let mut remaining = self.width as isize - self.col as isize;
        let mut cmds: Vec<(Mode, &Doc)> = docs.iter().rev().map(|d| (Mode::Flat, d)).collect();
        let mut rest_at = rest.len();
        loop {
            let (mode, doc) = match cmds.pop() {
                Some(c) => c,
                None => {
                    if rest_at == 0 {
                        return true;
                    }
                    rest_at -= 1;
                    (rest[rest_at].1, rest[rest_at].2)
                }
            };
            match doc {
                Doc::Text(s) => remaining -= s.chars().count() as isize,
                Doc::Verbatim(s) => {
                    if s.contains('\n') {
                        return true;
                    }
                    remaining -= s.chars().count() as isize;
                }
                Doc::Line => match mode {
                    Mode::Flat => remaining -= 1,
                    Mode::Break => return true,
                },
                Doc::SoftLine => {
                    if mode == Mode::Break {
                        return true;
                    }
                }
                Doc::HardLine | Doc::Comment(_) => return true,
                Doc::IfBreak(s) => {
                    if mode == Mode::Break {
                        remaining -= s.len() as isize;
                    }
                }
                Doc::LineSuffix(_) => {}
                Doc::Indent(docs) | Doc::Concat(docs) => {
                    cmds.extend(docs.iter().rev().map(|d| (mode, d)));
                }
                Doc::Group { docs, broken } => {
                    let m = if *broken { Mode::Break } else { mode };
                    cmds.extend(docs.iter().rev().map(|d| (m, d)));
                }
            }
            if remaining < 0 {
                return false;
            }
        }
    }
}
