//! The expand stage: after the modules are linked and before names are
//! resolved, run every macro use and splice in what it returns, until none
//! are left. Modules go in dependency order, so a macro library and
//! anything `definition` reads are already expanded.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use ouro_rt::macros::Node;

use super::decode::{Dec, Expansion};
use super::encode::{Enc, Origin};
use super::run::{Ran, Runner};
use crate::driver::diag::Diagnostic;
use crate::driver::source::{link, ModuleInfo, ParsedFile, Program, PRELUDE_FILE};
use crate::driver::span::{FileId, SourceMap, Span};
use crate::pipeline::ast::*;

pub(crate) const MAX_DEPTH: usize = 64;

/// Expand every macro use in `program`. `root`: the directory that built
/// macro libraries are kept under.
pub fn expand(
    program: &mut Program,
    map: Option<&SourceMap>,
    root: Option<PathBuf>,
) -> Vec<Diagnostic> {
    let mut runner = Runner::new(root);
    expand_with(program, map, &mut runner)
}

pub(crate) fn expand_with(
    program: &mut Program,
    map: Option<&SourceMap>,
    runner: &mut Runner,
) -> Vec<Diagnostic> {
    let infos = program.modules.clone();
    let mut decls = std::mem::take(&mut program.module.decls);
    let mut originals: Vec<Vec<Decl>> = Vec::new();
    for info in infos.iter().rev() {
        originals.push(decls.split_off(info.decls.start));
    }
    originals.reverse();
    let prelude = infos.iter().position(|m| m.file == PRELUDE_FILE);
    let mut x = Expander {
        map,
        runner,
        type_contracts: super::unroll::type_contracts(&infos, &originals),
        done: Vec::new(),
        originals,
        infos,
        expansions: std::mem::take(&mut program.expansions),
        next_mark: 0,
        diags: Vec::new(),
        contributions: Vec::new(),
        cur: 0,
        prelude,
        macro_uses: std::mem::take(&mut program.macro_uses),
        derive_failed: HashSet::new(),
        pending: HashSet::new(),
        unexpanded: HashSet::new(),
        reading_deferred: false,
        spill: Vec::new(),
    };
    for m in 0..x.infos.len() {
        x.cur = m;
        x.done.push(Vec::new());
        x.tops(m);
        let mut out = x.done.pop().unwrap_or_default();
        x.derive(&mut out);
        x.unroll(&mut out);
        for d in &mut out {
            x.walk_decl(d);
        }
        x.done.push(out);
    }
    x.collect();
    let mut all = Vec::new();
    for (m, ds) in x.done.into_iter().enumerate() {
        let start = all.len();
        all.extend(ds);
        program.modules[m].decls = start..all.len();
    }
    program.module.decls = all;
    program.expansions = x.expansions;
    program.macro_uses = x.macro_uses;
    x.diags
}

fn on_name(e: &Expr) -> Option<String> {
    match &e.kind {
        ExprKind::Name(n) => Some(n.clone()),
        ExprKind::Field { name, .. } => Some(name.name.clone()),
        _ => None,
    }
}

pub(crate) struct Expander<'a> {
    pub map: Option<&'a SourceMap>,
    pub runner: &'a mut Runner,
    pub infos: Vec<ModuleInfo>,
    pub originals: Vec<Vec<Decl>>,
    pub done: Vec<Vec<Decl>>,
    pub type_contracts: HashMap<(usize, String), Decl>,
    pub expansions: HashMap<Span, Expansion>,
    pub next_mark: u32,
    pub diags: Vec<Diagnostic>,
    /// `collect(target, item)`: the module that added it, the target, the
    /// item and the macro use.
    pub contributions: Vec<(usize, Expr, Expr, Span)>,
    pub cur: usize,
    pub prelude: Option<usize>,
    pub macro_uses: Vec<(Span, usize, String)>,
    pub derive_failed: HashSet<String>,
    /// Values some unexpanded top-level use is `on`.
    pub pending: HashSet<String>,
    /// Names of the current module's declarations not yet expanded.
    pub unexpanded: HashSet<String>,
    pub reading_deferred: bool,
    pub spill: Vec<Decl>,
}

/// The module and file of a library macro.
#[derive(Clone)]
pub(crate) struct LibMacro {
    pub module: usize,
    pub file: FileId,
    pub builtin: bool,
}

impl Expander<'_> {
    pub(crate) fn fresh(&mut self, span: Span) -> Span {
        self.next_mark += 1;
        span.marked(self.next_mark)
    }

    /// The module `m` brings `name` in from with `from x import name`.
    pub(crate) fn imported_from(&self, m: usize, name: &str) -> Option<usize> {
        self.infos[m]
            .imports
            .iter()
            .find_map(|li| match &li.import.kind {
                ImportKind::From { names, .. } if names.iter().any(|n| n.name == name) => li.target,
                _ => None,
            })
    }

    pub(crate) fn has_macro(&self, m: usize, name: &str) -> bool {
        self.originals[m]
            .iter()
            .any(|d| d.head == DeclHead::Macro && d.name.name == name)
    }

    pub(crate) fn lib_macro(&self, m: usize, word: &str) -> Option<LibMacro> {
        let t = self.imported_from(m, word)?;
        self.has_macro(t, word).then(|| LibMacro {
            module: t,
            file: self.infos[t].file,
            builtin: self.infos[t].library && ouro_builtins::has_macro(word),
        })
    }

    // ----- declarations ----------------------------------------------------------

    /// The top-level uses of module `m`, expanded into `done[m]` as they
    /// finish. A use waits while what it reads isn't expanded yet: a value
    /// other uses are `on`, or a later declaration of this module.
    fn tops(&mut self, m: usize) {
        let mut queue: std::collections::VecDeque<Decl> = self.originals[m].clone().into();
        loop {
            let before = queue.len();
            let mut waiting: Vec<Decl> = Vec::new();
            while let Some(d) = queue.pop_front() {
                self.pending = queue
                    .iter()
                    .chain(&waiting)
                    .filter_map(|x| x.on.as_ref().and_then(on_name))
                    .collect();
                self.unexpanded = queue
                    .iter()
                    .chain(&waiting)
                    .map(|x| x.name.name.clone())
                    .collect();
                let mut out = Vec::new();
                if let Some(d) = self.top(d, &mut out, 0) {
                    waiting.push(d);
                }
                self.done[m].append(&mut out);
                waiting.append(&mut self.spill);
            }
            if waiting.is_empty() {
                return;
            }
            if waiting.len() >= before {
                for d in &waiting {
                    let word = d.form.as_ref().map_or(d.name.span, |f| f.word.span);
                    self.diags.push(
                        Diagnostic::error(
                            word,
                            "this use waits on a use that waits on it",
                        )
                        .with_note("a use that reads a declaration with `definition` waits until it is expanded, and one that reads a compile-time list waits for every use `on` it"),
                    );
                }
                return;
            }
            queue = waiting.into();
        }
    }

    fn top(&mut self, d: Decl, out: &mut Vec<Decl>, depth: usize) -> Option<Decl> {
        let word = match (&d.head, &d.form) {
            (DeclHead::Form, Some(f)) if !d.header_error => f.word.clone(),
            _ => {
                out.push(d);
                return None;
            }
        };
        if let Some(lib) = self.lib_macro(self.cur, &word.name) {
            self.macro_uses
                .push((word.span, lib.module, word.name.clone()));
            if depth > MAX_DEPTH {
                self.diags.push(Diagnostic::error(
                    word.span,
                    format!("macro `{}` keeps making more macro uses", word.name),
                ));
                return None;
            }
            let mut enc = Enc::user();
            let node = enc.decl(&d);
            let Some(ran) = self.run_lib(&lib, &word, node, &mut enc, d.span) else {
                return std::mem::take(&mut self.reading_deferred).then_some(d);
            };
            let x = Expansion {
                macro_name: word.name.clone(),
                code: None,
                at_use: None,
                op_span: None,
                contract: false,
            };
            let made = self.decode(&enc, d.span, x, Some(lib.file), ran, |dec, n| dec.decls(n));
            for nd in made {
                if let Some(nd) = self.top(nd, out, depth + 1) {
                    self.spill.push(nd);
                }
            }
            return None;
        }
        if self.has_macro(self.cur, &word.name) {
            self.diags.push(
                Diagnostic::error(
                    word.span,
                    format!(
                        "the macro `{}` can't be used in the module that defines it",
                        word.name
                    ),
                )
                .with_note(
                    "a macro runs while its users compile, so it lives in a module they import",
                ),
            );
            return None;
        }
        self.diags.push(
            Diagnostic::error(word.span, format!("`{}` isn't a macro", word.name)).with_note(
                format!(
                    "a use like this one runs a macro, which is imported: `from mylib import {}`",
                    word.name
                ),
            ),
        );
        None
    }

    pub(crate) fn run_lib(
        &mut self,
        lib: &LibMacro,
        word: &Ident,
        node: Node,
        enc: &mut Enc,
        use_span: Span,
    ) -> Option<Ran> {
        if lib.builtin {
            let Expander {
                runner,
                done,
                infos,
                cur,
                contributions,
                pending,
                unexpanded,
                ..
            } = self;
            let mut reading = super::collect::Reading {
                contributions,
                pending,
                unexpanded,
                deferred: false,
            };
            let mut definition = |asked: Node| {
                super::collect::definition(done, infos, *cur, enc, &asked, &mut reading)
            };
            let out = runner.run_builtin(&word.name, node, &mut definition);
            self.reading_deferred = reading.deferred;
            return match out {
                Ok(_) | Err(_) if self.reading_deferred => None,
                Ok(ran) => Some(ran),
                Err(e) => {
                    self.diags.push(Diagnostic::error(use_span, e));
                    None
                }
            };
        }
        let key = self.infos[lib.module].name.clone();
        if !self.runner.has_library(&key) {
            let rust = self.library_rust(lib.module);
            self.runner.start(&key, rust);
        }
        let Expander {
            runner,
            done,
            infos,
            cur,
            contributions,
            pending,
            unexpanded,
            ..
        } = self;
        let mut reading = super::collect::Reading {
            contributions,
            pending,
            unexpanded,
            deferred: false,
        };
        let mut definition =
            |asked: Node| super::collect::definition(done, infos, *cur, enc, &asked, &mut reading);
        let out = runner.run(&key, &word.name, node, &mut definition);
        self.reading_deferred = reading.deferred;
        match out {
            Ok(_) | Err(_) if self.reading_deferred => None,
            Ok(ran) => Some(ran),
            Err(e) => {
                self.diags.push(Diagnostic::error(use_span, e));
                None
            }
        }
    }

    /// The Rust of macro library `t`: the module, what it imports, and the
    /// prelude, expanded and checked on their own.
    fn library_rust(&mut self, t: usize) -> Result<String, String> {
        let lib = self.infos[t].name.clone();
        let mut todo = vec![t];
        let mut seen = HashSet::new();
        let mut files = Vec::new();
        while let Some(m) = todo.pop() {
            if !seen.insert(m) || Some(m) == self.prelude {
                continue;
            }
            let info = &self.infos[m];
            todo.extend(info.imports.iter().filter_map(|li| li.target));
            files.push(ParsedFile {
                file: info.file,
                name: info.name.clone(),
                ast: Module {
                    imports: info.imports.iter().map(|li| li.import.clone()).collect(),
                    decls: self.originals[m].clone(),
                    span: Span::point(info.file, 0),
                },
                library: info.library,
            });
        }
        let errors = format!("the macro library `{lib}` has errors");
        let map = self.map.ok_or_else(|| errors.clone())?;
        let (mut sub, link_diags) = link(files, None);
        let diags = expand_with(&mut sub, Some(map), self.runner);
        if link_diags.iter().chain(&diags).any(Diagnostic::is_error) {
            return Err(errors);
        }
        let text = |f: FileId| map.text(f);
        let (typed, sema) = crate::pipeline::sema::analyze_program(&sub, &text, &[]);
        if sema.iter().any(Diagnostic::is_error) {
            return Err(errors);
        }
        let k = sub
            .modules
            .iter()
            .position(|m| m.name == lib)
            .ok_or_else(|| errors.clone())?;
        let macros = super::macros_in(&sub, &typed, k);
        Ok(crate::pipeline::codegen::generate_macro_library(
            &sub.module,
            &typed,
            map,
            macros,
            false,
        ))
    }

    pub(crate) fn decode<T>(
        &mut self,
        enc: &Enc,
        use_span: Span,
        expansion: Expansion,
        macro_file: Option<FileId>,
        ran: Ran,
        f: impl FnOnce(&mut Dec, &Node) -> T,
    ) -> T {
        let Origin::User { spans, saved } = &enc.origin else {
            unreachable!("a use is user code")
        };
        let map = self.map;
        let macro_src = macro_file.and_then(|f| Some((f, map?.text(f))));
        let contributions = &mut self.contributions;
        let mut dec = Dec {
            spans,
            saved,
            used: HashSet::new(),
            use_span,
            next_mark: &mut self.next_mark,
            expansions: &mut self.expansions,
            expansion,
            macro_src,
            diags: Vec::new(),
        };
        let out = f(&mut dec, &ran.node);
        for (t, i) in &ran.collected {
            let target = dec.expr(t);
            let item = dec.expr(i);
            let home = self
                .infos
                .iter()
                .position(|m| m.file == target.span.file)
                .unwrap_or(self.cur);
            contributions.push((home, target, item, use_span));
        }
        let diags = std::mem::take(&mut dec.diags);
        drop(dec);
        self.diags.extend(diags);
        out
    }

    fn builtin(&mut self, name: &str, node: Node, use_span: Span) -> Option<Ran> {
        match self.runner.run_builtin(name, node, &mut |n: Node| n) {
            Ok(ran) => Some(ran),
            Err(e) => {
                self.diags.push(Diagnostic::error(use_span, e));
                None
            }
        }
    }

    // ----- uses inside code ----------------------------------------------------------

    pub(crate) fn walk_decl(&mut self, d: &mut Decl) {
        for p in d.params.iter_mut().flatten() {
            if let Some(e) = &mut p.default {
                self.walk_expr(e);
            }
        }
        if let Some(e) = &mut d.init {
            self.walk_expr(e);
        }
        if let Some(b) = &mut d.body {
            self.walk_block(b);
        }
        for m in &mut d.members {
            match m {
                Member::Field(f) => {
                    if let Some(e) = &mut f.default {
                        self.walk_expr(e);
                    }
                }
                Member::Decl(x) => self.walk_decl(x),
                Member::Const(c) => self.walk_expr(&mut c.value),
            }
        }
    }

    fn walk_block(&mut self, b: &mut Block) {
        for s in &mut b.stmts {
            self.walk_stmt(s);
        }
    }

    fn walk_stmt(&mut self, s: &mut Stmt) {
        if let StmtKind::If { branches, .. } = &s.kind {
            if branches.len() > 1 {
                self.elif(s);
            }
        }
        match &mut s.kind {
            StmtKind::Let { value, except, .. } => {
                self.walk_expr(value);
                if let Some(x) = except {
                    self.walk_block(&mut x.block);
                }
            }
            StmtKind::Return(e) | StmtKind::Raise(e) => {
                if let Some(e) = e {
                    self.walk_expr(e);
                }
            }
            StmtKind::If {
                branches,
                else_body,
            } => {
                for b in branches {
                    self.walk_expr(&mut b.cond);
                    self.walk_block(&mut b.body);
                }
                if let Some(b) = else_body {
                    self.walk_block(b);
                }
            }
            StmtKind::Expr(e) => self.walk_expr(e),
            StmtKind::Try { body, arms, .. } => {
                self.walk_block(body);
                for a in arms {
                    if let Some(g) = &mut a.guard {
                        self.walk_expr(g);
                    }
                    self.walk_block(&mut a.body);
                }
            }
            StmtKind::Match { scrutinee, arms } => {
                self.walk_expr(scrutinee);
                for a in arms {
                    if let Some(g) = &mut a.guard {
                        self.walk_expr(g);
                    }
                    self.walk_block(&mut a.body);
                }
            }
            StmtKind::Yield { value, .. } => self.walk_expr(value),
            StmtKind::With { call, body, .. } => {
                self.walk_expr(call);
                self.walk_block(body);
            }
            StmtKind::Pass | StmtKind::Error => {}
        }
    }

    /// `if a: A elif b: B ...`: the `elif` macro turns everything from the
    /// first `elif` on into the `else` of the first `if`.
    fn elif(&mut self, s: &mut Stmt) {
        let StmtKind::If {
            branches,
            else_body,
        } = &mut s.kind
        else {
            return;
        };
        // Clones: if the macro fails, the `if` stays as it was.
        let mut rest = branches[1..].to_vec();
        let second = rest.remove(0);
        let after = if rest.is_empty() {
            else_body.clone()
        } else {
            let end = else_body
                .as_ref()
                .map_or(rest[rest.len() - 1].span, |b| b.span);
            let span = rest[0].span.to(end);
            Some(Block {
                stmts: vec![Stmt {
                    kind: StmtKind::If {
                        branches: rest,
                        else_body: else_body.clone(),
                    },
                    span,
                }],
                span,
            })
        };
        let use_span = match &after {
            Some(b) => second.span.to(b.span),
            None => second.span,
        };
        let mut enc = Enc::user();
        let cond = enc.expr(&second.cond);
        let body = enc.block(&second.body);
        let after_node = after.as_ref().map(|b| enc.block(b));
        let node = enc.clause_use("elif", second.span, vec![cond], Some(body), after_node);
        let Some(ran) = self.builtin("elif", node, use_span) else {
            return;
        };
        let x = Expansion {
            macro_name: "elif".into(),
            code: None,
            at_use: None,
            op_span: None,
            contract: false,
        };
        let stmts = self.decode(&enc, use_span, x, None, ran, |dec, n| {
            dec.stmts(std::slice::from_ref(n))
        });
        branches.truncate(1);
        let span = self.fresh(use_span);
        let made = Expansion {
            macro_name: "elif".into(),
            code: None,
            at_use: None,
            op_span: None,
            contract: false,
        };
        self.expansions.insert(span, made);
        *else_body = Some(Block { stmts, span });
    }

    pub(crate) fn walk_expr(&mut self, e: &mut Expr) {
        if let ExprKind::Binary {
            op: op @ (BinOp::And | BinOp::Or),
            op_span,
            lhs,
            rhs,
        } = &e.kind
        {
            let name = op.as_str();
            let op_span = *op_span;
            let mut enc = Enc::user();
            let args = vec![enc.expr(lhs), enc.expr(rhs)];
            let node = enc.clause_use(name, e.span, args, None, None);
            if let Some(ran) = self.builtin(name, node, e.span) {
                let x = Expansion {
                    macro_name: name.into(),
                    code: None,
                    at_use: None,
                    op_span: Some(op_span),
                    contract: false,
                };
                *e = self.decode(&enc, e.span, x, None, ran, |dec, n| dec.expr(n));
            }
        }
        self.expr_macro(e);
        match &mut e.kind {
            ExprKind::Call { func, args } => {
                self.walk_expr(func);
                for a in args {
                    self.walk_expr(&mut a.value);
                }
            }
            ExprKind::Field { base: x, .. } | ExprKind::Paren(x) | ExprKind::Spread(x) => {
                self.walk_expr(x)
            }
            ExprKind::Unary { operand, .. } => self.walk_expr(operand),
            ExprKind::Index { base: a, index: b } | ExprKind::Binary { lhs: a, rhs: b, .. } => {
                self.walk_expr(a);
                self.walk_expr(b);
            }
            ExprKind::Slice { base, lo, hi } => {
                self.walk_expr(base);
                for x in lo.iter_mut().chain(hi) {
                    self.walk_expr(x);
                }
            }
            ExprKind::List(items) | ExprKind::Tuple(items) | ExprKind::Dict(items) => {
                for x in items {
                    self.walk_expr(x);
                }
            }
            ExprKind::Comprehension { elem, clauses } | ExprKind::DictComp { elem, clauses } => {
                self.walk_expr(elem);
                for c in clauses {
                    match c {
                        CompClause::For { iter: x, .. } | CompClause::If { cond: x, .. } => {
                            self.walk_expr(x)
                        }
                    }
                }
            }
            ExprKind::Cond {
                then,
                cond,
                otherwise,
            } => {
                self.walk_expr(then);
                self.walk_expr(cond);
                self.walk_expr(otherwise);
            }
            ExprKind::Lambda(l) => self.walk_expr(&mut l.body),
            ExprKind::FStr(parts) => {
                for p in parts {
                    if let FStrPart::Expr(x, _) = p {
                        self.walk_expr(x);
                    }
                }
            }
            ExprKind::Quote(q) => {
                for h in &mut q.holes {
                    self.walk_expr(&mut h.expr);
                }
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Bool(_)
            | ExprKind::None
            | ExprKind::Name(_)
            | ExprKind::Hole(_)
            | ExprKind::Error => {}
        }
    }
}
