//! What the server computes from a document's text: diagnostics,
//! formatting edits, hover and definitions, as LSP JSON. All are pure
//! functions of the text.

use serde_json::{json, Value};

use crate::driver::diag::{Diagnostic, Severity};
use crate::driver::span::{SourceMap, Span};

/// Check `text` (the document at `uri`) and return its diagnostics as LSP
/// `Diagnostic` objects. The messages are the ones `ouro check` prints.
pub fn analyze(uri: &str, text: &str) -> Vec<Value> {
    let mut map = SourceMap::new();
    let file = map.add(uri, text);
    let diags = crate::check_file(&map, file);
    to_lsp_diagnostics(uri, text, &diags)
}

/// Convert compiler diagnostics for `text` into LSP diagnostics. Secondary
/// labels, the primary label and notes become `relatedInformation`.
pub fn to_lsp_diagnostics(uri: &str, text: &str, diags: &[Diagnostic]) -> Vec<Value> {
    let index = LineIndex::new(text);
    let location = |span: Span| json!({ "uri": uri, "range": index.range(span) });
    diags
        .iter()
        .map(|d| {
            let mut related = Vec::new();
            if let Some(label) = &d.primary_label {
                related.push(json!({ "location": location(d.span), "message": label }));
            }
            for label in &d.labels {
                related.push(json!({ "location": location(label.span), "message": label.message }));
            }
            for note in &d.notes {
                related.push(
                    json!({ "location": location(d.span), "message": format!("note: {note}") }),
                );
            }
            let severity = match d.severity {
                Severity::Error => 1,
                Severity::Warning => 2,
            };
            let mut out = json!({
                "range": index.range(d.span),
                "severity": severity,
                "source": "ouro",
                "message": d.message,
            });
            if !related.is_empty() {
                out["relatedInformation"] = Value::Array(related);
            }
            out
        })
        .collect()
}

/// The LSP `Hover` for the name at `position` (`{line, character}`) in
/// `text`: its type in Ouro syntax, as an `ouro` code block. `null` when
/// there is no name there or nothing is known about it.
pub fn hover(text: &str, position: &Value) -> Value {
    let index = LineIndex::new(text);
    let Some(pos) = index.offset_of(position) else {
        return Value::Null;
    };
    let mut map = SourceMap::new();
    let file = map.add("", text);
    match find(&map, file, pos) {
        Some(super::nav::Found {
            span,
            hover: Some(h),
            ..
        }) => json!({
            "contents": { "kind": "markdown", "value": super::builtins::markdown(&h) },
            "range": index.range(span),
        }),
        _ => Value::Null,
    }
}

/// The LSP `Location` of the binding or declaration of the name at
/// `position` in `text` (the document at `uri`), or `null`.
pub fn definition(uri: &str, text: &str, position: &Value) -> Value {
    let index = LineIndex::new(text);
    let Some(pos) = index.offset_of(position) else {
        return Value::Null;
    };
    let mut map = SourceMap::new();
    let file = map.add(uri, text);
    // A definition in the prelude has no file to jump to.
    match find(&map, file, pos)
        .and_then(|f| f.definition)
        .filter(|s| s.file == file)
    {
        Some(span) => json!({ "uri": uri, "range": index.range(span) }),
        None => Value::Null,
    }
}

/// The LSP `SemanticTokens` of `text`: every call whose callee can raise,
/// as a `function` token with the `raises` modifier (see [`TOKEN_TYPES`]).
pub fn semantic_tokens(text: &str) -> Value {
    let mut map = SourceMap::new();
    let file = map.add("", text);
    let spans = crate::driver::stack::with_large_stack(|| {
        super::nav::raising_callees(&crate::analyze(&map, file), file)
    });
    encode_tokens(text, &spans)
}

/// The token types the server declares: index 0 is what raising calls use.
pub const TOKEN_TYPES: [&str; 1] = ["function"];
/// The token modifiers the server declares: bit 0 marks a call that can raise.
pub const TOKEN_MODIFIERS: [&str; 1] = ["raises"];

/// Encode single-line `spans` (sorted, in `text`) as LSP semantic tokens.
pub fn encode_tokens(text: &str, spans: &[Span]) -> Value {
    let index = LineIndex::new(text);
    let mut data: Vec<usize> = Vec::new();
    let (mut prev_line, mut prev_col) = (0, 0);
    for span in spans {
        let (line, col) = index.line_col(span.start);
        let (end_line, end_col) = index.line_col(span.end);
        if end_line != line || end_col <= col {
            continue;
        }
        let delta_col = if line == prev_line {
            col - prev_col
        } else {
            col
        };
        data.extend([line - prev_line, delta_col, end_col - col, 0, 1]);
        (prev_line, prev_col) = (line, col);
    }
    json!({ "data": data })
}

/// Analyze `file` and find the name at `pos`. Both recurse over the tree,
/// so both run on the compiler's large stack.
fn find(
    map: &SourceMap,
    file: crate::driver::span::FileId,
    pos: usize,
) -> Option<super::nav::Found> {
    crate::driver::stack::with_large_stack(|| super::nav::at(&crate::analyze(map, file), file, pos))
}

/// Format `text` and return the LSP `TextEdit[]`: one edit replacing the
/// whole document with the output of [`crate::format_source`], or none when
/// the text is already formatted or has syntax errors.
pub fn format(text: &str) -> Value {
    match crate::format_source(text) {
        Ok(formatted) if formatted != text => {
            let index = LineIndex::new(text);
            let range = json!({ "start": index.position(0), "end": index.position(text.len()) });
            json!([{ "range": range, "newText": formatted }])
        }
        _ => json!([]),
    }
}

/// Maps byte offsets in a text to LSP positions (0-based line, UTF-16
/// column).
pub struct LineIndex<'a> {
    text: &'a str,
    line_starts: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    pub fn new(text: &'a str) -> LineIndex<'a> {
        let mut line_starts = vec![0];
        line_starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        LineIndex { text, line_starts }
    }

    /// `(line, character)` of byte offset `pos`, clamped to the text and to
    /// a character boundary.
    pub fn line_col(&self, pos: usize) -> (usize, usize) {
        let mut pos = pos.min(self.text.len());
        while !self.text.is_char_boundary(pos) {
            pos -= 1;
        }
        let line = match self.line_starts.binary_search(&pos) {
            Ok(i) => i,
            Err(i) => i - 1,
        };
        let start = self.line_starts[line];
        let col = self.text[start..pos].encode_utf16().count();
        (line, col)
    }

    /// The byte offset of LSP position `(line, character)`. A character
    /// past the end of the line clamps to the line's end; a line past the
    /// end of the text gives `None`.
    pub fn offset(&self, line: usize, character: usize) -> Option<usize> {
        let start = *self.line_starts.get(line)?;
        let end = self
            .line_starts
            .get(line + 1)
            .map_or(self.text.len(), |&e| e - 1);
        let mut units = 0;
        for (i, c) in self.text[start..end].char_indices() {
            if units >= character {
                return Some(start + i);
            }
            units += c.len_utf16();
        }
        Some(end)
    }

    /// [`LineIndex::offset`] of an LSP `Position` object.
    pub fn offset_of(&self, position: &Value) -> Option<usize> {
        let line = position["line"].as_u64()?;
        let character = position["character"].as_u64()?;
        self.offset(line as usize, character as usize)
    }

    pub fn position(&self, pos: usize) -> Value {
        let (line, character) = self.line_col(pos);
        json!({ "line": line, "character": character })
    }

    pub fn range(&self, span: Span) -> Value {
        json!({ "start": self.position(span.start), "end": self.position(span.end.max(span.start)) })
    }
}

#[cfg(test)]
mod tests;
