//! The module graph: which files are modules, what each import refers to,
//! and whether the imports form a cycle. [`link`] also merges every file's
//! declarations into one [`Module`], so the later stages work on the whole
//! program at once (each declaration remembers which file it came from).

use std::collections::HashMap;
use std::ops::Range;

use crate::driver::diag::Diagnostic;
use crate::driver::span::{FileId, Span};
use crate::pipeline::ast::*;

pub(crate) mod library;

#[cfg(test)]
mod tests;

/// The file id of the prelude's source (it is not in any source map).
pub const PRELUDE_FILE: FileId = FileId(u32::MAX);

/// The prelude's module name.
pub const PRELUDE_MODULE: &str = "<prelude>";

pub(crate) const PRELUDE_SRC: &str = include_str!("../../pipeline/sema/prelude.ouro");

/// Append the prelude as the last module. Its names are visible in every
/// module; it comes last so the indexes of the user's declarations don't
/// move.
fn append_prelude(decls: &mut Vec<Decl>, modules: &mut Vec<ModuleInfo>) {
    let parsed = crate::pipeline::parser::parse(PRELUDE_FILE, PRELUDE_SRC);
    debug_assert!(parsed.diagnostics.is_empty(), "the prelude parses");
    let start = decls.len();
    decls.extend(parsed.module.decls);
    modules.push(ModuleInfo {
        name: PRELUDE_MODULE.to_string(),
        file: PRELUDE_FILE,
        decls: start..decls.len(),
        imports: Vec::new(),
        library: false,
    });
}

/// One parsed file of a project.
pub struct ParsedFile {
    pub file: FileId,
    /// The dotted module name: `ledger.rules` for `ledger/rules.ouro`.
    pub name: String,
    pub ast: Module,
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
    /// This module's declarations, as indexes into [`Program::module`]'s.
    pub decls: Range<usize>,
    pub imports: Vec<LinkedImport>,
    /// Whether this is an embedded library module (it may import `ouro_regex`).
    pub library: bool,
}

/// A whole project, linked.
pub struct Program {
    /// Every module's declarations, dependencies first.
    pub module: Module,
    /// The same declarations as syntax nodes, once expanded.
    pub tree: Vec<ouro_rt::syntax::Node>,
    /// In the same order as the declarations.
    pub modules: Vec<ModuleInfo>,
    /// The module whose `main` starts the program, if there is one.
    pub entry: Option<usize>,
    /// Nodes macros made, by span: which macro.
    pub expansions: HashMap<Span, crate::constructs::macros::Expansion>,
    /// The word of each macro use, the module of the macro, and its name.
    pub macro_uses: Vec<(Span, usize, String)>,
}

impl Program {
    /// A program of one file with no imports.
    pub fn single(file: FileId, name: &str, ast: Module) -> Program {
        let span = ast.span;
        let n = ast.decls.len();
        let mut decls = ast.decls;
        let mut modules = vec![ModuleInfo {
            name: name.to_string(),
            file,
            decls: 0..n,
            imports: Vec::new(),
            library: false,
        }];
        append_prelude(&mut decls, &mut modules);
        Program {
            module: Module {
                imports: Vec::new(),
                decls,
                span,
            },
            modules,
            entry: Some(0),
            expansions: HashMap::new(),
            macro_uses: Vec::new(),
            tree: Vec::new(),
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
        for imp in &f.ast.imports {
            let path = match &imp.kind {
                ImportKind::Module(p) | ImportKind::From { path: p, .. } => p,
            };
            let dotted = path.dotted();
            // `ouro_regex` is built in for library files only, and a project
            // file of that name never takes its place.
            let internal = f.library
                && (dotted == crate::pipeline::sema::resolve::REGEX_MODULE
                    || dotted == crate::pipeline::sema::resolve::MACROS_HOST);
            let target = if internal {
                None
            } else {
                by_name.get(dotted.as_str()).copied()
            };
            // `math` is built in; a file of the project named `math` wins.
            if target.is_none()
                && !internal
                && dotted != crate::pipeline::sema::resolve::MATH_MODULE
            {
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
        decls.extend(f.ast.decls);
        let imports = f
            .ast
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
    let span = modules
        .first()
        .map_or(Span::new(FileId(0), 0, 0), |m| Span::point(m.file, 0));
    append_prelude(&mut decls, &mut modules);
    (
        Program {
            module: Module {
                imports: Vec::new(),
                decls,
                span,
            },
            modules,
            entry: entry_idx,
            expansions: HashMap::new(),
            macro_uses: Vec::new(),
            tree: Vec::new(),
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
        match &files[from].ast.imports[i].kind {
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
