use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::{Arg, Expr, ExprKind, Ident, TypeExpr};
use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::resolve::{Builtin, FuncId, Res};
use crate::pipeline::sema::types::Type;

use super::{arity, NAMES, PREFIX};

impl Checker<'_> {
    pub(crate) fn lower_rust(
        &mut self,
        t: &TypeExpr,
        name: &Ident,
        args: &[TypeExpr],
        quiet: bool,
    ) -> Type {
        let bare = name.name.strip_prefix(PREFIX).unwrap_or(&name.name);
        let targs: Vec<Type> = args.iter().map(|a| self.lower(a, quiet)).collect();
        let Some(n) = arity(bare) else {
            if !quiet {
                let all: Vec<&str> = NAMES.iter().map(|(n, _)| *n).collect();
                self.err(
                    Diagnostic::error(name.span, format!("unknown Rust type `{}`", name.name))
                        .with_note(format!("the runtime provides: {}", all.join(", "))),
                );
            }
            return Type::Error;
        };
        let m = self.typed.res.module_of_file(t.span.file);
        if !self.typed.res.modules[m].library {
            if !quiet {
                self.err(
                    Diagnostic::error(t.span, "`rust.` types are only for shipped library modules")
                        .with_note("Rust types are not part of the language for programs"),
                );
            }
            return Type::Error;
        }
        if n != targs.len() {
            if !quiet {
                self.err(Diagnostic::error(
                    t.span,
                    format!(
                        "`{}` takes {n} type argument{}",
                        name.name,
                        if n == 1 { "" } else { "s" }
                    ),
                ));
            }
            return Type::Error;
        }
        if targs.iter().any(Type::is_error) {
            return Type::Error;
        }
        let ty = Type::Rust(bare.into(), targs);
        if !quiet {
            self.typed.rust_refs.insert(name.span, ty.clone());
        }
        ty
    }
}

impl Checker<'_> {
    pub(crate) fn is_rust_call(&self, func: &Expr) -> bool {
        matches!(
            self.typed.res.uses.get(&func.span),
            Some(Res::Builtin(Builtin::RustCall))
        )
    }

    fn in_library(&self, span: Span) -> bool {
        if span.file == crate::driver::source::PRELUDE_FILE {
            return true;
        }
        let m = self.typed.res.module_of_file(span.file);
        self.typed.res.modules[m].library
    }

    pub(crate) fn rust_call(&mut self, call: &Expr, args: &[Arg], hint: Option<Type>) -> Type {
        if !self.in_library(call.span) {
            self.err(
                Diagnostic::error(call.span, "`rust_call` is only for shipped library modules")
                    .with_note("Rust functions are not part of the language for programs"),
            );
            self.synth_args(args);
            return Type::Error;
        }
        let path = match args.first().map(|a| (&a.value.kind, a.name.is_none())) {
            Some((ExprKind::Str(s), true)) => s.clone(),
            _ => {
                self.err(Diagnostic::error(
                    call.span,
                    "`rust_call` takes the function path as its first argument, as in `rust_call(\"module::function\", ...)`",
                ));
                self.synth_args(args);
                return Type::Error;
            }
        };
        if !valid_path(&path) {
            self.err(Diagnostic::error(
                args[0].value.span,
                format!("`{path}` is not a runtime function path like `module::function`"),
            ));
        }
        self.synth_args(&args[1..]);
        if takes_loc(&path) {
            match self.cur_fn {
                Some(f) => {
                    self.typed.loc_fns.insert(f);
                }
                None => self.err(Diagnostic::error(
                    call.span,
                    "a `_at` runtime function can only be called from a function",
                )),
            }
        }
        match hint {
            Some(t) => t,
            None => {
                self.err(
                    Diagnostic::error(call.span, "`rust_call` needs a result type")
                        .with_note("return it, or assign it to a local with an annotation: `x: T = rust_call(...)`"),
                );
                Type::Error
            }
        }
    }

    pub(crate) fn note_lib_call(&mut self, span: Span, callee: FuncId) {
        if let Some(f) = self.cur_fn {
            if self.in_library(span) {
                self.typed.lib_calls.push((f, callee));
            }
        }
    }

    pub(crate) fn close_loc_fns(&mut self) {
        loop {
            let mut grew = false;
            for &(caller, callee) in &self.typed.lib_calls {
                if self.typed.loc_fns.contains(&callee) && self.typed.loc_fns.insert(caller) {
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
    }
}

fn valid_path(path: &str) -> bool {
    let parts: Vec<&str> = path.split("::").collect();
    parts.len() >= 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

/// Runtime functions named `*_at` take a trailing `&Loc`.
pub(crate) fn takes_loc(path: &str) -> bool {
    path.ends_with("_at")
}
