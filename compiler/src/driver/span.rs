//! Source files and byte-offset spans.
//!
//! Spans are byte offsets into one file. Line and column numbers are computed
//! only when a diagnostic is rendered (see [`SourceMap::line_col`]).

/// Identifies a file in a [`SourceMap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(pub u32);

/// A half-open byte range `start..end` in one file.
///
/// `mark` is 0 for code as written. A node a macro made (from a `quote:`)
/// or the compiler copied (a contract's default hook) gets a fresh nonzero
/// mark: it points at the text it came from, but is a different key in the
/// checker's span-keyed tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    pub file: FileId,
    pub start: usize,
    pub end: usize,
    pub mark: u32,
}

impl Span {
    pub fn new(file: FileId, start: usize, end: usize) -> Span {
        debug_assert!(start <= end);
        Span {
            file,
            start,
            end,
            mark: 0,
        }
    }

    pub fn marked(self, mark: u32) -> Span {
        Span { mark, ..self }
    }

    /// A zero-width span at `pos`.
    pub fn point(file: FileId, pos: usize) -> Span {
        Span::new(file, pos, pos)
    }

    /// The smallest span covering both `self` and `other`.
    pub fn to(self, other: Span) -> Span {
        debug_assert_eq!(self.file, other.file);
        Span::new(
            self.file,
            self.start.min(other.start),
            self.end.max(other.end),
        )
        .marked(self.mark)
    }

    /// A zero-width span at the end of `self`.
    pub fn end_point(self) -> Span {
        Span::point(self.file, self.end).marked(self.mark)
    }

    pub fn len(self) -> usize {
        self.end - self.start
    }

    pub fn is_empty(self) -> bool {
        self.start == self.end
    }
}

/// One source file: its display path, text, and the byte offset of each line.
#[derive(Debug)]
pub struct SourceFile {
    pub path: String,
    pub text: String,
    line_starts: Vec<usize>,
}

impl SourceFile {
    fn new(path: String, text: String) -> SourceFile {
        let mut line_starts = vec![0];
        line_starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        SourceFile {
            path,
            text,
            line_starts,
        }
    }

    /// 0-based line index containing byte offset `pos`.
    pub fn line_index(&self, pos: usize) -> usize {
        match self.line_starts.binary_search(&pos) {
            Ok(i) => i,
            Err(i) => i - 1,
        }
    }

    /// The text of 0-based line `index`, without its line terminator.
    pub fn line_text(&self, index: usize) -> &str {
        let start = self.line_starts[index];
        let end = self
            .line_starts
            .get(index + 1)
            .map(|&e| e - 1)
            .unwrap_or(self.text.len());
        let line = &self.text[start..end];
        line.strip_suffix('\r').unwrap_or(line)
    }

    pub fn line_start(&self, index: usize) -> usize {
        self.line_starts[index]
    }

    /// 1-based line and column of byte offset `pos`. Columns count
    /// characters, not bytes.
    pub fn line_col(&self, pos: usize) -> (usize, usize) {
        let line = self.line_index(pos);
        let start = self.line_starts[line];
        let col = self.text[start..pos].chars().count() + 1;
        (line + 1, col)
    }
}

/// Every source file in a compilation.
#[derive(Debug, Default)]
pub struct SourceMap {
    files: Vec<SourceFile>,
}

impl SourceMap {
    pub fn new() -> SourceMap {
        SourceMap::default()
    }

    pub fn add(&mut self, path: impl Into<String>, text: impl Into<String>) -> FileId {
        let id = FileId(self.files.len() as u32);
        self.files.push(SourceFile::new(path.into(), text.into()));
        id
    }

    /// The number of files added.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn file(&self, id: FileId) -> &SourceFile {
        &self.files[id.0 as usize]
    }

    pub fn text(&self, id: FileId) -> &str {
        if id == crate::driver::source::PRELUDE_FILE {
            return crate::driver::source::PRELUDE_SRC;
        }
        &self.file(id).text
    }

    /// Source text covered by `span`.
    pub fn snippet(&self, span: Span) -> &str {
        &self.text(span.file)[span.start..span.end]
    }

    pub fn line_col(&self, span: Span) -> (usize, usize) {
        self.file(span.file).line_col(span.start)
    }
}

#[cfg(test)]
mod tests;
