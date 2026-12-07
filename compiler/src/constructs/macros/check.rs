use std::collections::HashMap;

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::info::ParamSig;
use crate::pipeline::sema::resolve::{Builtin, FuncId, Item};
use crate::pipeline::sema::types::*;

use super::Expansion;

/// An `and` or `or` the `macros` module's macros expanded (`b if a else False`,
/// `True if a else b`): the operator, its span, and the two operands.
pub(crate) fn logic_of<'e>(
    e: &'e Expr,
    expansions: &HashMap<Span, Expansion>,
) -> Option<(BinOp, Span, &'e Expr, &'e Expr)> {
    let ExprKind::Cond {
        then,
        cond,
        otherwise,
    } = &e.kind
    else {
        return None;
    };
    let x = expansions.get(&e.span)?;
    let op_span = x.op_span.unwrap_or(e.span);
    match x.macro_name.as_str() {
        "and" if matches!(otherwise.kind, ExprKind::Bool(false)) => {
            Some((BinOp::And, op_span, cond, then))
        }
        "or" if matches!(then.kind, ExprKind::Bool(true)) => {
            Some((BinOp::Or, op_span, cond, otherwise))
        }
        _ => None,
    }
}

impl Checker<'_> {
    pub(crate) fn macros_type(&self, name: &str) -> Option<Type> {
        let m = self.typed.res.macros_module()?;
        match self.typed.res.scopes[m].own.get(name)? {
            Item::Type(id) => Some(Type::Named(*id, name.into(), Vec::new())),
            _ => None,
        }
    }

    pub(crate) fn syntax_type(&self) -> Option<Type> {
        self.macros_type("Syntax")
    }

    /// What a hole or `collect` takes: code (`Syntax`, or a view of it such
    /// as `Param` or `Def`), a `str`, `int` or `bool`, or one of those or
    /// `None`.
    fn quotable(&self, t: &Type, syntax: &Type) -> bool {
        match t {
            Type::Str | Type::Int | Type::Bool | Type::Error => true,
            Type::Optional(inner) => self.quotable(inner, syntax),
            Type::Named(id, ..) => {
                t == syntax
                    || self.typed.record(*id).is_some_and(|r| {
                        r.fields
                            .iter()
                            .any(|f| f.name == "syntax" && &f.ty == syntax)
                    })
            }
            _ => false,
        }
    }

    fn not_quotable(&mut self, span: Span, t: &Type, what: &str) {
        self.err(
            Diagnostic::error(span, format!("{what} takes code or a plain value, not `{t}`"))
                .with_note("code is `Syntax` or a view of it such as `Param` or `Def`; a plain value is a `str`, `int` or `bool`"),
        );
    }

    /// `and`/`or` after expansion, checked as the operator it was.
    pub(crate) fn logic(&mut self, e: &Expr) -> Option<Type> {
        let (op, op_span, lhs, rhs) = logic_of(e, &self.typed.res.expansions)?;
        let ExprKind::Cond {
            then, otherwise, ..
        } = &e.kind
        else {
            return None;
        };
        let literal = if op == BinOp::And { otherwise } else { then };
        self.typed.expr_types.insert(literal.span, Type::Bool);
        Some(self.binary(op, op_span, lhs, rhs))
    }

    pub(crate) fn quote_expr(&mut self, q: &Quote) -> Type {
        let Some(syntax) = self.syntax_type() else {
            self.err(
                Diagnostic::error(q.kw_span, "`quote:` needs the `macros` module").with_note(
                    "import what the macro uses, as in `from macros import Syntax, Use`",
                ),
            );
            return Type::Error;
        };
        let module = self.module;
        let in_macro = self
            .cur_fn
            .is_some_and(|f| self.typed.res.func_decl(module, f).head == DeclHead::Macro);
        if !in_macro {
            self.typed.uses_syntax = true;
        }
        for h in &q.holes {
            let t = self.synth(&h.expr);
            let item = match (&t, h.splice) {
                (Type::List(item), true) => (**item).clone(),
                (Type::Error, _) => continue,
                (_, true) => {
                    self.err(Diagnostic::error(
                        h.expr.span,
                        format!("`{{..x}}` spreads a list, and this is `{t}`"),
                    ));
                    continue;
                }
                (_, false) => t.clone(),
            };
            if !self.quotable(&item, &syntax) {
                self.not_quotable(h.expr.span, &t, "a hole");
            }
        }
        syntax
    }

    pub(crate) fn host_call(&mut self, call: &Expr, b: Builtin, args: &[Arg]) -> Type {
        let Some(syntax) = self.syntax_type() else {
            return Type::Error;
        };
        self.typed.uses_syntax = true;
        if b == Builtin::HostDefinition {
            let params = [ParamSig {
                name: "name".into(),
                span: None,
                ty: syntax.clone(),
            }];
            self.args(call, b.name(), None, &params, args, &mut None);
            return syntax;
        }
        let params = [
            ParamSig {
                name: "target".into(),
                span: None,
                ty: Type::Optional(Box::new(syntax.clone())),
            },
            ParamSig {
                name: "item".into(),
                span: None,
                ty: Type::Error,
            },
        ];
        self.args(call, b.name(), None, &params, args, &mut None);
        let item = args
            .iter()
            .find(|a| a.name.as_ref().is_some_and(|n| n.name == "item"))
            .or_else(|| args.iter().filter(|a| a.name.is_none()).nth(1));
        if let Some(a) = item {
            if let Some(t) = self.typed.expr_types.get(&a.value.span).cloned() {
                if !self.quotable(&t, &syntax) {
                    self.not_quotable(a.value.span, &t, "`collect`");
                }
            }
        }
        Type::None
    }

    /// A call to a macro: macros only run while compiling.
    pub(crate) fn macro_called(&mut self, call: &Expr, decl: &Decl) {
        self.err(
            Diagnostic::error(
                call.span,
                format!(
                    "`{}` is a macro: it runs while compiling, and can't be called",
                    decl.name.name
                ),
            )
            .with_label(decl.name.span, "the macro is defined here")
            .with_note(format!(
                "use it at the start of a line, as in `{} name:`",
                decl.name.name
            )),
        );
    }

    /// Every macro takes the use and returns code, or `None` for nothing.
    pub(crate) fn macro_decls(&mut self) {
        let (Some(syntax), Some(use_ty)) = (self.syntax_type(), self.macros_type("Use")) else {
            return;
        };
        let module = self.module;
        for i in 0..self.typed.res.func_locs.len() {
            let f = FuncId(i as u32);
            let decl = self.typed.res.func_decl(module, f);
            if decl.head != DeclHead::Macro {
                continue;
            }
            let Some(sig) = self.typed.sigs[i].clone() else {
                continue;
            };
            let params_ok = sig.params.len() == 1 && sig.params[0].ty == use_ty;
            let ret_ok = sig.ret == syntax
                || sig.ret == Type::None
                || sig.ret == Type::Optional(Box::new(syntax.clone()));
            if params_ok && ret_ok && sig.raises.is_empty() && sig.tparams.is_empty() {
                continue;
            }
            self.err(
                Diagnostic::error(
                    decl.name.span,
                    format!(
                        "the macro `{}` must take one `Use` and return `Syntax` or `None`",
                        decl.name.name
                    ),
                )
                .with_note(format!(
                    "write `macro {}(use: Use) -> Syntax:`, after `from macros import Syntax, Use`",
                    decl.name.name
                )),
            );
        }
    }
}

pub(crate) fn is_elif_else(block: &Block, expansions: &HashMap<Span, Expansion>) -> bool {
    expansions
        .get(&block.span)
        .is_some_and(|x| x.macro_name == "elif")
}
