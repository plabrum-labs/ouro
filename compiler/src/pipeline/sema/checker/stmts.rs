use super::*;

impl Checker<'_> {
    // ----- declarations and statements ------------------------------------

    /// Check a top-level value's initializer against its annotation, or
    /// infer its type.
    pub(crate) fn value_decl(&mut self, id: FuncId, decl: v::DeclParts) {
        let Some(init) = decl.init() else { return };
        match decl.ret() {
            Some(te) => {
                let declared = match &self.typed.sigs[id.0 as usize] {
                    Some(sig) => sig.ret.clone(),
                    None => Type::Error,
                };
                self.narrow.clear();
                self.func = None;
                self.check(init, &declared, &Ctx::Annotation(te.span()));
            }
            None => {
                self.value_type(id);
            }
        }
    }

    /// The type of top-level value `f`, inferring it from its initializer
    /// the first time it is needed.
    pub(crate) fn value_type(&mut self, f: FuncId) -> Type {
        if let Some(sig) = &self.typed.sigs[f.0 as usize] {
            return sig.ret.clone();
        }
        if !self.value_started.insert(f) {
            // Being inferred (a cycle, reported by the resolver) or failed.
            return Type::Error;
        }
        let decl = self.typed.res.func_parts(self.tree, f);
        let Some(init) = decl.init() else {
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

    pub(crate) fn block(&mut self, block: v::Block) {
        self.block_facts(block);
    }

    /// Check `block`, and give what is narrowed at its end.
    pub(crate) fn block_facts(&mut self, block: v::Block) -> Facts {
        let mark = self.narrow.len();
        for stmt in block.stmts() {
            self.stmt(stmt);
        }
        self.narrow.split_off(mark)
    }

    pub(crate) fn stmt(&mut self, stmt: v::Stmt) {
        let saved = self.in_cleanup;
        self.in_cleanup = self.lend_cleanup.contains(&stmt.span());
        self.stmt_inner(stmt);
        self.in_cleanup = saved;
    }

    fn stmt_inner(&mut self, stmt: v::Stmt) {
        match stmt {
            v::Stmt::Yield(y) => {
                self.yield_stmt(y.target(), y.value(), kw_span(y.kw(), stmt.span()))
            }
            v::Stmt::With(w) => self.with_stmt(w.call(), w.target(), w.body()),
            v::Stmt::Let(l) if l.except().is_some() => {
                let ex = l.except().unwrap();
                self.except_let(l.target(), l.ty(), l.value(), ex)
            }
            v::Stmt::Let(l) => {
                let (target, value) = (l.target(), l.value());
                let t = match l.ty() {
                    Some(te) => {
                        let declared = self.lower(te, false);
                        self.check(value, &declared, &Ctx::Annotation(te.span()));
                        declared
                    }
                    None => self.synth(value),
                };
                self.bind_types(target, t);
            }
            v::Stmt::Return(r) => self.return_stmt(stmt.span(), r.value()),
            v::Stmt::If(i) => self.if_stmt(&i.branches().collect::<Vec<_>>(), i.else_body()),
            v::Stmt::ExprStmt(e) => self.expr_stmt(stmt, e.expr()),
            v::Stmt::Match(m) => self.match_stmt(stmt, m.scrutinee(), &cases(m)),
            v::Stmt::Raise(r) => self.raise_stmt(stmt, r.value()),
            v::Stmt::Try(t) => self.try_stmt(stmt, t.body(), &t.arms().collect::<Vec<_>>()),
            v::Stmt::Pass(_) | v::Stmt::StmtError(_) => {}
        }
    }

    pub(crate) fn expr_stmt(&mut self, stmt: v::Stmt, e: v::Expr) {
        let inner = strip_parens(e);
        match inner {
            v::Expr::ErrorExpr(_) => {}
            v::Expr::Call(_) => {
                let t = self.synth(e);
                if t.is_error() {
                    self.unknown_stmts.insert(stmt.span());
                }
                if !t.is_error() && t != Type::None {
                    let call = self.short(e, "...");
                    let d = Diagnostic::error(e.span(), "the result of this call is not used")
                        .with_primary_label(format!("this is `{t}`"))
                        .with_note(format!("write `_ = {call}` to discard it explicitly"));
                    self.err(d);
                }
            }
            _ => {
                let t = self.synth(e);
                if t.is_error() {
                    self.unknown_stmts.insert(stmt.span());
                } else {
                    self.err(
                        Diagnostic::error(e.span(), "only a call can be used as a statement")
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
    pub(crate) fn path_of(&self, e: v::Expr) -> Option<Path> {
        let e = strip_parens(e);
        match e {
            v::Expr::Name(_) => match self.typed.res.uses.get(&e.span())? {
                Res::Local(id) => Some(Path {
                    root: *id,
                    fields: Vec::new(),
                }),
                _ => None,
            },
            v::Expr::Attr(a) => match self.typed.accesses.get(&e.span())? {
                Access::Field(..) | Access::Value => {
                    let mut p = self.path_of(a.base())?;
                    p.fields.push(a.name().text().to_string());
                    Some(p)
                }
                Access::Property(_)
                | Access::Variant(..)
                | Access::Date(_)
                | Access::ContractConst(..)
                | Access::Descriptor(_)
                | Access::Method(_)
                | Access::FieldRef(..) => None,
            },
            _ => None,
        }
    }
}
