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

use crate::driver::diag::Diagnostic;
use crate::driver::source::{ModuleInfo, Program};
use crate::driver::span::{FileId, Span};
use crate::pipeline::ast::*;
use crate::pipeline::sema::types::DefId;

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

/// The name of the internal module only the embedded library can import.
pub const REGEX_MODULE: &str = "ouro_regex";

/// The internal module behind the shipped `macros` library.
pub const MACROS_HOST: &str = "ouro_macros";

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
    /// The `DateTime` type (`DateTime.of(...)` makes one).
    DateTime,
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
    /// `now() -> DateTime`: the current time in UTC.
    Now,
    /// `math.exp(x: float) -> float`: only in scope after
    /// `from math import exp`.
    Exp,
    /// `math.log(x: float) -> float`: only in scope after
    /// `from math import log`.
    Log,
    /// `ouro_regex.full_match(s: str, pattern: str) -> bool`: internal, only
    /// importable from the embedded library.
    FullMatch,
    HostDefinition,
    /// `collect(target, item)`, from the shipped `macros` module: `item` is
    /// code or a plain value, as in a hole.
    Collect,
    /// `rust_call("m::f", args...)`: shipped library modules only.
    RustCall,
}

impl Builtin {
    pub const ALL: [Builtin; 26] = [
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
        Builtin::DateTime,
        Builtin::Join,
        Builtin::Chars,
        Builtin::Split,
        Builtin::ParseInt,
        Builtin::Strip,
        Builtin::Now,
        Builtin::RustCall,
    ];

    /// The built-ins of the `math` module: not in scope until imported.
    pub const MATH: [Builtin; 2] = [Builtin::Exp, Builtin::Log];

    /// The built-in module a built-in lives in, if it isn't global.
    pub fn module(self) -> Option<&'static str> {
        match self {
            Builtin::Exp | Builtin::Log => Some(MATH_MODULE),
            Builtin::FullMatch => Some(REGEX_MODULE),
            Builtin::HostDefinition | Builtin::Collect => Some(MACROS_HOST),
            _ => None,
        }
    }

    /// The name `name` in the built-in module `module`.
    pub fn in_module(module: &str, name: &str) -> Option<Builtin> {
        match module {
            MATH_MODULE => Builtin::MATH.into_iter().find(|b| b.name() == name),
            REGEX_MODULE => (name == "full_match").then_some(Builtin::FullMatch),
            MACROS_HOST => match name {
                "host_definition" => Some(Builtin::HostDefinition),
                _ => None,
            },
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
            Builtin::DateTime => "DateTime",
            Builtin::Join => "join",
            Builtin::Chars => "chars",
            Builtin::Split => "split",
            Builtin::ParseInt => "parse_int",
            Builtin::Strip => "strip",
            Builtin::Now => "now",
            Builtin::Exp => "exp",
            Builtin::Log => "log",
            Builtin::FullMatch => "full_match",
            Builtin::HostDefinition => "host_definition",
            Builtin::Collect => "collect",
            Builtin::RustCall => "rust_call",
        }
    }

    pub fn from_name(name: &str) -> Option<Builtin> {
        Builtin::ALL.into_iter().find(|b| b.name() == name)
    }

    /// How the built-in is described in messages.
    pub fn kind(self) -> &'static str {
        match self {
            Builtin::Int
            | Builtin::Float
            | Builtin::Str
            | Builtin::Bool
            | Builtin::Date
            | Builtin::DateTime => "built-in type",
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
    /// `from checks import Checked` (the shipped `checks` module): the
    /// `Invalid` record of that module, which a checked record raises.
    pub checked: Option<DefId>,
    /// `from json import Json` (the shipped `json` module, where `Json` is
    /// always in scope): the `ValidationError` record of that module.
    pub json: Option<DefId>,
    /// Alongside `json`: the `Names` enum of the same module.
    pub json_names: Option<DefId>,
    /// Form words brought in by `from legacy_web import group` (the shipped `web`
    /// module).
    pub forms: std::collections::HashSet<String>,
    /// Alongside `forms`: the `Group` record of the `web` module, the type
    /// of a `group` declaration.
    pub web_group: Option<DefId>,
    /// Brought in by `from legacy_deps import dependency`: the `Dependency` record
    /// of the `deps` module, the type of a `dependency` declaration's name.
    pub dependency_type: Option<DefId>,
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
    /// The types that `model` declarations bind: which role each plays.
    pub model_types: HashMap<DefId, ModelRole>,
    /// Nodes macros made, by span: which macro.
    pub expansions: HashMap<Span, crate::constructs::macros::Expansion>,
    pub macro_uses: Vec<(Span, usize, String)>,
}

/// What a type bound by a `model` declaration is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelRole {
    /// The model's own type, and its id type if the `id` field names one.
    Model { id: Option<DefId> },
    /// The id type of `model`.
    Id { model: DefId },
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
            // A user's type that hides a prelude type isn't ambiguous.
            if module.decls[*d].span.file == crate::driver::source::PRELUDE_FILE {
                continue;
            }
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

    /// The shipped `macros` module, if the program imports it.
    pub fn macros_module(&self) -> Option<usize> {
        self.modules
            .iter()
            .position(|m| m.library && m.name == "macros")
    }

    /// The type `name` of the shipped library module `module`, if the program
    /// has it.
    pub fn library_item(&self, module: &str, name: &str) -> Option<DefId> {
        let m = self
            .modules
            .iter()
            .position(|m| m.library && m.name == module)?;
        match self.scopes[m].own.get(name)? {
            Item::Type(id) => Some(*id),
            _ => None,
        }
    }

    /// The prelude's module, if the program has one.
    pub fn prelude(&self) -> Option<usize> {
        self.modules
            .iter()
            .position(|m| m.name == crate::driver::source::PRELUDE_MODULE)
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
        tparam_names: Vec::new(),
        scopes: Vec::new(),
        expired: Vec::new(),
        func: FuncId(0),
        damaged: 0,
        lambda_params: false,
    };
    r.res.expansions = program.expansions.clone();
    r.res.macro_uses = program.macro_uses.clone();
    r.collect();
    for i in 0..r.res.func_locs.len() {
        r.func = FuncId(i as u32);
        r.cur = r.res.func_module(r.func);
        let decl = r.res.func_decl(module, r.func);
        r.decl(decl);
    }
    for i in 0..r.res.type_decls.len() {
        let id = DefId(i as u32);
        let decl = r.res.type_decl(module, id);
        if decl.head == DeclHead::Record {
            r.cur = r.res.type_module(id);
            r.field_defaults(decl);
        }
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
    /// Type parameters of the current function and its record: `T.hook(...)`.
    tparam_names: Vec<String>,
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

pub(super) const REBIND_NOTE: &str =
    "names can't be rebound or shadowed in Ouro; choose a new name";

mod cycles;
mod imports;
mod names;
mod scopes;
mod suggest;
mod walk;

pub(in crate::pipeline::sema) use cycles::value_cycle_diagnostics;
pub use suggest::{did_you_mean, type_kind};

#[cfg(test)]
mod tests;
