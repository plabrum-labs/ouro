use super::*;

impl Gen<'_> {
    pub(crate) fn block_stmts(&mut self, block: v::Block) {
        for s in block.stmts() {
            self.stmt(s);
        }
    }

    pub(super) fn block(&mut self, block: v::Block) {
        self.indent += 1;
        self.block_stmts(block);
        self.indent -= 1;
    }

    pub(super) fn stmt(&mut self, stmt: v::Stmt) {
        match stmt {
            v::Stmt::Yield(y) => self.yield_stmt(y.target(), y.value()),
            v::Stmt::With(w) => self.with_stmt(stmt, w.call(), w.target(), w.body()),
            v::Stmt::Let(l) => {
                let value = l.value();
                let v = match l.except() {
                    Some(ex)
                        if matches!(
                            self.typed.excepts[&value.span()],
                            ExceptKind::Raised { .. }
                        ) =>
                    {
                        self.except_raised(value, ex)
                    }
                    Some(ex) => {
                        let v = self.expr(value);
                        self.except_expr(value, v, ex)
                    }
                    None => self.expr(value),
                };
                match l.target() {
                    v::Target::Name(ident) => {
                        let id = self.typed.res.bindings[&ident.span()];
                        let t = rust_type(&self.typed.local_types[id.0 as usize], self.typed);
                        let name = mangle("v", ident.text());
                        self.line(&format!("let {name}: {t} = {v};"));
                    }
                    v::Target::Discard(_) | v::Target::Hole(_) => {
                        self.line(&format!("let _ = {v};"))
                    }
                    v::Target::Targets(items) => {
                        let local_type = |this: &Self, ident: v::Name| {
                            let id = this.typed.res.bindings[&ident.span()];
                            rust_type(&this.typed.local_types[id.0 as usize], this.typed)
                        };
                        let pat: Vec<String> = items
                            .items()
                            .map(|t| match t {
                                v::Target::Name(n) => mangle("v", n.text()),
                                _ => "_".to_string(),
                            })
                            .collect();
                        let tys: Vec<String> = items
                            .items()
                            .map(|t| match t {
                                v::Target::Name(n) => local_type(self, n),
                                _ => "_".to_string(),
                            })
                            .collect();
                        self.line(&format!(
                            "let ({}): ({}) = {v};",
                            pat.join(", "),
                            tys.join(", ")
                        ));
                    }
                }
            }
            v::Stmt::Return(r) if r.value().is_none() && !self.lend_rets.is_empty() => {
                self.lend_return(None)
            }
            v::Stmt::Return(r) if r.value().is_none() && self.fallible() => {
                self.line("return ::std::result::Result::Ok(());")
            }
            v::Stmt::Return(r) if r.value().is_none() => self.line("return;"),
            v::Stmt::Raise(r) => {
                let e = match r.value() {
                    Some(v) => {
                        let t = self.typed.raises_at[&stmt.span()].clone();
                        let v = self.expr(v);
                        if !t.is_closed() {
                            format!(
                                "<{} as crate::__Error>::raise({v})",
                                rust_type(&t, self.typed)
                            )
                        } else {
                            format!("{}({v})", self.raised_variant(&t))
                        }
                    }
                    None => {
                        let c = self
                            .caught
                            .last()
                            .cloned()
                            .flatten()
                            .expect("a bare `raise` is inside a handler");
                        format!("{c}.clone()")
                    }
                };
                let p = self.propagate("__e");
                self.line(&format!("{{ let __e = {e}; {p}; }}"));
            }
            v::Stmt::Try(t) => self.try_stmt(stmt, t.body(), &t.arms().collect::<Vec<_>>()),
            v::Stmt::Return(r) => {
                let e = r
                    .value()
                    .expect("a return without a value is handled above");
                if self.lends() && self.lend_rets.is_empty() {
                    self.lending_return(e)
                } else {
                    self.return_value(e)
                }
            }
            v::Stmt::If(i) => {
                for (n, b) in i.branches().enumerate() {
                    let c = self.expr(b.cond());
                    if n == 0 {
                        self.line(&format!("if {c} {{"));
                    } else {
                        self.line(&format!("}} else if {c} {{"));
                    }
                    self.block(b.body());
                }
                if let Some(body) = i.else_body() {
                    self.line("} else {");
                    self.block(body);
                }
                self.line("}");
            }
            v::Stmt::Pass(_) => {}
            v::Stmt::ExprStmt(e) => {
                let v = self.expr(e.expr());
                self.line(&format!("{v};"));
            }
            v::Stmt::Match(m) => self.match_stmt(m.scrutinee(), &cases(m)),
            v::Stmt::StmtError(_) => unreachable!("error statement reached codegen"),
        }
    }

    /// If `subject` matches `tp` (and the guard holds), bind its names, run
    /// `body` and leave the labeled block `label`.
    pub(crate) fn arm_alt(
        &mut self,
        tp: &TPat,
        subject: &str,
        guard: Option<v::Expr>,
        body: v::Block,
        label: &str,
    ) {
        let mut conds = Vec::new();
        let mut binds = Vec::new();
        self.pat_code(tp, subject, &mut conds, &mut binds);
        let cond = if conds.is_empty() {
            "true".to_string()
        } else {
            conds.join(" && ")
        };
        self.line(&format!("if {cond} {{"));
        self.indent += 1;
        for (id, value) in &binds {
            let local = self.typed.res.local(*id);
            let name = mangle("v", &local.name);
            let t = rust_type(&self.typed.local_types[id.0 as usize], self.typed);
            self.line(&format!("let {name}: {t} = {value};"));
        }
        if let Some(g) = guard {
            let c = self.expr(g);
            self.line(&format!("if {c} {{"));
            self.indent += 1;
        }
        self.block_stmts(body);
        self.line(&format!("break {label};"));
        if guard.is_some() {
            self.indent -= 1;
            self.line("}");
        }
        self.indent -= 1;
        self.line("}");
    }
}
