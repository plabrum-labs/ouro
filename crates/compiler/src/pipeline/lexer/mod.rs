//! The lexer: source text to tokens with INDENT/DEDENT.
//!
//! - Indentation produces `Indent`/`Dedent` from a stack of widths. Tabs in
//!   indentation are an error. Blank and comment-only lines produce nothing.
//! - Newlines inside `()`, `[]`, `{}` are ignored.
//! - Comments go to a side table, not the token stream.
//! - f-strings are lexed into literal pieces and the byte ranges of their
//!   embedded expressions; the parser lexes those with [`lex_fstring_expr`].
//! - Lexical errors are reported as diagnostics. Where a token was malformed
//!   the lexer emits a [`TokenKind::Error`] token; the parser treats it as
//!   "already reported" and never adds a second diagnostic for it.

use crate::constructs::strings::{Align, FormatSpec};
use crate::driver::diag::Diagnostic;
use crate::driver::span::{FileId, Span};

mod indent;
mod numbers;
mod strings;
mod tokens;

pub(crate) use numbers::{int_too_large_note, INT_TOO_LARGE};
pub use tokens::*;

/// Lex a whole file.
pub fn lex(file: FileId, src: &str) -> LexOutput {
    let mut lx = Lexer::new(file, src, 0, src.len(), Mode::File);
    lx.run();
    LexOutput {
        tokens: lx.tokens,
        comments: lx.comments,
        diagnostics: lx.diags,
        unclosed: lx.unclosed,
    }
}

/// Lex the source of an f-string's embedded expression (`span` is the range
/// inside the braces). Newlines are ignored and no indentation tokens are
/// produced. The result ends with `Eof`.
pub fn lex_fstring_expr(src: &str, span: Span) -> LexOutput {
    let mut lx = Lexer::new(span.file, src, span.start, span.end, Mode::Embedded);
    lx.run();
    LexOutput {
        tokens: lx.tokens,
        comments: Vec::new(),
        diagnostics: lx.diags,
        unclosed: Vec::new(),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    File,
    Embedded,
}

/// One level of the indentation stack. `alias` is a second width the block
/// accepts after a line was indented inconsistently (reported once).
#[derive(Clone, Copy)]
struct Level {
    width: usize,
    alias: Option<usize>,
}

struct Lexer<'a> {
    file: FileId,
    src: &'a str,
    pos: usize,
    end: usize,
    mode: Mode,
    tokens: Vec<Token>,
    comments: Vec<Comment>,
    diags: Vec<Diagnostic>,
    indents: Vec<Level>,
    /// Open brackets: the bracket char and its offset.
    brackets: Vec<(char, usize)>,
    /// Indentation width of the current logical line.
    line_indent: usize,
    reported_tab: bool,
    extra_tab_lines: usize,
    /// Start of the line that holds the last lexical error.
    last_error_line: Option<usize>,
    /// Set when an unclosed bracket was abandoned at a line break, to the
    /// indentation of the line that opened it: lines it swallowed (all
    /// indented deeper than that) may have an indentation that matches no
    /// block, which is a consequence of that one error and isn't reported
    /// again. Cleared by a line at or above that indentation.
    abandoned: Option<usize>,
    /// Where the first abandoned bracket opened (its `unclosed` range is
    /// stretched over every line it swallowed).
    abandoned_from: usize,
    /// Indentation width of the logical line before the current one.
    prev_indent: usize,
    /// An unclosed bracket was already reported for the brackets still open,
    /// so reporting the outer ones too would be a second error for one slip.
    unclosed_reported: bool,
    unclosed: Vec<(usize, usize)>,
}

impl<'a> Lexer<'a> {
    fn new(file: FileId, src: &'a str, start: usize, end: usize, mode: Mode) -> Lexer<'a> {
        Lexer {
            file,
            src,
            pos: start,
            end,
            mode,
            tokens: Vec::new(),
            comments: Vec::new(),
            diags: Vec::new(),
            indents: vec![Level {
                width: 0,
                alias: None,
            }],
            brackets: Vec::new(),
            line_indent: 0,
            reported_tab: false,
            extra_tab_lines: 0,
            last_error_line: None,
            abandoned: None,
            abandoned_from: 0,
            prev_indent: 0,
            unclosed_reported: false,
            unclosed: Vec::new(),
        }
    }

    fn span(&self, start: usize, end: usize) -> Span {
        Span::new(self.file, start, end)
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..self.end].chars().next()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.src[self.pos..self.end].chars().nth(n)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn push(&mut self, kind: TokenKind, start: usize, end: usize) {
        let span = self.span(start, end);
        self.tokens.push(Token { kind, span });
    }

    fn error(&mut self, start: usize, end: usize, message: impl Into<String>) {
        let span = self.span(start, end);
        self.report(Diagnostic::error(span, message));
    }

    /// Record a diagnostic, keeping at most one per source line: a second
    /// lexical error on the same line is almost always fallout from the
    /// first (a stray quote, a missing `#`, ...).
    fn report(&mut self, diag: Diagnostic) {
        let line_start = self.src[..diag.span.start].rfind('\n').map_or(0, |i| i + 1);
        if self.last_error_line == Some(line_start) {
            return;
        }
        self.last_error_line = Some(line_start);
        self.diags.push(diag);
    }

    fn last_is_line_end(&self) -> bool {
        matches!(
            self.tokens.last().map(|t| &t.kind),
            None | Some(TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent)
        )
    }

    fn run(&mut self) {
        if self.mode == Mode::File {
            self.start_line();
        }
        while let Some(c) = self.peek() {
            let start = self.pos;
            match c {
                ' ' | '\t' | '\x0c' => {
                    self.bump();
                }
                '\r' if self.peek_at(1) == Some('\n') => {
                    self.bump();
                }
                '\n' => {
                    self.bump();
                    self.newline(start);
                }
                '#' => self.comment(),
                '\\' => {
                    self.bump();
                    self.error(
                        start,
                        self.pos,
                        "backslash line continuations aren't supported; wrap the expression in parentheses instead",
                    );
                    self.push(TokenKind::Error, start, self.pos);
                }
                '"' if self.peek_at(1) == Some('"') && self.peek_at(2) == Some('"') => {
                    self.docstring(start);
                }
                '"' | '\'' => self.string(start, false),
                c if c.is_ascii_digit() => self.number(),
                '.' if self.peek_at(1).is_some_and(|d| d.is_ascii_digit()) => {
                    // `.5`: lex as a float anyway, but ask for a leading digit.
                    self.number_from_dot();
                }
                c if c == '_' || c.is_alphabetic() => self.word(),
                _ => self.punct(c),
            }
        }
        self.finish();
    }

    /// At end of input: close any brackets, end the last line, and dedent.
    fn finish(&mut self) {
        let end = self.end;
        if self.mode == Mode::Embedded {
            self.push(TokenKind::Eof, end, end);
            return;
        }
        if !self.brackets.is_empty() {
            self.report_unclosed(end);
        }
        if self.abandoned.take().is_some() {
            self.stretch_abandoned(end);
        }
        if !self.last_is_line_end() {
            self.push(TokenKind::Newline, end, end);
        }
        while self.indents.len() > 1 {
            self.indents.pop();
            self.push(TokenKind::Dedent, end, end);
        }
        self.push(TokenKind::Eof, end, end);
    }

    fn report_unclosed(&mut self, at: usize) {
        let (c, off) = self.brackets[0];
        let rest = &self.src[at..self.end];
        let reach = at + rest.len() - rest.trim_start().len();
        self.unclosed.push((off, reach));
        // A bracket cut off by an unterminated string on the same line has
        // that one error already.
        let line = self.src[..at].rfind('\n').map_or(0, |i| i + 1);
        if !self.unclosed_reported && self.last_error_line != Some(line) {
            self.error(off, off + 1, format!("`{c}` was never closed"));
        }
        self.unclosed_reported = false;
        self.brackets.clear();
        // Stops the parser where the closing bracket was expected.
        self.push(TokenKind::Error, at, at);
    }

    fn comment(&mut self) {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c == '\n' {
                break;
            }
            self.bump();
        }
        let text = self.src[start..self.pos].trim_end_matches('\r').to_string();
        let end = start + text.len();
        if self.mode == Mode::File {
            self.comments.push(Comment {
                text,
                span: self.span(start, end),
            });
        }
    }

    fn word(&mut self) {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c == '_' || c.is_alphanumeric() {
                self.bump();
            } else {
                break;
            }
        }
        let word = &self.src[start..self.pos];
        if matches!(self.peek(), Some('"' | '\'')) {
            if word == "f" || word == "F" {
                self.string(start, true);
                return;
            }
            let lower = word.to_ascii_lowercase();
            if matches!(lower.as_str(), "r" | "b" | "u" | "rb" | "br" | "fr" | "rf") {
                let prefix = word.to_string();
                self.string(start, false);
                self.tokens.pop();
                self.error(
                    start,
                    self.pos,
                    format!(
                        "`{prefix}` string prefixes aren't supported; only `f\"...\"` strings are"
                    ),
                );
                self.push(TokenKind::Error, start, self.pos);
                return;
            }
        }
        let kind = keyword(word).unwrap_or_else(|| TokenKind::Name(word.to_string()));
        self.push(kind, start, self.pos);
    }

    fn punct(&mut self, c: char) {
        use TokenKind as T;
        let start = self.pos;
        let next = self.peek_at(1);
        let (kind, len) = match (c, next) {
            ('*', Some('*')) if self.peek_at(2) == Some('=') => (T::AugAssign("**="), 3),
            ('/', Some('/')) if self.peek_at(2) == Some('=') => (T::AugAssign("//="), 3),
            ('.', Some('.')) if self.peek_at(2) == Some('.') => (T::Ellipsis, 3),
            ('*', Some('*')) => (T::StarStar, 2),
            ('/', Some('/')) => (T::SlashSlash, 2),
            ('-', Some('>')) => (T::Arrow, 2),
            ('=', Some('=')) => (T::EqEq, 2),
            ('=', Some('>')) => (T::FatArrow, 2),
            ('!', Some('=')) => (T::NotEq, 2),
            ('<', Some('=')) => (T::LtEq, 2),
            ('>', Some('=')) => (T::GtEq, 2),
            ('+', Some('=')) => (T::AugAssign("+="), 2),
            ('-', Some('=')) => (T::AugAssign("-="), 2),
            ('*', Some('=')) => (T::AugAssign("*="), 2),
            ('/', Some('=')) => (T::AugAssign("/="), 2),
            ('%', Some('=')) => (T::AugAssign("%="), 2),
            ('|', Some('=')) => (T::AugAssign("|="), 2),
            ('(', _) => (T::LParen, 1),
            (')', _) => (T::RParen, 1),
            ('[', _) => (T::LBracket, 1),
            (']', _) => (T::RBracket, 1),
            ('{', _) => (T::LBrace, 1),
            ('}', _) => (T::RBrace, 1),
            (',', _) => (T::Comma, 1),
            (':', _) => (T::Colon, 1),
            ('.', _) => (T::Dot, 1),
            ('=', _) => (T::Assign, 1),
            ('+', _) => (T::Plus, 1),
            ('-', _) => (T::Minus, 1),
            ('*', _) => (T::Star, 1),
            ('/', _) => (T::Slash, 1),
            ('%', _) => (T::Percent, 1),
            ('<', _) => (T::Lt, 1),
            ('>', _) => (T::Gt, 1),
            ('|', _) => (T::Pipe, 1),
            ('&', _) => (T::Amp, 1),
            ('~', _) => (T::Tilde, 1),
            _ => {
                self.bump();
                let message = match c {
                    '^' => "unexpected character `^`; Ouro has no bitwise operators".to_string(),
                    '!' => "unexpected character `!`; use `not` for negation".to_string(),
                    ';' => "unexpected `;`; put each statement on its own line".to_string(),
                    _ => format!("unexpected character `{c}`"),
                };
                self.error(start, self.pos, message);
                self.push(T::Error, start, self.pos);
                return;
            }
        };
        for _ in 0..len {
            self.bump();
        }
        if self.mode == Mode::File {
            match kind {
                T::LParen | T::LBracket | T::LBrace => self.brackets.push((c, start)),
                T::RParen | T::RBracket | T::RBrace => {
                    let want = match c {
                        ')' => '(',
                        ']' => '[',
                        _ => '{',
                    };
                    // A closer that matches an outer bracket means the inner
                    // ones were never closed: say so once, at the innermost.
                    if let Some(i) = self.brackets.iter().rposition(|b| b.0 == want) {
                        if i + 1 < self.brackets.len() {
                            let (open, off) = self.brackets[i + 1];
                            self.error(off, off + 1, format!("`{open}` was never closed"));
                            self.unclosed.push((off, self.pos));
                            self.push(T::Error, start, start);
                            self.brackets.truncate(i + 1);
                            self.unclosed_reported = true;
                        }
                    }
                    match self.brackets.pop() {
                        None => {
                            // After a dangling `,` this is the tail of a
                            // multi-line list whose opening line was edited;
                            // that line already has the error.
                            let mut real = self
                                .tokens
                                .iter()
                                .rev()
                                .map(|t| &t.kind)
                                .filter(|k| !matches!(k, T::Dedent | T::Indent));
                            let first_on_line = real.next() == Some(&T::Newline);
                            let orphan_tail = first_on_line
                                && (real.next() == Some(&T::Comma)
                                    || self.prev_indent > self.line_indent);
                            if !orphan_tail {
                                self.error(start, self.pos, format!("unmatched `{c}`"));
                            }
                            self.push(T::Error, start, self.pos);
                            return;
                        }
                        Some((open, off)) if open != want => {
                            self.report(
                                Diagnostic::error(
                                    self.span(start, self.pos),
                                    format!("`{c}` doesn't match the `{open}` it closes"),
                                )
                                .with_label(self.span(off, off + 1), "opened here"),
                            );
                            self.push(T::Error, start, self.pos);
                            return;
                        }
                        Some(_) => {
                            if self.brackets.is_empty() {
                                self.unclosed_reported = false;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        self.push(kind, start, self.pos);
    }
}

#[cfg(test)]
mod tests;
