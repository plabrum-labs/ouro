use crate::driver::span::Span;
use crate::pipeline::ast::{Arg, ExprKind};
use crate::pipeline::codegen::Gen;

use super::takes_loc;

impl Gen<'_> {
    pub(crate) fn rust_call(&mut self, args: &[Arg]) -> String {
        let ExprKind::Str(path) = &args[0].value.kind else {
            unreachable!("`rust_call` path is checked to be a string")
        };
        let mut vals: Vec<String> = args[1..].iter().map(|a| self.expr(&a.value)).collect();
        if takes_loc(path) {
            vals.push("__loc".into());
        }
        format!("::ouro_rt::{path}({})", vals.join(", "))
    }

    pub(crate) fn needs_loc(&self, f: crate::pipeline::sema::resolve::FuncId) -> bool {
        self.typed.loc_fns.contains(&f)
    }

    /// The hidden location argument of a method call, after any other.
    pub(crate) fn loc_arg(&mut self, f: crate::pipeline::sema::resolve::FuncId, span: Span) {
        if !self.needs_loc(f) {
            return;
        }
        let loc = if self.needs_loc(self.func) {
            "__loc".to_string()
        } else {
            self.loc(span)
        };
        self.extra_arg = Some(match self.extra_arg.take() {
            Some(other) => format!("{other}, {loc}"),
            None => loc,
        });
    }
}
