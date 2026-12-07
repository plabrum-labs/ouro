//! Semantic analysis: name resolution, type checking, and the analyses
//! after it (return paths, unreachable code, discards, unused names).

pub mod checker;
pub mod exhaust;
pub mod flow;
pub mod infer;
pub mod info;
pub mod resolve;
pub mod typed;
pub mod types;
pub mod unused;

use crate::driver::diag::Diagnostic;
use crate::driver::span::{FileId, Span};
use crate::pipeline::ast::Module;

pub use typed::Typed;

/// Gives the text of each file, for quoting code in messages.
pub type Srcs<'a> = &'a (dyn Fn(FileId) -> &'a str + Sync);

/// Resolve and type-check one parsed file. `src` is its text (used to quote
/// code in messages); `syntax_errors` are the spans of the parser's
/// diagnostics for it. Diagnostics are in no particular order.
pub fn analyze(module: &Module, src: &str, syntax_errors: &[Span]) -> (Typed, Vec<Diagnostic>) {
    use crate::driver::source::{PRELUDE_FILE, PRELUDE_SRC};
    let mut program =
        crate::driver::source::Program::single(module.span.file, "main", module.clone());
    let mut diags = crate::constructs::macros::expand(&mut program, None, None);
    let text = |f: FileId| if f == PRELUDE_FILE { PRELUDE_SRC } else { src };
    let (typed, sema) = analyze_program(&program, &text, syntax_errors);
    diags.extend(sema);
    (typed, diags)
}

/// Resolve and type-check a whole linked program. `src` gives each file's
/// text; `syntax_errors` are the spans of every parser diagnostic.
pub fn analyze_program<'a>(
    program: &'a crate::driver::source::Program,
    src: Srcs<'a>,
    syntax_errors: &'a [Span],
) -> (Typed, Vec<Diagnostic>) {
    crate::driver::stack::with_large_stack(|| analyze_here(program, src, syntax_errors))
}

fn analyze_here<'a>(
    program: &'a crate::driver::source::Program,
    src: Srcs<'a>,
    syntax_errors: &'a [Span],
) -> (Typed, Vec<Diagnostic>) {
    let module = &program.module;
    let (res, mut diags) = resolve::resolve(program);
    diags.extend(unused::unused(module, &res, syntax_errors));
    let (typed, more) = checker::check(module, src, res, syntax_errors);
    diags.extend(more);
    if !typed.models.is_empty() {
        diags.extend(crate::constructs::orm::loads_summary::check_loads(module, &typed).0);
    }
    // The prelude isn't a file anyone can look at: a label that points into
    // it ("`Result` is declared here") is dropped.
    for d in &mut diags {
        d.labels
            .retain(|l| l.span.file != crate::driver::source::PRELUDE_FILE);
    }
    (typed, diags)
}
