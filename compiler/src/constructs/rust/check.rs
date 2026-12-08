use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::{Decl, Ident, TypeExpr};
use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::resolve::FuncId;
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
    fn in_library(&self, span: Span) -> bool {
        if span.file == crate::driver::source::PRELUDE_FILE {
            return true;
        }
        let m = self.typed.res.module_of_file(span.file);
        self.typed.res.modules[m].library
    }

    /// `extern def`: shipped modules only, and a plain function: what the
    /// runtime function does when it fails is its own business, so it can't
    /// say `raises` or `lends`.
    pub(crate) fn check_extern(&mut self, id: FuncId, decl: &Decl) {
        let Some(kw) = decl.external else { return };
        for (span, what) in [
            (decl.raises.as_ref().map(|r| r.span), "raise"),
            (decl.lends, "lend"),
        ] {
            if let Some(span) = span {
                self.err(Diagnostic::error(
                    span,
                    format!("an `extern def` can't {what}: a runtime function returns its result"),
                ));
            }
        }
        if !self.in_library(kw) {
            self.err(
                Diagnostic::error(kw, "`extern def` is only for shipped library modules")
                    .with_note("Rust functions are not part of the language for programs"),
            );
            return;
        }
        if takes_loc(&decl.name.name) {
            self.typed.loc_fns.insert(id);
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

/// Runtime functions named `*_at` take a trailing `&Loc`.
pub(crate) fn takes_loc(path: &str) -> bool {
    path.ends_with("_at")
}
