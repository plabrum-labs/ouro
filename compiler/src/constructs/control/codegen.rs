use crate::pipeline::ast::*;
use crate::pipeline::codegen::*;

impl Gen<'_> {
    /// `return e`. A self call in tail position (`e` itself, or an arm of a
    /// conditional expression in tail position) becomes a jump back to the
    /// top of the function's loop; a conditional expression with such an
    /// arm is lowered to an `if` whose branches each return.
    pub(crate) fn return_value(&mut self, e: &Expr) {
        if !self.lend_rets.is_empty() {
            self.lend_return(Some(e));
            return;
        }
        // In a function that can raise, a self call inside a `try` body is an
        // ordinary call, so the `try` still sees its errors.
        let in_try = self.fallible() && self.targets.iter().any(Option::is_some);
        if self.tail && !in_try {
            let inner = strip_parens(e);
            if let Some(args) = is_self_call(inner, self.func, self.typed) {
                self.tail_call(inner.span, args);
                return;
            }
            if let ExprKind::Cond {
                then,
                cond,
                otherwise,
            } = &inner.kind
            {
                // A self call has exactly the return type, so the
                // conditional (and any parentheses) needs no coercion of
                // its own; each arm carries its own.
                if expr_has_tail_call(inner, self.func, self.typed)
                    && !self.typed.coercions.contains_key(&e.span)
                    && !self.typed.coercions.contains_key(&inner.span)
                {
                    let c = self.expr(cond);
                    self.line(&format!("if {c} {{"));
                    self.indent += 1;
                    self.return_value(then);
                    self.indent -= 1;
                    self.line("} else {");
                    self.indent += 1;
                    self.return_value(otherwise);
                    self.indent -= 1;
                    self.line("}");
                    return;
                }
            }
        }
        let v = self.expr(e);
        if self.fallible() {
            self.line(&format!("return ::std::result::Result::Ok({v});"));
        } else {
            self.line(&format!("return {v};"));
        }
    }
}
