//! Whole-project analysis for the editor: the project containing a document
//! is checked as `ouro check` would check it, but with the text of open
//! (possibly unsaved) documents in place of the files on disk.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::analysis::LineIndex;
use crate::driver::diag::{Diagnostic, Severity};
use crate::driver::source::library;
use crate::driver::span::{FileId, SourceMap, Span};
use crate::{Analysis, ProjectSpec};

/// The most files a project walk will collect.
const MAX_FILES: usize = 2000;

/// The path of a `file://` URI, with `%XX` escapes decoded.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&rest[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8(out).ok()?))
}

/// The `file://` URI of `path`, escaping what a URI needs escaped.
pub fn path_to_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The project that contains `file`: the nearest enclosing directory with a
/// `main.ouro` is the root and every `.ouro` file under it is a member;
/// without one, the file and what it imports.
pub fn spec_for(file: &Path) -> ProjectSpec {
    let root = file
        .parent()
        .into_iter()
        .flat_map(Path::ancestors)
        .find(|d| d.join("main.ouro").is_file());
    let Some(root) = root else {
        return ProjectSpec::of_file(file);
    };
    let mut files = Vec::new();
    collect(root, &mut files);
    if !files.iter().any(|f| f == file) {
        files.push(file.to_path_buf());
    }
    ProjectSpec::of_dir(root, files)
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for path in entries {
        if out.len() >= MAX_FILES {
            return;
        }
        let hidden = path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'));
        if hidden {
            continue;
        }
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "ouro") {
            out.push(path);
        }
    }
}

/// A checked project, with the files that were loaded.
pub struct Checked {
    pub map: SourceMap,
    pub analysis: Analysis,
    /// The URI to report for each loaded file (open documents keep the URI
    /// the editor used).
    pub uris: HashMap<FileId, String>,
}

impl Checked {
    /// The file of `uri` in the project, if it was loaded.
    pub fn file_of(&self, uri: &str) -> Option<FileId> {
        self.uris.iter().find(|(_, u)| *u == uri).map(|(f, _)| *f)
    }
}

/// Analyze the project containing the document `uri`, reading open
/// documents from `docs` and everything else from disk. `None` when `uri`
/// is not a file.
pub fn check(docs: &HashMap<String, String>, uri: &str) -> Option<Checked> {
    let path = uri_to_path(uri)?;
    let spec = spec_for(&path);
    let open: HashMap<PathBuf, (&String, &String)> = docs
        .iter()
        .filter_map(|(u, t)| Some((uri_to_path(u)?, (u, t))))
        .collect();
    let read = |p: &Path| match open.get(p) {
        Some((_, text)) => Ok((*text).clone()),
        None => std::fs::read_to_string(p).map_err(|e| e.to_string()),
    };
    let mut map = SourceMap::new();
    let a = crate::analyze_project(&mut map, &spec, &read);
    let mut uris = HashMap::new();
    for i in 0..map.len() {
        let id = FileId(i as u32);
        let p = PathBuf::from(&map.file(id).path);
        if let Some(name) = library::name_of(&p) {
            // A library file has no place on disk: jump to a copy. When the
            // copy cannot be written the file is left out, so jumps into it
            // are skipped.
            if let Some(real) = extract(name) {
                uris.insert(id, path_to_uri(&real));
            }
            continue;
        }
        let u = open
            .get(&p)
            .map_or_else(|| path_to_uri(&p), |(u, _)| (*u).clone());
        uris.insert(id, u);
    }
    Some(Checked {
        map,
        analysis: a.into_analysis(),
        uris,
    })
}

/// Write the embedded library module `name` to a temp file (only when missing
/// or different) so the editor can open it. `None` if that fails.
pub fn extract(name: &str) -> Option<PathBuf> {
    let source = library::source(name)?;
    let dir = std::env::temp_dir().join(concat!("ouro-lib-", env!("CARGO_PKG_VERSION")));
    let file = dir.join(format!("{name}.ouro"));
    if std::fs::read_to_string(&file).is_ok_and(|t| t == source) {
        return Some(file);
    }
    std::fs::create_dir_all(&dir).ok()?;
    std::fs::write(&file, source).ok()?;
    Some(file)
}

impl Checked {
    /// Whether `file` is an embedded library module.
    fn is_library(&self, file: FileId) -> bool {
        library::name_of(Path::new(&self.map.file(file).path)).is_some()
    }

    /// LSP diagnostics of every loaded file, by URI. Files without
    /// diagnostics are present with an empty list.
    pub fn diagnostics(&self) -> HashMap<String, Vec<Value>> {
        let mut out: HashMap<String, Vec<Value>> = self
            .uris
            .iter()
            .filter(|(f, _)| !self.is_library(**f))
            .map(|(_, u)| (u.clone(), Vec::new()))
            .collect();
        let indexes: HashMap<FileId, LineIndex> = self
            .uris
            .keys()
            .map(|&f| (f, LineIndex::new(self.map.text(f))))
            .collect();
        for d in &self.analysis.diagnostics {
            if self.is_library(d.span.file) {
                continue;
            }
            let Some(uri) = self.uris.get(&d.span.file) else {
                continue;
            };
            out.get_mut(uri)
                .unwrap()
                .push(self.lsp_diagnostic(d, &indexes));
        }
        out
    }

    fn lsp_diagnostic(&self, d: &Diagnostic, indexes: &HashMap<FileId, LineIndex>) -> Value {
        let location = |span: Span| -> Option<Value> {
            Some(json!({
                "uri": self.uris.get(&span.file)?,
                "range": indexes.get(&span.file)?.range(span),
            }))
        };
        let mut related = Vec::new();
        let mut add = |span: Span, message: String| {
            if let Some(loc) = location(span) {
                related.push(json!({ "location": loc, "message": message }));
            }
        };
        if let Some(label) = &d.primary_label {
            add(d.span, label.clone());
        }
        for label in &d.labels {
            add(label.span, label.message.clone());
        }
        for note in &d.notes {
            add(d.span, format!("note: {note}"));
        }
        let severity = match d.severity {
            Severity::Error => 1,
            Severity::Warning => 2,
        };
        let mut out = json!({
            "range": indexes[&d.span.file].range(d.span),
            "severity": severity,
            "source": "ouro",
            "message": d.message,
        });
        if !related.is_empty() {
            out["relatedInformation"] = Value::Array(related);
        }
        out
    }

    /// The LSP `Hover` at `position` in the document `uri`.
    pub fn hover(&self, uri: &str, position: &Value) -> Value {
        let Some((file, found)) = self.find(uri, position) else {
            return Value::Null;
        };
        let index = LineIndex::new(self.map.text(file));
        match found.hover {
            Some(h) => json!({
                "contents": { "kind": "markdown", "value": super::builtins::markdown(&h) },
                "range": index.range(found.span),
            }),
            None => Value::Null,
        }
    }

    /// The LSP `SemanticTokens` of the document `uri`: its calls that can
    /// raise.
    pub fn semantic_tokens(&self, uri: &str) -> Value {
        let Some(file) = self.file_of(uri) else {
            return Value::Null;
        };
        let spans = super::nav::raising_callees(&self.analysis, file);
        super::analysis::encode_tokens(self.map.text(file), &spans)
    }

    /// The LSP `Location` of the declaration of the name at `position`.
    pub fn definition(&self, uri: &str, position: &Value) -> Value {
        let Some((_, found)) = self.find(uri, position) else {
            return Value::Null;
        };
        let Some(span) = found.definition else {
            return Value::Null;
        };
        // A definition in the prelude has no file to jump to.
        let Some(target) = self.uris.get(&span.file) else {
            return Value::Null;
        };
        let index = LineIndex::new(self.map.text(span.file));
        json!({ "uri": target, "range": index.range(span) })
    }

    fn find(&self, uri: &str, position: &Value) -> Option<(FileId, super::nav::Found)> {
        let file = self.file_of(uri)?;
        let pos = LineIndex::new(self.map.text(file)).offset_of(position)?;
        let found = super::nav::at(&self.analysis, file, pos)?;
        Some((file, found))
    }
}

#[cfg(test)]
mod tests;
