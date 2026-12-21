//! The Ouro compiler.
//!
//! [`check_file`] lexes, parses, resolves and type-checks one file and
//! returns its diagnostics. [`compile_file`] also generates the Rust
//! program for it. [`analyze_project`] does the same for a project of
//! several files that import one another.

pub mod constructs;
pub mod driver;
pub mod lsp;
pub mod pipeline;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use constructs::imports::ImportKind;
use driver::diag::Diagnostic;
use driver::span::{FileId, SourceMap};
pub use pipeline::fmt::format_source;

/// Run every implemented stage on one file and return its diagnostics,
/// sorted by position.
pub fn check_file(map: &SourceMap, file: FileId) -> Vec<Diagnostic> {
    driver::stack::with_large_stack(|| analyze_file(map, file).1)
}

/// Everything the front end knows about one file: its syntax tree (as far
/// as it parsed), the checker's tables, and its diagnostics.
pub struct Analysis {
    pub tree: Vec<ouro_syntax::Node>,
    pub typed: pipeline::sema::Typed,
    pub diagnostics: Vec<Diagnostic>,
}

/// Run every implemented stage on one file and keep the results, for the
/// editor features (hover, go-to-definition).
pub fn analyze(map: &SourceMap, file: FileId) -> Analysis {
    driver::stack::with_large_stack(|| {
        let (typed, diagnostics, tree) = analyze_file(map, file);
        Analysis {
            tree,
            typed,
            diagnostics,
        }
    })
}

/// The checker's tables, the diagnostics, and the whole program (the file
/// plus `core`) that code generation needs.
fn analyze_file(
    map: &SourceMap,
    file: FileId,
) -> (
    pipeline::sema::Typed,
    Vec<Diagnostic>,
    Vec<ouro_syntax::Node>,
) {
    let src = map.text(file);
    let parsed = pipeline::parser::parse(file, src);
    let mut diagnostics = parsed.diagnostics;
    let syntax_errors: Vec<_> = diagnostics.iter().map(|d| d.span).collect();
    let mut program = driver::source::Program::single(file, "main", parsed.tree);
    let root = Path::new(&map.file(file).path)
        .parent()
        .map(Path::to_path_buf);
    diagnostics.extend(constructs::macros::expand(&mut program, Some(map), root));
    let (typed, sema) = pipeline::sema::analyze_program(&program, &|f| map.text(f), &syntax_errors);
    diagnostics.extend(sema);
    constructs::macros::blame_diagnostics(&mut diagnostics, &program.expansions);
    constructs::macros::drop_derived_cascades(&mut diagnostics, &program.expansions);
    constructs::macros::label_expansions(&mut diagnostics, &program.expansions);
    diagnostics.sort_by_key(|d| (d.span.file, d.span.start));
    (typed, diagnostics, program.tree)
}

/// Why a program could not be compiled.
#[derive(Debug)]
pub enum CompileError {
    /// The program has errors (and maybe warnings), in source order.
    Diagnostics(Vec<Diagnostic>),
    /// The file checks, but has no `main` to start from.
    NoMain { path: String },
}

impl CompileError {
    /// The text `ouro run` and `ouro build` print for this error.
    pub fn render(&self, map: &SourceMap) -> String {
        match self {
            CompileError::Diagnostics(d) => driver::diag::render_all(d, map),
            CompileError::NoMain { path } => format!(
                "error: no `main` function: add `def main() -> None:`\n --> {path}\n  |\n  = note: a program starts by running its `main` function\n"
            ),
        }
    }
}

/// A compiled program: the generated Rust, plus warnings to show.
pub struct Compiled {
    pub rust: String,
    pub warnings: Vec<Diagnostic>,
}

/// Check one file and, if it has no errors and has a `main`, generate the
/// Rust program for it.
pub fn compile_file(map: &SourceMap, file: FileId) -> Result<Compiled, CompileError> {
    driver::stack::with_large_stack(|| compile_file_here(map, file))
}

fn compile_file_here(map: &SourceMap, file: FileId) -> Result<Compiled, CompileError> {
    let (typed, diags, tree) = analyze_file(map, file);
    if diags.iter().any(Diagnostic::is_error) {
        return Err(CompileError::Diagnostics(diags));
    }
    if !pipeline::codegen::has_main(&typed) {
        return Err(CompileError::NoMain {
            path: map.file(file).path.clone(),
        });
    }
    let rust = pipeline::codegen::generate(&tree, &typed, map);
    Ok(Compiled {
        rust,
        warnings: diags,
    })
}

/// Where a project's files are and which one starts the program.
pub struct ProjectSpec {
    /// The project root: module names are paths relative to it.
    pub root: PathBuf,
    /// The files to check. Imports bring in more.
    pub files: Vec<PathBuf>,
    /// The file whose `main` runs, if any.
    pub entry: Option<PathBuf>,
}

impl ProjectSpec {
    /// A project of one file and whatever it imports, rooted at the file's
    /// directory.
    pub fn of_file(file: &Path) -> ProjectSpec {
        let root = file.parent().map(Path::to_path_buf).unwrap_or_default();
        ProjectSpec {
            root,
            files: vec![file.to_path_buf()],
            entry: Some(file.to_path_buf()),
        }
    }

    /// A project of every `.ouro` file under `dir` (given sorted); its
    /// entry is `main.ouro`.
    pub fn of_dir(dir: &Path, files: Vec<PathBuf>) -> ProjectSpec {
        let main = dir.join("main.ouro");
        let entry = files.contains(&main).then_some(main);
        ProjectSpec {
            root: dir.to_path_buf(),
            files,
            entry,
        }
    }

    /// The dotted module name of `file`: `ledger.rules` for
    /// `<root>/ledger/rules.ouro`.
    pub fn module_name(&self, file: &Path) -> String {
        let rel = file.strip_prefix(&self.root).unwrap_or(file);
        rel.with_extension("")
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(".")
    }

    /// The file an import of module `dotted` would be.
    fn module_file(&self, dotted: &str) -> PathBuf {
        let mut p = self.root.clone();
        for part in dotted.split('.') {
            p.push(part);
        }
        p.set_extension("ouro");
        p
    }
}

/// Everything the front end knows about a project.
pub struct ProjectAnalysis {
    pub program: driver::source::Program,
    pub typed: pipeline::sema::Typed,
    /// Syntax, import and type errors and warnings of every file.
    pub diagnostics: Vec<Diagnostic>,
    /// Each parsed file's comments are not kept; the paths of the files
    /// that couldn't be read are.
    pub unreadable: Vec<(PathBuf, String)>,
}

/// Load, parse, link, resolve and check a project. `read` gives a file's
/// text (the CLI reads the disk; the language server also knows unsaved
/// buffers). Files go into `map` as they are loaded.
pub fn analyze_project(
    map: &mut SourceMap,
    spec: &ProjectSpec,
    read: &dyn Fn(&Path) -> Result<String, String>,
) -> ProjectAnalysis {
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut unreadable = Vec::new();
    let mut parsed: Vec<driver::source::ParsedFile> = Vec::new();
    let mut by_path: HashMap<PathBuf, FileId> = HashMap::new();
    let mut syntax_errors: Vec<driver::span::Span> = Vec::new();
    let mut loaded_library: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut queue: std::collections::VecDeque<PathBuf> = spec.files.iter().cloned().collect();
    while let Some(path) = queue.pop_front() {
        if by_path.contains_key(&path) {
            continue;
        }
        let text = match read(&path) {
            Ok(t) => t,
            Err(e) => {
                unreadable.push((path, e));
                continue;
            }
        };
        let id = map.add(path.display().to_string(), text);
        by_path.insert(path.clone(), id);
        let out = pipeline::parser::parse(id, map.text(id));
        syntax_errors.extend(out.diagnostics.iter().map(|d| d.span));
        diagnostics.extend(out.diagnostics);
        for imp in &out.imports {
            let (ImportKind::Module(p) | ImportKind::From { path: p, .. }) = &imp.kind;
            let dotted = p.dotted();
            let file = spec.module_file(&dotted);
            if by_path.contains_key(&file) {
                continue;
            }
            if read(&file).is_ok() {
                queue.push_back(file);
            } else if driver::source::library::source(&dotted).is_some() {
                // Not a project file: an embedded library module, and the
                // library modules it imports.
                let mut todo = vec![dotted];
                while let Some(name) = todo.pop() {
                    let Some(src) = driver::source::library::source(&name) else {
                        continue;
                    };
                    if !loaded_library.insert(name.clone()) {
                        continue;
                    }
                    let lib_id = map.add(
                        driver::source::library::path(&name).display().to_string(),
                        src,
                    );
                    let lib = pipeline::parser::parse(lib_id, map.text(lib_id));
                    syntax_errors.extend(lib.diagnostics.iter().map(|d| d.span));
                    diagnostics.extend(lib.diagnostics);
                    for imp in &lib.imports {
                        let (ImportKind::Module(p) | ImportKind::From { path: p, .. }) = &imp.kind;
                        todo.push(p.dotted());
                    }
                    parsed.push(driver::source::ParsedFile {
                        file: lib_id,
                        name,
                        imports: lib.imports,
                        tree: lib.tree,
                        library: true,
                    });
                }
            }
        }
        parsed.push(driver::source::ParsedFile {
            file: id,
            name: spec.module_name(&path),
            imports: out.imports,
            tree: out.tree,
            library: false,
        });
    }
    let entry = spec.entry.as_ref().and_then(|e| by_path.get(e)).copied();
    let (mut program, link_diags) = driver::source::link(parsed, entry);
    diagnostics.extend(link_diags);
    diagnostics.extend(constructs::macros::expand(
        &mut program,
        Some(map),
        Some(spec.root.clone()),
    ));
    let (typed, sema_diags) = {
        let map: &SourceMap = map;
        let text = |f: FileId| map.text(f);
        let (t, d) = driver::stack::with_large_stack(|| {
            pipeline::sema::analyze_program(&program, &text, &syntax_errors)
        });
        (t, d)
    };
    diagnostics.extend(sema_diags);
    constructs::macros::blame_diagnostics(&mut diagnostics, &program.expansions);
    constructs::macros::drop_derived_cascades(&mut diagnostics, &program.expansions);
    constructs::macros::label_expansions(&mut diagnostics, &program.expansions);
    diagnostics.sort_by_key(|d| (d.span.file, d.span.start));
    ProjectAnalysis {
        program,
        typed,
        diagnostics,
        unreadable,
    }
}

impl ProjectAnalysis {
    /// The tables the editor features read, for the whole project.
    pub fn into_analysis(self) -> Analysis {
        Analysis {
            tree: self.program.tree,
            typed: self.typed,
            diagnostics: self.diagnostics,
        }
    }
}

/// Check a project: its diagnostics, sorted by file and position.
pub fn check_project(
    map: &mut SourceMap,
    spec: &ProjectSpec,
    read: &dyn Fn(&Path) -> Result<String, String>,
) -> Vec<Diagnostic> {
    let mut a = analyze_project(map, spec, read);
    let more = const_check_diagnostics(&a, map, spec);
    a.diagnostics.extend(more);
    a.diagnostics
}

/// Run the `check` of every checked record built from constants, by building
/// and running a probe program, and report each failure at its call. Does
/// nothing when there are no such builds or the analysis has errors. The
/// language server doesn't call this (it would run cargo on every edit).
pub fn const_check_diagnostics(
    a: &ProjectAnalysis,
    map: &SourceMap,
    spec: &ProjectSpec,
) -> Vec<Diagnostic> {
    use driver::build::probe::{run_probe, Ended, SiteResult};
    let checks = &a.typed.const_checks;
    if checks.is_empty() || a.diagnostics.iter().any(Diagnostic::is_error) {
        return Vec::new();
    }
    let probe = driver::stack::with_large_stack(|| {
        pipeline::codegen::generate_probe(&a.program.tree, &a.typed, map)
    });
    let entry = spec
        .entry
        .clone()
        .unwrap_or_else(|| spec.root.join("main.ouro"));
    let first = checks[0].span;
    let run = match run_probe(&probe.rust, &entry, probe.sites.len()) {
        Ok(run) => run,
        Err(e) => return vec![Diagnostic::error(first, e.to_string())],
    };
    let mut out = Vec::new();
    for (check, result) in checks.iter().zip(&run.results) {
        if let SiteResult::Err(message) = result {
            let call = map.snippet(check.span);
            let mut d =
                Diagnostic::error(check.span, format!("`{call}` fails its check: {message}"))
                    .with_note("`check` ran while compiling, because every argument is a constant");
            for (field, default) in &check.defaults {
                d = d.with_note(format!("`{field}` uses its default `{default}`"));
            }
            out.push(d);
        }
    }
    let missing = checks
        .iter()
        .zip(&run.results)
        .find(|(_, r)| **r == SiteResult::Missing);
    if let (Some((check, _)), false) = (missing, run.ended == Ended::Finished) {
        let call = map.snippet(check.span);
        let message = match &run.ended {
            Ended::Trapped(text) if !text.is_empty() => {
                format!("`{call}` stopped its check while compiling: {text}")
            }
            Ended::Trapped(_) => format!("`{call}` stopped its check while compiling"),
            _ => format!("`{call}` didn't finish its check while compiling (over 10 seconds)"),
        };
        out.push(
            Diagnostic::error(check.span, message)
                .with_note("`check` ran while compiling, because every argument is a constant"),
        );
    }
    out
}

/// Check a project and, if it has no errors and an entry `main`, generate
/// the Rust program for it.
pub fn compile_project(
    map: &mut SourceMap,
    spec: &ProjectSpec,
    read: &dyn Fn(&Path) -> Result<String, String>,
) -> Result<Compiled, CompileError> {
    let a = analyze_project(map, spec, read);
    let mut diagnostics = a.diagnostics.clone();
    diagnostics.extend(const_check_diagnostics(&a, map, spec));
    if diagnostics.iter().any(Diagnostic::is_error) {
        return Err(CompileError::Diagnostics(diagnostics));
    }
    if !pipeline::codegen::has_main(&a.typed) {
        let path = spec
            .entry
            .clone()
            .unwrap_or_else(|| spec.root.join("main.ouro"));
        return Err(CompileError::NoMain {
            path: path.display().to_string(),
        });
    }
    let rust = driver::stack::with_large_stack(|| {
        pipeline::codegen::generate(&a.program.tree, &a.typed, map)
    });
    Ok(Compiled {
        rust,
        warnings: diagnostics,
    })
}
