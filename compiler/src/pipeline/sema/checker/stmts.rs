use super::*;

impl Checker<'_> {
    // ----- declarations and statements ------------------------------------

    /// Check a top-level value's initializer against its annotation, or
    /// infer its type.
    pub(crate) fn value_decl(&mut self, id: FuncId, decl: &Decl) {
        let Some(init) = &decl.init else { return };
        match &decl.ret {
            Some(te) => {
                let declared = match &self.typed.sigs[id.0 as usize] {
                    Some(sig) => sig.ret.clone(),
                    None => Type::Error,
                };
                self.narrow.clear();
                self.func = None;
                self.check(init, &declared, &Ctx::Annotation(te.span));
            }
            None => {
                self.value_type(id);
            }
        }
    }

    /// The type of top-level value `f`, inferring it from its initializer
    /// the first time it is needed.
    pub(crate) fn value_type(&mut self, f: FuncId) -> Type {
        if let Some(t) = self.dependency_value(f) {
            return t;
        }
        if let Some(sig) = &self.typed.sigs[f.0 as usize] {
            return sig.ret.clone();
        }
        if !self.value_started.insert(f) {
            // Being inferred (a cycle, reported by the resolver) or failed.
            return Type::Error;
        }
        let decl = self.typed.res.func_decl(self.module, f);
        let Some(init) = &decl.init else {
            return Type::Error;
        };
        let saved_func = self.func.take();
        let saved_narrow = std::mem::take(&mut self.narrow);
        let saved_damaged = std::mem::replace(&mut self.damaged, false);
        let t = self.synth(init);
        self.func = saved_func;
        self.narrow = saved_narrow;
        self.damaged = saved_damaged;
        if !t.is_error() {
            self.typed.sigs[f.0 as usize] = Some(FuncSig {
                params: Vec::new(),
                ret: t.clone(),
                tparams: Vec::new(),
                ..FuncSig::no_raises()
            });
        }
        t
    }

    pub(crate) fn block(&mut self, block: &Block) {
        self.block_facts(block);
    }

    /// Check `block`, and give what is narrowed at its end.
    pub(crate) fn block_facts(&mut self, block: &Block) -> Facts {
        let mark = self.narrow.len();
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
        self.narrow.split_off(mark)
    }

    pub(crate) fn stmt(&mut self, stmt: &Stmt) {
        let saved = self.in_cleanup;
        self.in_cleanup = self.lend_cleanup.contains(&stmt.span);
        self.stmt_inner(stmt);
        self.in_cleanup = saved;
    }

    fn stmt_inner(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Yield {
                target,
                value,
                yield_span,
            } => self.yield_stmt(target.as_ref(), value, *yield_span),
            StmtKind::With {
                call, name, body, ..
            } => self.with_stmt(call, name, body),
            StmtKind::Let {
                target,
                ty,
                value,
                except: Some(ex),
            } => self.except_let(target, ty.as_ref(), value, ex),
            StmtKind::Let {
                target, ty, value, ..
            } => {
                let t = match ty {
                    Some(te) => {
                        let declared = self.lower(te, false);
                        self.check(value, &declared, &Ctx::Annotation(te.span));
                        declared
                    }
                    None => self.synth(value),
                };
                if let BindTarget::Name(ident) = target {
                    if let Some(&id) = self.typed.res.bindings.get(&ident.span) {
                        self.typed.local_types[id.0 as usize] = t;
                    }
                }
            }
            StmtKind::Return(value) => self.return_stmt(stmt.span, value.as_ref()),
            StmtKind::If {
                branches,
                else_body,
            } => self.if_stmt(branches, else_body.as_ref()),
            StmtKind::Expr(e) => self.expr_stmt(stmt, e),
            StmtKind::Match { scrutinee, arms } => self.match_stmt(stmt, scrutinee, arms),
            StmtKind::Raise(value) => self.raise_stmt(stmt, value.as_ref()),
            StmtKind::Try { body, arms, .. } => self.try_stmt(stmt, body, arms),
            StmtKind::Pass | StmtKind::Error => {}
        }
    }

    pub(crate) fn expr_stmt(&mut self, stmt: &Stmt, e: &Expr) {
        let inner = strip_parens(e);
        match &inner.kind {
            ExprKind::Error => {}
            ExprKind::Call { func, .. } => {
                if self.is_rust_call(func) {
                    self.hint = Some(Type::None);
                }
                let t = self.synth(e);
                if t.is_error() {
                    self.unknown_stmts.insert(stmt.span);
                }
                if !t.is_error() && t != Type::None {
                    let call = self.short(e, "...");
                    let d = Diagnostic::error(e.span, "the result of this call is not used")
                        .with_primary_label(format!("this is `{t}`"))
                        .with_note(format!("write `_ = {call}` to discard it explicitly"));
                    self.err(d);
                }
            }
            _ => {
                let t = self.synth(e);
                if t.is_error() {
                    self.unknown_stmts.insert(stmt.span);
                } else {
                    self.err(
                        Diagnostic::error(e.span, "only a call can be used as a statement")
                            .with_primary_label("this value is never used")
                            .with_note("to keep the value, bind it to a name: `name = ...`"),
                    );
                }
            }
        }
    }

    // ----- narrowing ------------------------------------------------------

    /// The narrowable path `e` reads, if it is one. Field accesses must have
    /// been checked already.
    pub(crate) fn path_of(&self, e: &Expr) -> Option<Path> {
        let e = strip_parens(e);
        match &e.kind {
            ExprKind::Name(_) => match self.typed.res.uses.get(&e.span)? {
                Res::Local(id) => Some(Path {
                    root: *id,
                    fields: Vec::new(),
                }),
                _ => None,
            },
            ExprKind::Field { base, name } => match self.typed.accesses.get(&e.span)? {
                Access::Field(..) | Access::Value => {
                    let mut p = self.path_of(base)?;
                    p.fields.push(name.name.clone());
                    Some(p)
                }
                Access::Property(_)
                | Access::Variant(..)
                | Access::Date(_)
                | Access::ContractConst(..)
                | Access::Descriptor(_)
                | Access::Method(_) => None,
            },
            _ => None,
        }
    }
}
