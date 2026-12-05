//! Name resolution: every name use becomes a function, a type (record,
//! enum or alias), a parameter, a local, or a built-in.
//!
//! Also enforced here:
//! - **no shadowing**: binding a name that is already visible (a local, a
//!   parameter, a top-level function, a built-in) is an error at the new
//!   binding, with a label at the earlier one;
//! - sibling branches (`if`/`elif`/`else` arms) are separate scopes, so each
//!   may bind the same name, and names bound in a block don't escape it;
//! - duplicate top-level declarations and duplicate parameters are errors.
//!
//! A `case` arm opens a scope holding its pattern's bindings, visible in
//! its guard and body. The alternatives of an or-pattern bind the same
//! names, and each name is one local.
//!
//! Top-level functions, methods and properties are all "functions" here,
//! numbered by [`FuncId`]; method bodies are resolved like function bodies,
//! with `self` as their first parameter. Members are reached through a value
//! (`inv.total`), so resolving them waits for the checker.
//!
//! An unknown name gets one diagnostic and no entry in [`Resolution::uses`];
//! the checker gives it an unknown type and reports nothing more.

use std::collections::HashMap;

use crate::diag::Diagnostic;
use crate::sema::modules::{ModuleInfo, Program};
use crate::sema::types::DefId;
use crate::span::{FileId, Span};
use crate::syntax::ast::*;

/// A function, method or property: an index into [`Resolution::func_locs`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FuncId(pub u32);

/// Where a function's declaration is: `module.decls[decl]`, or for a method
/// or property, member `member` of that record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FuncLoc {
    pub decl: usize,
    pub member: Option<usize>,
    /// The record a method or property belongs to.
    pub owner: Option<DefId>,
}

/// A parameter or local binding, unique within the module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LocalId(pub u32);

/// The name of the built-in `math` module.
pub const MATH_MODULE: &str = "math";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Builtin {
    Print,
    Int,
    Float,
    Str,
    /// `bool` is a type name. It is visible (so it can't be rebound) but
    /// can't be called: Ouro has no truthiness.
    Bool,
    CheckedAdd,
    CheckedSub,
    CheckedMul,
    CheckedDiv,
    CheckedMod,
    CheckedPow,
    Replace,
    /// `len(s: str) -> int` (the number of Unicode code points) and
    /// `len(xs: list[T]) -> int`.
    Len,
    /// `sum(xs)` on `list[int]` or `list[float]`.
    Sum,
    /// `max(xs)` / `min(xs)` on `list[int]`, `list[float]` or `list[str]`:
    /// `T | None`.
    Max,
    Min,
    /// `range(stop)` and `range(start, stop)`: `list[int]`.
    Range,
    /// The `Date` type (`Date.of(y, m, d)` makes one).
    Date,
    /// `join(parts, sep)`.
    Join,
    /// `chars(s) -> list[str]`.
    Chars,
    /// `split(s, sep) -> list[str]`.
    Split,
    /// `parse_int(s) -> int | None`.
    ParseInt,
    /// `strip(s) -> str`.
    Strip,
    /// `math.exp(x: float) -> float`: only in scope after
    /// `from math import exp`.
    Exp,
    /// `math.log(x: float) -> float`: only in scope after
    /// `from math import log`.
    Log,
}

impl Builtin {
    pub const ALL: [Builtin; 23] = [
        Builtin::Print,
        Builtin::Int,
        Builtin::Float,
        Builtin::Str,
        Builtin::Bool,
        Builtin::CheckedAdd,
        Builtin::CheckedSub,
        Builtin::CheckedMul,
        Builtin::CheckedDiv,
        Builtin::CheckedMod,
        Builtin::CheckedPow,
        Builtin::Replace,
        Builtin::Len,
        Builtin::Sum,
        Builtin::Max,
        Builtin::Min,
        Builtin::Range,
        Builtin::Date,
        Builtin::Join,
        Builtin::Chars,
        Builtin::Split,
        Builtin::ParseInt,
        Builtin::Strip,
    ];

    /// The built-ins of the `math` module: not in scope until imported.
    pub const MATH: [Builtin; 2] = [Builtin::Exp, Builtin::Log];

    /// The built-in module a built-in lives in, if it isn't global.
    pub fn module(self) -> Option<&'static str> {
        match self {
            Builtin::Exp | Builtin::Log => Some(MATH_MODULE),
            _ => None,
        }
    }

    /// The name `name` in the built-in module `module`.
    pub fn in_module(module: &str, name: &str) -> Option<Builtin> {
        match module {
            MATH_MODULE => Builtin::MATH.into_iter().find(|b| b.name() == name),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Builtin::Print => "print",
            Builtin::Int => "int",
            Builtin::Float => "float",
            Builtin::Str => "str",
            Builtin::Bool => "bool",
            Builtin::CheckedAdd => "checked_add",
            Builtin::CheckedSub => "checked_sub",
            Builtin::CheckedMul => "checked_mul",
            Builtin::CheckedDiv => "checked_div",
            Builtin::CheckedMod => "checked_mod",
            Builtin::CheckedPow => "checked_pow",
            Builtin::Replace => "replace",
            Builtin::Len => "len",
            Builtin::Sum => "sum",
            Builtin::Max => "max",
            Builtin::Min => "min",
            Builtin::Range => "range",
            Builtin::Date => "Date",
            Builtin::Join => "join",
            Builtin::Chars => "chars",
            Builtin::Split => "split",
            Builtin::ParseInt => "parse_int",
            Builtin::Strip => "strip",
            Builtin::Exp => "exp",
            Builtin::Log => "log",
        }
    }

    pub fn from_name(name: &str) -> Option<Builtin> {
        Builtin::ALL.into_iter().find(|b| b.name() == name)
    }

    /// How the built-in is described in messages.
    pub fn kind(self) -> &'static str {
        match self {
            Builtin::Int | Builtin::Float | Builtin::Str | Builtin::Bool | Builtin::Date => {
                "built-in type"
            }
            _ => "built-in function",
        }
    }
}

/// What a name use refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Res {
    Func(FuncId),
    Local(LocalId),
    Builtin(Builtin),
    /// A record, enum or type alias.
    Type(DefId),
    /// An immutable top-level value.
    Value(FuncId),
    /// An unqualified enum constructor (`Ok` or `Err`): the enum and the
    /// case's index.
    Ctor(DefId, usize),
}

/// A top-level name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Func(FuncId),
    Value(FuncId),
    Type(DefId),
}

impl Item {
    pub fn res(self) -> Res {
        match self {
            Item::Func(f) => Res::Func(f),
            Item::Value(f) => Res::Value(f),
            Item::Type(t) => Res::Type(t),
        }
    }
}

/// The top-level names visible in one module.
#[derive(Clone, Debug, Default)]
pub struct ModScope {
    /// Declared in this module (each name's first definition).
    pub own: HashMap<String, Item>,
    /// Brought in by `from m import name`.
    pub imported: HashMap<String, Item>,
    /// Modules brought in by `import a.b`: the path and the module.
    pub mod_imports: Vec<(Vec<String>, usize)>,
    /// Imported names that couldn't be brought in (reported); uses of them
    /// are not reported again.
    pub poisoned: std::collections::HashSet<String>,
    /// `from ledger import posting` brings the `posting` form into scope:
    /// this is the `PostingRule` contract of the module it came from.
    pub posting: Option<DefId>,
    /// Names of built-in modules brought in by `from math import exp`.
    pub builtin_imported: HashMap<String, Builtin>,
    /// Built-in modules brought in by `import math`.
    pub builtin_modules: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalKind {
    Param,
    Let,
    /// A name bound by a `case` pattern.
    Pattern,
    /// The name a comprehension's `for` binds.
    Comp,
}

#[derive(Clone, Debug)]
pub struct Local {
    pub name: String,
    /// The binding occurrence (the parameter name, the `x` of `x = e`, or
    /// the `x` of a comprehension's `for x in xs`).
    pub span: Span,
    pub kind: LocalKind,
    pub func: FuncId,
}

#[derive(Clone, Debug, Default)]
pub struct Resolution {
    /// Each resolved name use, keyed by the span of its `ExprKind::Name`.
    pub uses: HashMap<Span, Res>,
    /// Each binding occurrence (parameter name, `Let` target), keyed by the
    /// span of its identifier.
    pub bindings: HashMap<Span, LocalId>,
    /// Indexed by [`LocalId`].
    pub locals: Vec<Local>,
    /// Every function, method and property, indexed by [`FuncId`].
    pub func_locs: Vec<FuncLoc>,
    /// The top-level names of each module, indexed by module.
    pub scopes: Vec<ModScope>,
    /// The modules of the program, in declaration order.
    pub modules: Vec<ModuleInfo>,
    /// The module of each declaration, indexed like `Module::decls`.
    pub decl_module: Vec<usize>,
    /// The module whose `main` starts the program.
    pub entry: Option<usize>,
    /// The index in [`Module::decls`] of each type declaration, indexed by
    /// [`DefId`].
    pub type_decls: Vec<usize>,
    /// The span of each name use that resolved to nothing (reported).
    pub unknown: Vec<Span>,
    /// Each use of a function or value inside a function or value: the
    /// user, the used, and the use. (Method calls are not recorded.)
    pub edges: Vec<(FuncId, FuncId, Span)>,
}

impl Resolution {
    /// The module a file is.
    pub fn module_of_file(&self, file: FileId) -> usize {
        self.modules
            .iter()
            .position(|m| m.file == file)
            .unwrap_or(0)
    }

    /// The module declaring a type.
    pub fn type_module(&self, id: DefId) -> usize {
        self.decl_module[self.type_decls[id.0 as usize]]
    }

    /// `module.Name` for every type whose name another module's type shares.
    pub fn qualified_type_names(&self, module: &Module) -> HashMap<DefId, std::sync::Arc<str>> {
        let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, d) in self.type_decls.iter().enumerate() {
            let n = &module.decls[*d].name;
            by_name.entry(n.name.as_str()).or_default().push(i);
        }
        let mut out = HashMap::new();
        for (name, ids) in by_name {
            let mods: std::collections::HashSet<usize> = ids
                .iter()
                .map(|i| self.type_module(DefId(*i as u32)))
                .collect();
            if mods.len() > 1 {
                for i in ids {
                    let id = DefId(i as u32);
                    let m = &self.modules[self.type_module(id)].name;
                    out.insert(id, format!("{m}.{name}").as_str().into());
                }
            }
        }
        out
    }

    /// The module declaring a function, method, property or value.
    pub fn func_module(&self, f: FuncId) -> usize {
        self.decl_module[self.func_locs[f.0 as usize].decl]
    }

    /// What `name` means at the top level of module `m`: its own
    /// declaration, or an import.
    pub fn item_named(&self, m: usize, name: &str) -> Option<Item> {
        let scope = self.scopes.get(m)?;
        scope
            .own
            .get(name)
            .or_else(|| scope.imported.get(name))
            .or_else(|| self.scopes.get(self.prelude()?)?.own.get(name))
            .copied()
    }

    /// The type `name` in the file `file`.
    pub fn type_named(&self, file: FileId, name: &str) -> Option<DefId> {
        match self.item_named(self.module_of_file(file), name)? {
            Item::Type(t) => Some(t),
            _ => None,
        }
    }

    /// The prelude's module, if the program has one.
    pub fn prelude(&self) -> Option<usize> {
        self.modules
            .iter()
            .position(|m| m.name == super::modules::PRELUDE_MODULE)
    }

    /// The entry module's `main`.
    pub fn main_func(&self) -> Option<FuncId> {
        match self.scopes.get(self.entry?)?.own.get("main")? {
            Item::Func(f) => Some(*f),
            _ => None,
        }
    }

    pub fn local(&self, id: LocalId) -> &Local {
        &self.locals[id.0 as usize]
    }

    /// The declaration of a function, method or property.
    pub fn func_decl<'m>(&self, module: &'m Module, f: FuncId) -> &'m Decl {
        let loc = self.func_locs[f.0 as usize];
        let decl = &module.decls[loc.decl];
        match loc.member {
            None => decl,
            Some(i) => match &decl.members[i] {
                Member::Decl(d) => d,
                Member::Field(_) | Member::Const(_) => unreachable!("a FuncId names a field"),
            },
        }
    }

    /// The declaration of a record, enum or alias.
    pub fn type_decl<'m>(&self, module: &'m Module, id: DefId) -> &'m Decl {
        &module.decls[self.type_decls[id.0 as usize]]
    }

    /// Whether `f` is a top-level function (not a method or property).
    pub fn is_top_level(&self, f: FuncId) -> bool {
        self.func_locs[f.0 as usize].member.is_none()
    }
}

pub fn resolve(program: &Program) -> (Resolution, Vec<Diagnostic>) {
    let module = &program.module;
    let mut r = Resolver {
        module,
        program,
        cur: 0,
        res: Resolution::default(),
        diags: Vec::new(),
        self_contract: None,
        scopes: Vec::new(),
        expired: Vec::new(),
        func: FuncId(0),
        damaged: 0,
        lambda_params: false,
    };
    r.collect();
    for i in 0..r.res.func_locs.len() {
        r.func = FuncId(i as u32);
        r.cur = r.res.func_module(r.func);
        let decl = r.res.func_decl(module, r.func);
        r.decl(decl);
    }
    r.value_cycles();
    (r.res, r.diags)
}

struct Resolver<'a> {
    module: &'a Module,
    program: &'a Program,
    /// The module being resolved.
    cur: usize,
    res: Resolution,
    diags: Vec<Diagnostic>,
    /// The contract whose default hook is being resolved: `Self` names it.
    self_contract: Option<DefId>,
    /// Local scopes of the current function, innermost last.
    scopes: Vec<Vec<(String, LocalId)>>,
    /// Bindings of blocks and comprehensions that have ended, in the
    /// current function, for the "bound inside a block" hint.
    expired: Vec<(String, Span, LocalKind)>,
    func: FuncId,
    /// Nonzero inside the guard and body of a `case` arm whose pattern
    /// failed to parse, or the body of an `if` whose condition did: the
    /// names that header would have bound, or that lines swallowed by it
    /// bind, are unknown, so unknown names there are not reported (the
    /// syntax error already is).
    damaged: u32,
    /// Binding a lambda's parameters.
    lambda_params: bool,
}

const REBIND_NOTE: &str = "names can't be rebound or shadowed in Ouro; choose a new name";

impl<'a> Resolver<'a> {
    /// The declaration an item was declared by.
    fn item_decl(&self, item: Item) -> &'a Decl {
        let module = self.module;
        match item {
            Item::Func(f) | Item::Value(f) => self.res.func_decl(module, f),
            Item::Type(t) => self.res.type_decl(module, t),
        }
    }

    /// Number every function, method, property, value and type
    /// declaration, record the top-level names of every module, then bring
    /// in the imports.
    fn collect(&mut self) {
        let module = self.module;
        let program = self.program;
        self.res.modules = program.modules.clone();
        self.res.entry = program.entry;
        self.res.scopes = vec![ModScope::default(); program.modules.len()];
        self.res.decl_module = vec![0; module.decls.len()];
        for (m, info) in program.modules.iter().enumerate() {
            for i in info.decls.clone() {
                self.res.decl_module[i] = m;
                self.collect_decl(m, i);
            }
        }
        for m in 0..program.modules.len() {
            self.imports(m);
        }
    }

    fn collect_decl(&mut self, m: usize, i: usize) {
        let module = self.module;
        let decl = &module.decls[i];
        let name = &decl.name;
        let first = self.res.scopes[m]
            .own
            .get(&name.name)
            .map(|&item| self.item_decl(item));
        let duplicate = first.is_some();
        if let Some(first) = first {
            let message = if first.head == DeclHead::Def && decl.head == DeclHead::Def {
                format!("a function named `{}` is already defined", name.name)
            } else {
                format!("`{}` is already defined", name.name)
            };
            self.diags.push(
                Diagnostic::error(name.span, message)
                    .with_label(first.name.span, "first defined here"),
            );
        } else if let Some(b) = Builtin::from_name(&name.name) {
            self.diags.push(
                Diagnostic::error(
                    name.span,
                    format!("`{}` is already defined as a {}", name.name, b.kind()),
                )
                .with_note(REBIND_NOTE),
            );
        }
        match decl.head {
            DeclHead::Def | DeclHead::Property | DeclHead::Value => {
                let id = FuncId(self.res.func_locs.len() as u32);
                self.res.func_locs.push(FuncLoc {
                    decl: i,
                    member: None,
                    owner: None,
                });
                if !duplicate {
                    let item = if decl.head == DeclHead::Value {
                        Item::Value(id)
                    } else {
                        Item::Func(id)
                    };
                    self.res.scopes[m].own.insert(name.name.clone(), item);
                }
            }
            DeclHead::Record
            | DeclHead::Type
            | DeclHead::Enum
            | DeclHead::Contract
            | DeclHead::Module
            | DeclHead::Posting => {
                let id = DefId(self.res.type_decls.len() as u32);
                self.res.type_decls.push(i);
                if !duplicate {
                    self.res.scopes[m]
                        .own
                        .insert(name.name.clone(), Item::Type(id));
                }
                for (k, member) in decl.members.iter().enumerate() {
                    if let Member::Decl(_) = member {
                        self.res.func_locs.push(FuncLoc {
                            decl: i,
                            member: Some(k),
                            owner: Some(id),
                        });
                    }
                }
            }
        }
    }

    /// Bring in the names of module `m`'s imports.
    fn imports(&mut self, m: usize) {
        let program = self.program;
        for linked in &program.modules[m].imports {
            let Some(target) = linked.target else {
                if self.builtin_import(m, &linked.import) {
                    continue;
                }
                match &linked.import.kind {
                    ImportKind::From { names, .. } => self.res.scopes[m]
                        .poisoned
                        .extend(names.iter().map(|n| n.name.clone())),
                    ImportKind::Module(path) => {
                        self.res.scopes[m]
                            .poisoned
                            .insert(path.parts[0].name.clone());
                    }
                }
                continue;
            };
            match &linked.import.kind {
                ImportKind::Module(path) => {
                    let parts: Vec<String> = path.parts.iter().map(|p| p.name.clone()).collect();
                    let root = &path.parts[0];
                    self.check_import_name(m, root, None);
                    self.res.scopes[m].mod_imports.push((parts, target));
                }
                ImportKind::From { path, names } => {
                    let target_name = path.dotted();
                    for name in names {
                        // `from ledger import posting`: the `posting` form,
                        // checked against the module's `PostingRule`.
                        if name.name == "posting" {
                            if let Some(contract) = self.posting_contract(target) {
                                self.res.scopes[m].posting = Some(contract);
                                continue;
                            }
                        }
                        let Some(&item) = self.res.scopes[target].own.get(&name.name) else {
                            let mut d = Diagnostic::error(
                                name.span,
                                format!("module `{target_name}` has no name `{}`", name.name),
                            );
                            let own = self.res.scopes[target].own.keys().map(String::as_str);
                            if let Some(s) = did_you_mean(&name.name, own) {
                                d = d.with_note(format!("did you mean `{s}`?"));
                            }
                            self.diags.push(d);
                            self.res.scopes[m].poisoned.insert(name.name.clone());
                            continue;
                        };
                        let decl = self.item_decl(item);
                        if let Some(private) = decl.private {
                            self.diags.push(
                                Diagnostic::error(
                                    name.span,
                                    format!("`{}` is private to module `{target_name}`", name.name),
                                )
                                .with_label(private, format!("`{}` is declared `private` here", name.name))
                                .with_note("a `private` name can only be used in the file that declares it"),
                            );
                            self.res.scopes[m].poisoned.insert(name.name.clone());
                            continue;
                        }
                        if self.check_import_name(m, name, Some(item)) {
                            self.res.scopes[m].imported.insert(name.name.clone(), item);
                        }
                    }
                }
            }
        }
    }

    /// An import of a built-in module (`math`): bring its names in. Returns
    /// whether the import named one.
    fn builtin_import(&mut self, m: usize, import: &Import) -> bool {
        let (ImportKind::Module(path) | ImportKind::From { path, .. }) = &import.kind;
        let dotted = path.dotted();
        if dotted != MATH_MODULE {
            return false;
        }
        match &import.kind {
            ImportKind::Module(path) => {
                self.check_import_name(m, &path.parts[0], None);
                self.res.scopes[m].builtin_modules.push(dotted);
            }
            ImportKind::From { names, .. } => {
                for name in names {
                    let Some(b) = Builtin::in_module(&dotted, &name.name) else {
                        let mut d = Diagnostic::error(
                            name.span,
                            format!("module `{dotted}` has no name `{}`", name.name),
                        );
                        let all = Builtin::MATH.iter().map(|b| b.name());
                        if let Some(s) = did_you_mean(&name.name, all) {
                            d = d.with_note(format!("did you mean `{s}`?"));
                        }
                        self.diags.push(d);
                        self.res.scopes[m].poisoned.insert(name.name.clone());
                        continue;
                    };
                    if self.check_import_name(m, name, None) {
                        self.res.scopes[m]
                            .builtin_imported
                            .insert(name.name.clone(), b);
                    }
                }
            }
        }
        true
    }

    /// The contract `PostingRule` declared in module `m`, if it declares
    /// one: what the `posting` form checks against.
    fn posting_contract(&self, m: usize) -> Option<DefId> {
        match self.res.scopes[m].own.get("PostingRule")? {
            Item::Type(id) if self.res.type_decl(self.module, *id).head == DeclHead::Contract => {
                Some(*id)
            }
            _ => None,
        }
    }

    /// Whether `name` may be brought into module `m` (it is not already
    /// taken). Reports it if not.
    fn check_import_name(&mut self, m: usize, name: &Ident, item: Option<Item>) -> bool {
        let scope = &self.res.scopes[m];
        let taken = scope
            .own
            .get(&name.name)
            .map(|&i| (i, "defined in this file"))
            .or_else(|| scope.imported.get(&name.name).map(|&i| (i, "imported")));
        if let Some((existing, why)) = taken {
            if Some(existing) == item {
                return false;
            }
            let first = self.item_decl(existing).name.span;
            self.diags.push(
                Diagnostic::error(name.span, format!("`{}` is already {why}", name.name))
                    .with_label(first, "first defined here")
                    .with_note(REBIND_NOTE),
            );
            return false;
        }
        if let Some(b) = Builtin::from_name(&name.name)
            .or_else(|| scope.builtin_imported.get(&name.name).copied())
        {
            if scope.builtin_imported.get(&name.name) == Some(&b) {
                return false;
            }
            self.diags.push(
                Diagnostic::error(
                    name.span,
                    format!("`{}` is already defined as a {}", name.name, b.kind()),
                )
                .with_note(REBIND_NOTE),
            );
            return false;
        }
        true
    }

    fn decl(&mut self, decl: &Decl) {
        self.scopes.push(Vec::new());
        self.expired.clear();
        self.self_contract = self.res.func_locs[self.func.0 as usize]
            .owner
            .filter(|&o| self.res.type_decl(self.module, o).head == DeclHead::Contract);
        for param in decl.params.iter().flatten() {
            self.bind(&param.name, LocalKind::Param);
        }
        if let Some(body) = &decl.body {
            self.block(body);
        }
        if let Some(init) = &decl.init {
            self.expr(init);
        }
        self.scopes.clear();
    }

    fn lookup_local(&self, name: &str) -> Option<LocalId> {
        self.scopes
            .iter()
            .rev()
            .flat_map(|s| s.iter().rev())
            .find(|(n, _)| n == name)
            .map(|&(_, id)| id)
    }

    fn lookup(&self, name: &str) -> Option<Res> {
        if let Some(id) = self.lookup_local(name) {
            return Some(Res::Local(id));
        }
        if name == "Self" {
            if let Some(c) = self.self_contract {
                return Some(Res::Type(c));
            }
        }
        if let Some(item) = self.res.item_named(self.cur, name) {
            return Some(item.res());
        }
        if let Some(&b) = self.res.scopes[self.cur].builtin_imported.get(name) {
            return Some(Res::Builtin(b));
        }
        if let Some(b) = Builtin::from_name(name) {
            return Some(Res::Builtin(b));
        }
        None
    }

    /// Bind `ident` in the innermost scope, reporting it if the name is
    /// already visible. The new binding is used from here on either way.
    fn bind(&mut self, ident: &Ident, kind: LocalKind) {
        if let Some(existing) = self.lookup(&ident.name) {
            self.report_rebind(ident, kind, existing);
        } else if self.is_module_root(&ident.name) {
            self.diags.push(
                Diagnostic::error(
                    ident.span,
                    format!("`{}` is already defined as a module", ident.name),
                )
                .with_note(REBIND_NOTE),
            );
        }
        let id = LocalId(self.res.locals.len() as u32);
        self.res.locals.push(Local {
            name: ident.name.clone(),
            span: ident.span,
            kind,
            func: self.func,
        });
        self.res.bindings.insert(ident.span, id);
        self.scopes
            .last_mut()
            .expect("a scope is open")
            .push((ident.name.clone(), id));
    }

    fn report_rebind(&mut self, ident: &Ident, kind: LocalKind, existing: Res) {
        let name = &ident.name;
        let d = match existing {
            Res::Local(id) => {
                let earlier = self.res.local(id);
                if kind == LocalKind::Param
                    && earlier.kind == LocalKind::Param
                    && !self.lambda_params
                {
                    Diagnostic::error(ident.span, format!("duplicate parameter `{name}`"))
                        .with_label(earlier.span, "first declared here")
                } else {
                    let label = match earlier.kind {
                        LocalKind::Param => format!("`{name}` is a parameter here"),
                        LocalKind::Let | LocalKind::Pattern | LocalKind::Comp => {
                            format!("`{name}` was bound here")
                        }
                    };
                    Diagnostic::error(ident.span, format!("`{name}` is already bound"))
                        .with_primary_label(format!("can't bind `{name}` again"))
                        .with_label(earlier.span, label)
                        .with_note(REBIND_NOTE)
                }
            }
            Res::Type(t) => {
                let decl = self.res.type_decl(self.module, t);
                Diagnostic::error(
                    ident.span,
                    format!("`{name}` is already defined as a {}", type_kind(decl.head)),
                )
                .with_label(decl.name.span, format!("`{name}` is defined here"))
                .with_note(REBIND_NOTE)
            }
            Res::Value(f) => {
                let span = self.res.func_decl(self.module, f).name.span;
                Diagnostic::error(
                    ident.span,
                    format!("`{name}` is already defined as a top-level value"),
                )
                .with_label(span, format!("`{name}` is defined here"))
                .with_note(REBIND_NOTE)
            }
            Res::Func(f) => {
                let span = self.res.func_decl(self.module, f).name.span;
                Diagnostic::error(
                    ident.span,
                    format!("`{name}` is already defined as a function"),
                )
                .with_label(span, format!("`{name}` is defined here"))
                .with_note(REBIND_NOTE)
            }
            Res::Builtin(b) => Diagnostic::error(
                ident.span,
                format!("`{name}` is already defined as a {}", b.kind()),
            )
            .with_note(REBIND_NOTE),
            Res::Ctor(..) => Diagnostic::error(
                ident.span,
                format!("`{name}` is already defined as an enum case"),
            )
            .with_note(REBIND_NOTE),
        };
        self.diags.push(d);
    }

    fn block(&mut self, block: &Block) {
        self.scopes.push(Vec::new());
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
        self.end_scope();
    }

    /// Close the innermost scope, remembering its names for the hint.
    fn end_scope(&mut self) {
        let scope = self.scopes.pop().expect("an open scope");
        for (name, id) in scope {
            let local = self.res.local(id);
            self.expired.push((name, local.span, local.kind));
        }
    }

    /// A comprehension is a scope of its own. As in Python, the first
    /// iterable is evaluated outside it; each later clause and the element
    /// see the names bound before them.
    fn comprehension(&mut self, elem: &Expr, clauses: &[CompClause]) {
        let mut opened = false;
        for c in clauses {
            match c {
                CompClause::For { target, iter, .. } => {
                    self.expr(iter);
                    if !opened {
                        self.scopes.push(Vec::new());
                        opened = true;
                    }
                    if let CompTarget::Name(ident) = target {
                        self.bind(ident, LocalKind::Comp);
                    }
                }
                CompClause::If { cond, .. } => self.expr(cond),
            }
        }
        self.expr(elem);
        if opened {
            self.end_scope();
        }
    }

    fn stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Let {
                target,
                value,
                except,
                ..
            } => {
                self.expr(value);
                if let Some(ex) = except {
                    self.scopes.push(Vec::new());
                    if let Some(b) = ex.binding.as_ref().filter(|b| b.name != "_") {
                        self.bind(b, LocalKind::Let);
                    }
                    self.block(&ex.block);
                    self.end_scope();
                }
                if let BindTarget::Name(ident) = target {
                    self.bind(ident, LocalKind::Let);
                }
            }
            StmtKind::Return(value) | StmtKind::Raise(value) => {
                if let Some(e) = value {
                    self.expr(e);
                }
            }
            StmtKind::Try { body, arms, .. } => {
                self.block(body);
                for arm in arms {
                    self.scopes.push(Vec::new());
                    if let Some(p) = &arm.pattern {
                        self.bind_pattern(p, None);
                    }
                    let damaged = matches!(
                        arm.pattern.as_ref().map(|p| &p.kind),
                        Some(PatternKind::Error)
                    );
                    self.damaged += u32::from(damaged);
                    if let Some(g) = &arm.guard {
                        self.expr(g);
                    }
                    self.block(&arm.body);
                    self.damaged -= u32::from(damaged);
                    self.end_scope();
                }
            }
            StmtKind::If {
                branches,
                else_body,
            } => {
                for b in branches {
                    self.expr(&b.cond);
                    let damaged = matches!(b.cond.kind, ExprKind::Error);
                    self.damaged += u32::from(damaged);
                    self.block(&b.body);
                    self.damaged -= u32::from(damaged);
                }
                if let Some(body) = else_body {
                    self.block(body);
                }
            }
            StmtKind::Expr(e) => self.expr(e),
            StmtKind::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                for arm in arms {
                    self.scopes.push(Vec::new());
                    self.bind_pattern(&arm.pattern, None);
                    let damaged = matches!(arm.pattern.kind, PatternKind::Error);
                    self.damaged += u32::from(damaged);
                    if let Some(g) = &arm.guard {
                        self.expr(g);
                    }
                    self.block(&arm.body);
                    self.damaged -= u32::from(damaged);
                    self.end_scope();
                }
            }
            StmtKind::Pass | StmtKind::Error => {}
        }
    }

    /// Bind the names in `p`. `reuse`: the names the first alternative of an
    /// enclosing or-pattern bound; a later alternative binds the same
    /// locals instead of new ones.
    fn bind_pattern(&mut self, p: &Pattern, reuse: Option<&HashMap<String, LocalId>>) {
        match &p.kind {
            PatternKind::Binding(ident) => self.bind_pattern_name(ident, reuse),
            PatternKind::As { pat, name } => {
                self.bind_pattern(pat, reuse);
                self.bind_pattern_name(name, reuse);
            }
            PatternKind::Paren(inner) => self.bind_pattern(inner, reuse),
            PatternKind::Ctor { args, .. } => {
                for a in args.iter().flatten() {
                    self.bind_pattern(&a.pat, reuse);
                }
            }
            PatternKind::Tuple(items) => {
                for item in items {
                    self.bind_pattern(item, reuse);
                }
            }
            PatternKind::List { items, rest } => {
                for item in items {
                    self.bind_pattern(item, reuse);
                }
                if let Some(Some(name)) = rest.as_ref().map(|r| r.name.as_ref()) {
                    self.bind_pattern_name(name, reuse);
                }
            }
            PatternKind::Or(alts) => {
                let Some((first, rest)) = alts.split_first() else {
                    return;
                };
                let mark = self.scopes.last().map_or(0, Vec::len);
                self.bind_pattern(first, reuse);
                let bound: HashMap<String, LocalId> = self
                    .scopes
                    .last()
                    .map(|s| s[mark..].iter().cloned().collect())
                    .unwrap_or_default();
                let mut all = bound.clone();
                if let Some(r) = reuse {
                    all.extend(r.iter().map(|(k, v)| (k.clone(), *v)));
                }
                for alt in rest {
                    self.bind_pattern(alt, Some(&all));
                }
            }
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::None
            | PatternKind::Error => {}
        }
    }

    fn bind_pattern_name(&mut self, ident: &Ident, reuse: Option<&HashMap<String, LocalId>>) {
        if let Some(&id) = reuse.and_then(|r| r.get(&ident.name)) {
            self.res.bindings.insert(ident.span, id);
            return;
        }
        // A name the first alternative didn't bind is a new binding; the
        // checker reports the mismatch.
        self.bind(ident, LocalKind::Pattern);
    }

    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Name(name) => match self.lookup(name) {
                Some(res) => {
                    self.record_use(e.span, res);
                }
                None => self.unknown(name, e.span),
            },
            ExprKind::Call { func, args } => {
                self.expr(func);
                for a in args {
                    self.expr(&a.value);
                }
            }
            ExprKind::Field { base, .. } => {
                if !self.qualified(e) {
                    self.expr(base);
                }
            }
            ExprKind::Index { base, index } => {
                self.expr(base);
                self.expr(index);
            }
            ExprKind::Paren(inner) => self.expr(inner),
            ExprKind::Unary { operand, .. } => self.expr(operand),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            ExprKind::Cond {
                then,
                cond,
                otherwise,
            } => {
                self.expr(then);
                self.expr(cond);
                self.expr(otherwise);
            }
            ExprKind::FStr(parts) => {
                for p in parts {
                    if let FStrPart::Expr(e, _) = p {
                        self.expr(e);
                    }
                }
            }
            ExprKind::List(items) | ExprKind::Tuple(items) => {
                for e in items {
                    self.expr(e);
                }
            }
            ExprKind::Comprehension { elem, clauses } => self.comprehension(elem, clauses),
            ExprKind::Lambda(l) => {
                self.scopes.push(Vec::new());
                // A lambda's parameter that repeats an enclosing one is a
                // rebinding, not a duplicate parameter.
                self.lambda_params = true;
                for p in &l.params {
                    if p.name.name != "_" {
                        self.bind(&p.name, LocalKind::Param);
                    }
                }
                self.lambda_params = false;
                self.expr(&l.body);
                self.end_scope();
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Bool(_)
            | ExprKind::None
            | ExprKind::Error => {}
        }
    }

    fn record_use(&mut self, span: Span, res: Res) {
        self.res.uses.insert(span, res);
        if let Res::Func(f) | Res::Value(f) = res {
            self.res.edges.push((self.func, f, span));
        }
    }

    /// Report each top-level value that depends on itself, directly or
    /// through functions and other values.
    fn value_cycles(&mut self) {
        let d = value_cycle_diagnostics(&self.res, self.module, &self.res.edges, &[]);
        self.diags.extend(d);
    }

    /// `a.b.name` where `a.b` is an imported module: resolve `name` in it.
    /// Returns whether `e` was handled (so the caller must not resolve its
    /// base as a value).
    fn qualified(&mut self, e: &Expr) -> bool {
        let mut parts: Vec<(&str, Span)> = Vec::new();
        let mut cur = e;
        loop {
            match &cur.kind {
                ExprKind::Field { base, name } => {
                    parts.push((&name.name, name.span));
                    cur = base;
                }
                ExprKind::Name(n) => {
                    parts.push((n, cur.span));
                    break;
                }
                _ => return false,
            }
        }
        parts.reverse();
        let root = parts[0].0;
        if self.lookup_local(root).is_some() || self.res.item_named(self.cur, root).is_some() {
            return false;
        }
        let imports = self.res.scopes[self.cur].mod_imports.clone();
        let names: Vec<&str> = parts.iter().map(|p| p.0).collect();
        if let [module, member] = names[..] {
            if self.res.scopes[self.cur]
                .builtin_modules
                .iter()
                .any(|b| b == module)
            {
                match Builtin::in_module(module, member) {
                    Some(b) => self.record_use(e.span, Res::Builtin(b)),
                    None => {
                        self.res.unknown.push(e.span);
                        let mut d = Diagnostic::error(
                            parts[1].1,
                            format!("module `{module}` has no name `{member}`"),
                        );
                        let all = Builtin::MATH.iter().map(|b| b.name());
                        if let Some(s) = did_you_mean(member, all) {
                            d = d.with_note(format!("did you mean `{s}`?"));
                        }
                        self.diags.push(d);
                    }
                }
                return true;
            }
        }
        // `a.b.name` with `a.b` a module.
        let found = imports
            .iter()
            .find(|(p, _)| p.len() + 1 == names.len() && p.iter().zip(&names).all(|(a, b)| a == b));
        if let Some(&(_, target)) = found {
            let (member, span) = parts[parts.len() - 1];
            let module_name = self.res.modules[target].name.clone();
            match self.res.scopes[target].own.get(member).copied() {
                None => {
                    self.res.unknown.push(e.span);
                    let mut d = Diagnostic::error(
                        span,
                        format!("module `{module_name}` has no name `{member}`"),
                    );
                    let own = self.res.scopes[target].own.keys().map(String::as_str);
                    if let Some(s) = did_you_mean(member, own) {
                        d = d.with_note(format!("did you mean `{s}`?"));
                    }
                    self.diags.push(d);
                }
                Some(item) => {
                    let decl = self.item_decl(item);
                    if let Some(private) = decl.private {
                        self.res.unknown.push(e.span);
                        self.diags.push(
                            Diagnostic::error(
                                span,
                                format!("`{member}` is private to module `{module_name}`"),
                            )
                            .with_label(private, format!("`{member}` is declared `private` here"))
                            .with_note(
                                "a `private` name can only be used in the file that declares it",
                            ),
                        );
                    } else {
                        self.record_use(e.span, item.res());
                    }
                }
            }
            return true;
        }
        // `a.b` where `a.b` is itself a module (or `a` alone is a prefix).
        if imports
            .iter()
            .any(|(p, _)| p.len() >= names.len() && p.iter().zip(&names).all(|(a, b)| a == b))
        {
            self.res.unknown.push(e.span);
            self.diags.push(
                Diagnostic::error(
                    e.span,
                    format!("`{}` is a module, not a value", names.join(".")),
                )
                .with_note(format!(
                    "use a name from it, as in `{}.name`",
                    names.join(".")
                )),
            );
            return true;
        }
        false
    }

    fn is_module_root(&self, name: &str) -> bool {
        self.res.scopes[self.cur]
            .mod_imports
            .iter()
            .any(|(p, _)| p[0] == name)
            || self.res.scopes[self.cur]
                .builtin_modules
                .iter()
                .any(|b| b == name)
    }

    fn unknown(&mut self, name: &str, span: Span) {
        self.res.unknown.push(span);
        if self.damaged > 0 || self.res.scopes[self.cur].poisoned.contains(name) {
            return;
        }
        if self.is_module_root(name) {
            self.diags.push(
                Diagnostic::error(span, format!("`{name}` is a module, not a value"))
                    .with_note(format!("use a name from it, as in `{name}.name`")),
            );
            return;
        }
        let mut d = Diagnostic::error(span, format!("unknown name `{name}`"));
        let math = [MATH_MODULE]
            .into_iter()
            .find(|m| Builtin::in_module(m, name).is_some());
        let removed = match name {
            "Ok" => Some("return the value itself: `return x`"),
            "Err" => Some("raise the error: `raise e`"),
            _ => None,
        };
        let variants: Vec<&str> = self
            .module
            .decls
            .iter()
            .filter(|d| d.head == DeclHead::Enum)
            .filter(|d| d.variants.iter().any(|v| v.name.name == name))
            .map(|d| d.name.name.as_str())
            .collect();
        if let (Some(module), true) = (math, variants.is_empty()) {
            d = d.with_note(format!(
                "`{name}` is in the `{module}` module; add `from {module} import {name}` at the top"
            ));
        } else if let [enum_name] = variants.as_slice() {
            d = d.with_note(format!(
                "`{name}` is a case of the enum `{enum_name}`; write `{enum_name}.{name}`"
            ));
        } else if let (Some(note), true) = (removed, variants.is_empty()) {
            d = Diagnostic::error(span, format!("`{name}` doesn't exist in Ouro")).with_note(note);
        } else if let Some(&(_, bound, kind)) = self.expired.iter().rev().find(|(n, ..)| n == name)
        {
            // Checked before `python_habit`: a name the user did bind (now
            // out of scope) isn't a reach for Python's built-in.
            d = if kind == LocalKind::Comp {
                d.with_label(
                    bound,
                    format!("`{name}` is bound here, inside a comprehension"),
                )
                .with_note("a comprehension's `for` names are visible only inside its `[...]`")
            } else {
                d.with_label(bound, format!("`{name}` is bound here, inside a block"))
                    .with_note("a name bound inside a block (such as an `if` branch) isn't visible after the block ends")
            };
        } else if let Some(note) = python_habit(name) {
            d = d.with_note(note);
        } else if let Some(s) = self.suggest(name) {
            d = d.with_note(format!("did you mean `{s}`?"));
        }
        self.diags.push(d);
    }

    fn suggest(&self, name: &str) -> Option<String> {
        let mut candidates: Vec<&str> = self
            .scopes
            .iter()
            .flatten()
            .map(|(n, _)| n.as_str())
            .collect();
        let scope = &self.res.scopes[self.cur];
        candidates.extend(scope.own.keys().map(String::as_str));
        candidates.extend(scope.imported.keys().map(String::as_str));
        candidates.extend(scope.builtin_imported.keys().map(String::as_str));
        candidates.extend(Builtin::ALL.iter().map(|b| b.name()));
        candidates.extend(["True", "False", "None"]);
        did_you_mean(name, candidates)
    }
}

/// How a type declaration is described in messages: "record", "enum",
/// "type alias".
pub fn type_kind(head: DeclHead) -> &'static str {
    match head {
        DeclHead::Record => "record",
        DeclHead::Enum => "enum",
        DeclHead::Contract => "contract",
        DeclHead::Module | DeclHead::Posting => "module",
        DeclHead::Type => "type alias",
        DeclHead::Def | DeclHead::Property => "function",
        DeclHead::Value => "value",
    }
}

/// The one obviously closest candidate, if any: same letters ignoring
/// case, or within a small edit distance and strictly closer than every
/// other candidate.
pub fn did_you_mean<'a>(
    name: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    let lower = name.to_lowercase();
    let mut best: Option<(usize, &str)> = None;
    let mut tie = false;
    for c in candidates {
        if c == name {
            continue;
        }
        let d = if c.to_lowercase() == lower {
            0
        } else {
            edit_distance(name, c)
        };
        match best {
            Some((bd, bc)) if d == bd && bc != c => tie = true,
            Some((bd, _)) if d >= bd => {}
            _ => {
                best = Some((d, c));
                tie = false;
            }
        }
    }
    let (d, c) = best?;
    let limit = (name.chars().count() / 3).max(1);
    (d <= limit && !tie).then(|| c.to_string())
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != cb);
            cur.push(sub.min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

type Edge = (FuncId, FuncId, Span);

/// A path from `v` back to `v` over `edges`: the nodes along it (starting
/// at `v`) and the span of the closing edge.
fn find_cycle(n: usize, edges: &[Edge], v: usize) -> Option<(Vec<usize>, Span)> {
    let mut prev: HashMap<usize, (usize, Span)> = HashMap::new();
    let mut queue = std::collections::VecDeque::from([v]);
    let mut back: Option<(usize, Span)> = None;
    'bfs: while let Some(f) = queue.pop_front() {
        for &(from, to, span) in edges {
            if from.0 as usize != f {
                continue;
            }
            let to = to.0 as usize;
            if to == v {
                back = Some((f, span));
                break 'bfs;
            }
            if to < n {
                if let std::collections::hash_map::Entry::Vacant(e) = prev.entry(to) {
                    e.insert((f, span));
                    queue.push_back(to);
                }
            }
        }
    }
    let (last, closing) = back?;
    let mut path = vec![last];
    while *path.last().unwrap() != v {
        path.push(prev[path.last().unwrap()].0);
    }
    path.reverse();
    Some((path, closing))
}

/// Each top-level value that depends on itself over `edges`, except those
/// that already do over `known` (reported before).
pub(super) fn value_cycle_diagnostics(
    res: &Resolution,
    module: &Module,
    edges: &[Edge],
    known: &[Edge],
) -> Vec<Diagnostic> {
    let n = res.func_locs.len();
    let mut reported: Vec<Vec<usize>> = Vec::new();
    let mut diags = Vec::new();
    for v in 0..n {
        let decl = res.func_decl(module, FuncId(v as u32));
        if decl.head != DeclHead::Value {
            continue;
        }
        if !known.is_empty() && find_cycle(n, known, v).is_some() {
            continue;
        }
        let Some((path, closing)) = find_cycle(n, edges, v) else {
            continue;
        };
        let mut key = path.clone();
        key.sort_unstable();
        if reported.contains(&key) {
            continue;
        }
        reported.push(key);
        let name = &decl.name.name;
        let d = if path.len() == 1 {
            Diagnostic::error(closing, format!("`{name}` is used in its own definition"))
                .with_label(decl.name.span, format!("`{name}` is defined here"))
                .with_note("a top-level value can't refer to itself; it is computed once, from other things")
        } else {
            let names: Vec<String> = path
                .iter()
                .chain(std::iter::once(&v))
                .map(|&f| res.func_decl(module, FuncId(f as u32)).name.name.clone())
                .collect();
            Diagnostic::error(closing, format!("`{name}` is defined in terms of itself"))
                .with_label(decl.name.span, format!("`{name}` is defined here"))
                .with_note(format!("the cycle is {}", names.join(" -> ")))
        };
        diags.push(d);
    }
    diags
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::span::FileId;
    use crate::syntax::parser::parse;

    fn run(src: &str) -> (Resolution, Vec<String>) {
        let out = parse(FileId(0), src);
        assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
        let program = Program::single(FileId(0), "main", out.module);
        let (res, diags) = resolve(&program);
        (res, diags.into_iter().map(|d| d.message).collect())
    }

    #[test]
    fn sibling_branches_may_bind_the_same_name() {
        let src = "\
def f(n: int) -> int:
    if n > 0:
        y = 1
        return y
    elif n < 0:
        y = 2
        return y
    else:
        y = 3
        return y
";
        let (_, diags) = run(src);
        assert!(diags.is_empty(), "{diags:?}");
    }

    #[test]
    fn names_bound_in_a_block_do_not_escape_it() {
        let src = "\
def f(n: int) -> int:
    if n > 0:
        y = 1
    return y
";
        let (_, diags) = run(src);
        assert_eq!(diags, ["unknown name `y`"]);
        // ...but the name may be bound again after the block.
        let src = "\
def f(n: int) -> int:
    if n > 0:
        y = 1
    y = 2
    return y
";
        assert!(run(src).1.is_empty());
    }

    #[test]
    fn shadowing_is_an_error() {
        let src = "\
def g() -> None:
    pass

def f(n: int) -> None:
    n = 1
    g = 2
    str = 3
    a = 1
    if True:
        a = 2
";
        let (_, diags) = run(src);
        assert_eq!(
            diags,
            [
                "`n` is already bound",
                "`g` is already defined as a function",
                "`str` is already defined as a built-in type",
                "`a` is already bound",
            ]
        );
    }

    #[test]
    fn duplicates() {
        let src = "\
def f(a: int, a: int) -> None:
    pass

def f() -> None:
    pass

def print() -> None:
    pass
";
        let (_, diags) = run(src);
        assert_eq!(
            diags,
            [
                "a function named `f` is already defined",
                "`print` is already defined as a built-in function",
                "duplicate parameter `a`",
            ]
        );
    }

    #[test]
    fn uses_resolve_to_the_right_thing() {
        let src = "\
def f(n: int) -> int:
    m = n
    return f(m) + checked_add(1, 2)
";
        let (res, diags) = run(src);
        assert!(diags.is_empty());
        let mut uses: Vec<_> = res.uses.iter().collect();
        uses.sort_by_key(|(s, _)| s.start);
        let kinds: Vec<String> = uses
            .iter()
            .map(|(_, r)| match r {
                Res::Local(id) => format!("local {}", res.local(*id).name),
                Res::Func(f) => format!("func {}", f.0),
                Res::Builtin(b) => format!("builtin {}", b.name()),
                Res::Type(t) => format!("type {}", t.0),
                Res::Value(f) => format!("value {}", f.0),
                Res::Ctor(d, i) => format!("ctor {}.{}", d.0, i),
            })
            .collect();
        assert_eq!(
            kinds,
            ["local n", "func 0", "local m", "builtin checked_add"]
        );
    }

    #[test]
    fn comprehension_scopes() {
        // Names don't escape, so siblings may reuse them; later clauses and
        // the element see earlier names.
        let src = "\
def f(xs: list[int]) -> list[int]:
    a = [x + y for x in xs for y in [x] if y > 0]
    b = [x for x in xs]
    return a + b + [0 for _ in xs for _ in xs]
";
        assert!(run(src).1.is_empty(), "{:?}", run(src).1);
        // The first iterable is outside the comprehension's scope.
        let (_, diags) = run("def f() -> list[int]:\n    return [x for x in x]\n");
        assert_eq!(diags, ["unknown name `x`"]);
        // No shadowing, and nothing escapes.
        let (_, diags) = run("def f(x: list[int]) -> list[int]:\n    return [x for x in x]\n");
        assert_eq!(diags, ["`x` is already bound"]);
        let (_, diags) =
            run("def f(xs: list[int]) -> list[int]:\n    return [x for x in xs for x in xs]\n");
        assert_eq!(diags, ["`x` is already bound"]);
        let (_, diags) =
            run("def f(xs: list[int]) -> int:\n    ys = [x for x in xs]\n    return x\n");
        assert_eq!(diags, ["unknown name `x`"]);
    }

    #[test]
    fn suggestions() {
        assert_eq!(did_you_mean("fod", ["food", "bar"]), Some("food".into()));
        assert_eq!(did_you_mean("true", ["True", "False"]), Some("True".into()));
        assert_eq!(did_you_mean("xyz", ["food"]), None);
        assert_eq!(did_you_mean("ab", ["ac", "ad"]), None);
    }
}

/// A note for a Python builtin that Ouro provides as a list method.
fn python_habit(name: &str) -> Option<String> {
    Some(match name {
        "sorted" => "`sorted` is a list method in Ouro: `xs.sorted(key=fn(x) => ...)`".to_string(),
        "map" | "filter" | "any" | "all" => {
            format!("`{name}` is a list method in Ouro: `xs.{name}(...)`")
        }
        "reduce" => "use the list method `fold`: `xs.fold(init, fn(acc, x) => ...)`".to_string(),
        _ => return None,
    })
}
