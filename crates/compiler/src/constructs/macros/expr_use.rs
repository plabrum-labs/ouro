//! Expression macros: `name(args)` and `recv.name(args)` where `name` is a
//! macro the file imports. The returned expression replaces the call.

use ouro_syntax::{Kind, Node};

use super::boundary::{Enc, Expansion};
use super::expand::{Expander, MAX_DEPTH};
use crate::driver::diag::Diagnostic;

impl Expander<'_> {
    pub(crate) fn expr_macro(&mut self, e: &mut Node) {
        for depth in 0.. {
            if e.kind != Kind::Call {
                return;
            }
            let func = e.part("func");
            let (word, recv) = match func.kind {
                Kind::Name => (func.clone(), None),
                Kind::Attr => (func.part("name").clone(), Some(func.part("base").clone())),
                _ => return,
            };
            let Some(lib) = self.lib_macro(self.cur, &word.text) else {
                return;
            };
            self.macro_uses
                .push((word.span, lib.module, word.text.to_string()));
            if depth > MAX_DEPTH {
                self.diags.push(Diagnostic::error(
                    word.span,
                    format!("macro `{}` keeps making more macro uses", word.text),
                ));
                return;
            }
            let mut enc = Enc::user();
            let node = enc.expr_use(&word.text, e.span, recv.as_ref(), e.parts("args"));
            let Some(ran) = self.run_lib(&lib, &word.text, node, &mut enc, e.span) else {
                *e = Node::leaf(Kind::ErrorExpr, "", e.span);
                return;
            };
            let x = Expansion {
                macro_name: word.text.to_string(),
                code: None,
                at_use: None,
                op_span: None,
                contract: false,
                blame: None,
            };
            let span = e.span;
            let reported = x.clone();
            *e = self.decode(&enc, span, x, Some(lib.file), ran, |dec, n| dec.expr(n));
            // Errors and traps in the made expression report at the use.
            if matches!(
                e.kind,
                Kind::Call
                    | Kind::Binary
                    | Kind::Index
                    | Kind::Slice
                    | Kind::Attr
                    | Kind::Unary
                    | Kind::Cond
            ) {
                e.span = self.fresh(span);
                self.expansions.insert(e.span, reported);
            }
        }
    }
}
