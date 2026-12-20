//! Diagnostics and their rustc/Elm-style rendering.

use std::fmt::Write as _;

use crate::driver::span::{SourceMap, Span};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// A secondary label: a span with a short message, shown under the primary
/// snippet.
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub span: Span,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub message: String,
    pub span: Span,
    /// Optional text printed after the primary caret.
    pub primary_label: Option<String>,
    pub labels: Vec<Label>,
    pub notes: Vec<String>,
}

impl Diagnostic {
    pub fn error(span: Span, message: impl Into<String>) -> Diagnostic {
        Diagnostic {
            severity: Severity::Error,
            message: message.into(),
            span,
            primary_label: None,
            labels: Vec::new(),
            notes: Vec::new(),
        }
    }

    pub fn warning(span: Span, message: impl Into<String>) -> Diagnostic {
        Diagnostic {
            severity: Severity::Warning,
            ..Diagnostic::error(span, message)
        }
    }

    pub fn with_primary_label(mut self, text: impl Into<String>) -> Diagnostic {
        self.primary_label = Some(text.into());
        self
    }

    pub fn with_label(mut self, span: Span, message: impl Into<String>) -> Diagnostic {
        self.labels.push(Label {
            span,
            message: message.into(),
        });
        self
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Diagnostic {
        self.notes.push(note.into());
        self
    }

    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }

    /// Render in the rustc/Elm style:
    ///
    /// ```text
    /// error: expected `:` after the function header
    ///   --> file.ouro:3:31
    ///    |
    ///  3 | def add(a: int, b: int) -> int
    ///    |                               ^
    /// ```
    pub fn render(&self, map: &SourceMap) -> String {
        let mut out = String::new();
        let kind = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        let _ = writeln!(out, "{kind}: {}", self.message);

        let file = map.file(self.span.file);
        let (line, col) = file.line_col(self.span.start);
        let max_line = std::iter::once(self.span)
            .chain(self.labels.iter().map(|l| l.span))
            .map(|s| map.file(s.file).line_index(s.start) + 1)
            .max()
            .unwrap_or(line);
        let width = max_line.to_string().len();
        let pad = " ".repeat(width);

        let _ = writeln!(out, " {pad}--> {}:{line}:{col}", file.path);
        let _ = writeln!(out, " {pad} |");
        let mut window = render_snippet(
            &mut out,
            map,
            self.span,
            '^',
            self.primary_label.as_deref(),
            width,
        );
        let line_of = |s: Span| (s.file, map.file(s.file).line_index(s.start));
        let mut prev = line_of(self.span);
        for label in &self.labels {
            let here = line_of(label.span);
            if here == prev {
                // Same line as the snippet just shown: only add an underline.
                render_underline(
                    &mut out,
                    map,
                    label.span,
                    '-',
                    Some(&label.message),
                    width,
                    window,
                );
                continue;
            }
            prev = here;
            if label.span.file != self.span.file {
                let f = map.file(label.span.file);
                let (l, c) = f.line_col(label.span.start);
                let _ = writeln!(out, " {pad}::: {}:{l}:{c}", f.path);
            }
            let _ = writeln!(out, " {pad} |");
            window = render_snippet(&mut out, map, label.span, '-', Some(&label.message), width);
        }
        if !self.notes.is_empty() {
            let _ = writeln!(out, " {pad} |");
            for note in &self.notes {
                let _ = writeln!(out, " {pad} = note: {note}");
            }
        }
        out
    }
}

/// Display width of `s` with tabs expanded to four columns.
fn display_width(s: &str) -> usize {
    s.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

/// Source lines longer than this (in columns) are shown only in part: a
/// window around the marker, with `...` where text was cut.
const MAX_LINE: usize = 120;

/// Columns kept to the left of the marker when a long line is cut.
const LEFT_CONTEXT: usize = 40;

/// The part of a source line that is shown, in display columns.
#[derive(Clone, Copy, Debug)]
struct Window {
    start: usize,
    end: usize,
    len: usize,
}

impl Window {
    /// The window of a line `len` columns long that shows `col`.
    fn around(col: usize, len: usize) -> Window {
        if len <= MAX_LINE {
            return Window {
                start: 0,
                end: len,
                len,
            };
        }
        let mut start = col.saturating_sub(LEFT_CONTEXT);
        let mut end = (start + MAX_LINE).min(len);
        if end == len {
            start = len - MAX_LINE;
        }
        // Don't cut off a mere few columns: show them instead of `...`.
        if start <= 3 {
            start = 0;
        }
        if len - end <= 3 {
            end = len;
        }
        Window { start, end, len }
    }

    /// Where display column `col` of the line appears in the shown text.
    fn column(&self, col: usize) -> usize {
        let col = col.clamp(self.start, self.end);
        col - self.start + if self.start > 0 { 3 } else { 0 }
    }
}

fn render_snippet(
    out: &mut String,
    map: &SourceMap,
    span: Span,
    marker: char,
    label: Option<&str>,
    width: usize,
) -> Window {
    let file = map.file(span.file);
    let index = file.line_index(span.start);
    let text = file.line_text(index);
    let shown: Vec<char> = text.replace('\t', "    ").trim_end().chars().collect();
    let start_in_line = (span.start - file.line_start(index)).min(text.len());
    let window = Window::around(display_width(&text[..start_in_line]), shown.len());
    let mut line: String = shown[window.start..window.end].iter().collect();
    if window.start > 0 {
        line.insert_str(0, "...");
    }
    if window.end < window.len {
        line.push_str("...");
    }
    let _ = writeln!(out, " {:>width$} | {line}", index + 1);
    render_underline(out, map, span, marker, label, width, window);
    window
}

/// The marker line under a snippet line: `^^^ label`.
fn render_underline(
    out: &mut String,
    map: &SourceMap,
    span: Span,
    marker: char,
    label: Option<&str>,
    width: usize,
    window: Window,
) {
    let file = map.file(span.file);
    let index = file.line_index(span.start);
    let text = file.line_text(index);
    let line_start = file.line_start(index);
    let start_in_line = (span.start - line_start).min(text.len());
    let end_in_line = (span.end.saturating_sub(line_start)).clamp(start_in_line, text.len());

    let from = display_width(&text[..start_in_line]);
    let to = from + display_width(&text[start_in_line..end_in_line]);
    // A marker past the end of a cut line goes just after its `...`.
    let before = if from >= window.end && window.end < window.len {
        window.column(window.end) + 3
    } else {
        window.column(from)
    };
    let under = window.column(to).saturating_sub(window.column(from)).max(1);

    let pad = " ".repeat(width);
    let _ = write!(
        out,
        " {pad} | {}{}",
        " ".repeat(before),
        marker.to_string().repeat(under)
    );
    if let Some(label) = label {
        let _ = write!(out, " {label}");
    }
    out.push('\n');
}

/// Render many diagnostics, each followed by a blank line.
pub fn render_all(diags: &[Diagnostic], map: &SourceMap) -> String {
    let mut out = String::new();
    for d in diags {
        out.push_str(&d.render(map));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests;
