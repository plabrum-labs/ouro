use crate::pipeline::codegen::*;
use crate::pipeline::sema::exhaust::TPat;
use crate::pipeline::sema::flow;
use crate::pipeline::sema::typed::ExceptKind;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

impl Gen<'_> {
    /// `crate::__Raised::Ek` for error type `t`.
    pub(crate) fn raised_variant(&self, t: &Type) -> String {
        let k = self
            .typed
            .error_types
            .iter()
            .position(|e| e == t)
            .expect("an error type is registered");
        format!("crate::__Raised::E{k}")
    }

    /// `match e { Ok(v) => v, Err(err) => { block } }`, or the same on
    /// `Some`/`None`. The block leaves the function, so it needs no value.
    pub(crate) fn except_expr(&mut self, value: v::Expr, subject: String, ex: v::Except) -> String {
        let kind = self.typed.excepts[&value.span()].clone();
        // The block's statements are generated into a scratch buffer.
        let saved = std::mem::take(&mut self.out);
        let saved_indent = self.indent;
        self.indent = 0;
        self.block_stmts(ex.block());
        let body = std::mem::replace(&mut self.out, saved);
        self.indent = saved_indent;
        let body = body.replace('\n', " ");
        match kind {
            ExceptKind::Raised { .. } => unreachable!("lowered by except_raised"),
            ExceptKind::Optional => format!(
                "match {subject} {{ ::std::option::Option::Some(__ok) => __ok, ::std::option::Option::None => {{ {body} }} }}"
            ),
        }
    }

    /// A one-line `except` on a call that can raise: the whole right-hand
    /// side runs in a labeled block that every error leaves with `Err`.
    pub(crate) fn except_raised(&mut self, value: v::Expr, ex: v::Except) -> String {
        let ExceptKind::Raised { types } = self.typed.excepts[&value.span()].clone() else {
            unreachable!("checked as raised")
        };
        let n = self.fresh().trim_start_matches("__t").to_string();
        let label = format!("'__x{n}");
        let c = format!("__c{n}");
        self.targets.push(Some(label.clone()));
        let v = self.expr(value);
        self.targets.pop();
        let bind = match ex.binding().filter(|b| b.text() != "_") {
            Some(b) if types.len() == 1 => {
                let id = self.typed.res.bindings[&b.span()];
                let t = rust_type(&self.typed.local_types[id.0 as usize], self.typed);
                if !types[0].is_closed() {
                    format!(
                        "let {}: {t} = <{} as crate::__Error>::caught(&{c}).unwrap();",
                        mangle("v", b.text()),
                        rust_type(&types[0], self.typed)
                    )
                } else {
                    format!(
                        "let {}: {t} = match &{c} {{ {}(__x) => __x.clone(), _ => ::std::unreachable!() }};",
                        mangle("v", b.text()),
                        self.raised_variant(&types[0])
                    )
                }
            }
            _ => String::new(),
        };
        let saved = std::mem::take(&mut self.out);
        let saved_indent = self.indent;
        self.indent = 0;
        self.caught.push(Some(c.clone()));
        self.block_stmts(ex.block());
        self.caught.pop();
        let body = std::mem::replace(&mut self.out, saved);
        self.indent = saved_indent;
        let body = body.replace('\n', " ");
        format!(
            "match ({label}: {{ ::std::result::Result::Ok::<_, crate::__Raised>({v}) }}) {{ ::std::result::Result::Ok(__v) => __v, ::std::result::Result::Err({c}) => {{ {bind} {body} }} }}"
        )
    }

    /// `try:` body and `except` arms. The body is a labeled block that
    /// evaluates to `Err(error)` when something in it raises; the handlers
    /// then test the error against each arm in turn, like a `match`.
    pub(crate) fn try_stmt(&mut self, stmt: v::Stmt, body: v::Block, arms: &[v::ExceptArm]) {
        let info = self.typed.tries[&stmt.span()].clone();
        let n = self.fresh().trim_start_matches("__t").to_string();
        let (label, r, c, h) = (
            format!("'__try{n}"),
            format!("__r{n}"),
            format!("__c{n}"),
            format!("'__h{n}"),
        );
        self.line(&format!(
            "let {r}: ::std::result::Result<(), crate::__Raised> = {label}: {{"
        ));
        self.indent += 1;
        self.targets.push(Some(label));
        self.block_stmts(body);
        self.targets.pop();
        self.line("::std::result::Result::Ok(())");
        self.indent -= 1;
        self.line("};");
        self.line(&format!("if let ::std::result::Result::Err({c}) = {r} {{"));
        self.indent += 1;
        self.line(&format!("{h}: {{"));
        self.indent += 1;
        self.caught.push(Some(c.clone()));
        // Clauses for error parameters run after those for concrete types.
        let mut param_alts: Vec<(v::ExceptArm, &Type, &TPat)> = Vec::new();
        for (&arm, alts) in arms.iter().zip(&info.arms) {
            for (t, tp) in alts {
                if !t.is_closed() {
                    param_alts.push((arm, t, tp));
                    continue;
                }
                let ty = rust_type(t, self.typed);
                let s = format!("__s{n}");
                self.line(&format!("if let {}(__v) = &{c} {{", self.raised_variant(t)));
                self.indent += 1;
                self.line(&format!("let {s}: {ty} = __v.clone();"));
                let alts = if has_binds(tp) {
                    expand_or(tp)
                } else {
                    vec![tp.clone()]
                };
                for alt in &alts {
                    self.arm_alt(alt, &s, arm.guard(), arm.body(), &h);
                }
                self.indent -= 1;
                self.line("}");
            }
        }
        for (arm, t, tp) in &param_alts {
            let ty = rust_type(t, self.typed);
            let s = format!("__s{n}");
            self.line(&format!(
                "if let ::std::option::Option::Some({s}) = <{ty} as crate::__Error>::caught(&{c}) {{"
            ));
            self.indent += 1;
            let alts = if has_binds(tp) {
                expand_or(tp)
            } else {
                vec![(*tp).clone()]
            };
            for alt in &alts {
                self.arm_alt(alt, &s, arm.guard(), arm.body(), &h);
            }
            self.indent -= 1;
            self.line("}");
        }
        self.caught.pop();
        if info.covered.len() < info.types.len() {
            let p = self.propagate(&format!("{c}.clone()"));
            self.line(&format!("{p};"));
        } else {
            self.line("::std::unreachable!();");
        }
        self.indent -= 1;
        self.line("}");
        self.indent -= 1;
        self.line("}");
        let none = std::collections::HashSet::new();
        if flow::stmt_flow(stmt, &none) == flow::Flow::Exits {
            self.line("::std::unreachable!();");
        }
    }
}
