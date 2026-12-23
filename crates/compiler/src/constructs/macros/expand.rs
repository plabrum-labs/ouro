//! The expand stage: after the modules are linked and before names are
//! resolved, run every macro use and splice in what it returns, until none
//! are left. Modules go in dependency order, so a macro library and
//! anything `definition` reads are already expanded.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use ouro_syntax::macros::Node as Wire;
use ouro_syntax::{view as v, Kind, Node};

use super::boundary::{Dec, Enc, Expansion, Origin};
use super::run::{Ran, Runner};
use crate::constructs::imports::ImportKind;
use crate::driver::diag::Diagnostic;
use crate::driver::source::{link, ModuleInfo, ParsedFile, Program, Unnamed, CORE_FILE};
use crate::driver::span::{FileId, SourceMap, Span};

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

/// A declaration's name.
pub(crate) fn name_of(d: &Node) -> &str {
    &d.part("name").text
}

/// Whether an optional part of a declaration is there.
pub(crate) fn has(d: &Node, part: &str) -> bool {
    !d.part(part).is_absent()
}

pub(crate) fn expand_with(
    program: &mut Program,
    map: Option<&SourceMap>,
    runner: &mut Runner,
) -> Vec<Diagnostic> {
    let infos = program.modules.clone();
    let mut decls: Vec<Node> = std::mem::take(&mut program.tree);
    let mut originals: Vec<Vec<Node>> = Vec::new();
    for info in infos.iter().rev() {
        originals.push(decls.split_off(info.decls.start));
    }
    originals.reverse();
    let core = infos.iter().position(|m| m.file == CORE_FILE);
    let mut x = Expander {
        map,
        runner,
        type_contracts: super::unroll::type_contracts(&infos, &originals),
        done: Vec::new(),
        made_by: Vec::new(),
        originals,
        infos,
        expansions: std::mem::take(&mut program.expansions),
        next_mark: 0,
        diags: Vec::new(),
        contributions: Vec::new(),
        cur: 0,
        core,
        macro_uses: std::mem::take(&mut program.macro_uses),
        derive_failed: HashSet::new(),
        pending: HashSet::new(),
        own_on: None,
        unexpanded: HashSet::new(),
        reading_deferred: false,
        spill: Vec::new(),
    };
    for m in 0..x.infos.len() {
        x.cur = m;
        x.done.push(Vec::new());
        x.made_by.push(HashMap::new());
        x.tops(m);
        let mut out = x.done.pop().unwrap_or_default();
        x.derive(&mut out);
        x.unroll(&mut out);
        let n = out.len();
        x.done.push(out);
        // Expression macros read this module's declarations with `definition`.
        for i in 0..n {
            let mut d = x.done[m][i].clone();
            x.walk(&mut d);
            x.done[m][i] = d;
        }
    }
    program.unnamed = x.unnamed();
    x.collect();
    let mut tree = Vec::new();
    for (m, ds) in x.done.into_iter().enumerate() {
        let start = tree.len();
        tree.extend(ds);
        program.modules[m].decls = start..tree.len();
    }
    program.tree = tree;
    program.expansions = x.expansions;
    program.macro_uses = x.macro_uses;
    x.diags
}

/// The name a use is `on`: `x` of `on x` or of `on m.x`.
fn on_name(e: &Node) -> Option<String> {
    match e.kind {
        Kind::Name => Some(e.text.to_string()),
        Kind::Attr => Some(e.part("name").text.to_string()),
        _ => None,
    }
}

pub(crate) struct Expander<'a> {
    pub map: Option<&'a SourceMap>,
    pub runner: &'a mut Runner,
    pub infos: Vec<ModuleInfo>,
    pub originals: Vec<Vec<Node>>,
    pub done: Vec<Vec<Node>>,
    /// Per module: the top-level names macro uses made, and the use (as written) that made each.
    pub made_by: Vec<HashMap<String, Node>>,
    pub type_contracts: HashMap<(usize, String), Node>,
    pub expansions: HashMap<Span, Expansion>,
    pub next_mark: u32,
    pub diags: Vec<Diagnostic>,
    /// `collect(target, item)`: the module that added it, the target, the
    /// item and the macro use.
    pub contributions: Vec<(usize, Node, Node, Span)>,
    pub cur: usize,
    pub core: Option<usize>,
    pub macro_uses: Vec<(Span, usize, String)>,
    pub derive_failed: HashSet<String>,
    /// Values some unexpanded top-level use is `on`.
    pub pending: HashSet<String>,
    /// The value the use being expanded is `on`.
    pub own_on: Option<String>,
    /// Names of the current module's declarations not yet expanded.
    pub unexpanded: HashSet<String>,
    pub reading_deferred: bool,
    pub spill: Vec<Node>,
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
            .any(|d| d.kind == Kind::Macro && name_of(d) == name)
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
        let mut queue: std::collections::VecDeque<Node> = self.originals[m].clone().into();
        loop {
            let before = queue.len();
            let mut waiting: Vec<Node> = Vec::new();
            while let Some(d) = queue.pop_front() {
                self.pending = queue
                    .iter()
                    .chain(&waiting)
                    .filter_map(|x| on_name(x.part("on")))
                    .collect();
                self.unexpanded = queue
                    .iter()
                    .chain(&waiting)
                    .map(|x| name_of(x).to_string())
                    .collect();
                self.own_on = on_name(d.part("on"));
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
                    let word = match d.part("form").kind {
                        Kind::FormHead => d.part("form").part("word").span,
                        _ => d.part("name").span,
                    };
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

    fn unnamed(&self) -> HashMap<(usize, String), Unnamed> {
        let mut found = HashMap::new();
        for (m, made) in self.made_by.iter().enumerate() {
            let declared: HashSet<&str> = self.done[m].iter().map(name_of).collect();
            for (name, used) in made {
                if name_of(used) != name || declared.contains(name.as_str()) {
                    continue;
                }
                let unnamed = Unnamed {
                    word: used.part("form").part("word").text.to_string(),
                    failed: !made.iter().any(|(n, u)| n != name && u.span == used.span),
                    on: !used.part("on").is_absent(),
                };
                found.insert((m, name.clone()), unnamed);
            }
        }
        found
    }

    fn top(&mut self, d: Node, out: &mut Vec<Node>, depth: usize) -> Option<Node> {
        let form = d.part("form");
        if d.kind != Kind::Use || form.is_absent() || has(&d, "broken") {
            out.push(d);
            return None;
        }
        let word = form.part("word").clone();
        if let Some(lib) = self.lib_macro(self.cur, &word.text) {
            self.macro_uses
                .push((word.span, lib.module, word.text.to_string()));
            if depth > MAX_DEPTH {
                self.diags.push(Diagnostic::error(
                    word.span,
                    format!("macro `{}` keeps making more macro uses", word.text),
                ));
                return None;
            }
            let mut enc = Enc::user();
            let node = enc.wire(&d);
            let Some(ran) = self.run_lib(&lib, &word.text, node, &mut enc, d.span) else {
                return std::mem::take(&mut self.reading_deferred).then_some(d);
            };
            let x = Expansion {
                macro_name: word.text.to_string(),
                code: None,
                at_use: None,
                op_span: None,
                contract: false,
                blame: None,
            };
            let made = self.decode(&enc, d.span, x, Some(lib.file), ran, |dec, n| dec.decls(n));
            let made_by = &mut self.made_by[self.cur];
            made_by.insert(name_of(&d).to_string(), d.clone());
            for nd in made.iter().filter(|nd| !name_of(nd).is_empty()) {
                made_by.insert(name_of(nd).to_string(), d.clone());
            }
            for nd in made {
                if let Some(nd) = self.top(nd, out, depth + 1) {
                    self.spill.push(nd);
                }
            }
            return None;
        }
        if self.has_macro(self.cur, &word.text) {
            self.diags.push(
                Diagnostic::error(
                    word.span,
                    format!(
                        "the macro `{}` can't be used in the module that defines it",
                        word.text
                    ),
                )
                .with_note(
                    "a macro runs while its users compile, so it lives in a module they import",
                ),
            );
            return None;
        }
        self.diags.push(
            Diagnostic::error(word.span, format!("`{}` isn't a macro", word.text)).with_note(
                format!(
                    "a use like this one runs a macro, which is imported: `from mylib import {}`",
                    word.text
                ),
            ),
        );
        None
    }

    pub(crate) fn run_lib(
        &mut self,
        lib: &LibMacro,
        word: &str,
        node: Wire,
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
                own_on,
                unexpanded,
                made_by,
                ..
            } = self;
            let mut reading = super::collect::Reading {
                contributions,
                pending,
                own_on: own_on.clone(),
                unexpanded,
                made_by,
                deferred: false,
            };
            let mut definition = |asked: Wire| {
                super::collect::definition(done, infos, *cur, enc, &asked, &mut reading)
            };
            let out = runner.run_builtin(word, node, &mut definition);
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
            own_on,
            unexpanded,
            made_by,
            ..
        } = self;
        let mut reading = super::collect::Reading {
            contributions,
            pending,
            own_on: own_on.clone(),
            unexpanded,
            made_by,
            deferred: false,
        };
        let mut definition =
            |asked: Wire| super::collect::definition(done, infos, *cur, enc, &asked, &mut reading);
        let out = runner.run(&key, word, node, &mut definition);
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
    /// `core`, expanded and checked on their own.
    fn library_rust(&mut self, t: usize) -> Result<String, String> {
        let lib = self.infos[t].name.clone();
        let mut todo = vec![t];
        let mut seen = HashSet::new();
        let mut files = Vec::new();
        while let Some(m) = todo.pop() {
            if !seen.insert(m) || crate::driver::source::is_implicit(self.infos[m].file) {
                continue;
            }
            let info = &self.infos[m];
            todo.extend(info.imports.iter().filter_map(|li| li.target));
            files.push(ParsedFile {
                file: info.file,
                name: info.name.clone(),
                imports: info.imports.iter().map(|li| li.import.clone()).collect(),
                tree: self.originals[m].clone(),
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
            &sub.tree, &typed, map, macros, false,
        ))
    }

    pub(crate) fn decode<T>(
        &mut self,
        enc: &Enc,
        use_span: Span,
        expansion: Expansion,
        macro_file: Option<FileId>,
        ran: Ran,
        f: impl FnOnce(&mut Dec, &Wire) -> T,
    ) -> T {
        let Origin::User { spans } = &enc.origin else {
            unreachable!("a use is user code")
        };
        let map = self.map;
        let macro_src = macro_file.and_then(|f| Some((f, map?.text(f))));
        let contributions = &mut self.contributions;
        let mut dec = Dec {
            spans,
            own: enc.own,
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

    fn builtin(&mut self, name: &str, node: Wire, use_span: Span) -> Option<Ran> {
        match self.runner.run_builtin(name, node, &mut |n: Wire| n) {
            Ok(ran) => Some(ran),
            Err(e) => {
                self.diags.push(Diagnostic::error(use_span, e));
                None
            }
        }
    }

    // ----- uses inside code ----------------------------------------------------------

    /// Expand the uses in `n` and under it: `and`, `or`, `elif` and
    /// expression macros. A quote's own code is left as it is; only what
    /// its holes compute runs here.
    pub(crate) fn walk(&mut self, n: &mut Node) {
        match n.kind {
            Kind::If if n.parts("branches").len() > 1 => self.elif(n),
            Kind::Binary => self.and_or(n),
            _ => {}
        }
        self.expr_macro(n);
        if n.kind == Kind::Quote {
            for h in n.parts_mut("holes") {
                self.walk(h.part_mut("expr"));
            }
            return;
        }
        if n.children.is_empty() {
            return;
        }
        for c in std::sync::Arc::make_mut(&mut n.children) {
            self.walk(c);
        }
    }

    /// `if a: A elif b: B ...`: the `elif` macro turns everything from the
    /// first `elif` on into the `else` of the first `if`.
    fn elif(&mut self, s: &mut Node) {
        let branches = s.parts("branches");
        let else_body = s.part("else_body");
        let else_body = (!else_body.is_absent()).then(|| else_body.clone());
        let second = branches[1].clone();
        let rest = branches[2..].to_vec();
        let after = if rest.is_empty() {
            else_body.clone()
        } else {
            let end = else_body
                .as_ref()
                .map_or(rest[rest.len() - 1].span, |b| b.span);
            let span = rest[0].span.to(end);
            Some(v::Block::new(span, vec![v::If::new(span, rest, else_body)]))
        };
        let use_span = match &after {
            Some(b) => second.span.to(b.span),
            None => second.span,
        };
        let mut enc = Enc::user();
        let node = enc.clause_use(
            "elif",
            second.span,
            vec![second.part("cond").clone()],
            Some(second.part("body").clone()),
            after,
        );
        let Some(ran) = self.builtin("elif", node, use_span) else {
            return;
        };
        let x = Expansion {
            macro_name: "elif".into(),
            code: None,
            at_use: None,
            op_span: None,
            contract: false,
            blame: None,
        };
        let stmts = self.decode(&enc, use_span, x, None, ran, |dec, n| {
            dec.stmts(std::slice::from_ref(n))
        });
        let first = s.parts("branches")[0].clone();
        s.set_parts("branches", vec![first]);
        let span = self.fresh(use_span);
        let made = Expansion {
            macro_name: "elif".into(),
            code: None,
            at_use: None,
            op_span: None,
            contract: false,
            blame: None,
        };
        self.expansions.insert(span, made);
        *s.part_mut("else_body") = v::Block::new(span, stmts);
    }

    /// `a and b`, `a or b`: the built-in macros.
    fn and_or(&mut self, e: &mut Node) {
        let op = e.part("op");
        let name = match &*op.text {
            "and" => "and",
            "or" => "or",
            _ => return,
        };
        let op_span = op.span;
        let mut enc = Enc::user();
        let args = vec![e.part("lhs").clone(), e.part("rhs").clone()];
        let node = enc.clause_use(name, e.span, args, None, None);
        if let Some(ran) = self.builtin(name, node, e.span) {
            let x = Expansion {
                macro_name: name.into(),
                code: None,
                at_use: None,
                op_span: Some(op_span),
                contract: false,
                blame: None,
            };
            *e = self.decode(&enc, e.span, x, None, ran, |dec, n| dec.expr(n));
        }
    }
}
