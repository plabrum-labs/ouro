//! Expression macros: `name(args)` and `recv.name(args)` where `name` is a
//! macro the file imports. The returned expression replaces the call.

use super::decode::Expansion;
use super::encode::Enc;
use super::expand::{Expander, MAX_DEPTH};
use crate::driver::diag::Diagnostic;
use crate::pipeline::ast::*;

impl Expander<'_> {
    pub(crate) fn expr_macro(&mut self, e: &mut Expr) {
        for depth in 0.. {
            let ExprKind::Call { func, args } = &e.kind else {
                return;
            };
            let (word, recv) = match &func.kind {
                ExprKind::Name(n) => (
                    Ident {
                        name: n.clone(),
                        span: func.span,
                    },
                    None,
                ),
                ExprKind::Field { base, name } => (name.clone(), Some(&**base)),
                _ => return,
            };
            let Some(lib) = self.lib_macro(self.cur, &word.name) else {
                return;
            };
            self.macro_uses
                .push((word.span, lib.module, word.name.clone()));
            if depth > MAX_DEPTH {
                self.diags.push(Diagnostic::error(
                    word.span,
                    format!("macro `{}` keeps making more macro uses", word.name),
                ));
                return;
            }
            let mut enc = Enc::user();
            let node = enc.expr_use(&word.name, e, recv, args);
            let Some(ran) = self.run_lib(&lib, &word, node, &mut enc, e.span) else {
                *e = Expr {
                    kind: ExprKind::Error,
                    span: e.span,
                };
                return;
            };
            let x = Expansion {
                macro_name: word.name.clone(),
                code: None,
                at_use: None,
                op_span: None,
                contract: false,
            };
            let span = e.span;
            let reported = x.clone();
            *e = self.decode(&enc, span, x, Some(lib.file), ran, |dec, n| dec.expr(n));
            // Errors and traps in the made expression report at the use.
            if matches!(
                e.kind,
                ExprKind::Call { .. }
                    | ExprKind::Binary { .. }
                    | ExprKind::Index { .. }
                    | ExprKind::Slice { .. }
                    | ExprKind::Field { .. }
                    | ExprKind::Unary { .. }
                    | ExprKind::Cond { .. }
            ) {
                e.span = self.fresh(span);
                self.expansions.insert(e.span, reported);
            }
        }
    }
}
