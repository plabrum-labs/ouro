//! The module graph: which files are modules, what each import refers to,
//! and whether the imports form a cycle. [`link`] also merges every file's
//! declarations into one list, so the later stages work on the whole
//! program at once (each declaration remembers which file it came from).

use std::collections::HashMap;
use std::ops::Range;

use crate::constructs::imports::{Import, ImportKind};
use crate::driver::diag::Diagnostic;
use crate::driver::span::{FileId, Span};
use ouro_syntax::Node;

pub(crate) mod library;

#[cfg(test)]
mod tests;

/// The file id of `core`'s source (it is not in any source map).
pub const CORE_FILE: FileId = FileId(u32::MAX);

/// The file id of `dates`' source (it is not in any source map).
pub const DATES_FILE: FileId = FileId(u32::MAX - 1);

/// `core`'s module name.
pub const CORE_MODULE: &str = "<core>";

/// `dates`' module name.
pub const DATES_MODULE: &str = "<dates>";

pub(crate) const CORE_SRC: &str = include_str!("../../../../../library/core.ouro");
pub(crate) const DATES_SRC: &str = include_str!("../../../../../library/dates.ouro");

/// The text of an implicit module, which no source map holds.
pub(crate) fn implicit_src(file: FileId) -> Option<&'static str> {
    match file {
        CORE_FILE => Some(CORE_SRC),
        DATES_FILE => Some(DATES_SRC),
        _ => None,
    }
}

pub(crate) fn is_implicit(file: FileId) -> bool {
    implicit_src(file).is_some()
}

/// Append the implicit modules, `dates` then `core` last. Their names are
/// visible in every module; they come last so the indexes of the user's
/// declarations don't move.
fn append_implicit(decls: &mut Vec<Node>, modules: &mut Vec<ModuleInfo>) {
    for (file, name, src) in [
        (DATES_FILE, DATES_MODULE, DATES_SRC),
        (CORE_FILE, CORE_MODULE, CORE_SRC),
    ] {
        let parsed = crate::pipeline::parser::parse(file, src);
        debug_assert!(parsed.diagnostics.is_empty(), "`{name}` parses");
        let start = decls.len();
        decls.extend(parsed.tree);
        modules.push(ModuleInfo {
            name: name.to_string(),
            file,
            decls: start..decls.len(),
            imports: Vec::new(),
            library: true,
        });
    }
}

/// One parsed file of a project.
pub struct ParsedFile {
    pub file: FileId,
    /// The dotted module name: `ledger.rules` for `ledger/rules.ouro`.
    pub name: String,
    pub imports: Vec<Import>,
    pub tree: Vec<Node>,
    /// Whether the file is an embedded library module.
    pub library: bool,
}

/// A linked import: the import line, and the module it names (`None` if no
/// such module exists; that has been reported).
#[derive(Clone, Debug)]
pub struct LinkedImport {
    pub import: Import,
    pub target: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct ModuleInfo {
    /// The dotted module name.
    pub name: String,
    pub file: FileId,
    /// This module's declarations, as indexes into [`Program::tree`].
    pub decls: Range<usize>,
    pub imports: Vec<LinkedImport>,
    /// Whether this is an embedded library module (it may import `ouro_macros`).
    pub library: bool,
}

/// A whole project, linked.
pub struct Program {
    /// Every module's declarations, dependencies first; after the expand
    /// stage, with every macro use replaced.
    pub tree: Vec<Node>,
    /// In the same order as the declarations.
    pub modules: Vec<ModuleInfo>,
    /// The module whose `main` starts the program, if there is one.
    pub entry: Option<usize>,
    /// Nodes macros made, by span: which macro.
    pub expansions: HashMap<Span, crate::constructs::macros::Expansion>,
    /// The word of each macro use, the module of the macro, and its name.
    pub macro_uses: Vec<(Span, usize, String)>,
    /// By module and name: the top-level uses that declared nothing under their name.
    pub unnamed: HashMap<(usize, String), Unnamed>,
}

pub struct Unnamed {
    pub word: String,
    /// Whether the use declared nothing at all, so it failed and said why.
    pub failed: bool,
    pub on: bool,
}

impl Program {
    /// A program of one file with no imports.
    pub fn single(file: FileId, name: &str, mut decls: Vec<Node>) -> Program {
        let n = decls.len();
        let mut modules = vec![ModuleInfo {
            name: name.to_string(),
            file,
            decls: 0..n,
            imports: Vec::new(),
            library: false,
        }];
        append_implicit(&mut decls, &mut modules);
        Program {
            tree: decls,
            modules,
            entry: Some(0),
            expansions: HashMap::new(),
            macro_uses: Vec::new(),
            unnamed: HashMap::new(),
        }
    }
}

/// Link parsed files into a program. `entry` is the file whose `main` runs.
pub fn link(files: Vec<ParsedFile>, entry: Option<FileId>) -> (Program, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let by_name: HashMap<&str, usize> = files
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.as_str(), i))
        .collect();

    // Resolve imports.
    let mut targets: Vec<Vec<Option<usize>>> = Vec::new();
    for f in &files {
        let mut row = Vec::new();
        for imp in &f.imports {
            let path = match &imp.kind {
                ImportKind::Module(p) | ImportKind::From { path: p, .. } => p,
            };
            let dotted = path.dotted();
            // `ouro_macros` is built in for library files only, and a project
            // file of that name never takes its place.
            let internal = f.library && dotted == crate::pipeline::sema::resolve::MACROS_HOST;
            let target = if internal {
                None
            } else {
                by_name.get(dotted.as_str()).copied()
            };
            if target.is_none() && !internal {
                diags.push(
                    Diagnostic::error(path.span, format!("no module named `{dotted}`")).with_note(
                        format!(
                        "a module is a `.ouro` file in the project; `{dotted}` would be `{}.ouro`",
                        dotted.replace('.', "/")
                    ),
                    ),
                );
            }
            row.push(target);
        }
        targets.push(row);
    }

    // Import cycles, found by depth-first search; the order is the files'
    // order (sorted by path), so the result is deterministic.
    let n = files.len();
    let mut state = vec![0u8; n]; // 0 new, 1 on the stack, 2 done
    let mut order: Vec<usize> = Vec::new();
    let mut seen_cycles: Vec<Vec<usize>> = Vec::new();
    for start in 0..n {
        if state[start] != 0 {
            continue;
        }
        // (module, next import index)
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        state[start] = 1;
        while let Some(&mut (m, ref mut next)) = stack.last_mut() {
            if *next >= targets[m].len() {
                state[m] = 2;
                order.push(m);
                stack.pop();
                continue;
            }
            let i = *next;
            *next += 1;
            let Some(t) = targets[m][i] else { continue };
            match state[t] {
                0 => {
                    state[t] = 1;
                    stack.push((t, 0));
                }
                1 => {
                    let from = stack.iter().position(|&(x, _)| x == t).unwrap();
                    let cycle: Vec<usize> = stack[from..].iter().map(|&(x, _)| x).collect();
                    let mut key = cycle.clone();
                    key.sort_unstable();
                    if seen_cycles.contains(&key) {
                        continue;
                    }
                    seen_cycles.push(key);
                    diags.push(cycle_diagnostic(&files, &targets, &cycle));
                }
                _ => {}
            }
        }
    }

    // Merge, dependencies first.
    let mut new_index = vec![0usize; n];
    for (pos, &old) in order.iter().enumerate() {
        new_index[old] = pos;
    }
    let mut slots: Vec<Option<ParsedFile>> = files.into_iter().map(Some).collect();
    let mut decls = Vec::new();
    let mut modules = Vec::new();
    let mut entry_idx = None;
    for (pos, &old) in order.iter().enumerate() {
        let f = slots[old].take().expect("each file is merged once");
        if Some(f.file) == entry {
            entry_idx = Some(pos);
        }
        let start = decls.len();
        decls.extend(f.tree);
        let imports = f
            .imports
            .into_iter()
            .zip(&targets[old])
            .map(|(import, t)| LinkedImport {
                import,
                target: t.map(|t| new_index[t]),
            })
            .collect();
        modules.push(ModuleInfo {
            name: f.name,
            file: f.file,
            decls: start..decls.len(),
            imports,
            library: f.library,
        });
    }
    append_implicit(&mut decls, &mut modules);
    (
        Program {
            tree: decls,
            modules,
            entry: entry_idx,
            expansions: HashMap::new(),
            macro_uses: Vec::new(),
            unnamed: HashMap::new(),
        },
        diags,
    )
}

fn cycle_diagnostic(
    files: &[ParsedFile],
    targets: &[Vec<Option<usize>>],
    cycle: &[usize],
) -> Diagnostic {
    // The import in `from` that names `to`.
    let hop = |from: usize, to: usize| -> Span {
        let i = targets[from]
            .iter()
            .position(|&t| t == Some(to))
            .expect("a cycle follows imports");
        match &files[from].imports[i].kind {
            ImportKind::Module(p) | ImportKind::From { path: p, .. } => p.span,
        }
    };
    let k = cycle.len();
    let name = |i: usize| files[cycle[i % k]].name.as_str();
    let mut d = Diagnostic::error(
        hop(cycle[0], cycle[1 % k]),
        format!("import cycle: `{}` imports `{}`", name(0), name(1)),
    );
    for i in 1..k {
        d = d.with_label(
            hop(cycle[i], cycle[(i + 1) % k]),
            format!("which imports `{}`", name(i + 1)),
        );
    }
    let path: Vec<&str> = (0..=k).map(name).collect();
    d.with_note(format!("the cycle is {}", path.join(" -> ")))
        .with_note(
            "modules can't import each other in a circle; move the shared code into a third module",
        )
}
