use super::*;

impl Gen<'_> {
    pub(crate) fn block_stmts(&mut self, block: &Block) {
        for s in &block.stmts {
            self.stmt(s);
        }
    }

    pub(super) fn block(&mut self, block: &Block) {
        self.indent += 1;
        self.block_stmts(block);
        self.indent -= 1;
    }

    pub(super) fn stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Yield { target, value, .. } => self.yield_stmt(target.as_ref(), value),
            StmtKind::With {
                call, name, body, ..
            } => self.with_stmt(stmt, call, name, body),
            StmtKind::Let {
                target,
                value,
                except,
                ..
            } => {
                let v = match except {
                    Some(ex)
                        if matches!(self.typed.excepts[&value.span], ExceptKind::Raised { .. }) =>
                    {
                        self.except_raised(value, ex)
                    }
                    Some(ex) => {
                        let v = self.expr(value);
                        self.except_expr(value, v, ex)
                    }
                    None => self.expr(value),
                };
                match target {
                    BindTarget::Name(ident) => {
                        let id = self.typed.res.bindings[&ident.span];
                        let t = rust_type(&self.typed.local_types[id.0 as usize], self.typed);
                        let name = mangle("v", &ident.name);
                        self.line(&format!("let {name}: {t} = {v};"));
                    }
                    BindTarget::Discard(_) => self.line(&format!("let _ = {v};")),
                    BindTarget::Tuple(items, _) => {
                        let local_type = |this: &Self, ident: &Ident| {
                            let id = this.typed.res.bindings[&ident.span];
                            rust_type(&this.typed.local_types[id.0 as usize], this.typed)
                        };
                        let pat: Vec<String> = items
                            .iter()
                            .map(|t| match t {
                                BindTarget::Name(n) => mangle("v", &n.name),
                                _ => "_".to_string(),
                            })
                            .collect();
                        let tys: Vec<String> = items
                            .iter()
                            .map(|t| match t {
                                BindTarget::Name(n) => local_type(self, n),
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
            StmtKind::Return(None) if !self.lend_rets.is_empty() => self.lend_return(None),
            StmtKind::Return(None) if self.fallible() => {
                self.line("return ::std::result::Result::Ok(());")
            }
            StmtKind::Return(None) => self.line("return;"),
            StmtKind::Raise(value) => {
                let e = match value {
                    Some(v) => {
                        let t = self.typed.raises_at[&stmt.span].clone();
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
            StmtKind::Try { body, arms, .. } => self.try_stmt(stmt, body, arms),
            StmtKind::Return(Some(e)) if self.lends() && self.lend_rets.is_empty() => {
                self.lending_return(e)
            }
            StmtKind::Return(Some(e)) => self.return_value(e),
            StmtKind::If {
                branches,
                else_body,
            } => {
                for (i, b) in branches.iter().enumerate() {
                    let c = self.expr(&b.cond);
                    if i == 0 {
                        self.line(&format!("if {c} {{"));
                    } else {
                        self.line(&format!("}} else if {c} {{"));
                    }
                    self.block(&b.body);
                }
                if let Some(body) = else_body {
                    self.line("} else {");
                    self.block(body);
                }
                self.line("}");
            }
            StmtKind::Pass => {}
            StmtKind::Expr(e) => {
                let v = self.expr(e);
                self.line(&format!("{v};"));
            }
            StmtKind::Match { scrutinee, arms } => self.match_stmt(scrutinee, arms),
            StmtKind::Error => unreachable!("error statement reached codegen"),
        }
    }

    /// If `subject` matches `tp` (and the guard holds), bind its names, run
    /// `body` and leave the labeled block `label`.
    pub(crate) fn arm_alt(
        &mut self,
        tp: &TPat,
        subject: &str,
        guard: Option<&Expr>,
        body: &Block,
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
