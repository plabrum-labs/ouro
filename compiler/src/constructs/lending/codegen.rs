//! Lowering of lending definitions: the borrower closure parameter,
//! `yield`, and `return g(...)`.

use crate::pipeline::codegen::*;
use crate::pipeline::sema::flow;
use crate::pipeline::sema::info::FuncSig;
use crate::pipeline::sema::resolve::{Item, Res};
use crate::pipeline::sema::typed::CallKind;
use crate::pipeline::tree::{v, View};

impl Gen<'_> {
    /// Whether the current function lends.
    pub(crate) fn lends(&self) -> bool {
        self.typed.sigs[self.func.0 as usize]
            .as_ref()
            .is_some_and(|s| s.lends)
    }

    /// A lending `def`: it takes the borrower as its last parameter and
    /// returns what the borrower returned (or the setup's error). The code
    /// after the `yield` is the cleanup.
    pub(crate) fn lending_decl(&mut self, sig: &FuncSig, body: v::Block, name: &str) {
        self.tail = false;
        self.targets.clear();
        self.caught.clear();
        let mut params: Vec<String> = sig
            .params
            .iter()
            .map(|p| {
                let t = rust_type(&p.ty, self.typed);
                format!("{}: {t}", mangle("v", &p.name))
            })
            .collect();
        if self.needs_loc(self.func) {
            params.push("__loc: &::ouro_rt::Loc".to_string());
        }
        params.push(format!("__with: {}", with_type(&sig.ret, self.typed)));
        self.line(&format!(
            "pub(crate) fn {name}({}) -> ::std::result::Result<(), crate::__Raised> {{",
            params.join(", ")
        ));
        self.indent += 1;
        self.line("let mut __lent: ::std::result::Result<(), crate::__Raised> = ::std::result::Result::Ok(());");
        self.block_stmts(body);
        self.line("__lent");
        self.indent -= 1;
        self.line("}");
    }

    /// `yield v` and `name = yield v`.
    pub(crate) fn yield_stmt(&mut self, target: Option<v::Target>, value: v::Expr) {
        let v = self.expr(value);
        self.line(&format!("__lent = __with({v});"));
        let Some(v::Target::Name(ident)) = target else {
            return;
        };
        let outcome = self
            .typed
            .res
            .prelude()
            .and_then(|m| self.typed.res.scopes.get(m)?.own.get("Outcome").copied());
        let Some(Item::Type(id)) = outcome else {
            unreachable!("the prelude declares `Outcome`")
        };
        let ok = self.build_variant(id, 0, &[], &[]);
        let failed = self.build_variant(id, 1, &[], &[]);
        self.line(&format!(
            "let {} = if __lent.is_ok() {{ {ok} }} else {{ {failed} }};",
            mangle("v", ident.text())
        ));
    }

    /// `return g(...)`: pass the borrower on.
    pub(crate) fn lending_return(&mut self, e: v::Expr) {
        self.pass_with = true;
        let v = self.expr(strip_parens(e));
        self.pass_with = false;
        self.line(&format!("return {v};"));
    }
}

impl Gen<'_> {
    /// `return` inside a `with` block: store the value for the code after
    /// the block, and leave the block's closure.
    pub(crate) fn lend_return(&mut self, value: Option<v::Expr>) {
        let v = value.map_or_else(|| "()".to_string(), |e| self.expr(e));
        let r = self.lend_rets.last().cloned().expect("inside a `with`");
        self.line(&format!(
            "{{ {r} = ::std::option::Option::Some({v}); return ::std::result::Result::Ok(()); }}"
        ));
    }

    /// `with f(a) as name: body`.
    pub(crate) fn with_stmt(
        &mut self,
        stmt: v::Stmt,
        call: v::Expr,
        name: v::Target,
        body: v::Block,
    ) {
        let inner = strip_parens(call);
        let v::Expr::Call(c) = inner else {
            unreachable!("a checked `with` calls a function")
        };
        let func = c.func();
        let arg_nodes = self.with_defaults(inner.span(), &c.args().collect::<Vec<_>>());
        let args = &arg_nodes.iter().map(v::Arg::of).collect::<Vec<_>>();
        let n = self.fresh().trim_start_matches("__t").to_string();
        let (ret, res) = (format!("__ret{n}"), format!("__r{n}"));
        // `R`: what the enclosing function returns; a lending one returns
        // nothing of its own.
        let sig = self.typed.sigs[self.func.0 as usize].clone().unwrap();
        let r_ty = if sig.lends {
            "()".to_string()
        } else {
            rust_type(&sig.ret, self.typed)
        };
        self.line(&format!(
            "let mut {ret}: ::std::option::Option<{r_ty}> = ::std::option::Option::None;"
        ));
        // The callee and arguments, in the outer context, in source order.
        let (callee, order): (String, Vec<usize>) =
            if matches!(self.typed.calls.get(&inner.span()), Some(CallKind::FnValue)) {
                let t = self.fresh();
                let f = self.expr(func);
                self.line(&format!("let {t} = {f};"));
                (format!("({t}.0)"), (0..args.len()).collect())
            } else {
                let Some(&Res::Func(id)) = self.typed.res.uses.get(&func.span()) else {
                    unreachable!("a checked `with` calls a lending function")
                };
                let fsig = self.typed.sigs[id.0 as usize].clone().unwrap();
                let names: Vec<&str> = fsig.params.iter().map(|p| p.name.as_str()).collect();
                (self.func_path(id), arg_order(&names, args))
            };
        let mut temps = Vec::new();
        for a in args {
            let t = self.fresh();
            let v = self.expr(a.value());
            self.line(&format!("let {t} = {v};"));
            temps.push(t);
        }
        let mut vals: Vec<&str> = order.iter().map(|&i| temps[i].as_str()).collect();
        let loc = match self.typed.res.uses.get(&func.span()) {
            Some(&Res::Func(id)) if self.needs_loc(id) => Some(if self.needs_loc(self.func) {
                "__loc".to_string()
            } else {
                self.loc(inner.span())
            }),
            _ => None,
        };
        vals.extend(loc.as_deref());
        // The borrower: the block as a closure.
        let lent = rust_type(self.ty(inner), self.typed);
        let param = match name {
            v::Target::Name(ident) => format!("{}: {lent}", mangle("v", ident.text())),
            v::Target::Discard(_) | v::Target::Targets(_) => format!("_: {lent}"),
        };
        let sep = if vals.is_empty() { "" } else { ", " };
        self.line(&format!(
            "let {res} = {callee}({}{sep}&mut |{param}| -> ::std::result::Result<(), crate::__Raised> {{",
            vals.join(", ")
        ));
        self.indent += 1;
        let saved = (
            std::mem::replace(&mut self.targets, vec![None]),
            self.tail,
            std::mem::take(&mut self.pass_with),
        );
        self.tail = false;
        self.lend_rets.push(ret.clone());
        self.block_stmts(body);
        self.lend_rets.pop();
        (self.targets, self.tail, self.pass_with) = saved;
        self.line("::std::result::Result::Ok(())");
        self.indent -= 1;
        self.line("});");
        // The callee's error (setup failed, or the block's error came back).
        self.line(&format!(
            "if let ::std::result::Result::Err(__e) = {res} {{"
        ));
        self.indent += 1;
        // A function that can't raise has no `Err` to return; the callee
        // can't have raised either (the checker would have said so).
        let can_err = sig.lends
            || self.fallible()
            || !self.lend_rets.is_empty()
            || matches!(self.targets.last(), Some(Some(_)));
        if can_err {
            let p = self.propagate("__e");
            self.line(&format!("{p};"));
        } else {
            self.line("::std::unreachable!();");
        }
        self.indent -= 1;
        self.line("}");
        // A `return` in the block.
        self.line(&format!(
            "if let ::std::option::Option::Some(__v) = {ret} {{"
        ));
        self.indent += 1;
        if !self.lend_rets.is_empty() {
            let outer = self.lend_rets.last().cloned().unwrap();
            self.line(&format!(
                "{outer} = ::std::option::Option::Some(__v); return ::std::result::Result::Ok(());"
            ));
        } else if sig.lends {
            self.line("return __lent;");
        } else if self.fallible() {
            self.line("return ::std::result::Result::Ok(__v);");
        } else {
            self.line("return __v;");
        }
        self.indent -= 1;
        self.line("}");
        let none = std::collections::HashSet::new();
        if flow::stmt_flow(stmt, &none) == flow::Flow::Exits {
            self.line("::std::unreachable!();");
        }
    }
}
