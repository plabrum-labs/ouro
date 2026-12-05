//! The bidirectional type checker, with narrowing, and the discard rule.
//!
//! Output is a set of side tables keyed by AST spans ([`Typed`]). Every
//! expression node in a v0 AST has a distinct span (a parent's span always
//! covers more text than any child's), so a span identifies its expression.
//! Codegen reads every expression's type, the coercion points, and the
//! narrowed uses from there, and what each field access and call means
//! (`accesses`, `calls`); the editor reads `member_refs` and `type_refs`.
//!
//! Before any body is checked, the type declarations are built into
//! [`Typed::types`] (aliases expanded, wrapped types and record fields
//! lowered, `implements Eq` and self-containment checked), then every
//! signature.
//!
//! [`Type::Error`] marks anything already reported (syntax error nodes,
//! unknown names, ...). It is compatible with every type, so one mistake
//! never produces a second diagnostic downstream.

mod contracts;
mod errors;
mod lambdas;
mod lists;

/// JC-018.
const REPEAT_NOTE: &str = "`*` repeats a `str` by an `int`: `\"-\" * 20`";

use std::collections::{HashMap, HashSet};

use crate::diag::Diagnostic;
use crate::sema::exhaust::{self, Ctor, TPat, TPatKind, P};
use crate::sema::flow;
use crate::sema::resolve::{
    did_you_mean, Builtin, FuncId, Item, LocalId, LocalKind, Res, Resolution,
};
use crate::sema::types::{
    is_subtype, join, optional, same, subst_raises, DefId, Type, TypeParamId,
};
use crate::sema::Srcs;
use crate::span::Span;
use crate::syntax::ast::*;

/// A parameter in a known signature.
#[derive(Clone, Debug)]
pub struct ParamSig {
    pub name: String,
    /// The parameter's name in its declaration; `None` for built-ins.
    pub span: Option<Span>,
    pub ty: Type,
}

#[derive(Clone, Debug)]
pub struct FuncSig {
    pub params: Vec<ParamSig>,
    pub ret: Type,
    /// The generic parameters (`def f[T](...)`), empty for most functions.
    pub tparams: Vec<TypeParamInfo>,
    /// The error types the function can raise (`raises A | B`), with the
    /// span of each type in the clause and of the whole clause.
    pub raises: Vec<Type>,
    pub raises_spans: Vec<Span>,
    pub raises_span: Option<Span>,
    /// A posting hook that left its signature out: the contract's set.
    pub raises_inherited: bool,
}

impl FuncSig {
    /// Placeholder values for the `raises` fields.
    fn no_raises() -> FuncSig {
        FuncSig {
            params: Vec::new(),
            ret: Type::Error,
            tparams: Vec::new(),
            raises: Vec::new(),
            raises_spans: Vec::new(),
            raises_span: None,
            raises_inherited: false,
        }
    }
}

/// A generic parameter of a function or type declaration.
#[derive(Clone, Debug)]
pub struct TypeParamInfo {
    pub id: TypeParamId,
    pub name: String,
    /// The declaration's name for it.
    pub span: Span,
    /// Declared `T: Eq`.
    pub eq: bool,
}

/// A record, enum, type alias, contract or implementation.
#[derive(Clone, Debug)]
pub struct TypeInfo {
    pub name: String,
    /// The name in its declaration.
    pub span: Span,
    pub kind: TypeKind,
    /// The generic parameters (`record Page[T]`), in order.
    pub params: Vec<TypeParamInfo>,
}

impl TypeInfo {
    /// The substitution that takes this declaration's field types to those
    /// of the instance `args`.
    pub fn instance(&self, args: &[Type]) -> Vec<(TypeParamId, Type)> {
        self.params
            .iter()
            .zip(args)
            .map(|(p, a)| (p.id, a.clone()))
            .collect()
    }
}

#[derive(Clone, Debug)]
pub enum TypeKind {
    Record(RecordInfo),
    Enum(EnumInfo),
    /// `type A = target`, expanded wherever it is used.
    Alias {
        target: Type,
    },
    /// `contract C[T]:` ...
    Contract(ContractInfo),
    /// `module X implements C[A]:` or `posting X(S):`: a named, stateless
    /// implementation of a contract. Used as a value, it has the type
    /// `C[A]`.
    Impl(ImplInfo),
}

/// A contract: its required constants and its hooks.
#[derive(Clone, Debug, Default)]
pub struct ContractInfo {
    pub consts: Vec<ConstInfo>,
    pub hooks: Vec<HookInfo>,
}

/// A constant a contract requires (`id: str`).
#[derive(Clone, Debug)]
pub struct ConstInfo {
    pub name: String,
    pub span: Span,
    /// In terms of the contract's own type parameters.
    pub ty: Type,
}

#[derive(Clone, Debug)]
pub struct HookInfo {
    pub name: String,
    pub func: FuncId,
    /// Declared without a body: every implementation must supply it.
    pub required: bool,
}

/// What an implementation (`module ... implements`, `posting`) supplies.
#[derive(Clone, Debug, Default)]
pub struct ImplInfo {
    /// The contract implemented; `None` after an error.
    pub contract: Option<DefId>,
    /// The contract's type arguments.
    pub args: Vec<Type>,
    /// A `posting` declaration.
    pub posting: bool,
    /// The hooks it defines, by name.
    pub funcs: Vec<(String, FuncId)>,
    /// The constants it defines: name, and the index of the member.
    pub consts: Vec<(String, usize)>,
}

#[derive(Clone, Debug, Default)]
pub struct RecordInfo {
    pub fields: Vec<FieldInfo>,
    /// The wrapped type of `record R(Base)`: a distinct type with no
    /// fields, the same representation as `Base`, and its `Eq`, ordering
    /// and hash. `None` for a record with fields.
    pub base: Option<Type>,
    /// Declared `implements Eq`.
    pub eq: bool,
    /// Methods and properties, by name.
    pub funcs: Vec<(String, FuncId)>,
}

#[derive(Clone, Debug, Default)]
pub struct EnumInfo {
    pub variants: Vec<VariantInfo>,
    /// Declared `implements Eq`.
    pub eq: bool,
}

#[derive(Clone, Debug)]
pub struct VariantInfo {
    pub name: String,
    /// The case's name in its declaration.
    pub span: Span,
    /// The payload fields (none for a unit case).
    pub fields: Vec<FieldInfo>,
    /// The payload failed to parse; uses of the case aren't checked.
    pub broken: bool,
}

#[derive(Clone, Debug)]
pub struct FieldInfo {
    pub name: String,
    /// The field's name in its declaration.
    pub span: Span,
    pub ty: Type,
    /// The default value, if the field declares one.
    pub default: Option<Expr>,
    /// Declared `private`: usable only in the declaring file.
    pub private: bool,
}

/// What a field access `base.name` reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// A stored field: the record and the field's index.
    Field(DefId, usize),
    /// A property: computed by calling it.
    Property(FuncId),
    /// The `.value` of a record that wraps a value.
    Value,
    /// A unit case of an enum, as in `Account.SUPPLIES_EXPENSE`.
    Variant(DefId, usize),
    /// `.year`, `.month` or `.day` of a `Date`.
    Date(DatePart),
    /// A constant of a contract (`rule.id`, `X.id`, `Self.id`): the
    /// contract and the constant's index.
    ContractConst(DefId, usize),
    /// `X.descriptor` of a `posting X`.
    Descriptor(DefId),
    /// `Record.method` used as a function value: the method.
    Method(FuncId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatePart {
    Year,
    Month,
    Day,
    Weekday,
}

/// What a call does, when it isn't a plain function or built-in call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallKind {
    /// `Invoice(id=..., ...)`
    Construct(DefId),
    /// `InvoiceId("inv-1")`
    Wrap(DefId),
    /// `inv.m(x)` (`receiver`) or `Invoice.m(inv, x)`.
    Method { func: FuncId, receiver: bool },
    /// `replace(inv, f=v)` on a record.
    Replace(DefId),
    /// `Date.of(y, m, d)`
    DateOf,
    /// `Shape.Circle(radius=2.0)`: case `.1` of enum `.0` with a payload.
    Variant(DefId, usize),
    /// `X.hook(args)` where module `X` defines `hook` itself: a direct call.
    ImplHook(FuncId),
    /// `rule.hook(args)`, `X.hook(args)` (a default `X` doesn't override)
    /// or `Self.hook(args)`: the call goes through the contract value.
    Hook,
    /// `f(x)` where `f` is a function value (a local, a field, a call
    /// result).
    FnValue,
    /// `xs.map(f)` and the other list methods.
    ListMethod(ListMethod),
}

/// The methods of `list[T]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListMethod {
    Map,
    Filter,
    Fold,
    /// `xs.sorted()`
    Sorted,
    /// `xs.sorted(key=f)`
    SortedBy,
    Any,
    All,
    Find,
}

/// What a member name refers to: a field name in an access, a constructor
/// keyword or a `replace` keyword; a method or property name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberRef {
    Field(DefId, usize),
    Func(FuncId),
    /// A case of an enum, in a construction or a pattern.
    Variant(DefId, usize),
}

/// The checker's output for one module.
#[derive(Debug, Default)]
pub struct Typed {
    pub res: Resolution,
    /// Records, enums, aliases, contracts and implementations, indexed by
    /// [`DefId`].
    pub types: Vec<TypeInfo>,
    /// Each type name in an annotation that names a declared type.
    pub type_refs: HashMap<Span, DefId>,
    /// Each field access (`ExprKind::Field`), keyed by its span.
    pub accesses: HashMap<Span, Access>,
    /// Constructor, wrapping, method and `replace` calls, keyed by the span
    /// of the call.
    pub calls: HashMap<Span, CallKind>,
    /// Member names in accesses, calls and keyword arguments, keyed by the
    /// name's span.
    pub member_refs: HashMap<Span, MemberRef>,
    /// Indexed by [`FuncId`]. `None` when the header had a syntax error: the
    /// function exists, but calls to it are not checked.
    pub sigs: Vec<Option<FuncSig>>,
    /// Declared or inferred type of each local, indexed by [`LocalId`].
    pub local_types: Vec<Type>,
    /// The type of every checked expression, keyed by its span. For a
    /// narrowed name use this is the narrowed type.
    pub expr_types: HashMap<Span, Type>,
    /// Coercion points: the expression with this span has the type in
    /// `expr_types` and is used at the (wider) type stored here. In v0 every
    /// coercion wraps a value into `T | None`.
    pub coercions: HashMap<Span, Type>,
    /// Name uses and field accesses whose value is declared `T | None` but
    /// has been narrowed to `T` here; the checker has proved the value is
    /// not `None`.
    pub unwraps: HashSet<Span>,
    /// The checked pattern of each `case` arm, keyed by the arm's span.
    pub arms: HashMap<Span, TPat>,
    /// Generic parameters declared `T: Eq`.
    pub param_eq: HashSet<TypeParamId>,
    /// The type arguments each generic call or construction was
    /// instantiated with, keyed by the call's span.
    pub instances: HashMap<Span, Vec<Type>>,
    /// The bindings of the `except` clauses: the type of the success value.
    pub excepts: HashMap<Span, ExceptKind>,
    /// Every error type used in a `raises` clause or a `raise`, sorted.
    pub error_types: Vec<Type>,
    /// Calls that can raise: the call's span to the callee's error types.
    pub raising_calls: HashMap<Span, Vec<Type>>,
    /// The same calls keyed by the span of the callee's name (`f` in
    /// `f(x)`, `m` in `x.m(y)`), for the editor.
    pub raising_callees: HashMap<Span, Vec<Type>>,
    /// Calls whose callee can fail in general but whose error set is empty
    /// here (an error type argument is `None`): they can't raise.
    pub silent_calls: HashSet<Span>,
    /// Type parameters that stand for an error type: members of a `raises`
    /// clause, or at an error position of a type used in a signature.
    pub error_params: HashSet<TypeParamId>,
    /// Per generic function, the error types that mention its type
    /// parameters (`RuleFailed[E]`): the Rust item must require `__Error`
    /// of each.
    pub error_bounds: HashMap<FuncId, Vec<Type>>,
    /// Each `raise value` statement's span to the error type.
    pub raises_at: HashMap<Span, Type>,
    /// Each `try` statement, keyed by the statement's span.
    pub tries: HashMap<Span, TryInfo>,
}

/// What the checker worked out about a `try` statement.
#[derive(Clone, Debug, Default)]
pub struct TryInfo {
    /// The error types that can reach the `except` clauses.
    pub types: Vec<Type>,
    /// Per arm: the (type, pattern) alternatives it can still catch.
    pub arms: Vec<Vec<(Type, TPat)>>,
    /// Types the clauses handle completely (nothing passes up).
    pub covered: Vec<Type>,
}

/// What an `except` clause unwraps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExceptKind {
    /// `T | None`
    Optional,
    /// A call that can raise: the block handles every error of the whole
    /// right-hand side.
    Raised { types: Vec<Type> },
}

impl Typed {
    pub fn enum_info(&self, id: DefId) -> Option<&EnumInfo> {
        match &self.types[id.0 as usize].kind {
            TypeKind::Enum(e) => Some(e),
            _ => None,
        }
    }

    /// A record with fields (not one that wraps a value).
    pub fn record(&self, id: DefId) -> Option<&RecordInfo> {
        self.any_record(id).filter(|r| r.base.is_none())
    }

    /// A record with fields or one that wraps a value.
    pub fn any_record(&self, id: DefId) -> Option<&RecordInfo> {
        match &self.types[id.0 as usize].kind {
            TypeKind::Record(r) => Some(r),
            _ => None,
        }
    }

    /// The wrapped type of `record R(Base)`.
    pub fn wrapped_base(&self, id: DefId) -> Option<&Type> {
        self.any_record(id)?.base.as_ref()
    }

    /// Whether `==` works on `t`.
    pub fn is_eq(&self, t: &Type) -> bool {
        t.is_eq(
            &|id| match &self.types[id.0 as usize].kind {
                TypeKind::Record(r) => match &r.base {
                    Some(base) => self.is_eq(base),
                    None => r.eq,
                },
                TypeKind::Enum(e) => e.eq,
                TypeKind::Alias { .. } => true,
                // Contract values are never `Eq`.
                TypeKind::Contract(_) | TypeKind::Impl(_) => false,
            },
            &|p| self.param_eq.contains(&p),
        )
    }

    /// `t` with every record that wraps a value replaced by its base: the
    /// type values have at run time.
    pub fn erase(&self, t: &Type) -> Type {
        match t {
            Type::Named(id, name, args) => match self.wrapped_base(*id) {
                Some(base) => self.erase(base),
                None => Type::Named(
                    *id,
                    name.clone(),
                    args.iter().map(|a| self.erase(a)).collect(),
                ),
            },
            Type::Optional(inner) => optional(self.erase(inner)),
            Type::List(inner) => Type::List(Box::new(self.erase(inner))),
            Type::Tuple(ts) => Type::Tuple(ts.iter().map(|t| self.erase(t)).collect()),
            Type::Fn {
                params,
                ret,
                raises,
            } => Type::Fn {
                params: params.iter().map(|t| self.erase(t)).collect(),
                ret: Box::new(self.erase(ret)),
                raises: raises.clone(),
            },
            _ => t.clone(),
        }
    }

    pub fn contract(&self, id: DefId) -> Option<&ContractInfo> {
        match &self.types[id.0 as usize].kind {
            TypeKind::Contract(c) => Some(c),
            _ => None,
        }
    }

    pub fn imp(&self, id: DefId) -> Option<&ImplInfo> {
        match &self.types[id.0 as usize].kind {
            TypeKind::Impl(i) => Some(i),
            _ => None,
        }
    }

    /// The method or property `name` of record `id`.
    pub fn member_func(&self, id: DefId, name: &str) -> Option<FuncId> {
        self.any_record(id)?
            .funcs
            .iter()
            .find(|(n, _)| n == name)
            .map(|&(_, f)| f)
    }
}

/// `syntax_errors` are the positions of the parser's diagnostics: the flow
/// analyses (unreachable code, missing `return`) skip any function that
/// contains one, because parser recovery can drop or join statements and
/// make paths look different from what was written.
pub fn check<'a>(
    module: &'a Module,
    src: Srcs<'a>,
    res: Resolution,
    syntax_errors: &'a [Span],
) -> (Typed, Vec<Diagnostic>) {
    super::types::set_qualified_names(res.qualified_type_names(module));
    let mut c = Checker {
        module,
        srcs: src,
        syntax_errors,
        damaged: false,
        unknown_stmts: HashSet::new(),
        typed: Typed {
            local_types: vec![Type::Error; res.locals.len()],
            res,
            ..Typed::default()
        },
        diags: Vec::new(),
        narrow: Vec::new(),
        func: None,
        value_started: HashSet::new(),
        none_reported: HashSet::new(),
        alias_state: Vec::new(),
        next_param: 0,
        tparams: Vec::new(),
        hint: None,
        cur_hint: None,
        frames: Vec::new(),
        handlers: Vec::new(),
        pat_broken: false,
        error_set: Default::default(),
        in_types: false,
        cur_fn: None,
        fn_errs: HashMap::new(),
        errors_ready: false,
        pending_error_args: Vec::new(),
        error_args_seen: HashSet::new(),
        hook_maps: HashMap::new(),
    };
    c.in_types = true;
    c.types();
    c.in_types = false;
    c.signatures();
    c.contracts();
    c.error_params();
    for i in 0..c.typed.res.func_locs.len() {
        let f = FuncId(i as u32);
        let decl = c.typed.res.func_decl(module, f);
        c.decl(f, decl);
    }
    c.member_value_cycles(module);
    c.nested_optionals();
    c.finish_errors();
    let mut error_types: Vec<Type> = c.error_set.iter().cloned().collect();
    error_types.sort_by_key(|t| (t.def_id(), t.to_string()));
    c.typed.error_types = error_types;
    (c.typed, c.diags)
}

/// An argument waiting for its parameter type to be fully known.
struct Pending<'e> {
    expr: &'e Expr,
    /// `None` for an empty list literal, checked against the instantiated
    /// parameter type instead.
    found: Option<Type>,
    /// The parameter's type, mentioning generic parameters.
    pat: Type,
    ctx: PendingCtx,
    /// A lambda: synthesized in `finish_infer`, with a parameter type that
    /// the other arguments have determined by then.
    lambda: bool,
}

enum PendingCtx {
    Arg { func: String, param: ParamSig },
    Field { record: String, field: FieldInfo },
}

struct Bound {
    id: TypeParamId,
    ty: Type,
    /// The argument that bound it.
    at: Option<Span>,
}

/// Type inference for one generic call: what each generic parameter has
/// been bound to so far.
struct Infer<'e> {
    params: Vec<TypeParamInfo>,
    bound: Vec<Bound>,
    /// Guesses from the type the result is expected to have. An argument's
    /// type wins over a guess unless it fits inside it (`Ok(1)` expected as
    /// `Result[int | None, E]`).
    seeds: Vec<(TypeParamId, Type)>,
    pending: Vec<Pending<'e>>,
    /// An argument of unknown type was seen, which may be why a parameter
    /// is undetermined.
    saw_error: bool,
}

/// Two arguments want one type parameter to be different types.
struct Conflict {
    param: String,
    first: Type,
    first_at: Option<Span>,
    second: Type,
}

impl<'e> Infer<'e> {
    fn new(params: Vec<TypeParamInfo>) -> Infer<'e> {
        Infer {
            params,
            bound: Vec::new(),
            seeds: Vec::new(),
            pending: Vec::new(),
            saw_error: false,
        }
    }

    /// What is known so far, guesses included: the hint for an argument.
    fn partial(&self) -> Vec<(TypeParamId, Type)> {
        let mut m: Vec<(TypeParamId, Type)> =
            self.bound.iter().map(|b| (b.id, b.ty.clone())).collect();
        for (id, t) in &self.seeds {
            if !m.iter().any(|(p, _)| p == id) {
                m.push((*id, t.clone()));
            }
        }
        m
    }

    /// The final binding of each parameter that has one.
    fn map(&self) -> Vec<(TypeParamId, Type)> {
        let mut m = Vec::new();
        for p in &self.params {
            let bound = self.bound.iter().find(|b| b.id == p.id).map(|b| &b.ty);
            let seed = self
                .seeds
                .iter()
                .find(|(id, _)| *id == p.id)
                .map(|(_, t)| t);
            let ty = match (bound, seed) {
                (Some(b), Some(s)) if is_subtype(b, s) => s,
                (Some(b), _) => b,
                (None, Some(s)) => s,
                (None, None) => continue,
            };
            m.push((p.id, ty.clone()));
        }
        m
    }

    fn is_param(&self, id: TypeParamId) -> bool {
        self.params.iter().any(|p| p.id == id)
    }

    /// Whether `t` mentions one of the parameters being inferred (as
    /// opposed to a parameter of the enclosing function).
    fn mentions(&self, t: &Type) -> bool {
        match t {
            Type::Param(id, _) => self.is_param(*id),
            Type::Optional(t) | Type::List(t) => self.mentions(t),
            Type::Tuple(ts) => ts.iter().any(|t| self.mentions(t)),
            Type::Named(_, _, args) => args.iter().any(|t| self.mentions(t)),
            Type::Fn {
                params,
                ret,
                raises,
            } => params
                .iter()
                .chain([&**ret])
                .chain(raises)
                .any(|t| self.mentions(t)),
            _ => false,
        }
    }

    /// The type an argument for `ty` is expected to have, as far as it is
    /// known: parameters nothing has determined yet become unknown, so a
    /// nested generic call can't mistake them for real types.
    fn hint(&self, ty: &Type) -> Type {
        let mut map = self.partial();
        for p in &self.params {
            if !map.iter().any(|(id, _)| *id == p.id) {
                map.push((p.id, Type::Error));
            }
        }
        ty.subst(&map)
    }

    /// Guess parameters from the type the result is expected to have.
    fn seed(&mut self, pat: &Type, hint: &Type) {
        match (pat, hint) {
            (Type::Param(id, _), h) if self.is_param(*id) => {
                if !self.seeds.iter().any(|(p, _)| p == id) && !h.is_error() && !self.mentions(h) {
                    self.seeds.push((*id, h.clone()));
                }
            }
            (Type::Optional(p), Type::Optional(h)) => self.seed(p, h),
            (p, Type::Optional(h)) if !matches!(p, Type::Param(..)) => self.seed(p, h),
            (Type::List(p), Type::List(h)) => self.seed(p, h),
            (Type::Tuple(ps), Type::Tuple(hs)) if ps.len() == hs.len() => {
                for (p, h) in ps.iter().zip(hs) {
                    self.seed(p, h);
                }
            }
            (
                Type::Fn {
                    params: pp,
                    ret: pr,
                    ..
                },
                Type::Fn {
                    params: hp,
                    ret: hr,
                    ..
                },
            ) if pp.len() == hp.len() => {
                for (p, h) in pp.iter().zip(hp) {
                    self.seed(p, h);
                }
                self.seed(pr, hr);
            }
            (Type::Named(i, _, pa), Type::Named(j, _, ha)) if i == j && pa.len() == ha.len() => {
                for (p, h) in pa.iter().zip(ha) {
                    self.seed(p, h);
                }
            }
            _ => {}
        }
    }

    /// Match a parameter type against an argument's type, binding generic
    /// parameters. Mismatches that don't involve a parameter are left to
    /// the ordinary check afterwards.
    fn unify(&mut self, pat: &Type, found: &Type, at: Span) -> Result<(), Box<Conflict>> {
        match (pat, found) {
            (_, Type::Error) => {
                self.saw_error = true;
                Ok(())
            }
            (Type::Param(id, name), f) if self.is_param(*id) => {
                match self.bound.iter_mut().find(|b| b.id == *id) {
                    None => self.bound.push(Bound {
                        id: *id,
                        ty: f.clone(),
                        at: Some(at),
                    }),
                    Some(b) if is_subtype(f, &b.ty) => {}
                    Some(b) if is_subtype(&b.ty, f) => {
                        b.ty = f.clone();
                        b.at = Some(at);
                    }
                    // Both fit the type the context expects: `T.R(1, None)`
                    // as `T[int | None]`.
                    Some(b)
                        if self
                            .seeds
                            .iter()
                            .any(|(p, s)| p == id && is_subtype(&b.ty, s) && is_subtype(f, s)) =>
                    {
                        let seed = self.seeds.iter().find(|(p, _)| p == id).unwrap().1.clone();
                        b.ty = seed;
                        b.at = Some(at);
                    }
                    Some(b) => {
                        return Err(Box::new(Conflict {
                            param: name.to_string(),
                            first: b.ty.clone(),
                            first_at: b.at,
                            second: f.clone(),
                        }))
                    }
                }
                Ok(())
            }
            (Type::Optional(p), Type::Optional(f)) => self.unify(p, f, at),
            (Type::Optional(_), Type::None) => Ok(()),
            (Type::Optional(p), f) => self.unify(p, f, at),
            (Type::List(p), Type::List(f)) => self.unify(p, f, at),
            (Type::Tuple(ps), Type::Tuple(fs)) if ps.len() == fs.len() => {
                for (p, f) in ps.iter().zip(fs) {
                    self.unify(p, f, at)?;
                }
                Ok(())
            }
            (Type::Named(i, _, pa), Type::Named(j, _, fa)) if i == j && pa.len() == fa.len() => {
                for (p, f) in pa.iter().zip(fa) {
                    self.unify(p, f, at)?;
                }
                Ok(())
            }
            (
                Type::Fn {
                    params: pp,
                    ret: pr,
                    raises: praises,
                },
                Type::Fn {
                    params: fp,
                    ret: fr,
                    raises: fraises,
                },
            ) if pp.len() == fp.len() => {
                for (p, f) in pp.iter().zip(fp) {
                    self.unify(p, f, at)?;
                }
                self.unify(pr, fr, at)?;
                let vars: Vec<&Type> = praises
                    .iter()
                    .filter(|t| matches!(t, Type::Param(id, _) if self.is_param(*id)))
                    .collect();
                let left: Vec<&Type> = fraises
                    .iter()
                    .filter(|t| !t.is_error() && !praises.contains(t))
                    .collect();
                match vars.len() {
                    0 => {}
                    1 => {
                        let target = left.first().map_or(Type::None, |t| (*t).clone());
                        self.bind_raises(vars[0], &target, at)?;
                    }
                    _ if left.is_empty() => {
                        for v in vars {
                            self.bind_raises(v, &Type::None, at)?;
                        }
                    }
                    _ => {}
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Bind an error parameter of a function type to what its argument
    /// raises. `None` (raises nothing) gives way to a real error type.
    fn bind_raises(&mut self, var: &Type, t: &Type, at: Span) -> Result<(), Box<Conflict>> {
        let Type::Param(id, _) = var else {
            return Ok(());
        };
        match self.bound.iter_mut().find(|b| b.id == *id) {
            None => {
                self.bound.push(Bound {
                    id: *id,
                    ty: t.clone(),
                    at: Some(at),
                });
                Ok(())
            }
            Some(b) if b.ty == Type::None => {
                b.ty = t.clone();
                b.at = Some(at);
                Ok(())
            }
            Some(_) if *t == Type::None => Ok(()),
            Some(_) => self.unify(var, t, at),
        }
    }
}

/// A narrowable path: a local, or a chain of stored fields (or wrapped
/// `.value`s) starting at one. Properties are never part of a path.
#[derive(Clone, Debug, PartialEq)]
struct Path {
    root: LocalId,
    fields: Vec<String>,
}

/// Narrowing facts: these paths have these (non-optional) types.
type Facts = Vec<(Path, Type)>;

#[derive(Clone, Copy, PartialEq)]
enum AliasState {
    Todo,
    Active,
    Done,
}

/// What one function's body raises and calls, in terms of its own type
/// parameters.
#[derive(Default)]
struct FnErrs {
    /// Error types mentioning type parameters.
    open: Vec<Type>,
    /// Calls with type arguments (the callee and its parameters' bindings).
    calls: Vec<(FuncId, Vec<(TypeParamId, Type)>)>,
}

struct FuncCtx {
    name: String,
    name_span: Span,
    ret: Type,
    ret_span: Option<Span>,
    raises: Vec<Type>,
    raises_spans: Vec<Span>,
    /// Declared error types something in the body can raise.
    used: HashSet<Type>,
    is_main: bool,
    /// The `raises` clause is fixed elsewhere (contract hook, inherited).
    exempt: bool,
    /// The body calls something whose signature is unknown, which may raise.
    unsure: bool,
}

/// Where an expected type came from, for mismatch messages.
enum Ctx<'a> {
    Arg {
        func: &'a str,
        param: &'a ParamSig,
    },
    Field {
        record: &'a str,
        field: &'a FieldInfo,
    },
    Return,
    Annotation(Span),
    /// The index in `xs[i]`.
    Index,
    /// An argument of a call through a function value.
    ValueArg {
        callee: &'a str,
        index: usize,
    },
    /// The body of a lambda whose result type is known.
    LambdaBody {
        ret_span: Option<Span>,
    },
}

struct Checker<'a> {
    module: &'a Module,
    srcs: Srcs<'a>,
    syntax_errors: &'a [Span],
    /// Whether the current function contains a syntax error. Parser
    /// recovery may have dropped an `is None` check, so "might be `None`"
    /// is not reported there.
    damaged: bool,
    /// Expression statements of unknown type (see [`flow`]).
    unknown_stmts: HashSet<Span>,
    typed: Typed,
    diags: Vec<Diagnostic>,
    /// Narrowing facts in force, innermost last. Blocks truncate it on exit.
    narrow: Facts,
    func: Option<FuncCtx>,
    /// Top-level values whose type inference has started.
    value_started: HashSet<FuncId>,
    /// `x = <T | None>` bindings already reported as used without handling
    /// `None`; later uses stay quiet.
    none_reported: HashSet<LocalId>,
    /// Progress of expanding each type alias (indexed by [`DefId`]).
    alias_state: Vec<AliasState>,
    /// The next generic parameter id.
    next_param: u32,
    /// The generic parameters in scope while lowering annotations.
    tparams: Vec<(String, Type)>,
    /// The expected type of the expression `synth` is about to check, set
    /// by `check` for constructor calls to infer their type arguments from.
    hint: Option<Type>,
    /// `hint` as seen by the expression being synthesized.
    cur_hint: Option<Type>,
    /// Error sites collected by the enclosing `try` bodies and one-line
    /// `except` expressions of the current function, innermost last.
    frames: Vec<Vec<errors::Raised>>,
    /// The error types the enclosing handler blocks are handling (for a
    /// bare `raise`); `None` for a handler of a `None`.
    handlers: Vec<Option<Vec<Type>>>,
    /// A pattern in an `except` arm was a syntax error.
    pat_broken: bool,
    error_set: HashSet<Type>,
    /// Whether `error_params` is final, so error arguments can be checked
    /// as types are lowered.
    errors_ready: bool,
    /// Lowering type declarations (fields), not function signatures.
    in_types: bool,
    /// The function whose body is being checked.
    cur_fn: Option<FuncId>,
    /// The error types and generic calls of each function body, for
    /// [`Checker::finish_errors`].
    fn_errs: HashMap<FuncId, FnErrs>,
    /// Type arguments at (maybe) error positions seen before then.
    pending_error_args: Vec<(DefId, Vec<Type>, Vec<Span>, bool)>,
    /// Spans of type arguments already checked.
    error_args_seen: HashSet<Span>,
    /// The substitution of the contract a hook call went through, by call.
    hook_maps: HashMap<Span, Vec<(TypeParamId, Type)>>,
}

const NO_TRUTHINESS: &str =
    "Ouro has no truthiness: conditions and `and`/`or`/`not` operands must be `bool`";

impl Checker<'_> {
    fn err(&mut self, d: Diagnostic) {
        self.diags.push(d);
    }

    fn snippet(&self, span: Span) -> &str {
        &(self.srcs)(span.file)[span.start..span.end]
    }

    /// Whether `span` is in the file that declares type `id`.
    fn in_file_of(&self, id: DefId, span: Span) -> bool {
        self.typed.types[id.0 as usize].span.file == span.file
    }

    /// `` `x` `` for short expressions, "this value" otherwise.
    fn describe(&self, e: &Expr) -> String {
        let s = self.snippet(e.span);
        if s.chars().count() <= 30 && !s.contains('\n') {
            format!("`{s}`")
        } else {
            "this value".into()
        }
    }

    /// The snippet, or `fallback` if it is too long to quote.
    fn short(&self, e: &Expr, fallback: &str) -> String {
        let s = self.snippet(e.span);
        if s.chars().count() <= 30 && !s.contains('\n') {
            s.to_string()
        } else {
            fallback.to_string()
        }
    }

    fn maybe_none_note(&self, e: &Expr) -> String {
        const BIND: &str = "bind it to a name and check it with `is not None` first";
        let e = strip_parens(e);
        match &e.kind {
            ExprKind::Name(n) => format!(
                "check it first with `if {n} is not None:`, or return early with `if {n} is None:`"
            ),
            ExprKind::Index { .. } => {
                format!("indexing a list gives `None` when the index is out of range; {BIND}")
            }
            ExprKind::Call { func, .. }
                if matches!(
                    self.typed.res.uses.get(&func.span),
                    Some(Res::Builtin(Builtin::Max | Builtin::Min))
                ) =>
            {
                format!("`max` and `min` give `None` for an empty list; {BIND}")
            }
            ExprKind::Field { name, .. }
                if self
                    .typed
                    .accesses
                    .get(&e.span)
                    .is_some_and(|a| matches!(a, Access::Property(_))) =>
            {
                let n = &name.name;
                let s = self.short(e, "...");
                format!("`{n}` is a property, so it is computed again on every access and checking it doesn't narrow it; bind it to a name first, as in `{n} = {s}`, and check that")
            }
            ExprKind::Field { .. } if self.path_of(e).is_some() => {
                let s = self.short(e, "...");
                format!("check it first with `if {s} is not None:`, or return early with `if {s} is None:`")
            }
            _ => BIND.into(),
        }
    }

    // ----- type declarations ----------------------------------------------

    /// Build [`Typed::types`]: expand aliases, lower wrapped types and record
    /// fields, then check `implements Eq` and self-containing records.
    fn types(&mut self) {
        let module = self.module;
        let count = self.typed.res.type_decls.len();
        for i in 0..count {
            let decl = self.typed.res.type_decl(module, DefId(i as u32));
            let kind = match decl.head {
                DeclHead::Record => TypeKind::Record(RecordInfo::default()),
                DeclHead::Enum => TypeKind::Enum(EnumInfo::default()),
                DeclHead::Contract => TypeKind::Contract(ContractInfo::default()),
                DeclHead::Module | DeclHead::Posting => TypeKind::Impl(ImplInfo::default()),
                _ => TypeKind::Alias {
                    target: Type::Error,
                },
            };
            let params = self.declare_tparams(decl, true);
            self.typed.types.push(TypeInfo {
                name: decl.name.name.clone(),
                span: decl.name.span,
                kind,
                params,
            });
        }
        self.alias_state = vec![AliasState::Todo; count];
        for i in 0..count {
            if let TypeKind::Alias { .. } = self.typed.types[i].kind {
                self.alias_target(DefId(i as u32));
            }
        }
        for i in 0..count {
            let id = DefId(i as u32);
            let decl = self.typed.res.type_decl(module, id);
            if let (DeclHead::Record, Some(v)) = (decl.head, &decl.value) {
                let base = self.lower(v, decl.header_error);
                self.typed.types[i].kind = TypeKind::Record(RecordInfo {
                    base: Some(base),
                    ..RecordInfo::default()
                });
            }
        }
        // A record that wraps a value erases to it, so one defined in terms
        // of itself would have no representation.
        for i in 0..count {
            let id = DefId(i as u32);
            let Some(base) = self.typed.wrapped_base(id).cloned() else {
                continue;
            };
            if self.wraps(&base, id, &mut Vec::new()) {
                let info = &self.typed.types[i];
                self.err(
                    Diagnostic::error(
                        info.span,
                        format!("the record `{}` is defined in terms of itself", info.name),
                    )
                    .with_note("a record that wraps a value has the same representation as that value, so the value's type can't contain the record"),
                );
                self.typed.types[i].kind = TypeKind::Record(RecordInfo {
                    base: Some(Type::Error),
                    ..RecordInfo::default()
                });
            }
        }
        let mut members: HashMap<(usize, usize), FuncId> = HashMap::new();
        for (i, loc) in self.typed.res.func_locs.iter().enumerate() {
            if let Some(m) = loc.member {
                members.insert((loc.decl, m), FuncId(i as u32));
            }
        }
        for i in 0..count {
            let id = DefId(i as u32);
            let decl = self.typed.res.type_decl(module, id);
            let tmark = self.tparams.len();
            let params = self.typed.types[i].params.clone();
            self.push_tparams(&params);
            if decl.head == DeclHead::Record {
                let base = self.typed.wrapped_base(id).cloned();
                let mut info = self.record_info(decl, self.typed.res.type_decls[i], &members);
                info.base = base;
                self.typed.types[i].kind = TypeKind::Record(info);
            } else if decl.head == DeclHead::Enum {
                let info = self.enum_info(decl);
                self.typed.types[i].kind = TypeKind::Enum(info);
            } else if decl.head == DeclHead::Contract {
                let info = self.contract_info(decl, self.typed.res.type_decls[i], &members);
                self.typed.types[i].kind = TypeKind::Contract(info);
            } else if matches!(decl.head, DeclHead::Module | DeclHead::Posting) {
                let info = self.impl_info(decl, self.typed.res.type_decls[i], &members);
                self.typed.types[i].kind = TypeKind::Impl(info);
            }
            self.tparams.truncate(tmark);
            self.check_params_used(i);
            if !decl.header_error {
                self.check_capitalized(&decl.name, "type name");
            }
        }
        for i in 0..count {
            let id = DefId(i as u32);
            let decl = self.typed.res.type_decl(module, id);
            match decl.head {
                DeclHead::Record => {
                    self.check_eq(id, decl);
                    self.check_size(id);
                }
                DeclHead::Enum => self.check_enum_eq(id, decl),
                _ => {}
            }
        }
    }

    /// Give each generic parameter of `decl` an id and check its bound.
    /// `is_type`: a type declaration, whose parameters are `Eq` when the
    /// type's own `Eq` is conditional on them.
    fn declare_tparams(&mut self, decl: &Decl, is_type: bool) -> Vec<TypeParamInfo> {
        let mut out: Vec<TypeParamInfo> = Vec::new();
        for p in &decl.type_params {
            if let Some(first) = out.iter().find(|o| o.name == p.name.name) {
                let first = first.span;
                self.err(
                    Diagnostic::error(
                        p.name.span,
                        format!("the type parameter `{}` is declared twice", p.name.name),
                    )
                    .with_label(first, "first declared here"),
                );
                continue;
            }
            let mut eq = false;
            if let Some(b) = &p.bound {
                match &b.kind {
                    TypeExprKind::Name { name, args } if name.name == "Eq" && args.is_empty() => {
                        eq = true;
                    }
                    TypeExprKind::Error => {}
                    _ => self.err(
                        Diagnostic::error(b.span, "the only bound that exists is `Eq`")
                            .with_note(format!("write `{}: Eq`", p.name.name)),
                    ),
                }
                if is_type {
                    self.err(
                        Diagnostic::error(
                            b.span,
                            "a type parameter of a record or enum can't have a bound",
                        )
                        .with_note(
                            "`Eq` on a generic type is conditional: `Page[T]` is `Eq` when `T` is",
                        ),
                    );
                    eq = false;
                }
            }
            let id = TypeParamId(self.next_param);
            self.next_param += 1;
            if eq || is_type {
                self.typed.param_eq.insert(id);
            }
            out.push(TypeParamInfo {
                id,
                name: p.name.name.clone(),
                span: p.name.span,
                eq,
            });
        }
        out
    }

    /// Every type parameter of a record or enum must appear in a field.
    fn check_params_used(&mut self, i: usize) {
        let info = &self.typed.types[i];
        let field_types: Vec<&Type> = match &info.kind {
            TypeKind::Record(r) => r.fields.iter().map(|f| &f.ty).collect(),
            TypeKind::Enum(e) => e
                .variants
                .iter()
                .flat_map(|v| v.fields.iter().map(|f| &f.ty))
                .collect(),
            _ => return,
        };
        let unused: Vec<(String, Span)> = info
            .params
            .iter()
            .filter(|p| !field_types.iter().any(|t| t.mentions(p.id)))
            .map(|p| (p.name.clone(), p.span))
            .collect();
        let kind = if matches!(info.kind, TypeKind::Record(_)) {
            "field"
        } else {
            "case payload"
        };
        for (name, span) in unused {
            self.err(
                Diagnostic::error(span, format!("the type parameter `{name}` is never used"))
                    .with_note(format!(
                        "a generic type's parameters must appear in a {kind}, as in `value: {name}`"
                    )),
            );
        }
    }

    /// Bring `params` into scope for annotations.
    fn push_tparams(&mut self, params: &[TypeParamInfo]) {
        for p in params {
            self.tparams
                .push((p.name.clone(), Type::Param(p.id, p.name.as_str().into())));
        }
    }

    /// The type an alias stands for, expanding it on first use.
    fn alias_target(&mut self, id: DefId) -> Type {
        let i = id.0 as usize;
        match self.alias_state[i] {
            AliasState::Done => match &self.typed.types[i].kind {
                TypeKind::Alias { target } => target.clone(),
                _ => Type::Error,
            },
            AliasState::Active => {
                let decl = self.typed.res.type_decl(self.module, id);
                if !decl.header_error {
                    self.err(
                        Diagnostic::error(
                            decl.name.span,
                            format!("the type alias `{}` refers to itself", decl.name.name),
                        )
                        .with_note("an alias is just another name for its type, so it can't be part of that type"),
                    );
                }
                Type::Error
            }
            AliasState::Todo => {
                self.alias_state[i] = AliasState::Active;
                let decl = self.typed.res.type_decl(self.module, id);
                let target = match &decl.value {
                    Some(v) => self.lower(v, decl.header_error),
                    None => Type::Error,
                };
                self.alias_state[i] = AliasState::Done;
                self.typed.types[i].kind = TypeKind::Alias {
                    target: target.clone(),
                };
                target
            }
        }
    }

    /// Whether `t`, with wrapping records looked through, contains the
    /// wrapping record `target`.
    fn wraps(&self, t: &Type, target: DefId, seen: &mut Vec<DefId>) -> bool {
        match t {
            Type::Named(id, ..) => {
                if *id == target {
                    return true;
                }
                match self.typed.wrapped_base(*id) {
                    Some(base) if !seen.contains(id) => {
                        seen.push(*id);
                        self.wraps(base, target, seen)
                    }
                    _ => false,
                }
            }
            Type::Optional(inner) | Type::List(inner) => self.wraps(inner, target, seen),
            Type::Tuple(ts) => ts.iter().any(|t| self.wraps(t, target, seen)),
            _ => false,
        }
    }

    /// Fields (with their defaults checked), methods and properties of a
    /// record, and whether it declares `implements Eq`.
    fn record_info(
        &mut self,
        decl: &Decl,
        index: usize,
        members: &HashMap<(usize, usize), FuncId>,
    ) -> RecordInfo {
        let mut info = RecordInfo::default();
        let mut seen: HashMap<&str, Span> = HashMap::new();
        for (m, member) in decl.members.iter().enumerate() {
            let name = match member {
                Member::Field(f) => &f.name,
                Member::Decl(d) => &d.name,
                Member::Const(c) => &c.name,
            };
            if let Some(&first) = seen.get(name.name.as_str()) {
                self.err(
                    Diagnostic::error(
                        name.span,
                        format!(
                            "`{}` is already declared in `{}`",
                            name.name, decl.name.name
                        ),
                    )
                    .with_label(first, "first declared here"),
                );
                continue;
            }
            seen.insert(&name.name, name.span);
            if decl.value.is_some() && name.name == "value" {
                self.err(
                    Diagnostic::error(
                        name.span,
                        format!(
                            "`value` is the value `{}` wraps, so it can't be declared again",
                            decl.name.name
                        ),
                    )
                    .with_note("choose another name"),
                );
                continue;
            }
            match member {
                Member::Field(f) => {
                    let ty = self.lower(&f.ty, false);
                    if let Some(default) = &f.default {
                        if is_constant(default) {
                            self.check(default, &ty, &Ctx::Annotation(f.ty.span));
                        } else if !matches!(default.kind, ExprKind::Error) {
                            self.err(
                                Diagnostic::error(
                                    default.span,
                                    "a field default must be a constant: a literal or `None`",
                                )
                                .with_note("compute other values where the record is constructed"),
                            );
                        }
                    }
                    info.fields.push(FieldInfo {
                        name: f.name.name.clone(),
                        span: f.name.span,
                        ty,
                        default: f.default.clone(),
                        private: f.private.is_some(),
                    });
                }
                Member::Const(_) => {}
                Member::Decl(d) => {
                    if !decl.type_params.is_empty() {
                        self.err(Diagnostic::error(
                            d.name.span,
                            format!(
                                "methods on a generic record aren't supported yet: `{}` is generic",
                                decl.name.name
                            ),
                        ));
                        continue;
                    }
                    if let Some(&f) = members.get(&(index, m)) {
                        info.funcs.push((d.name.name.clone(), f));
                    }
                }
            }
        }
        info.eq = self.relation_eq(decl, "record");
        info
    }

    /// Whether the declaration says `implements Eq`; any other relation is
    /// reported.
    fn relation_eq(&mut self, decl: &Decl, noun: &str) -> bool {
        let Some(rel) = &decl.relation else {
            return false;
        };
        match &rel.target.kind {
            TypeExprKind::Name { name, args } if name.name == "Eq" && args.is_empty() => true,
            TypeExprKind::Error => false,
            _ => {
                let article = if noun == "enum" { "an" } else { "a" };
                let mut d = Diagnostic::error(
                    rel.target.span,
                    format!("{article} {noun} can only implement `Eq` for now"),
                );
                if matches!(&rel.target.kind, TypeExprKind::Name { name, .. } if name.name == "Ord" || name.name == "Hash")
                {
                    d = d.with_note(format!(
                        "ordering and hashing aren't generated for {noun}s yet"
                    ));
                }
                self.err(d);
                false
            }
        }
    }

    /// Type names and enum cases start with a capital letter: in a pattern,
    /// a capitalized name is a constructor and a lowercase one binds.
    fn check_capitalized(&mut self, ident: &Ident, what: &str) {
        let n = &ident.name;
        if n.starts_with(|c: char| c.is_uppercase()) {
            return;
        }
        let mut chars = n.chars();
        let capital: String = match chars.next() {
            Some(c) => c.to_uppercase().chain(chars).collect(),
            None => return,
        };
        let note = if what == "enum case" {
            format!("in a pattern, a capitalized name is a case and a lowercase name binds a value, so `{n}` would be read as a binding; write `{capital}`")
        } else {
            format!("user-defined types are capitalized, as in `{capital}`")
        };
        self.err(
            Diagnostic::error(
                ident.span,
                format!("the {what} `{n}` must start with a capital letter"),
            )
            .with_note(note),
        );
    }

    /// The cases of an enum, with their payload fields, and whether it
    /// declares `implements Eq`.
    fn enum_info(&mut self, decl: &Decl) -> EnumInfo {
        let mut info = EnumInfo::default();
        let mut seen: HashMap<&str, Span> = HashMap::new();
        for v in &decl.variants {
            if let Some(&first) = seen.get(v.name.name.as_str()) {
                self.err(
                    Diagnostic::error(
                        v.name.span,
                        format!(
                            "`{}` is already a case of `{}`",
                            v.name.name, decl.name.name
                        ),
                    )
                    .with_label(first, "first declared here"),
                );
                continue;
            }
            seen.insert(&v.name.name, v.name.span);
            self.check_capitalized(&v.name, "enum case");
            let mut fields: Vec<FieldInfo> = Vec::new();
            for f in &v.fields {
                if let Some(first) = fields.iter().find(|x| x.name == f.name.name) {
                    let first = first.span;
                    self.err(
                        Diagnostic::error(
                            f.name.span,
                            format!("`{}` is already a field of `{}`", f.name.name, v.name.name),
                        )
                        .with_label(first, "first declared here"),
                    );
                    continue;
                }
                let ty = self.lower(&f.ty, false);
                fields.push(FieldInfo {
                    name: f.name.name.clone(),
                    span: f.name.span,
                    ty,
                    default: None,
                    private: false,
                });
            }
            info.variants.push(VariantInfo {
                name: v.name.name.clone(),
                span: v.name.span,
                fields,
                broken: v.broken,
            });
        }
        info.eq = self.relation_eq(decl, "enum");
        info
    }

    /// `implements Eq` on an enum needs every payload field to be `Eq`.
    fn check_enum_eq(&mut self, id: DefId, decl: &Decl) {
        let Some(rel) = &decl.relation else { return };
        let Some(info) = self.typed.enum_info(id) else {
            return;
        };
        if !info.eq {
            return;
        }
        let name = &decl.name.name;
        let mut bad: Vec<(String, FieldInfo)> = Vec::new();
        for v in &info.variants {
            for f in &v.fields {
                if !self.typed.is_eq(&f.ty) {
                    bad.push((v.name.clone(), f.clone()));
                }
            }
        }
        for (case, f) in bad {
            let mut d = Diagnostic::error(
                rel.span,
                format!(
                    "`{name}` can't implement `Eq`, because field `{}` of `{case}` isn't `Eq`",
                    f.name
                ),
            )
            .with_label(f.span, format!("`{}` is `{}`", f.name, f.ty));
            match f.ty.without_none() {
                Type::Float => {
                    d = d.with_note("`float` isn't `Eq`, because `nan == nan` is false");
                }
                _ if contains_fn(&f.ty) => {
                    d = d.with_note(FN_EQ_NOTE);
                }
                Type::Named(r, rn, ..) if self.typed.record(*r).is_some() => {
                    d = d.with_note(format!(
                        "`{rn}` doesn't implement `Eq`; declare it as `record {rn} implements Eq:`"
                    ));
                }
                Type::Named(r, rn, ..) if self.typed.enum_info(*r).is_some() => {
                    d = d.with_note(format!(
                        "`{rn}` doesn't implement `Eq`; declare it as `enum {rn} implements Eq:`"
                    ));
                }
                _ => {}
            }
            self.err(d);
        }
    }

    /// `implements Eq` needs every field to be `Eq`.
    fn check_eq(&mut self, id: DefId, decl: &Decl) {
        let Some(rel) = &decl.relation else { return };
        let Some(info) = self.typed.any_record(id) else {
            return;
        };
        if !info.eq {
            return;
        }
        let name = &decl.name.name;
        // A record that wraps a value is `Eq` when the value is.
        if let Some(base) = &info.base {
            if !self.typed.is_eq(base) {
                let mut d = Diagnostic::error(
                    rel.span,
                    format!("`{name}` can't implement `Eq`, because `{base}` isn't `Eq`"),
                );
                if base.without_none() == &Type::Float {
                    d = d.with_note("`float` isn't `Eq`, because `nan == nan` is false");
                }
                self.err(d);
            }
            return;
        }
        let bad: Vec<FieldInfo> = info
            .fields
            .iter()
            .filter(|f| !self.typed.is_eq(&f.ty))
            .cloned()
            .collect();
        for f in bad {
            let mut d = Diagnostic::error(
                rel.span,
                format!(
                    "`{name}` can't implement `Eq`, because field `{}` isn't `Eq`",
                    f.name
                ),
            )
            .with_label(f.span, format!("`{}` is `{}`", f.name, f.ty));
            let inner = f.ty.without_none();
            match inner {
                Type::Float => {
                    d = d.with_note("`float` isn't `Eq`, because `nan == nan` is false");
                }
                _ if contains_fn(&f.ty) => {
                    d = d.with_note(FN_EQ_NOTE);
                }
                Type::Named(r, rn, ..) if self.typed.record(*r).is_some() => {
                    d = d.with_note(format!(
                        "`{rn}` doesn't implement `Eq`; declare it as `record {rn} implements Eq:`"
                    ));
                }
                _ => {}
            }
            self.err(d);
        }
    }

    /// The record a field of type `t` holds directly (not through an
    /// optional or a list), looking through records that wrap a value.
    fn direct_record(&self, t: &Type) -> Option<DefId> {
        match t {
            Type::Named(id, ..) if self.typed.record(*id).is_some() => Some(*id),
            Type::Named(id, ..) => self.direct_record(self.typed.wrapped_base(*id)?),
            _ => None,
        }
    }

    /// Whether record `at` leads back to `target` through fields that hold
    /// records directly. `path` collects the records on the way.
    fn leads_to(
        &self,
        at: DefId,
        target: DefId,
        seen: &mut Vec<DefId>,
        path: &mut Vec<DefId>,
    ) -> bool {
        let Some(info) = self.typed.record(at) else {
            return false;
        };
        for f in &info.fields {
            let Some(next) = self.direct_record(&f.ty) else {
                continue;
            };
            if next == target {
                return true;
            }
            if !seen.contains(&next) {
                seen.push(next);
                path.push(next);
                if self.leads_to(next, target, seen, path) {
                    return true;
                }
                path.pop();
            }
        }
        false
    }

    /// A record that contains itself directly would be infinitely large.
    /// Reported once per cycle, at the first record of the cycle.
    fn check_size(&mut self, id: DefId) {
        let Some(info) = self.typed.record(id) else {
            return;
        };
        let name = self.typed.types[id.0 as usize].name.clone();
        for f in info.fields.clone() {
            let Some(next) = self.direct_record(&f.ty) else {
                continue;
            };
            let mut path = vec![next];
            if next != id && !self.leads_to(next, id, &mut vec![next], &mut path) {
                continue;
            }
            if path.iter().any(|r| r.0 < id.0) {
                return;
            }
            let label = if next == id {
                format!("`{}` holds a `{name}` directly", f.name)
            } else {
                let next_name = &self.typed.types[next.0 as usize].name;
                format!(
                    "`{}` holds a `{next_name}`, which leads back to `{name}`",
                    f.name
                )
            };
            self.err(
                Diagnostic::error(f.span, format!("the record `{name}` would be infinitely large"))
                    .with_primary_label(label)
                    .with_note(format!(
                        "a record can only contain itself through an optional field, as in `{}: {} | None`",
                        f.name, f.ty
                    )),
            );
            return;
        }
    }

    // ----- signatures and types -------------------------------------------

    fn signatures(&mut self) {
        let module = self.module;
        let n = self.typed.res.func_locs.len();
        self.typed.sigs = vec![None; n];
        // Hooks of implementations are checked against their contract's
        // hooks, so those signatures come first.
        let is_impl_hook = |c: &Checker, i: usize| {
            c.typed.res.func_locs[i]
                .owner
                .is_some_and(|o| c.typed.imp(o).is_some())
        };
        let order: Vec<usize> = (0..n)
            .filter(|&i| !is_impl_hook(self, i))
            .chain((0..n).filter(|&i| is_impl_hook(self, i)))
            .collect();
        for i in order {
            let f = FuncId(i as u32);
            let owner = self.typed.res.func_locs[i].owner;
            let decl = self.typed.res.func_decl(module, f);
            if let Some(o) = owner {
                if self.typed.contract(o).is_some() || self.typed.imp(o).is_some() {
                    let sig = self.hook_signature(i, o);
                    self.typed.sigs[i] = sig;
                    continue;
                }
            }
            if decl.head == DeclHead::Value {
                // No annotation: the type is inferred from the initializer.
                let sig = decl.ret.as_ref().map(|t| FuncSig {
                    params: Vec::new(),
                    ret: self.lower(t, false),
                    tparams: Vec::new(),
                    ..FuncSig::no_raises()
                });
                self.typed.sigs[i] = sig;
                continue;
            }
            let quiet = decl.header_error;
            let mut ok = !decl.header_error;
            let tparams = self.declare_tparams(decl, false);
            let tmark = self.tparams.len();
            self.push_tparams(&tparams);
            let mut params: Vec<ParamSig> = Vec::new();
            for (j, p) in decl.params.iter().flatten().enumerate() {
                let is_self = owner.is_some() && j == 0 && p.name.name == "self";
                let ty = match (&p.ty, owner) {
                    (None, Some(r)) => self.named_type(r),
                    (Some(t), Some(r)) if is_self => {
                        let ty = self.named_type(r);
                        let record = &self.typed.types[r.0 as usize].name;
                        self.err(
                            Diagnostic::error(t.span, "`self` is written without a type")
                                .with_note(format!(
                                    "in a method of `{record}`, `self` is always {}",
                                    article(&ty)
                                )),
                        );
                        ty
                    }
                    (Some(t), _) => self.lower(t, quiet),
                    (None, None) => Type::Error,
                };
                params.push(ParamSig {
                    name: p.name.name.clone(),
                    span: Some(p.name.span),
                    ty,
                });
            }
            if owner.is_some() && !quiet {
                let property = decl.head == DeclHead::Property;
                let name = &decl.name.name;
                let has_self = params.first().is_some_and(|p| p.name == "self");
                if !has_self {
                    ok = false;
                    let what = if property { "property" } else { "method" };
                    self.err(
                        Diagnostic::error(
                            decl.name.span,
                            format!("a {what}'s first parameter must be `self`"),
                        )
                        .with_note(format!(
                            "write `{} {name}(self{}) -> ...:`",
                            decl.head.as_str(),
                            if property { "" } else { ", ..." }
                        )),
                    );
                } else if property && params.len() > 1 {
                    ok = false;
                    let ps = decl.params.as_deref().unwrap_or(&[]);
                    let extra = ps[1].span.to(ps[ps.len() - 1].span);
                    self.err(
                        Diagnostic::error(extra, "a property takes only `self`")
                            .with_note(format!("a property is read like a field, as in `x.{name}`; use a method (`def`) to take arguments")),
                    );
                }
            }
            for (p, sig) in decl.params.iter().flatten().zip(&params) {
                if let Some(&id) = self.typed.res.bindings.get(&p.name.span) {
                    self.typed.local_types[id.0 as usize] = sig.ty.clone();
                }
            }
            let ret = match &decl.ret {
                Some(t) => self.lower(t, quiet),
                None => Type::Error,
            };
            let (raises, raises_spans, raises_span) = self.def_raises(i, decl, quiet);
            self.tparams.truncate(tmark);
            self.typed.sigs[i] = ok.then_some(FuncSig {
                params,
                ret,
                tparams,
                raises,
                raises_spans,
                raises_span,
                raises_inherited: false,
            });
        }
        // `main`, if present, must be `def main() -> None`.
        if let Some(id) = self.typed.res.main_func() {
            let decl = self.typed.res.func_decl(module, id);
            if let Some(sig) = &self.typed.sigs[id.0 as usize] {
                let has_params = !sig.params.is_empty();
                let bad_ret = !sig.ret.is_error() && sig.ret != Type::None;
                let problem = match (has_params, bad_ret) {
                    (true, true) => Some(format!(
                        "this `main` takes parameters and returns `{}`",
                        sig.ret
                    )),
                    (true, false) => Some("this `main` takes parameters".to_string()),
                    (false, true) => Some(format!("this `main` returns `{}`", sig.ret)),
                    (false, false) => None,
                };
                if let Some(problem) = problem {
                    let header = decl
                        .head_span
                        .to(decl.ret.as_ref().map_or(decl.name.span, |t| t.span));
                    self.err(
                        Diagnostic::error(header, "`main` must be declared as `def main() -> None`")
                            .with_primary_label(problem)
                            .with_note("`main` is where the program starts; it takes no arguments and returns nothing"),
                    );
                }
            }
        }
    }

    /// Lower a type annotation. `quiet` suppresses diagnostics (for headers
    /// that already have a syntax error).
    fn lower(&mut self, t: &TypeExpr, quiet: bool) -> Type {
        match &t.kind {
            TypeExprKind::Error => Type::Error,
            TypeExprKind::None => Type::None,
            TypeExprKind::Paren(inner) => self.lower(inner, quiet),
            TypeExprKind::Fn {
                params,
                ret,
                raises,
            } => {
                let ps: Vec<Type> = params.iter().map(|p| self.lower(p, quiet)).collect();
                let r = self.lower(ret, quiet);
                let rs = match raises {
                    Some(r) => self.lower_raises(r, quiet).0,
                    None => Vec::new(),
                };
                if ps.iter().any(Type::is_error) || r.is_error() {
                    return Type::Error;
                }
                Type::func(ps, r, rs)
            }
            TypeExprKind::Name { name, args } => {
                match name.name.as_str() {
                    "list" | "tuple" => return self.lower_container(t, name, args, quiet),
                    _ => {}
                }
                if let Some((_, t)) = self.tparams.iter().rev().find(|(n, _)| *n == name.name) {
                    let t = t.clone();
                    if !args.is_empty() && !quiet {
                        self.err(Diagnostic::error(
                            args[0].span.to(args[args.len() - 1].span),
                            format!(
                                "the type parameter `{}` doesn't take type arguments",
                                name.name
                            ),
                        ));
                    }
                    return t;
                }
                let base = match name.name.as_str() {
                    "int" => Some(Type::Int),
                    "float" => Some(Type::Float),
                    "bool" => Some(Type::Bool),
                    "str" => Some(Type::Str),
                    "Date" => Some(Type::Date),
                    _ => None,
                };
                match base {
                    Some(ty) if args.is_empty() => ty,
                    Some(_) => {
                        if !quiet {
                            self.err(Diagnostic::error(
                                t.span,
                                format!("`{}` doesn't take type arguments", name.name),
                            ));
                        }
                        Type::Error
                    }
                    None if self.typed.res.type_named(t.span.file, &name.name).is_some() => {
                        let id = self.typed.res.type_named(t.span.file, &name.name).unwrap();
                        if let TypeKind::Impl(i) = &self.typed.types[id.0 as usize].kind {
                            if !quiet {
                                let hint = i.contract.map(|c| {
                                    Type::Named(
                                        c,
                                        self.typed.types[c.0 as usize].name.as_str().into(),
                                        i.args.clone(),
                                    )
                                });
                                let mut d = Diagnostic::error(
                                    name.span,
                                    format!("`{}` is not a type", name.name),
                                );
                                if let Some(h) = hint {
                                    d = d.with_note(format!(
                                        "`{}` is a value of type `{h}`; use that type",
                                        name.name
                                    ));
                                }
                                self.err(d);
                            }
                            return Type::Error;
                        }
                        self.typed.type_refs.insert(name.span, id);
                        let nparams = self.typed.types[id.0 as usize].params.len();
                        let targs: Vec<Type> = args.iter().map(|a| self.lower(a, quiet)).collect();
                        if nparams != targs.len() {
                            if !quiet {
                                let msg = if nparams == 0 {
                                    format!("`{}` doesn't take type arguments", name.name)
                                } else {
                                    let names: Vec<&str> = self.typed.types[id.0 as usize]
                                        .params
                                        .iter()
                                        .map(|p| p.name.as_str())
                                        .collect();
                                    format!(
                                        "`{}` takes {nparams} type argument{}, as in `{}[{}]`",
                                        name.name,
                                        if nparams == 1 { "" } else { "s" },
                                        name.name,
                                        names.join(", ")
                                    )
                                };
                                self.err(Diagnostic::error(t.span, msg));
                            }
                            return Type::Error;
                        }
                        if targs.iter().any(Type::is_error) {
                            return Type::Error;
                        }
                        if !quiet {
                            let spans: Vec<Span> = args.iter().map(|a| a.span).collect();
                            self.error_args(id, &targs, &spans);
                        }
                        match self.named_type(id) {
                            Type::Named(i, n, _) => Type::Named(i, n, targs),
                            other => other,
                        }
                    }
                    None => {
                        if !quiet {
                            let d = if matches!(name.name.as_str(), "dict" | "set") {
                                Diagnostic::error(
                                    name.span,
                                    format!("`{}` types aren't supported yet", name.name),
                                )
                            } else {
                                if name.name == "Result" {
                                    self.err(
                                        Diagnostic::error(
                                            name.span,
                                            "`Result` doesn't exist in Ouro",
                                        )
                                        .with_note("declare what a function can raise: `def f(...) -> T raises E:`"),
                                    );
                                    return Type::Error;
                                }
                                let mut d = Diagnostic::error(
                                    name.span,
                                    format!("unknown type `{}`", name.name),
                                );
                                let builtins =
                                    ["int", "float", "bool", "str", "None", "list", "tuple"];
                                let m = self.typed.res.module_of_file(t.span.file);
                                let scope = &self.typed.res.scopes[m];
                                let user = scope
                                    .own
                                    .iter()
                                    .chain(&scope.imported)
                                    .filter(|(_, i)| matches!(i, Item::Type(_)))
                                    .map(|(n, _)| n.as_str());
                                if let Some(s) =
                                    did_you_mean(&name.name, builtins.into_iter().chain(user))
                                {
                                    d = d.with_note(format!("did you mean `{s}`?"));
                                }
                                d
                            };
                            self.err(d);
                        }
                        Type::Error
                    }
                }
            }
            TypeExprKind::Union(parts) => {
                let tys: Vec<Type> = parts.iter().map(|p| self.lower(p, quiet)).collect();
                if tys.iter().any(Type::is_error) {
                    return Type::Error;
                }
                let mut value: Option<Type> = None;
                let mut has_none = false;
                for ty in tys {
                    match (ty, &value) {
                        (Type::None, _) => has_none = true,
                        (ty, None) => value = Some(ty),
                        (ty, Some(v)) if &ty == v => {}
                        _ => {
                            if !quiet {
                                self.err(
                                    Diagnostic::error(t.span, "only `T | None` unions are supported")
                                        .with_note("a union can combine one type with `None`, as in `int | None`"),
                                );
                            }
                            return Type::Error;
                        }
                    }
                }
                match value {
                    Some(v) if has_none => optional(v),
                    Some(v) => v,
                    None => Type::None,
                }
            }
        }
    }

    /// `list[T]` and `tuple[A, B, ...]`.
    fn lower_container(
        &mut self,
        t: &TypeExpr,
        name: &Ident,
        args: &[TypeExpr],
        quiet: bool,
    ) -> Type {
        let tys: Vec<Type> = args.iter().map(|a| self.lower(a, quiet)).collect();
        let problem = match (name.name.as_str(), tys.len()) {
            ("list", 1) | ("tuple", 2..) => None,
            ("list", 0) => Some("`list` needs an element type, as in `list[int]`"),
            ("list", _) => Some("`list` takes one element type, as in `list[int]`"),
            (_, 0) => Some("`tuple` needs its element types, as in `tuple[int, str]`"),
            _ => Some("a tuple has at least two elements, as in `tuple[int, str]`"),
        };
        if let Some(p) = problem {
            if !quiet {
                self.err(Diagnostic::error(t.span, p));
            }
            return Type::Error;
        }
        if tys.iter().any(Type::is_error) {
            return Type::Error;
        }
        if name.name == "list" {
            Type::List(Box::new(tys.into_iter().next().unwrap()))
        } else {
            Type::Tuple(tys)
        }
    }

    /// The type a declared type name stands for.
    fn named_type(&mut self, id: DefId) -> Type {
        match &self.typed.types[id.0 as usize].kind {
            TypeKind::Alias { .. } => self.alias_target(id),
            _ => Type::Named(
                id,
                self.typed.types[id.0 as usize].name.as_str().into(),
                Vec::new(),
            ),
        }
    }

    // ----- declarations and statements ------------------------------------

    fn decl(&mut self, id: FuncId, decl: &Decl) {
        let mark = self.tparams.len();
        if let Some(Some(sig)) = self.typed.sigs.get(id.0 as usize) {
            let tps = sig.tparams.clone();
            self.push_tparams(&tps);
        }
        self.decl_inner(id, decl);
        self.tparams.truncate(mark);
    }

    fn decl_inner(&mut self, id: FuncId, decl: &Decl) {
        if decl.head == DeclHead::Value {
            self.value_decl(id, decl);
            return;
        }
        let Some(body) = &decl.body else { return };
        let ret = match &self.typed.sigs[id.0 as usize] {
            Some(sig) => sig.ret.clone(),
            None => match &decl.ret {
                Some(t) => self.lower(t, true),
                None => Type::Error,
            },
        };
        let sig = self.typed.sigs[id.0 as usize].clone();
        let owner = self.typed.res.func_locs[id.0 as usize].owner;
        let in_contract = owner.is_some_and(|o| self.typed.contract(o).is_some());
        self.cur_fn = Some(id);
        self.fn_errs.entry(id).or_default();
        if let Some(sig) = &sig {
            self.note_sig_errors(sig);
        }
        self.func = Some(FuncCtx {
            name: decl.name.name.clone(),
            name_span: decl.name.span,
            ret: ret.clone(),
            ret_span: decl.ret.as_ref().map(|t| t.span),
            raises: sig.as_ref().map(|s| s.raises.clone()).unwrap_or_default(),
            raises_spans: sig
                .as_ref()
                .map(|s| s.raises_spans.clone())
                .unwrap_or_default(),
            used: HashSet::new(),
            is_main: self.typed.res.main_func() == Some(id),
            unsure: false,
            exempt: in_contract || sig.as_ref().is_some_and(|s| s.raises_inherited),
        });
        self.frames.clear();
        self.handlers.clear();
        let diags_before = self.diags.len();
        self.narrow.clear();
        let span = decl.span;
        self.damaged = self
            .syntax_errors
            .iter()
            .any(|e| e.file == span.file && span.start <= e.start && e.start <= span.end);
        self.block(body);
        if self.damaged {
            self.func = None;
            return;
        }
        if self.diags.len() == diags_before {
            self.unused_raises(body.span);
        }
        flow::unreachable(
            (self.srcs)(body.span.file),
            body,
            &self.unknown_stmts,
            &mut self.diags,
        );
        if !ret.is_error() && ret != Type::None {
            let ret_span = decl.ret.as_ref().map_or(decl.name.span, |t| t.span);
            flow::missing_return(
                (self.srcs)(body.span.file),
                decl,
                body,
                &ret.to_string(),
                ret_span,
                &self.unknown_stmts,
                &mut self.diags,
            );
        }
        self.func = None;
    }

    /// Check a top-level value's initializer against its annotation, or
    /// infer its type.
    fn value_decl(&mut self, id: FuncId, decl: &Decl) {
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
    fn value_type(&mut self, f: FuncId) -> Type {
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

    fn block(&mut self, block: &Block) {
        let mark = self.narrow.len();
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
        self.narrow.truncate(mark);
    }

    fn stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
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

    /// `x = e except err: block` on a call that can raise, `x = e except:
    /// block` on an optional.
    fn except_let(
        &mut self,
        target: &BindTarget,
        ty: Option<&TypeExpr>,
        value: &Expr,
        ex: &Except,
    ) {
        self.frames.push(Vec::new());
        let vt = self.synth(value);
        let raised = self.frames.pop().unwrap_or_default();
        let mut raised_types: Vec<Type> = Vec::new();
        for r in &raised {
            if !raised_types.contains(&r.ty) {
                raised_types.push(r.ty.clone());
            }
        }
        let (ok, err) = match &vt {
            _ if !raised_types.is_empty() => {
                // Every error of the whole right-hand side is handled here.
                let mut err = Type::Error;
                if let Some(b) = ex.binding.as_ref().filter(|b| b.name != "_") {
                    if raised_types.len() == 1 {
                        err = raised_types[0].clone();
                    } else {
                        let names: Vec<String> =
                            raised_types.iter().map(|t| format!("`{t}`")).collect();
                        let list = match names.split_last() {
                            Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
                            None => String::new(),
                        };
                        self.err(
                            Diagnostic::error(
                                b.span,
                                format!(
                                    "`{}` would be {list}; a name can hold only one type",
                                    b.name
                                ),
                            )
                            .with_note("use a `try` with one `except` clause per type"),
                        );
                    }
                }
                self.typed.excepts.insert(
                    value.span,
                    ExceptKind::Raised {
                        types: raised_types.clone(),
                    },
                );
                (vt.clone(), err)
            }
            Type::Error => (Type::Error, Type::Error),
            Type::Optional(inner) => {
                if let Some(b) = &ex.binding {
                    self.err(
                        Diagnostic::error(b.span, "`except` on a `T | None` has no error to name")
                            .with_note("write `except:` with no name"),
                    );
                }
                self.typed.excepts.insert(value.span, ExceptKind::Optional);
                ((**inner).clone(), Type::Error)
            }
            other => {
                self.err(
                    Diagnostic::error(
                        value.span,
                        format!("`except` needs a call that can raise or a `T | None`, but this is `{other}`"),
                    )
                    .with_primary_label(format!("this is `{other}`, which can't fail"))
                    .with_note("`except` handles the errors of a call that can raise, or the `None` of a `T | None`"),
                );
                (Type::Error, Type::Error)
            }
        };
        if let Some(b) = &ex.binding {
            if let Some(&id) = self.typed.res.bindings.get(&b.span) {
                self.typed.local_types[id.0 as usize] = err;
            }
        }
        let mark = self.narrow.len();
        self.handlers
            .push((!raised_types.is_empty()).then(|| raised_types.clone()));
        self.block(&ex.block);
        self.handlers.pop();
        self.narrow.truncate(mark);
        if !self.damaged && flow::block_flow(&ex.block, &self.unknown_stmts) == flow::Flow::Falls {
            self.err(
                Diagnostic::error(ex.span, "the `except` block must leave the function")
                    .with_primary_label("this block can reach its end")
                    .with_note("end it with a `return` or a `raise`; after an `except`, the name holds the success value, so the failure case must not continue"),
            );
        }
        let t = match ty {
            Some(te) => {
                let declared = self.lower(te, false);
                if !ok.is_error() && !is_subtype(&ok, &declared) {
                    self.err(
                        Diagnostic::error(
                            value.span,
                            format!("expected `{declared}`, found `{ok}`"),
                        )
                        .with_primary_label(format!("the success value is `{ok}`"))
                        .with_label(te.span, "expected because of this annotation"),
                    );
                }
                declared
            }
            None => ok,
        };
        if let BindTarget::Name(ident) = target {
            if let Some(&id) = self.typed.res.bindings.get(&ident.span) {
                self.typed.local_types[id.0 as usize] = t;
            }
        }
    }

    fn return_stmt(&mut self, span: Span, value: Option<&Expr>) {
        let Some(func) = &self.func else { return };
        let (name, ret, ret_span) = (func.name.clone(), func.ret.clone(), func.ret_span);
        match value {
            None if ret.is_error() || ret == Type::None => {}
            None => self.err(
                Diagnostic::error(span, "this `return` needs a value")
                    .with_primary_label(format!("`{name}` returns `{ret}`")),
            ),
            Some(e) if ret == Type::None => {
                let t = self.synth(e);
                if !t.is_error() && t != Type::None {
                    let mut d = Diagnostic::error(
                        e.span,
                        format!("`{name}` returns `None`, so this `return` can't have a value"),
                    )
                    .with_primary_label(format!("this is `{t}`"));
                    if let Some(rs) = ret_span {
                        d = d.with_label(rs, "the return type is declared here");
                    }
                    self.err(d.with_note(format!(
                        "write a bare `return`, or change the return type to `-> {t}`"
                    )));
                }
            }
            Some(e) => self.check(e, &ret, &Ctx::Return),
        }
    }

    fn if_stmt(&mut self, branches: &[CondBlock], else_body: Option<&Block>) {
        let mark = self.narrow.len();
        // Facts that hold at the start of each arm that may fall through.
        let mut falls: Vec<Facts> = Vec::new();
        // Facts known because every earlier condition was false.
        let mut prior_false: Facts = Vec::new();
        for b in branches {
            self.narrow.extend(prior_false.iter().cloned());
            self.condition(&b.cond);
            let (when_true, when_false) = self.facts(&b.cond);
            self.narrow.extend(when_true.iter().cloned());
            self.block(&b.body);
            self.narrow.truncate(mark);
            if flow::block_flow(&b.body, &self.unknown_stmts) != flow::Flow::Exits {
                let mut entry = prior_false.clone();
                entry.extend(when_true);
                falls.push(entry);
            }
            prior_false.extend(when_false);
        }
        let else_falls = match else_body {
            Some(body) => {
                self.narrow.extend(prior_false.iter().cloned());
                self.block(body);
                self.narrow.truncate(mark);
                flow::block_flow(body, &self.unknown_stmts) != flow::Flow::Exits
            }
            None => true,
        };
        if else_falls {
            falls.push(prior_false);
        }
        // After the `if`, a fact holds if it holds in every arm that can
        // fall through: `if x is None: return` leaves `x` narrowed.
        if let Some((first, rest)) = falls.split_first() {
            let common: Facts = first
                .iter()
                .filter(|f| rest.iter().all(|r| r.contains(f)))
                .cloned()
                .collect();
            self.narrow.extend(common);
        }
    }

    fn expr_stmt(&mut self, stmt: &Stmt, e: &Expr) {
        let inner = strip_parens(e);
        match &inner.kind {
            ExprKind::Error => {}
            ExprKind::Call { .. } => {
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

    /// The facts that hold when `cond` is true, and when it is false.
    fn facts(&self, cond: &Expr) -> (Facts, Facts) {
        match &cond.kind {
            ExprKind::Paren(inner) => self.facts(inner),
            ExprKind::Unary {
                op: UnaryOp::Not,
                operand,
                ..
            } => {
                let (t, f) = self.facts(operand);
                (f, t)
            }
            ExprKind::Binary { op, lhs, rhs, .. } => match op {
                BinOp::And => {
                    let (mut t, _) = self.facts(lhs);
                    t.extend(self.facts(rhs).0);
                    (t, Vec::new())
                }
                BinOp::Or => {
                    let (_, mut f) = self.facts(lhs);
                    f.extend(self.facts(rhs).1);
                    (Vec::new(), f)
                }
                BinOp::Is | BinOp::IsNot => {
                    let Some(fact) = self.none_test(lhs, rhs) else {
                        return (Vec::new(), Vec::new());
                    };
                    if *op == BinOp::IsNot {
                        (vec![fact], Vec::new())
                    } else {
                        (Vec::new(), vec![fact])
                    }
                }
                _ => (Vec::new(), Vec::new()),
            },
            _ => (Vec::new(), Vec::new()),
        }
    }

    /// For `x is None` where `x` is a path (a local, or stored fields from
    /// one) of type `T | None` here: `(x, T)`.
    ///
    /// A right side of unknown type (`x is Noen`) counts as `None`, so the
    /// mistake doesn't also cost the narrowing.
    fn none_test(&self, lhs: &Expr, rhs: &Expr) -> Option<(Path, Type)> {
        if !self.is_none_literal(rhs) {
            return None;
        }
        let lhs = strip_parens(lhs);
        let path = self.path_of(lhs)?;
        match self.typed.expr_types.get(&lhs.span)? {
            Type::Optional(t) => Some((path, (**t).clone())),
            _ => None,
        }
    }

    /// The narrowable path `e` reads, if it is one. Field accesses must have
    /// been checked already.
    fn path_of(&self, e: &Expr) -> Option<Path> {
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

    /// The narrowed type of the path `e` reads, recording the unwrap.
    fn narrowed(&mut self, e: &Expr) -> Option<Type> {
        let path = self.path_of(e)?;
        let t = self
            .narrow
            .iter()
            .rev()
            .find(|(p, _)| *p == path)
            .map(|(_, t)| t.clone())?;
        self.typed.unwraps.insert(e.span);
        Some(t)
    }

    // ----- expressions ----------------------------------------------------

    /// Check `e` against `expected`, recording a coercion where a subtype
    /// is used at a wider type.
    fn check(&mut self, e: &Expr, expected: &Type, ctx: &Ctx) {
        if let ExprKind::Cond {
            then,
            cond,
            otherwise,
        } = &e.kind
        {
            self.condition(cond);
            let (t, f) = self.facts(cond);
            let mark = self.narrow.len();
            self.narrow.extend(t);
            self.check(then, expected, ctx);
            self.narrow.truncate(mark);
            self.narrow.extend(f);
            self.check(otherwise, expected, ctx);
            self.narrow.truncate(mark);
            self.typed.expr_types.insert(e.span, expected.clone());
            return;
        }
        if let Some(t) = self.check_container(e, expected, ctx) {
            self.typed.expr_types.insert(e.span, t.clone());
            self.expect(e, &t, expected, ctx);
            return;
        }
        self.hint = Some(expected.clone());
        let found = self.synth(e);
        self.hint = None;
        self.expect(e, &found, expected, ctx);
    }

    /// Check a list literal, comprehension or tuple (maybe in parentheses)
    /// against the list or tuple type inside `expected`, so each element is
    /// checked against its expected type: `xs: list[int | None] = [1]` and
    /// an empty `[]` get their types from the context. Returns the
    /// container's type, or `None` if `e` isn't one or `expected` doesn't
    /// fit its shape (then the caller synthesizes and reports a mismatch).
    fn check_container(&mut self, e: &Expr, expected: &Type, ctx: &Ctx) -> Option<Type> {
        let target = expected.without_none();
        match (&e.kind, target) {
            (ExprKind::Paren(inner), _) => {
                let t = self.check_container(inner, expected, ctx)?;
                self.typed.expr_types.insert(inner.span, t.clone());
                Some(t)
            }
            (ExprKind::List(items), Type::Error) if items.is_empty() => Some(Type::Error),
            (ExprKind::List(items), t) if items.is_empty() && !matches!(t, Type::List(_)) => {
                self.err(Diagnostic::error(
                    e.span,
                    format!("expected `{expected}`, found an empty list"),
                ));
                Some(Type::Error)
            }
            (ExprKind::List(items), Type::List(elem)) => {
                for item in items {
                    self.check(item, elem, ctx);
                }
                Some(target.clone())
            }
            (ExprKind::Comprehension { elem, clauses }, Type::List(t)) => {
                let mark = self.clauses(clauses);
                self.check(elem, t, ctx);
                self.narrow.truncate(mark);
                Some(target.clone())
            }
            (ExprKind::Tuple(items), Type::Tuple(ts)) if items.len() == ts.len() => {
                for (item, t) in items.iter().zip(ts) {
                    self.check(item, t, ctx);
                }
                Some(target.clone())
            }
            _ => None,
        }
    }

    /// Synthesize `e` knowing the type it is expected to have, so a
    /// constructor inside it can infer its type arguments.
    fn synth_with(&mut self, e: &Expr, hint: Type) -> Type {
        self.hint = Some(hint);
        self.synth(e)
    }

    /// Synthesize `e`, but give an empty list literal the list type in
    /// `hint` (the other side of `+` or `==`, the other arm of a
    /// conditional expression) instead of asking for an annotation.
    fn synth_hinted(&mut self, e: &Expr, hint: &Type) -> Type {
        if is_empty_list(e) {
            if let t @ Type::List(_) = hint.without_none() {
                let t = t.clone();
                let mut x = e;
                loop {
                    self.typed.expr_types.insert(x.span, t.clone());
                    match &x.kind {
                        ExprKind::Paren(inner) => x = inner,
                        _ => break,
                    }
                }
                return t;
            }
        }
        self.synth_with(e, hint.clone())
    }

    /// Synthesize both sides of a binary operation; an empty list literal on
    /// one side takes its type from the other.
    fn synth_pair(&mut self, lhs: &Expr, rhs: &Expr) -> (Type, Type) {
        if is_empty_list(lhs) && !is_empty_list(rhs) {
            let rt = self.synth(rhs);
            let lt = self.synth_hinted(lhs, &rt);
            (lt, rt)
        } else {
            let lt = self.synth(lhs);
            let rt = self.synth_hinted(rhs, &lt);
            (lt, rt)
        }
    }

    /// Check a comprehension's clauses in order: each `for` binds its name
    /// to the element type of its list, and each `if` narrows what follows
    /// it. Returns the narrowing mark to truncate to after the element.
    fn clauses(&mut self, clauses: &[CompClause]) -> usize {
        let mark = self.narrow.len();
        for c in clauses {
            match c {
                CompClause::For { target, iter, .. } => {
                    let t = self.synth(iter);
                    let elem = match &t {
                        Type::List(elem) => (**elem).clone(),
                        Type::Error => Type::Error,
                        Type::Optional(inner) if matches!(**inner, Type::List(_)) => {
                            self.might_be_none(iter, &t);
                            Type::Error
                        }
                        _ => {
                            let mut d = Diagnostic::error(
                                iter.span,
                                format!("a comprehension's `for` goes through a list, but this is `{t}`"),
                            );
                            if t == Type::Int {
                                let n = self.short(iter, "n");
                                d = d.with_note(format!(
                                    "for the numbers from 0 up to {n}, write `range({n})`"
                                ));
                            }
                            self.err(d);
                            Type::Error
                        }
                    };
                    if let CompTarget::Name(ident) = target {
                        if let Some(&id) = self.typed.res.bindings.get(&ident.span) {
                            self.typed.local_types[id.0 as usize] = elem;
                        }
                    }
                }
                CompClause::If { cond, .. } => {
                    self.condition(cond);
                    let (when_true, _) = self.facts(cond);
                    self.narrow.extend(when_true);
                }
            }
        }
        mark
    }

    fn expect(&mut self, e: &Expr, found: &Type, expected: &Type, ctx: &Ctx) {
        if is_subtype(found, expected) {
            if found != expected && !found.is_error() && !expected.is_error() {
                self.typed.coercions.insert(e.span, expected.clone());
            }
            return;
        }
        if let Type::Optional(inner) = found {
            if self.damaged && is_subtype(inner, expected) {
                return;
            }
        }
        let mut d = Diagnostic::error(e.span, format!("expected `{expected}`, found `{found}`"));
        match ctx {
            Ctx::Field { record, field } => {
                d = d
                    .with_primary_label(format!(
                        "field `{}` of `{record}` is `{expected}`",
                        field.name
                    ))
                    .with_label(field.span, "field declared here");
            }
            Ctx::Arg { func, param } => {
                d = d.with_primary_label(format!(
                    "argument `{}` of `{func}` must be `{expected}`",
                    param.name
                ));
                if let Some(span) = param.span {
                    d = d.with_label(span, "parameter declared here");
                }
            }
            Ctx::Return => {
                let f = self.func.as_ref().expect("in a function");
                d = d.with_primary_label(format!("`{}` returns `{expected}`", f.name));
                if let Some(span) = f.ret_span {
                    d = d.with_label(span, "return type declared here");
                }
            }
            Ctx::Annotation(span) => {
                d = d
                    .with_primary_label(format!("this is `{found}`"))
                    .with_label(*span, "expected because of this annotation");
            }
            Ctx::Index => d = d.with_primary_label("a list index must be an `int`"),
            Ctx::ValueArg { callee, index } => {
                d = d.with_primary_label(format!(
                    "argument {index} of `{callee}` must be `{expected}`"
                ));
            }
            Ctx::LambdaBody { ret_span } => {
                d = d.with_primary_label(format!("the lambda must return `{expected}`"));
                if let Some(span) = ret_span {
                    d = d.with_label(*span, "return type declared here");
                }
            }
        }
        if let Type::Optional(inner) = found {
            if is_subtype(inner, expected) {
                if let Some(id) = self.unhandled_let(e) {
                    if self.none_reported.contains(&id) {
                        return;
                    }
                    d = self.unhandled_binding(d, id, found);
                } else {
                    d = d.with_note(format!(
                        "{} might be `None`; {}",
                        self.describe(e),
                        self.maybe_none_note(e)
                    ));
                }
            }
        }
        if let Some(conv) = conversion(found, expected) {
            d = d.with_note(format!(
                "Ouro doesn't convert between `int` and `float` automatically; write `{conv}({})`",
                self.short(e, "...")
            ));
        }
        if let Some(note) = self.nominal_note(e, found, expected) {
            d = d.with_note(note);
        }
        self.err(d);
    }

    /// Why a record isn't accepted for another type, and how to convert
    /// when there is a way.
    fn nominal_note(&self, e: &Expr, found: &Type, expected: &Type) -> Option<String> {
        let expected = expected.without_none();
        let wrapper = |t: &Type| match t {
            Type::Named(id, ..) => self
                .typed
                .wrapped_base(*id)
                .map(|b| (t.message_name().unwrap_or_default(), b)),
            _ => None,
        };
        let record = |t: &Type| match t {
            Type::Named(id, ..) if self.typed.record(*id).is_some() => t.message_name(),
            _ => None,
        };
        let s = self.short(e, "...");
        if let (Some(a), Some(b)) = (record(found), record(expected)) {
            return Some(format!(
                "`{a}` and `{b}` are different records, even if their fields are the same"
            ));
        }
        match (wrapper(found), wrapper(expected)) {
            (Some((a, base_a)), Some((b, base_b))) => {
                Some(if base_a == base_b {
                    format!("`{a}` and `{b}` are distinct types, even though both are based on `{base_a}`")
                } else {
                    format!("`{a}` and `{b}` are distinct types")
                })
            }
            (Some((a, base)), None) if is_subtype(base, expected) => Some(format!(
                "`{a}` is a distinct type based on `{base}`; unwrap it with `{s}.value`"
            )),
            (None, Some((b, base))) if is_subtype(found, base) => Some(format!(
                "`{b}` is a distinct type based on `{base}`; wrap the value with `{b}({s})`"
            )),
            _ => None,
        }
    }

    fn condition(&mut self, cond: &Expr) {
        let t = self.synth(cond);
        if t.is_error() || t == Type::Bool {
            return;
        }
        let x = self.short(cond, "x");
        let suggestion = match &t {
            Type::Int => format!("; compare explicitly, as in `{x} != 0`"),
            Type::Str => format!("; compare explicitly, as in `{x} != \"\"`"),
            Type::Optional(_) => format!("; test for a value with `{x} is not None`"),
            Type::List(_) => format!("; test for elements with `len({x}) > 0`"),
            _ => String::new(),
        };
        self.err(
            Diagnostic::error(
                cond.span,
                format!("a condition must be `bool`, found `{t}`"),
            )
            .with_note(format!("{NO_TRUTHINESS}{suggestion}")),
        );
    }

    /// Synthesize the type of `e` and record it.
    fn synth(&mut self, e: &Expr) -> Type {
        self.cur_hint = self.hint.take();
        let t = self.synth_inner(e);
        self.typed.expr_types.insert(e.span, t.clone());
        t
    }

    fn synth_inner(&mut self, e: &Expr) -> Type {
        match &e.kind {
            ExprKind::Int(_) => Type::Int,
            ExprKind::Float(_) => Type::Float,
            ExprKind::Str(_) => Type::Str,
            ExprKind::Bool(_) => Type::Bool,
            ExprKind::None => Type::None,
            ExprKind::Error => Type::Error,
            ExprKind::FStr(parts) => {
                for p in parts {
                    if let FStrPart::Expr(x, spec) = p {
                        let t = self.synth(x);
                        if !t.is_printable() {
                            let d = Diagnostic::error(
                                x.span,
                                format!("{} value can't be formatted in an f-string", article(&t)),
                            ).with_note("f-strings can format `int`, `float`, `bool`, `str`, and optionals of those");
                            let d = self.with_value_note(d, x, &t);
                            self.err(d);
                        } else if let Some(spec) = spec {
                            self.format_spec(x, &t, spec);
                        }
                    }
                }
                Type::Str
            }
            ExprKind::Name(name) => self.name(e, name),
            ExprKind::Lambda(l) => self.lambda(e, l),
            ExprKind::Paren(inner) => self.synth(inner),
            ExprKind::Call { func, args } => self.call(e, func, args),
            ExprKind::Field { base, name } => {
                if self.typed.res.uses.contains_key(&e.span) {
                    self.name(e, &name.name)
                } else {
                    self.field(e, base, name)
                }
            }
            ExprKind::Index { base, index } => self.index(e, base, index),
            ExprKind::List(items) => self.list(e, items),
            ExprKind::Tuple(items) => {
                let tys: Vec<Type> = items.iter().map(|i| self.synth(i)).collect();
                if tys.iter().any(Type::is_error) {
                    Type::Error
                } else {
                    Type::Tuple(tys)
                }
            }
            ExprKind::Comprehension { elem, clauses } => {
                let mark = self.clauses(clauses);
                let t = self.synth(elem);
                self.narrow.truncate(mark);
                if t.is_error() {
                    Type::Error
                } else {
                    Type::List(Box::new(t))
                }
            }
            ExprKind::Unary {
                op,
                op_span,
                operand,
            } => self.unary(*op, *op_span, operand),
            ExprKind::Binary {
                op,
                op_span,
                lhs,
                rhs,
            } => self.binary(*op, *op_span, lhs, rhs),
            ExprKind::Cond {
                then,
                cond,
                otherwise,
            } => {
                self.condition(cond);
                let (t, f) = self.facts(cond);
                let mark = self.narrow.len();
                // An empty `[]` arm takes its type from the other arm.
                let then_first = !is_empty_list(then) || is_empty_list(otherwise);
                let arm = |c: &mut Self, which: bool, hint: &Type| {
                    c.narrow.truncate(mark);
                    c.narrow.extend(if which { t.clone() } else { f.clone() });
                    let ty = c.synth_hinted(if which { then } else { otherwise }, hint);
                    c.narrow.truncate(mark);
                    ty
                };
                let (a, b) = if then_first {
                    let a = arm(self, true, &Type::Error);
                    let b = arm(self, false, &a);
                    (a, b)
                } else {
                    let b = arm(self, false, &Type::Error);
                    let a = arm(self, true, &b);
                    (a, b)
                };
                match join(&a, &b) {
                    Some(j) => {
                        for (arm, t) in [(then, &a), (otherwise, &b)] {
                            if *t != j && !j.is_error() {
                                self.typed.coercions.insert(arm.span, j.clone());
                            }
                        }
                        j
                    }
                    None => {
                        self.err(
                            Diagnostic::error(
                                otherwise.span,
                                format!("the two branches of this conditional expression have different types, `{a}` and `{b}`"),
                            )
                            .with_primary_label(format!("this is `{b}`"))
                            .with_label(then.span, format!("this is `{a}`")),
                        );
                        Type::Error
                    }
                }
            }
        }
    }

    /// JC-002: which parts of a format spec apply to the value's type.
    fn format_spec(&mut self, x: &Expr, t: &Type, spec: &FormatSpec) {
        let text = self.snippet(spec.span).to_string();
        let shown = self.short(x, "x");
        if let Some(n) = spec.precision {
            if matches!(t, Type::Int | Type::Str) {
                let at = text.find('.').map_or(spec.span, |i| {
                    Span::new(spec.span.file, spec.span.start + i, spec.span.end)
                });
                let mut d = Diagnostic::error(
                    at,
                    format!("format spec `.{n}f` needs a `float`, but this is `{t}`"),
                );
                if *t == Type::Int {
                    d = d.with_note(format!("convert first, as in `{{float({shown}):.{n}f}}`"));
                }
                self.err(d);
                return;
            }
        }
        match t {
            Type::Int | Type::Error => {}
            Type::Float | Type::Str => {
                let part = if spec.zero {
                    "0"
                } else if spec.grouping {
                    ","
                } else {
                    return;
                };
                // Point at the offending character, not the whole spec.
                let at = if part == "," {
                    text.rfind(',')
                } else {
                    text.find('0')
                }
                .map_or(spec.span, |i| {
                    Span::new(spec.span.file, spec.span.start + i, spec.span.start + i + 1)
                });
                let note = if part == "0" {
                    "zero-padding only works on an `int`; to pad other values, use a width like `{x:>8}`"
                } else {
                    "thousands separators only work on an `int`"
                };
                self.err(
                    Diagnostic::error(
                        at,
                        format!("format spec `{part}` needs an `int`, but this is `{t}`"),
                    )
                    .with_note(note),
                );
            }
            _ => {
                let note = match t {
                    Type::Bool => format!("use `str({shown})` to format `True`/`False`"),
                    Type::Optional(_) | Type::None => format!(
                        "check for `None` first, or format the text: `{{str({shown}):{text}}}`"
                    ),
                    _ => String::new(),
                };
                let mut d =
                    Diagnostic::error(spec.span, format!("format specs don't apply to `{t}`"));
                if !note.is_empty() {
                    d = d.with_note(note);
                }
                self.err(d);
            }
        }
    }

    fn name(&mut self, e: &Expr, name: &str) -> Type {
        let span = e.span;
        match self.typed.res.uses.get(&span).copied() {
            None => Type::Error,
            Some(Res::Local(id)) => {
                if let Some(t) = self.narrowed(e) {
                    return t;
                }
                self.typed.local_types[id.0 as usize].clone()
            }
            Some(Res::Type(id)) => {
                let info = &self.typed.types[id.0 as usize];
                let d = match &info.kind {
                    // `X` is a value of its contract's type.
                    TypeKind::Impl(i) => {
                        return match i.contract {
                            Some(c) => Type::Named(
                                c,
                                self.typed.types[c.0 as usize].name.as_str().into(),
                                i.args.clone(),
                            ),
                            None => Type::Error,
                        };
                    }
                    // `Self` in a default hook is the current implementation.
                    TypeKind::Contract(_) if name == "Self" => {
                        let params = info
                            .params
                            .iter()
                            .map(|p| Type::Param(p.id, p.name.as_str().into()))
                            .collect();
                        return Type::Named(id, info.name.as_str().into(), params);
                    }
                    TypeKind::Contract(_) => {
                        Diagnostic::error(span, format!("`{name}` is a contract, not a value"))
                            .with_note("a contract's hooks are called on an implementation (`module` or `posting`) or on a value of the contract's type")
                    }
                    TypeKind::Record(r) => {
                        let how = if r.base.is_some() {
                            format!("wrap a value with `{name}(...)`")
                        } else {
                            format!("construct a value with `{name}(field=...)`")
                        };
                        Diagnostic::error(span, format!("`{name}` is a record type, not a value"))
                            .with_note(how)
                    }
                    TypeKind::Enum(_) => {
                        Diagnostic::error(span, format!("`{name}` is an enum, not a value"))
                            .with_note(format!("use one of its cases, as in `{name}.CaseName`"))
                    }
                    TypeKind::Alias { .. } => {
                        Diagnostic::error(span, format!("`{name}` is a type alias, not a value"))
                    }
                };
                self.err(d);
                Type::Error
            }
            Some(Res::Func(f)) => self.func_value(span, f, name),
            Some(Res::Value(f)) => self.value_type(f),
            Some(Res::Ctor(id, i)) => {
                let info = self.typed.enum_info(id).expect("an enum");
                let v = &info.variants[i];
                let fields: Vec<String> =
                    v.fields.iter().map(|f| format!("{}=...", f.name)).collect();
                self.err(
                    Diagnostic::error(
                        span,
                        format!("`{name}` has a payload, so it must be called"),
                    )
                    .with_note(format!("write `{name}({})`", fields.join(", "))),
                );
                Type::Error
            }
            Some(Res::Builtin(b @ (Builtin::Bool | Builtin::Date))) => {
                self.err(Diagnostic::error(
                    span,
                    format!("`{}` is a type, not a value", b.name()),
                ));
                Type::Error
            }
            Some(Res::Builtin(b)) => {
                self.err(
                    Diagnostic::error(
                        span,
                        format!("`{name}` is a {}, which can't be used as a value", b.kind()),
                    )
                    .with_note(format!("wrap it in a lambda: `fn(x) => {name}(x)`")),
                );
                Type::Error
            }
        }
    }

    fn unary(&mut self, op: UnaryOp, op_span: Span, operand: &Expr) -> Type {
        let t = self.synth(operand);
        match (op, &t) {
            (_, Type::Error) => Type::Error,
            (UnaryOp::Neg, Type::Int | Type::Float) => t,
            (UnaryOp::Not, Type::Bool) => Type::Bool,
            (UnaryOp::Neg, Type::Optional(_)) => {
                self.might_be_none(operand, &t);
                Type::Error
            }
            (UnaryOp::Neg, _) => {
                self.err(
                    Diagnostic::error(op_span, format!("can't negate {}", article(&t)))
                        .with_label(operand.span, format!("this is `{t}`")),
                );
                Type::Error
            }
            (UnaryOp::Not, _) => {
                self.err(
                    Diagnostic::error(operand.span, format!("`not` needs a `bool`, found `{t}`"))
                        .with_note(NO_TRUTHINESS),
                );
                Type::Bool
            }
        }
    }

    /// The `x = <T | None>` binding `e` names, if it is one.
    fn unhandled_let(&self, e: &Expr) -> Option<LocalId> {
        let e = strip_parens(e);
        if !matches!(e.kind, ExprKind::Name(_)) {
            return None;
        }
        match self.typed.res.uses.get(&e.span)? {
            Res::Local(id)
                if self.typed.res.local(*id).kind == LocalKind::Let
                    && self.typed.local_types[id.0 as usize].is_optional()
                    && self.is_unannotated(self.typed.res.local(*id).span) =>
            {
                Some(*id)
            }
            _ => None,
        }
    }

    /// Whether the binding at `span` is a plain `x = e`: an annotated
    /// `x: T | None = e` chose its optional type on purpose.
    fn is_unannotated(&self, span: Span) -> bool {
        (self.srcs)(span.file)[span.end..]
            .trim_start_matches([' ', '\t'])
            .starts_with('=')
    }

    /// Marks the binding reported and treats it as handled from here on (the
    /// program doesn't compile anyway), so one forgotten `except:` is one error.
    fn unhandled_binding(&mut self, d: Diagnostic, id: LocalId, t: &Type) -> Diagnostic {
        self.none_reported.insert(id);
        let local = self.typed.res.local(id);
        let (span, name) = (local.span, local.name.clone());
        if let Type::Optional(inner) = t {
            self.typed.local_types[id.0 as usize] = (**inner).clone();
        }
        d.with_label(span, format!("`{name}` is `{t}` because of this binding"))
            .with_note("handle `None` with `except:` or an `is None` check")
    }

    fn might_be_none(&mut self, e: &Expr, t: &Type) {
        if self.damaged {
            return;
        }
        let what = self.describe(e);
        if let Some(id) = self.unhandled_let(e) {
            if self.none_reported.contains(&id) {
                return;
            }
            let d = Diagnostic::error(e.span, format!("{what} might be `None`"))
                .with_primary_label(format!("this is `{t}`"));
            let d = self.unhandled_binding(d, id, t);
            self.err(d);
            return;
        }
        self.err(
            Diagnostic::error(e.span, format!("{what} might be `None`"))
                .with_primary_label(format!("this is `{t}`"))
                .with_note(self.maybe_none_note(e)),
        );
    }

    fn binary(&mut self, op: BinOp, op_span: Span, lhs: &Expr, rhs: &Expr) -> Type {
        match op {
            BinOp::And | BinOp::Or => {
                self.bool_operand(op, lhs);
                let (t, f) = self.facts(lhs);
                let mark = self.narrow.len();
                // `x is not None and x > 3`: the right side sees the left's facts.
                self.narrow.extend(if op == BinOp::And { t } else { f });
                self.bool_operand(op, rhs);
                self.narrow.truncate(mark);
                Type::Bool
            }
            BinOp::Is | BinOp::IsNot => {
                let lt = self.synth(lhs);
                let rt = self.synth(rhs);
                if !self.is_none_literal(rhs) {
                    self.err(
                        Diagnostic::error(
                            op_span,
                            format!("`{}` can only test for `None`", op.as_str()),
                        )
                        .with_note(format!(
                            "write `{} None`, or compare values with `{}`",
                            op.as_str(),
                            if op == BinOp::Is { "==" } else { "!=" }
                        )),
                    );
                    return Type::Bool;
                }
                if !lt.is_error() && !rt.is_error() && !lt.is_optional() {
                    let what = self.describe(lhs);
                    let msg = if lt == Type::None {
                        format!("{what} is always `None`")
                    } else {
                        format!("{what} is `{lt}`, so it can never be None")
                    };
                    let mut d = Diagnostic::error(lhs.span, msg);
                    let narrowed = self.typed.unwraps.contains(&strip_parens(lhs).span);
                    if narrowed {
                        d = d.with_note(format!(
                            "{what} is declared as `{}`, but an earlier check means it can't be `None` here",
                            optional(lt.clone())
                        ));
                    } else {
                        d = d.with_note("only a value of type `T | None` can be `None`");
                    }
                    self.err(d);
                }
                Type::Bool
            }
            BinOp::In | BinOp::NotIn => {
                let lt = self.synth(lhs);
                let rt = self.synth(rhs);
                let elem = match &rt {
                    Type::Error => return Type::Bool,
                    Type::List(elem) => (**elem).clone(),
                    Type::Optional(inner) if matches!(**inner, Type::List(_)) => {
                        self.might_be_none(rhs, &rt);
                        return Type::Bool;
                    }
                    _ => {
                        let mut d = Diagnostic::error(
                            rhs.span,
                            format!("`{}` needs a list on the right, found `{rt}`", op.as_str()),
                        )
                        .with_primary_label(format!("this is `{rt}`"));
                        if rt == Type::Str {
                            d = d.with_note("substring tests aren't supported");
                        }
                        self.err(d);
                        return Type::Bool;
                    }
                };
                if lt.is_error() || elem.is_error() {
                    return Type::Bool;
                }
                if join(&lt, &elem).as_ref() != Some(&elem) {
                    self.err(
                        Diagnostic::error(
                            op_span,
                            format!("can't test `{lt}` against `{rt}` using `{}`", op.as_str()),
                        )
                        .with_label(lhs.span, format!("this is `{lt}`"))
                        .with_label(rhs.span, format!("this is `{rt}`"))
                        .with_note(format!("the list holds `{elem}` values")),
                    );
                    return Type::Bool;
                }
                if elem.without_none() == &Type::Float || !self.typed.is_eq(&elem) {
                    let mut d = Diagnostic::error(
                        op_span,
                        format!(
                            "`{}` needs an `Eq` element type, but `{rt}` isn't `Eq`",
                            op.as_str()
                        ),
                    );
                    if elem.without_none() == &Type::Float {
                        d = d.with_note("`float` values can't be compared for equality, because `nan == nan` is false");
                    } else if contains_float(&elem) {
                        d = d.with_note("`float` values can't be compared for equality, because `nan == nan` is false, so lists and tuples holding them can't be either");
                    } else if contains_fn(&elem) {
                        d = d.with_note(FN_EQ_NOTE);
                    } else if matches!(elem.without_none(), Type::Named(id, ..) if self.typed.contract(*id).is_some())
                    {
                        d = d.with_note(
                            "contract values are never `Eq`; compare their `id`s instead",
                        );
                    } else if elem.has_params() {
                        d = d.with_note("a generic type can only be compared when it is declared `Eq`; write the bound on the parameter, as in `def f[T: Eq](...)`");
                    } else if let Type::Named(id, name, ..) = elem.without_none() {
                        if self.typed.record(*id).is_some() {
                            d = d.with_note(format!(
                                "`{name}` doesn't implement `Eq`; declare it as `record {name} implements Eq:` to compare its values field by field"
                            ));
                        } else if self.typed.enum_info(*id).is_some() {
                            d = d.with_note(format!(
                                "`{name}` doesn't implement `Eq`; declare it as `enum {name} implements Eq:` to compare its values, or use `match` to inspect one"
                            ));
                        }
                    }
                    self.err(d);
                    return Type::Bool;
                }
                if lt != elem {
                    self.typed.coercions.insert(lhs.span, elem);
                }
                Type::Bool
            }
            BinOp::Eq | BinOp::NotEq => {
                let (lt, rt) = self.synth_pair(lhs, rhs);
                let Some(j) = join(&lt, &rt) else {
                    self.err(
                        Diagnostic::error(
                            op_span,
                            format!("can't compare `{lt}` with `{rt}` using `{}`", op.as_str()),
                        )
                        .with_label(lhs.span, format!("this is `{lt}`"))
                        .with_label(rhs.span, format!("this is `{rt}`")),
                    );
                    return Type::Bool;
                };
                if j.without_none() == &Type::Float {
                    self.err(
                        Diagnostic::error(op_span, format!("`{}` doesn't work on `float`", op.as_str()))
                            .with_note("`float` values can't be compared for equality, because `nan == nan` is false")
                            .with_note("compare with `<` or `>`, or check that the difference is within a tolerance, as in `a - b < 0.001 and b - a < 0.001`"),
                    );
                    return Type::Bool;
                }
                if !self.typed.is_eq(&j) {
                    let mut d = Diagnostic::error(
                        op_span,
                        format!("`{}` doesn't work on `{j}`", op.as_str()),
                    );
                    if contains_float(&j) {
                        d = d.with_note("`float` values can't be compared for equality, because `nan == nan` is false, so lists and tuples holding them can't be either");
                    } else if contains_fn(&j) {
                        d = d.with_note(FN_EQ_NOTE);
                    } else if matches!(j.without_none(), Type::Named(id, ..) if self.typed.contract(*id).is_some())
                    {
                        d = d.with_note(
                            "contract values are never `Eq`; compare their `id`s instead",
                        );
                    } else if j.has_params() {
                        d = d.with_note("a generic type can only be compared when it is declared `Eq`; write the bound on the parameter, as in `def f[T: Eq](...)`");
                    } else if let Type::Named(id, name, ..) = j.without_none() {
                        if self.declared_eq(*id) {
                            d = d.with_note(format!(
                                "`{name}` is `Eq` only when its type arguments are, and one of the arguments of `{j}` isn't"
                            ));
                        } else if self.typed.record(*id).is_some() {
                            d = d.with_note(format!(
                                "`{name}` doesn't implement `Eq`; declare it as `record {name} implements Eq:` to compare its values field by field"
                            ));
                        } else if self.typed.enum_info(*id).is_some() {
                            d = d.with_note(format!(
                                "`{name}` doesn't implement `Eq`; declare it as `enum {name} implements Eq:` to compare its values, or use `match` to inspect one"
                            ));
                        }
                    }
                    self.err(d);
                    return Type::Bool;
                }
                for (side, t) in [(lhs, &lt), (rhs, &rt)] {
                    if *t != j && !j.is_error() {
                        self.typed.coercions.insert(side.span, j.clone());
                    }
                }
                Type::Bool
            }
            BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq => {
                let lt = self.synth(lhs);
                let rt = self.synth(rhs);
                // A record wrapping an unknown type is unknown too.
                if self.typed.erase(&lt).is_error() || self.typed.erase(&rt).is_error() {
                    return Type::Bool;
                }
                for (side, t) in [(lhs, &lt), (rhs, &rt)] {
                    if t.is_optional() {
                        self.might_be_none(side, t);
                        return Type::Bool;
                    }
                }
                match (&lt, &rt) {
                    (Type::Int, Type::Int)
                    | (Type::Float, Type::Float)
                    | (Type::Str, Type::Str)
                    | (Type::Date, Type::Date) => {}
                    // A record that wraps a value orders like the value.
                    (Type::Named(a, ..), Type::Named(b, ..))
                        if a == b
                            && matches!(
                                self.typed.erase(&lt),
                                Type::Int | Type::Float | Type::Str
                            ) => {}
                    (Type::Int, Type::Float) | (Type::Float, Type::Int) => {
                        self.mixed(op, lhs, &lt, rhs);
                    }
                    _ if lt == rt => self.err(Diagnostic::error(
                        op_span,
                        format!("`{}` doesn't work on `{lt}`", op.as_str()),
                    )),
                    _ => self.err(
                        Diagnostic::error(
                            op_span,
                            format!("can't compare `{lt}` with `{rt}` using `{}`", op.as_str()),
                        )
                        .with_label(lhs.span, format!("this is `{lt}`"))
                        .with_label(rhs.span, format!("this is `{rt}`")),
                    ),
                }
                Type::Bool
            }
            _ => self.arith(op, op_span, lhs, rhs),
        }
    }

    /// `None`, or an expression of unknown type (already reported) standing
    /// where `None` probably was. Call after `rhs` has been synthesized.
    fn is_none_literal(&self, rhs: &Expr) -> bool {
        let r = strip_parens(rhs);
        matches!(r.kind, ExprKind::None)
            || self
                .typed
                .expr_types
                .get(&rhs.span)
                .is_some_and(Type::is_error)
    }

    fn bool_operand(&mut self, op: BinOp, e: &Expr) {
        let t = self.synth(e);
        if !t.is_error() && t != Type::Bool {
            self.err(
                Diagnostic::error(
                    e.span,
                    format!("`{}` needs `bool` operands, found `{t}`", op.as_str()),
                )
                .with_note(NO_TRUTHINESS),
            );
        }
    }

    /// "can't mix `int` and `float`", pointing at the `int` side.
    fn mixed(&mut self, op: BinOp, lhs: &Expr, lt: &Type, rhs: &Expr) {
        let (int_side, float_side) = if *lt == Type::Int {
            (lhs, rhs)
        } else {
            (rhs, lhs)
        };
        let i = self.short(int_side, "...");
        let f = self.short(float_side, "...");
        self.err(
            Diagnostic::error(int_side.span, format!("can't mix `int` and `float` in `{}`", op.as_str()))
                .with_primary_label("this is `int`")
                .with_label(float_side.span, "this is `float`")
                .with_note(format!(
                    "Ouro doesn't convert between them automatically; write `float({i})`, or `int({f})` to truncate"
                )),
        );
    }

    fn arith(&mut self, op: BinOp, op_span: Span, lhs: &Expr, rhs: &Expr) -> Type {
        let (lt, rt) = if op == BinOp::Add {
            self.synth_pair(lhs, rhs)
        } else {
            (self.synth(lhs), self.synth(rhs))
        };
        if lt.is_error() || rt.is_error() {
            return Type::Error;
        }
        for (side, t) in [(lhs, &lt), (rhs, &rt)] {
            if t.is_optional() {
                self.might_be_none(side, t);
                return Type::Error;
            }
        }
        let sym = op.as_str();
        match (&lt, &rt) {
            (Type::Int, Type::Int) => {
                if op == BinOp::Div {
                    self.err(
                        Diagnostic::error(op_span, "`/` is float division and doesn't work on `int`")
                            .with_note("use `//` for integer (floor) division, or convert both sides with `float(...)` first"),
                    );
                    return Type::Error;
                }
                Type::Int
            }
            (Type::Float, Type::Float) => match op {
                BinOp::FloorDiv => {
                    self.err(
                        Diagnostic::error(
                            op_span,
                            "`//` is integer division and doesn't work on `float`",
                        )
                        .with_note("use `/` for float division"),
                    );
                    Type::Error
                }
                BinOp::Mod => {
                    self.err(Diagnostic::error(
                        op_span,
                        "`%` works only on `int`, not `float`",
                    ));
                    Type::Error
                }
                _ => Type::Float,
            },
            (Type::Str, Type::Str) if op == BinOp::Add => Type::Str,
            // JC-018: repetition.
            (Type::Str, Type::Int) | (Type::Int, Type::Str) if op == BinOp::Mul => Type::Str,
            (Type::List(_), Type::List(_)) if op == BinOp::Add => match join(&lt, &rt) {
                Some(j) => {
                    for (side, t) in [(lhs, &lt), (rhs, &rt)] {
                        if *t != j {
                            self.typed.coercions.insert(side.span, j.clone());
                        }
                    }
                    j
                }
                None => {
                    self.err(
                        Diagnostic::error(op_span, format!("can't use `+` on `{lt}` and `{rt}`"))
                            .with_label(lhs.span, format!("this is `{lt}`"))
                            .with_label(rhs.span, format!("this is `{rt}`"))
                            .with_note("`+` joins two lists whose elements have the same type"),
                    );
                    Type::Error
                }
            },
            (Type::Int, Type::Float) | (Type::Float, Type::Int) => {
                self.mixed(op, lhs, &lt, rhs);
                Type::Error
            }
            (Type::Str, Type::Int | Type::Float | Type::Bool)
            | (Type::Int | Type::Float | Type::Bool, Type::Str)
                if op == BinOp::Add =>
            {
                let other = if lt == Type::Str { rhs } else { lhs };
                let o = self.short(other, "...");
                self.err(
                    Diagnostic::error(op_span, format!("can't use `+` on `{lt}` and `{rt}`"))
                        .with_label(lhs.span, format!("this is `{lt}`"))
                        .with_label(rhs.span, format!("this is `{rt}`"))
                        .with_note(format!("convert with `str({o})`, or use an f-string")),
                );
                Type::Error
            }
            _ if lt == rt && !(op == BinOp::Mul && lt == Type::Str) => {
                self.err(Diagnostic::error(
                    op_span,
                    format!("`{sym}` doesn't work on `{lt}`"),
                ));
                Type::Error
            }
            _ => {
                let mut d =
                    Diagnostic::error(op_span, format!("can't use `{sym}` on `{lt}` and `{rt}`"))
                        .with_label(lhs.span, format!("this is `{lt}`"))
                        .with_label(rhs.span, format!("this is `{rt}`"));
                if op == BinOp::Mul
                    && matches!(
                        (&lt, &rt),
                        (Type::Str, Type::Float | Type::Str) | (Type::Float, Type::Str)
                    )
                {
                    d = d.with_note(REPEAT_NOTE);
                }
                self.err(d);
                Type::Error
            }
        }
    }

    // ----- lists and tuples -------------------------------------------------

    fn index(&mut self, e: &Expr, base: &Expr, index: &Expr) -> Type {
        let b = self.synth(base);
        match &b {
            Type::List(t) => {
                self.check(index, &Type::Int, &Ctx::Index);
                optional((**t).clone())
            }
            Type::Error => {
                self.synth(index);
                Type::Error
            }
            Type::Tuple(ts) => {
                self.synth(index);
                let names: Vec<String> = (0..ts.len()).map(|i| format!("x{i}")).collect();
                let t = self.short(base, "t");
                self.err(
                    Diagnostic::error(e.span, "a tuple's elements can't be read by index")
                        .with_primary_label(format!("this is `{b}`"))
                        .with_note(format!(
                            "take the tuple apart with `match`: `match {t}:` then `case ({}):`",
                            names.join(", ")
                        )),
                );
                Type::Error
            }
            Type::Optional(inner) if matches!(**inner, Type::List(_)) => {
                self.synth(index);
                self.might_be_none(base, &b);
                Type::Error
            }
            Type::Str => {
                self.synth(index);
                self.err(Diagnostic::error(
                    e.span,
                    "indexing a `str` isn't supported yet",
                ));
                Type::Error
            }
            _ => {
                self.synth(index);
                self.err(
                    Diagnostic::error(e.span, format!("{} value can't be indexed", article(&b)))
                        .with_note("only lists can be indexed, as in `xs[0]`"),
                );
                Type::Error
            }
        }
    }

    /// A list literal: its elements must join into one type. An empty `[]`
    /// element takes the type of the others.
    fn list(&mut self, e: &Expr, items: &[Expr]) -> Type {
        // What the context expects of the elements, if it says.
        let elem_hint = match &self.cur_hint {
            Some(Type::List(h)) if !h.is_error() => Some((**h).clone()),
            _ => None,
        };
        let Some(first) = items.iter().position(|i| !is_empty_list(i)) else {
            if items.is_empty() {
                // Where an unknown type is expected (a call whose
                // definition failed to parse) there's nothing to ask for.
                if matches!(self.cur_hint, Some(Type::Error)) {
                    return Type::Error;
                }
                self.err(
                    Diagnostic::error(e.span, "this empty list needs a type")
                        .with_note("an empty list's element type must come from where it is used; add an annotation, as in `xs: list[int] = []`"),
                );
            } else {
                // `[[], []]`: report the first inner one.
                self.list(&items[0], &[]);
            }
            return Type::Error;
        };
        let mut acc = match &elem_hint {
            Some(h) => self.synth_with(&items[first], h.clone()),
            None => self.synth(&items[first]),
        };
        let mut tys = vec![Type::Error; items.len()];
        tys[first] = acc.clone();
        for (i, item) in items.iter().enumerate() {
            if i == first || is_empty_list(item) {
                continue;
            }
            let t = match &elem_hint {
                Some(h) => self.synth_with(item, h.clone()),
                None => self.synth(item),
            };
            match join(&acc, &t) {
                Some(j) => acc = j,
                None => {
                    self.err(
                        Diagnostic::error(
                            item.span,
                            format!("a list's elements must have one type, but this list mixes `{acc}` and `{t}`"),
                        )
                        .with_primary_label(format!("this is `{t}`"))
                        .with_label(items[first].span, format!("this is `{acc}`"))
                        .with_note("to group values of different types, use a tuple, as in `(1, \"a\")`"),
                    );
                    return Type::Error;
                }
            }
            tys[i] = t;
        }
        if acc.is_error() {
            return Type::Error;
        }
        for (item, t) in items.iter().zip(&tys) {
            if is_empty_list(item) {
                self.synth_hinted(item, &acc);
            } else if *t != acc {
                self.typed.coercions.insert(item.span, acc.clone());
            }
        }
        Type::List(Box::new(acc))
    }

    /// "doesn't take keyword arguments", with a pointer for Python's
    /// `max(xs, key=f)` habit.
    fn builtin_kwarg_error(name: &str, kw: &Ident) -> Diagnostic {
        let d = Diagnostic::error(
            kw.span,
            format!("`{name}(...)` doesn't take keyword arguments"),
        );
        if matches!(name, "max" | "min") && kw.name == "key" {
            d.with_note(format!(
                "to pick by a field, sort by it with `xs.sorted(key=fn(p) => p.age)`, or compute the field in a comprehension, e.g. `{name}([p.age for p in people])`"
            ))
        } else {
            d
        }
    }

    /// The single positional argument of a built-in that takes one, or
    /// `None` after reporting the problem (all arguments are synthesized).
    fn one_arg<'e>(&mut self, call: &Expr, name: &str, args: &'e [Arg]) -> Option<&'e Expr> {
        if let Some(kw) = args.iter().find_map(|a| a.name.as_ref()) {
            self.synth_args(args);
            self.err(Self::builtin_kwarg_error(name, kw));
            return None;
        }
        match args {
            [arg] => Some(&arg.value),
            _ => {
                self.synth_args(args);
                let mut d = Diagnostic::error(
                    call.span,
                    format!("`{name}(...)` takes exactly one argument"),
                );
                if matches!(name, "max" | "min") && args.len() > 1 {
                    let items: Vec<String> =
                        args.iter().map(|a| self.short(&a.value, "...")).collect();
                    d = d.with_note(format!(
                        "`{name}` takes one list: write `{name}([{}])`",
                        items.join(", ")
                    ));
                }
                self.err(d);
                None
            }
        }
    }

    /// `min(a, b)` and `max(a, b)`: two values of the same orderable type.
    fn min_max_pair(&mut self, b: Builtin, args: &[Arg]) -> Type {
        let name = b.name();
        if let Some(kw) = args.iter().find_map(|a| a.name.as_ref()) {
            self.synth_args(args);
            self.err(Self::builtin_kwarg_error(name, kw));
            return Type::Error;
        }
        let (a, c) = (&args[0].value, &args[1].value);
        let (at, ct) = (self.synth(a), self.synth(c));
        if at.is_error() || ct.is_error() {
            return Type::Error;
        }
        for (side, t) in [(a, &at), (c, &ct)] {
            if t.is_optional() {
                self.might_be_none(side, t);
                return Type::Error;
            }
        }
        for (side, t) in [(a, &at), (c, &ct)] {
            if !matches!(t, Type::Int | Type::Float | Type::Str) {
                self.err(
                    Diagnostic::error(
                        side.span,
                        format!("`{name}` works on `int`, `float` and `str`, not `{t}`"),
                    )
                    .with_primary_label(format!("this is `{t}`")),
                );
                return Type::Error;
            }
        }
        if at == ct {
            return at;
        }
        if matches!(
            (&at, &ct),
            (Type::Int, Type::Float) | (Type::Float, Type::Int)
        ) {
            let (i, f) = if at == Type::Int { (a, c) } else { (c, a) };
            let (is, fs) = (self.short(i, "..."), self.short(f, "..."));
            self.err(
                Diagnostic::error(i.span, format!("can't mix `int` and `float` in `{name}`"))
                    .with_primary_label("this is `int`")
                    .with_label(f.span, "this is `float`")
                    .with_note(format!(
                        "Ouro doesn't convert between them automatically; write `float({is})`, or `int({fs})` to truncate"
                    )),
            );
        } else {
            self.err(
                Diagnostic::error(
                    c.span,
                    format!("`{name}` needs two values of the same type, not `{at}` and `{ct}`"),
                )
                .with_label(a.span, format!("this is `{at}`"))
                .with_primary_label(format!("this is `{ct}`")),
            );
        }
        Type::Error
    }

    /// `sum`, `max`, `min`: one list argument whose element type is in
    /// `allowed`. Returns the element type, or `Error` after reporting.
    fn list_of(&mut self, call: &Expr, b: Builtin, args: &[Arg], allowed: &[Type]) -> Type {
        let name = b.name();
        let Some(arg) = self.one_arg(call, name, args) else {
            return Type::Error;
        };
        let t = self.synth(arg);
        match &t {
            Type::Error => Type::Error,
            Type::List(elem) if allowed.contains(elem) => (**elem).clone(),
            Type::Optional(inner) if matches!(**inner, Type::List(_)) => {
                self.might_be_none(arg, &t);
                Type::Error
            }
            _ => {
                let kinds: Vec<String> = allowed.iter().map(|a| format!("`list[{a}]`")).collect();
                let kinds = match kinds.as_slice() {
                    [a, b] => format!("{a} and {b}"),
                    [init @ .., last] => format!("{}, and {last}", init.join(", ")),
                    [] => unreachable!(),
                };
                let mut d =
                    Diagnostic::error(arg.span, format!("`{name}` works on {kinds}, not `{t}`"))
                        .with_primary_label(format!("this is `{t}`"));
                if let Type::List(elem) = &t {
                    if elem.is_optional() && allowed.contains(elem.without_none()) {
                        d = d.with_note(
                            "leave out the `None`s first: `[x for x in xs if x is not None]`",
                        );
                    }
                }
                self.err(d);
                Type::Error
            }
        }
    }

    // ----- calls ----------------------------------------------------------

    fn call(&mut self, call: &Expr, func: &Expr, args: &[Arg]) -> Type {
        let t = self.call_inner(call, func, args);
        self.note_call_raises(call, func);
        t
    }

    fn call_inner(&mut self, call: &Expr, func: &Expr, args: &[Arg]) -> Type {
        let hint = self.cur_hint.take();
        if let ExprKind::Field { base, name } = &func.kind {
            if !self.typed.res.uses.contains_key(&func.span) {
                self.cur_hint = hint;
                return self.method_call(call, func, base, name, args);
            }
        }
        let target = match &func.kind {
            ExprKind::Name(_) | ExprKind::Field { .. } => {
                self.typed.res.uses.get(&func.span).copied()
            }
            _ => None,
        };
        match target {
            Some(Res::Type(id)) => {
                self.typed.expr_types.insert(func.span, Type::Error);
                self.type_call(call, id, args, hint)
            }
            Some(Res::Ctor(id, i)) => {
                self.typed.expr_types.insert(func.span, Type::Error);
                let ExprKind::Name(n) = &func.kind else {
                    unreachable!("an unqualified constructor is a name")
                };
                let ident = Ident {
                    name: n.clone(),
                    span: func.span,
                };
                self.variant_call(call, id, &ident, args, hint, Some(i))
            }
            Some(Res::Func(id)) => {
                self.typed.expr_types.insert(func.span, Type::Error);
                let module = self.module;
                let decl = self.typed.res.func_decl(module, id);
                match self.typed.sigs[id.0 as usize].clone() {
                    Some(sig) if !sig.tparams.is_empty() => {
                        let mut inf = Infer::new(sig.tparams.clone());
                        if let Some(h) = &hint {
                            inf.seed(&sig.ret, h);
                        }
                        self.args(
                            call,
                            &decl.name.name,
                            Some(decl.name.span),
                            &sig.params,
                            args,
                            &mut Some(&mut inf),
                        );
                        match self.finish_infer(inf, call, &decl.name.name) {
                            Some(targs) => {
                                let map: Vec<(TypeParamId, Type)> = sig
                                    .tparams
                                    .iter()
                                    .zip(&targs)
                                    .map(|(p, t)| (p.id, t.clone()))
                                    .collect();
                                if sig.ret.collapses(&map)
                                    || sig.params.iter().any(|p| p.ty.collapses(&map))
                                {
                                    let shown: Vec<String> = sig
                                        .tparams
                                        .iter()
                                        .zip(&targs)
                                        .map(|(p, t)| format!("`{}` = `{t}`", p.name))
                                        .collect();
                                    self.err(
                                        Diagnostic::error(
                                            call.span,
                                            format!(
                                                "`{}` can't be used with {}",
                                                decl.name.name,
                                                shown.join(", ")
                                            ),
                                        )
                                        .with_label(decl.name.span, "its signature has a `T | None` that would hold an optional inside an optional")
                                        .with_note("use a type that isn't optional for the parameter, or put the optional in the function's own result"),
                                    );
                                }
                                self.inferred_error_args(&decl.name.name, &sig, &targs, call, args);
                                self.typed.instances.insert(call.span, targs);
                                sig.ret.subst(&map)
                            }
                            None => Type::Error,
                        }
                    }
                    Some(sig) => {
                        self.args(
                            call,
                            &decl.name.name,
                            Some(decl.name.span),
                            &sig.params,
                            args,
                            &mut None,
                        );
                        sig.ret
                    }
                    None => {
                        self.synth_args(args);
                        Type::Error
                    }
                }
            }
            Some(Res::Builtin(b)) => {
                self.typed.expr_types.insert(func.span, Type::Error);
                self.builtin_call(call, b, args)
            }
            Some(Res::Value(f)) => {
                let t = self.value_type(f);
                self.typed.expr_types.insert(func.span, t.clone());
                self.call_typed(call, func, t.clone(), args, |c| {
                    format!("{} is `{t}`, not a function", c.describe(func))
                })
            }
            Some(Res::Local(_)) => {
                let t = self.synth(func);
                self.call_typed(call, func, t.clone(), args, |c| {
                    format!("{} is `{t}`, not a function", c.describe(func))
                })
            }
            None => {
                let t = self.synth(func);
                self.call_typed(call, func, t.clone(), args, |_| {
                    format!("{} value can't be called", article(&t))
                })
            }
        }
    }

    fn synth_args(&mut self, args: &[Arg]) {
        for a in args {
            // The callee isn't known, so nothing is expected of the argument.
            self.synth_with(&a.value, Type::Error);
        }
    }

    /// Match `args` to `params` by Python's rules and check each one.
    fn args<'e>(
        &mut self,
        call: &Expr,
        fname: &str,
        def: Option<Span>,
        params: &[ParamSig],
        args: &'e [Arg],
        infer: &mut Option<&mut Infer<'e>>,
    ) {
        // A positional argument after a keyword one is a syntax error that
        // has been reported; don't guess how the arguments were meant.
        let mut seen_kw = false;
        for a in args {
            if a.name.is_some() {
                seen_kw = true;
            } else if seen_kw {
                self.synth_args(args);
                return;
            }
        }
        let with_def = |d: Diagnostic| match def {
            Some(span) => d.with_label(span, format!("`{fname}` is defined here")),
            None => d,
        };
        let mut filled: Vec<Option<Span>> = vec![None; params.len()];
        // An unknown or repeated keyword is usually a misspelled parameter,
        // so don't also report that parameter as missing.
        let mut suppress_missing = false;
        let positional: Vec<&Arg> = args.iter().filter(|a| a.name.is_none()).collect();
        for (i, a) in positional.iter().enumerate() {
            match params.get(i) {
                Some(p) => {
                    self.arg(&a.value, p, fname, infer);
                    filled[i] = Some(a.span);
                }
                None => {
                    if i == params.len() {
                        let n = params.len();
                        let d = Diagnostic::error(
                            a.span,
                            format!(
                                "`{fname}` takes {n} argument{}, but {} were given",
                                if n == 1 { "" } else { "s" },
                                positional.len()
                            ),
                        )
                        .with_primary_label("unexpected argument");
                        self.err(with_def(d));
                    }
                    self.synth(&a.value);
                }
            }
        }
        for a in args {
            let Some(kw) = &a.name else { continue };
            match params.iter().position(|p| p.name == kw.name) {
                None => {
                    suppress_missing = true;
                    let mut d = Diagnostic::error(
                        kw.span,
                        format!("`{fname}` has no parameter named `{}`", kw.name),
                    );
                    if let Some(s) = did_you_mean(&kw.name, params.iter().map(|p| p.name.as_str()))
                    {
                        d = d.with_note(format!("did you mean `{s}`?"));
                    }
                    self.err(with_def(d));
                    self.synth(&a.value);
                }
                Some(i) => {
                    if let Some(first) = filled[i] {
                        suppress_missing = true;
                        self.err(
                            Diagnostic::error(
                                kw.span,
                                format!("argument `{}` is given twice", kw.name),
                            )
                            .with_label(first, "first given here"),
                        );
                        self.synth(&a.value);
                    } else {
                        let p = &params[i];
                        self.arg(&a.value, p, fname, infer);
                        filled[i] = Some(a.span);
                    }
                }
            }
        }
        let missing: Vec<String> = params
            .iter()
            .zip(&filled)
            .filter(|(_, f)| f.is_none())
            .map(|(p, _)| format!("`{}`", p.name))
            .collect();
        if !missing.is_empty() && !suppress_missing {
            let list = match missing.as_slice() {
                [one] => format!("argument {one}"),
                [init @ .., last] => format!("arguments {} and {last}", init.join(", ")),
                [] => unreachable!(),
            };
            let sig = params
                .iter()
                .map(|p| format!("{}: {}", p.name, p.ty))
                .collect::<Vec<_>>()
                .join(", ");
            let d = Diagnostic::error(call.span, format!("missing {list} in call to `{fname}`"))
                .with_note(format!("`{fname}` takes `({sig})`"));
            self.err(with_def(d));
        }
    }

    // ----- generic inference ----------------------------------------------

    /// Check one argument against a parameter. With an inference context,
    /// an argument for a parameter that mentions generic parameters is
    /// synthesized and unified now and compared with the instantiated
    /// parameter type in [`Checker::finish_infer`].
    fn arg<'e>(
        &mut self,
        value: &'e Expr,
        p: &ParamSig,
        fname: &str,
        infer: &mut Option<&mut Infer<'e>>,
    ) {
        match infer {
            Some(inf) if p.ty.has_params() => {
                // An empty list takes its type from the instantiated
                // parameter, so it can't be synthesized yet.
                let hint = inf.hint(&p.ty);
                let lambda = is_lambda(value);
                let found =
                    (!lambda && !self.needs_expected(value)).then(|| self.synth_with(value, hint));
                if let Some(found) = &found {
                    if !self.unify_arg(inf, &p.ty, found, value) {
                        return;
                    }
                }
                inf.pending.push(Pending {
                    expr: value,
                    found,
                    pat: p.ty.clone(),
                    ctx: PendingCtx::Arg {
                        func: fname.to_string(),
                        param: p.clone(),
                    },
                    lambda,
                });
            }
            _ => self.check(
                value,
                &p.ty,
                &Ctx::Arg {
                    func: fname,
                    param: p,
                },
            ),
        }
    }

    /// Whether `e` can't be given a type without knowing what is expected: an
    /// empty list, or a case of a generic enum without a payload
    /// (`Tree.Leaf`). Such an argument waits until the other arguments have
    /// determined the type parameters, whatever order they are written in.
    fn needs_expected(&self, e: &Expr) -> bool {
        if is_empty_list(e) {
            return true;
        }
        let ExprKind::Field { base, .. } = &strip_parens(e).kind else {
            return false;
        };
        match self.typed.res.uses.get(&strip_parens(base).span) {
            Some(Res::Type(id)) => {
                self.typed.enum_info(*id).is_some()
                    && !self.typed.types[id.0 as usize].params.is_empty()
            }
            _ => false,
        }
    }

    /// Unify one argument's type with its parameter type, reporting two
    /// arguments that need the same type parameter to be different types.
    fn unify_arg(&mut self, inf: &mut Infer, pat: &Type, found: &Type, value: &Expr) -> bool {
        if let Err(c) = inf.unify(pat, found, value.span) {
            let mut d = Diagnostic::error(
                value.span,
                format!("expected `{}`, found `{}`", c.first, c.second),
            )
            .with_primary_label(format!(
                "this is `{}`, but `{}` is already `{}`",
                c.second, c.param, c.first
            ));
            if let Some(at) = c.first_at {
                d = d.with_label(
                    at,
                    format!("`{}` is `{}` because of this argument", c.param, c.first),
                );
            }
            d = d.with_note(format!(
                "`{}` and `{}` are different types, and `{}` must be one type for every argument that uses it",
                c.first, c.second, c.param
            ));
            self.err(d);
            return false;
        }
        true
    }

    /// Finish a generic call or construction: every parameter must be
    /// known, each argument must fit its instantiated parameter, and `Eq`
    /// bounds must hold. Returns the type arguments in declaration order,
    /// or `None` after an error.
    fn finish_infer(&mut self, mut inf: Infer, call: &Expr, what: &str) -> Option<Vec<Type>> {
        // Lambdas wait for the other arguments to determine their parameter
        // types.
        for i in 0..inf.pending.len() {
            if !inf.pending[i].lambda {
                continue;
            }
            let expr = inf.pending[i].expr;
            let pat = inf.pending[i].pat.clone();
            let hint = if inf.saw_error {
                Type::Error
            } else {
                inf.hint(&pat)
            };
            let found = self.synth_with(expr, hint);
            self.unify_arg(&mut inf, &pat, &found, expr);
            inf.pending[i].found = Some(found);
        }
        let map = inf.map();
        let mut args = Vec::new();
        let mut missing = None;
        for p in &inf.params {
            match map.iter().find(|(id, _)| *id == p.id) {
                Some((_, t)) => args.push(t.clone()),
                None => {
                    missing.get_or_insert(p.name.clone());
                }
            }
        }
        let mut ok = true;
        if let Some(name) = missing {
            if inf.saw_error {
                return None;
            }
            let mut d = Diagnostic::error(
                call.span,
                format!("can't tell what type `{name}` is in this use of `{what}`"),
            )
            .with_primary_label(format!("nothing here determines `{name}`"));
            d = d.with_note(
                "add a type annotation to the name, or return it from a function that declares its type",
            );
            self.err(d);
            return None;
        }
        for pend in &inf.pending {
            let expected = pend.pat.subst(&map);
            let ctx = match &pend.ctx {
                PendingCtx::Arg { func, param } => Ctx::Arg { func, param },
                PendingCtx::Field { record, field } => Ctx::Field { record, field },
            };
            match &pend.found {
                Some(found) => self.expect(pend.expr, found, &expected, &ctx),
                None => self.check(pend.expr, &expected, &ctx),
            }
        }
        for p in &inf.params {
            if !p.eq {
                continue;
            }
            let Some((_, t)) = map.iter().find(|(id, _)| *id == p.id) else {
                continue;
            };
            if !self.typed.is_eq(t) {
                let at = inf
                    .bound
                    .iter()
                    .find(|b| b.id == p.id)
                    .and_then(|b| b.at)
                    .unwrap_or(call.span);
                let mut d = Diagnostic::error(
                    at,
                    format!("`{t}` can't be used for `{}`, which must be `Eq`", p.name),
                )
                .with_primary_label(format!(
                    "`{what}` needs `{}: Eq`, but this is `{t}`",
                    p.name
                ));
                match t.without_none() {
                    Type::Float => {
                        d = d.with_note("`float` isn't `Eq`, because `nan == nan` is false");
                    }
                    _ if contains_fn(t) => {
                        d = d.with_note(FN_EQ_NOTE);
                    }
                    Type::Named(r, rn, ..) if self.declared_eq(*r) => {
                        d = d.with_note(format!(
                            "`{rn}` is `Eq` only when its type arguments are, and one of the arguments of `{t}` isn't"
                        ));
                    }
                    Type::Named(r, rn, ..) if self.typed.record(*r).is_some() => {
                        d = d.with_note(format!(
                            "`{rn}` doesn't implement `Eq`; declare it as `record {rn} implements Eq:`"
                        ));
                    }
                    Type::Named(r, rn, ..) if self.typed.enum_info(*r).is_some() => {
                        d = d.with_note(format!(
                            "`{rn}` doesn't implement `Eq`; declare it as `enum {rn} implements Eq:`"
                        ));
                    }
                    _ => {}
                }
                self.err(d);
                ok = false;
            }
        }
        ok.then_some(args)
    }

    /// Add "use `.value`" to a diagnostic about a wrapping record used where
    /// only its base would do.
    fn with_value_note(&self, d: Diagnostic, e: &Expr, t: &Type) -> Diagnostic {
        match t.without_none() {
            Type::Named(id, name, ..) => match self.typed.wrapped_base(*id) {
                Some(base) if !base.is_error() => d.with_note(format!(
                    "`{name}` is a distinct type; use its `{base}` with `{}.value`",
                    self.short(e, "...")
                )),
                _ => d,
            },
            _ => d,
        }
    }

    // ----- enums ------------------------------------------------------------

    /// The enum `e` names, when `e` is a bare type name (`Shape` in
    /// `Shape.Circle`).
    fn enum_type_name(&self, e: &Expr) -> Option<DefId> {
        let e = strip_parens(e);
        if !matches!(e.kind, ExprKind::Name(_)) {
            return None;
        }
        match self.typed.res.uses.get(&e.span) {
            Some(Res::Type(id)) if self.typed.enum_info(*id).is_some() => Some(*id),
            _ => None,
        }
    }

    /// "`Shape` has no case `Foo`", with a suggestion.
    fn no_variant(&mut self, id: DefId, name: &Ident) {
        let info = &self.typed.types[id.0 as usize];
        let e = self.typed.enum_info(id).expect("an enum");
        let mut d = Diagnostic::error(
            name.span,
            format!("`{}` has no case `{}`", info.name, name.name),
        )
        .with_label(info.span, format!("`{}` is declared here", info.name));
        let elsewhere: Vec<&str> = self
            .typed
            .types
            .iter()
            .filter(|t| t.name != info.name)
            .filter(|t| matches!(&t.kind, TypeKind::Enum(o) if o.variants.iter().any(|v| v.name == name.name)))
            .map(|t| t.name.as_str())
            .collect();
        if matches!(name.name.as_str(), "Ok" | "Err") {
            d = d
                .with_note("`Ok` and `Err` don't exist in Ouro; handle errors with `try`/`except`");
        } else if let Some(s) = did_you_mean(&name.name, e.variants.iter().map(|v| v.name.as_str()))
        {
            d = d.with_note(format!("did you mean `{s}`?"));
        } else if let [other] = elsewhere.as_slice() {
            d = d.with_note(format!(
                "`{}` is a case of `{other}`, not of `{}`",
                name.name, info.name
            ));
        } else {
            let all: Vec<String> = e.variants.iter().map(|v| format!("`{}`", v.name)).collect();
            d = d.with_note(format!("its cases are {}", all.join(", ")));
        }
        self.err(d);
    }

    /// `Shape.Empty`: a case without a payload, as a value.
    fn variant_value(&mut self, e: &Expr, id: DefId, name: &Ident) -> Type {
        let hint = self.cur_hint.take();
        let tname = self.typed.types[id.0 as usize].name.clone();
        let tparams = self.typed.types[id.0 as usize].params.clone();
        let self_ty = self.generic_self(id, &tname, &tparams);
        let info = self.typed.enum_info(id).expect("an enum").clone();
        let Some(i) = info.variants.iter().position(|v| v.name == name.name) else {
            self.no_variant(id, name);
            return Type::Error;
        };
        self.typed
            .member_refs
            .insert(name.span, MemberRef::Variant(id, i));
        let v = &info.variants[i];
        if !v.fields.is_empty() {
            let fields: Vec<String> = v.fields.iter().map(|f| format!("{}=...", f.name)).collect();
            let d = Diagnostic::error(
                e.span,
                format!(
                    "`{tname}.{}` has a payload, so it must be called",
                    name.name
                ),
            )
            .with_label(v.span, format!("`{}` is declared here", v.name))
            .with_note(format!(
                "write `{tname}.{}({})`",
                name.name,
                fields.join(", ")
            ));
            self.err(d);
            return Type::Error;
        }
        self.typed.accesses.insert(e.span, Access::Variant(id, i));
        if tparams.is_empty() {
            return self_ty;
        }
        let mut inf = Infer::new(tparams.clone());
        if let Some(h) = &hint {
            inf.seed(&self_ty, h);
        }
        match self.finish_infer(inf, e, &format!("{tname}.{}", name.name)) {
            Some(targs) => {
                let map = self.typed.types[id.0 as usize].instance(&targs);
                self.typed.instances.insert(e.span, targs);
                self_ty.subst(&map)
            }
            None => Type::Error,
        }
    }

    /// `Named(id, name, [T, U, ...])`: the type of the declaration inside
    /// its own definition.
    fn generic_self(&self, id: DefId, name: &str, tparams: &[TypeParamInfo]) -> Type {
        Type::Named(
            id,
            name.into(),
            tparams
                .iter()
                .map(|p| Type::Param(p.id, p.name.as_str().into()))
                .collect(),
        )
    }

    /// `Shape.Circle(radius=2.0)` (or `Ok(x)`, with `case` given): a case
    /// with a payload, constructed.
    fn variant_call(
        &mut self,
        call: &Expr,
        id: DefId,
        name: &Ident,
        args: &[Arg],
        hint: Option<Type>,
        case: Option<usize>,
    ) -> Type {
        let tname = self.typed.types[id.0 as usize].name.clone();
        let tparams = self.typed.types[id.0 as usize].params.clone();
        let self_ty = self.generic_self(id, &tname, &tparams);
        let info = self.typed.enum_info(id).expect("an enum");
        let found = case.or_else(|| info.variants.iter().position(|v| v.name == name.name));
        let Some(i) = found else {
            self.no_variant(id, name);
            self.synth_args(args);
            return Type::Error;
        };
        let v = info.variants[i].clone();
        self.typed
            .member_refs
            .insert(name.span, MemberRef::Variant(id, i));
        let shown = if case.is_some() {
            name.name.clone()
        } else {
            format!("{tname}.{}", name.name)
        };
        if v.broken {
            self.synth_args(args);
            return Type::Error;
        }
        if v.fields.is_empty() {
            self.synth_args(args);
            self.err(
                Diagnostic::error(
                    call.span,
                    format!("`{shown}` has no payload, so it isn't called"),
                )
                .with_label(v.span, format!("`{}` is declared here", v.name))
                .with_note(format!("write `{shown}`")),
            );
            return Type::Error;
        }
        self.typed.calls.insert(call.span, CallKind::Variant(id, i));
        let params: Vec<ParamSig> = v
            .fields
            .iter()
            .map(|f| ParamSig {
                name: f.name.clone(),
                span: Some(f.span),
                ty: f.ty.clone(),
            })
            .collect();
        if tparams.is_empty() {
            self.args(call, &shown, Some(v.span), &params, args, &mut None);
            return self_ty;
        }
        let mut inf = Infer::new(tparams);
        if let Some(h) = &hint {
            inf.seed(&self_ty, h);
        }
        self.args(
            call,
            &shown,
            Some(v.span),
            &params,
            args,
            &mut Some(&mut inf),
        );
        match self.finish_infer(inf, call, &shown) {
            Some(targs) => {
                let map = self.typed.types[id.0 as usize].instance(&targs);
                self.typed.instances.insert(call.span, targs);
                self_ty.subst(&map)
            }
            None => Type::Error,
        }
    }

    // ----- match and patterns ---------------------------------------------

    fn match_stmt(&mut self, stmt: &Stmt, scrutinee: &Expr, arms: &[MatchArm]) {
        let ty = self.synth(scrutinee);
        let path = self.path_of(scrutinee);
        let types = self.typed.types.clone();
        let env = exhaust::Env { types: &types };
        // The constructor skeletons of the arms without a guard so far.
        let mut rows: Vec<Vec<P>> = Vec::new();
        // Parser recovery may have dropped or joined cases.
        let mut checkable = !ty.is_error() && !self.damaged;
        let mut any_guard = false;
        for arm in arms {
            let errors_before = self.diags.len();
            let none_covered = matches!(ty, Type::Optional(_))
                && checkable
                && !exhaust::useful(
                    &env,
                    &rows,
                    &[P::Ctor(Ctor::None, Vec::new())],
                    std::slice::from_ref(&ty),
                );
            let tp = self.pattern(&arm.pattern, &ty, none_covered);
            if self.diags.len() > errors_before || matches!(arm.pattern.kind, PatternKind::Error) {
                checkable = false;
            }
            let skeleton = tp.skeleton();
            let mark = self.narrow.len();
            if let (Some(path), Type::Optional(inner)) = (&path, &ty) {
                if tp.always_some() || none_covered {
                    self.narrow.push((path.clone(), (**inner).clone()));
                }
            }
            if let Some(g) = &arm.guard {
                any_guard = true;
                self.condition(g);
                let (when_true, _) = self.facts(g);
                self.narrow.extend(when_true);
            }
            self.block(&arm.body);
            self.narrow.truncate(mark);
            if checkable
                && !exhaust::useful(
                    &env,
                    &rows,
                    std::slice::from_ref(&skeleton),
                    std::slice::from_ref(&ty),
                )
            {
                let header = arm.pattern.span.start.min(arm.span.start);
                let span = Span::new(arm.span.file, header, arm.pattern.span.end);
                self.err(
                    Diagnostic::error(span, "this case can never match")
                        .with_primary_label(
                            "every value it would match is handled by the cases above",
                        )
                        .with_note(
                            "remove it, or move it above the case that handles those values",
                        ),
                );
            }
            if arm.guard.is_none() {
                rows.push(vec![skeleton]);
            }
            self.typed.arms.insert(arm.span, tp);
        }
        if !checkable || arms.is_empty() {
            return;
        }
        if let Some(example) = exhaust::missing(&env, &rows, std::slice::from_ref(&ty)) {
            let shown = exhaust::show(&env, &example[0], &ty);
            let head = scrutinee.span.start.min(stmt.span.start);
            let span = Span::new(
                stmt.span.file,
                stmt.span.start,
                scrutinee.span.end.max(head),
            );
            let mut d = Diagnostic::error(span, "this `match` doesn't handle every case")
                .with_primary_label(if shown == "_" {
                    "some values aren't handled".to_string()
                } else {
                    format!("`{shown}` isn't handled")
                });
            if shown == "_" {
                d = d.with_note("add a `case _:` to handle everything else");
            } else {
                d = d.with_note(format!(
                    "add a `case {shown}:`, or a `case _:` to handle everything else"
                ));
            }
            if any_guard {
                d = d.with_note("a `case` with an `if` guard might not match, so it doesn't count as handling its pattern");
            }
            self.err(d);
        }
    }

    /// Check `p` against a value of type `ty`. `none_covered`: `ty` is
    /// `T | None` and an earlier case already handled `None`, so a binding
    /// here has type `T`.
    fn pattern(&mut self, p: &Pattern, ty: &Type, none_covered: bool) -> TPat {
        let wrap_some = |inner: TPat, ty: &Type| TPat {
            kind: TPatKind::Ctor(Ctor::Some, vec![inner]),
            ty: ty.clone(),
        };
        match &p.kind {
            PatternKind::Error => TPat::wild(ty.clone()),
            PatternKind::Wildcard => TPat::wild(ty.clone()),
            PatternKind::Paren(inner) => self.pattern(inner, ty, none_covered),
            PatternKind::Binding(ident) => {
                let Some(&id) = self.typed.res.bindings.get(&ident.span) else {
                    return TPat::wild(ty.clone());
                };
                match ty {
                    Type::Optional(inner) if none_covered => {
                        self.typed.local_types[id.0 as usize] = (**inner).clone();
                        let bind = TPat {
                            kind: TPatKind::Bind(id),
                            ty: (**inner).clone(),
                        };
                        wrap_some(bind, ty)
                    }
                    _ => {
                        self.typed.local_types[id.0 as usize] = ty.clone();
                        TPat {
                            kind: TPatKind::Bind(id),
                            ty: ty.clone(),
                        }
                    }
                }
            }
            PatternKind::As { pat, name } => {
                let inner = self.pattern(pat, ty, none_covered);
                let Some(&id) = self.typed.res.bindings.get(&name.span) else {
                    return inner;
                };
                // `Draft as d` on `T | None` binds the `T`.
                match inner {
                    TPat {
                        kind: TPatKind::Ctor(Ctor::Some, mut subs),
                        ty: oty,
                    } if subs.len() == 1 => {
                        let sub = subs.remove(0);
                        self.typed.local_types[id.0 as usize] = sub.ty.clone();
                        let sty = sub.ty.clone();
                        wrap_some(
                            TPat {
                                kind: TPatKind::As(Box::new(sub), id),
                                ty: sty,
                            },
                            &oty,
                        )
                    }
                    inner => {
                        self.typed.local_types[id.0 as usize] = ty.clone();
                        TPat {
                            kind: TPatKind::As(Box::new(inner), id),
                            ty: ty.clone(),
                        }
                    }
                }
            }
            PatternKind::Tuple(items) => {
                let inner = ty.without_none().clone();
                let tp = match &inner {
                    Type::Tuple(ts) if ts.len() == items.len() => {
                        let subs: Vec<TPat> = items
                            .iter()
                            .zip(ts)
                            .map(|(item, t)| self.pattern(item, t, false))
                            .collect();
                        TPat {
                            kind: TPatKind::Ctor(Ctor::Tuple(items.len()), subs),
                            ty: inner.clone(),
                        }
                    }
                    Type::Error => return TPat::wild(ty.clone()),
                    _ => {
                        for item in items {
                            self.pattern(item, &Type::Error, false);
                        }
                        let what = format!("a tuple of {}", items.len());
                        self.pattern_mismatch(p, ty, &what);
                        return TPat::wild(ty.clone());
                    }
                };
                if ty.is_optional() {
                    wrap_some(tp, ty)
                } else {
                    tp
                }
            }
            PatternKind::List { items, rest } => {
                let inner = ty.without_none().clone();
                let Type::List(elem) = &inner else {
                    for item in items {
                        self.pattern(item, &Type::Error, false);
                    }
                    if !inner.is_error() {
                        self.pattern_mismatch(p, ty, "a list");
                    }
                    return TPat::wild(ty.clone());
                };
                // `[a, b, *rest]` is `Cons(a, Cons(b, rest))`.
                let mut tail = match rest {
                    None => TPat {
                        kind: TPatKind::Ctor(Ctor::Nil, Vec::new()),
                        ty: inner.clone(),
                    },
                    Some(ListRest {
                        name: Some(name), ..
                    }) => match self.typed.res.bindings.get(&name.span).copied() {
                        Some(id) => {
                            self.typed.local_types[id.0 as usize] = inner.clone();
                            TPat {
                                kind: TPatKind::Bind(id),
                                ty: inner.clone(),
                            }
                        }
                        None => TPat::wild(inner.clone()),
                    },
                    Some(_) => TPat::wild(inner.clone()),
                };
                let elems: Vec<TPat> = items
                    .iter()
                    .map(|item| self.pattern(item, elem, false))
                    .collect();
                for head in elems.into_iter().rev() {
                    tail = TPat {
                        kind: TPatKind::Ctor(Ctor::Cons, vec![head, tail]),
                        ty: inner.clone(),
                    };
                }
                if ty.is_optional() {
                    wrap_some(tail, ty)
                } else {
                    tail
                }
            }
            PatternKind::Or(alts) => {
                let tps: Vec<TPat> = alts
                    .iter()
                    .map(|a| self.pattern(a, ty, none_covered))
                    .collect();
                self.check_or_bindings(alts, &tps);
                TPat {
                    kind: TPatKind::Or(tps),
                    ty: ty.clone(),
                }
            }
            PatternKind::None => {
                if matches!(ty, Type::Optional(_) | Type::None) {
                    TPat {
                        kind: TPatKind::Ctor(Ctor::None, Vec::new()),
                        ty: ty.clone(),
                    }
                } else {
                    if !ty.is_error() {
                        self.err(
                            Diagnostic::error(
                                p.span,
                                format!("this value is never `None`: it is `{ty}`"),
                            )
                            .with_note("only a value of type `T | None` can be `None`"),
                        );
                    }
                    TPat::wild(ty.clone())
                }
            }
            PatternKind::Literal(lit) => {
                let (lt, ctor, what) = match lit {
                    Literal::Int(v) => (Type::Int, Some(Ctor::Int(*v)), "an `int`"),
                    Literal::Str(v) => (Type::Str, Some(Ctor::Str(v.clone())), "a `str`"),
                    Literal::Bool(v) => (Type::Bool, Some(Ctor::Bool(*v)), "a `bool`"),
                    Literal::Float(_) => (Type::Float, None, "a `float`"),
                };
                let inner = ty.without_none();
                if inner.is_error() {
                    return TPat::wild(ty.clone());
                }
                let Some(ctor) = ctor else {
                    self.err(
                        Diagnostic::error(p.span, "a `float` can't be used as a pattern")
                            .with_note("`float` values can't be compared for equality, because `nan == nan` is false; use a guard such as `case x if x > 0.0:`"),
                    );
                    return TPat::wild(ty.clone());
                };
                if *inner != lt {
                    self.pattern_mismatch(p, ty, what);
                    return TPat::wild(ty.clone());
                }
                let tp = TPat {
                    kind: TPatKind::Ctor(ctor, Vec::new()),
                    ty: inner.clone(),
                };
                if ty.is_optional() {
                    wrap_some(tp, ty)
                } else {
                    tp
                }
            }
            PatternKind::Ctor { name, targs, args } => {
                if let Some(ts) = targs {
                    self.err(
                        Diagnostic::error(
                            ts[0].span.to(ts[ts.len() - 1].span),
                            "type arguments are written only in an `except` pattern",
                        )
                        .with_note("in a `match`, the subject's type already fixes them"),
                    );
                }
                let inner = ty.without_none().clone();
                let tp = self.ctor_pattern(p, name, args.as_deref(), &inner);
                if ty.is_optional() && !matches!(tp.kind, TPatKind::Wild) {
                    wrap_some(tp, ty)
                } else if ty.is_optional() {
                    TPat::wild(ty.clone())
                } else {
                    tp
                }
            }
        }
    }

    fn pattern_mismatch(&mut self, p: &Pattern, ty: &Type, what: &str) {
        self.err(
            Diagnostic::error(
                p.span,
                format!("this pattern is {what}, but the value being matched is `{ty}`"),
            )
            .with_primary_label(format!("can never match {}", article(ty))),
        );
    }

    /// The names an or-pattern's alternatives bind must agree.
    fn check_or_bindings(&mut self, alts: &[Pattern], tps: &[TPat]) {
        fn binds(tp: &TPat, out: &mut Vec<(LocalId, Type)>) {
            match &tp.kind {
                TPatKind::Bind(id) => out.push((*id, tp.ty.clone())),
                TPatKind::As(inner, id) => {
                    out.push((*id, tp.ty.clone()));
                    binds(inner, out);
                }
                TPatKind::Ctor(_, subs) | TPatKind::Or(subs) => {
                    for s in subs {
                        binds(s, out);
                    }
                }
                TPatKind::Wild => {}
            }
        }
        let mut sets: Vec<Vec<(LocalId, Type)>> = Vec::new();
        for tp in tps {
            let mut v = Vec::new();
            binds(tp, &mut v);
            v.sort_by_key(|(id, _)| id.0);
            sets.push(v);
        }
        let Some(first) = sets.first() else { return };
        for (alt, set) in alts.iter().zip(&sets).skip(1) {
            let ids = |s: &[(LocalId, Type)]| s.iter().map(|(i, _)| *i).collect::<Vec<_>>();
            if ids(set) != ids(first) {
                self.err(
                    Diagnostic::error(
                        alt.span,
                        "every alternative of an or-pattern must bind the same names",
                    )
                    .with_note("bind the name in each alternative, or in none of them"),
                );
            } else if set != first {
                self.err(Diagnostic::error(
                    alt.span,
                    "a name bound in an or-pattern must have the same type in every alternative",
                ));
            }
        }
    }

    /// A capitalized pattern: a case of the enum being matched, or the
    /// record being matched.
    fn ctor_pattern(
        &mut self,
        p: &Pattern,
        name: &Ident,
        args: Option<&[PatArg]>,
        ty: &Type,
    ) -> TPat {
        let n = &name.name;
        let Type::Named(id, tname, targs) = ty else {
            if !ty.is_error() {
                self.err(
                    Diagnostic::error(
                        p.span,
                        format!("`{n}` names an enum case or a record, but the value being matched is `{ty}`"),
                    )
                    .with_primary_label(format!("can never match {}", article(ty))),
                );
            }
            return TPat::wild(ty.clone());
        };
        let id = *id;
        let map = self.typed.types[id.0 as usize].instance(targs);
        let inst = |fields: &[FieldInfo]| -> Vec<FieldInfo> {
            fields
                .iter()
                .map(|f| FieldInfo {
                    ty: f.ty.subst(&map),
                    ..f.clone()
                })
                .collect()
        };
        if let Some(info) = self.typed.enum_info(id) {
            let Some(vi) = info.variants.iter().position(|v| v.name == *n) else {
                self.no_variant(id, name);
                return TPat::wild(ty.clone());
            };
            let mut variant = info.variants[vi].clone();
            variant.fields = inst(&variant.fields);
            self.typed
                .member_refs
                .insert(name.span, MemberRef::Variant(id, vi));
            let full = format!("{tname}.{n}");
            let subs = if variant.broken {
                // Bind the names it mentions, with unknown types.
                for a in args.into_iter().flatten() {
                    self.pattern(&a.pat, &Type::Error, false);
                }
                Vec::new()
            } else {
                self.payload_patterns(p, &full, &variant.fields, args, false)
            };
            return TPat {
                kind: TPatKind::Ctor(Ctor::Variant(id, vi), subs),
                ty: ty.clone(),
            };
        }
        if let Some(record) = self.typed.record(id).cloned() {
            if **tname != **n {
                self.err(
                    Diagnostic::error(
                        name.span,
                        format!(
                            "`{n}` is not the type being matched, which is the record `{tname}`"
                        ),
                    )
                    .with_note(format!("write `{tname}(field=pattern, ...)`")),
                );
                return TPat::wild(ty.clone());
            }
            self.typed.type_refs.insert(name.span, id);
            let fields = inst(&record.fields);
            for a in args.unwrap_or(&[]) {
                if let Some(kw) = &a.name {
                    let private = record.fields.iter().any(|f| f.name == kw.name && f.private);
                    if private && !self.in_file_of(id, kw.span) {
                        self.private_member(id, kw, "field");
                    }
                }
            }
            let subs = self.payload_patterns(p, tname, &fields, args, true);
            return TPat {
                kind: TPatKind::Ctor(Ctor::Record(id), subs),
                ty: ty.clone(),
            };
        }
        if self.typed.wrapped_base(id).is_some() {
            self.err(
                Diagnostic::error(
                    p.span,
                    format!("`{tname}` wraps one value, so it has no pattern"),
                )
                .with_note("match on its `.value` instead"),
            );
            return TPat::wild(ty.clone());
        }
        self.err(
            Diagnostic::error(
                p.span,
                format!(
                    "`{n}` names an enum case or a record, but the value being matched is `{ty}`"
                ),
            )
            .with_primary_label(format!("can never match {}", article(ty))),
        );
        TPat::wild(ty.clone())
    }

    /// The sub-patterns of a constructor pattern, one per field in
    /// declaration order, from positional and named arguments.
    /// `named_only`: a record, whose patterns name every field they use.
    fn payload_patterns(
        &mut self,
        p: &Pattern,
        what: &str,
        fields: &[FieldInfo],
        args: Option<&[PatArg]>,
        named_only: bool,
    ) -> Vec<TPat> {
        let mut subs: Vec<Option<TPat>> = vec![None; fields.len()];
        let args = match args {
            Some(a) => a,
            None if fields.is_empty() || named_only => &[],
            None => {
                let wilds: Vec<String> = fields.iter().map(|_| "_".to_string()).collect();
                self.err(
                    Diagnostic::error(
                        p.span,
                        format!("`{what}` has a payload, so its pattern needs parentheses"),
                    )
                    .with_note(format!(
                        "write `{}({})`, naming each field or using `_` to ignore it",
                        what.rsplit('.').next().unwrap_or(what),
                        wilds.join(", ")
                    )),
                );
                return fields.iter().map(|f| TPat::wild(f.ty.clone())).collect();
            }
        };
        if fields.is_empty() && !named_only && !args.is_empty() {
            self.err(
                Diagnostic::error(
                    p.span,
                    format!("`{what}` has no payload, so its pattern takes no arguments"),
                )
                .with_note(format!(
                    "write `{}`",
                    what.rsplit('.').next().unwrap_or(what)
                )),
            );
            return Vec::new();
        }
        let mut positional = 0usize;
        let mut used_named = false;
        for a in args {
            let (i, field) = match &a.name {
                None => {
                    if named_only {
                        self.err(
                            Diagnostic::error(
                                a.span,
                                format!("a pattern for the record `{what}` names its fields"),
                            )
                            .with_note("write `field=pattern`, as in `Invoice(state=Draft)`"),
                        );
                        continue;
                    }
                    let i = positional;
                    positional += 1;
                    match fields.get(i) {
                        Some(f) => (i, f),
                        None => {
                            if i == fields.len() {
                                self.err(Diagnostic::error(
                                    a.span,
                                    format!(
                                        "`{what}` has {} field{}, but this pattern has more",
                                        fields.len(),
                                        if fields.len() == 1 { "" } else { "s" }
                                    ),
                                ));
                            }
                            continue;
                        }
                    }
                }
                Some(kw) => {
                    used_named = true;
                    match fields.iter().position(|f| f.name == kw.name) {
                        Some(i) => (i, &fields[i]),
                        None => {
                            let mut d = Diagnostic::error(
                                kw.span,
                                format!("`{what}` has no field named `{}`", kw.name),
                            );
                            if let Some(s) =
                                did_you_mean(&kw.name, fields.iter().map(|f| f.name.as_str()))
                            {
                                d = d.with_note(format!("did you mean `{s}`?"));
                            }
                            self.err(d);
                            continue;
                        }
                    }
                }
            };
            if subs[i].is_some() {
                self.err(Diagnostic::error(
                    a.span,
                    format!("field `{}` is matched twice", field.name),
                ));
                continue;
            }
            let ft = field.ty.clone();
            subs[i] = Some(self.pattern(&a.pat, &ft, false));
        }
        if !named_only
            && !used_named
            && args.iter().all(|a| a.name.is_none())
            && positional < fields.len()
            && !fields.is_empty()
        {
            let missing: Vec<String> = fields[positional..]
                .iter()
                .map(|f| format!("`{}`", f.name))
                .collect();
            self.err(
                Diagnostic::error(
                    p.span,
                    format!(
                        "`{what}` has {} field{}, but this pattern has {positional}",
                        fields.len(),
                        if fields.len() == 1 { "" } else { "s" }
                    ),
                )
                .with_note(format!(
                    "list every field, using `_` to ignore one; missing {}",
                    missing.join(", ")
                )),
            );
        }
        subs.into_iter()
            .zip(fields)
            .map(|(s, f)| s.unwrap_or_else(|| TPat::wild(f.ty.clone())))
            .collect()
    }

    // ----- records ---------------------------------------------------------

    /// `base.name`: a field, a property, or a wrapped value's `.value`.
    fn field(&mut self, e: &Expr, base: &Expr, name: &Ident) -> Type {
        if let Some(id) = self.enum_type_name(base) {
            self.typed.expr_types.insert(base.span, Type::Error);
            return self.variant_value(e, id, name);
        }
        // `X.descriptor` of a `posting X`.
        if let Some(imp) = self.impl_name(base) {
            if name.name == "descriptor" && self.typed.imp(imp).is_some_and(|i| i.posting) {
                self.typed.expr_types.insert(base.span, Type::Error);
                self.typed.accesses.insert(e.span, Access::Descriptor(imp));
                return match self.descriptor_type(imp) {
                    Some((_, t)) => t,
                    None => Type::Error,
                };
            }
        }
        if let Some(t) = self.method_value(e, base, name) {
            return t;
        }
        let bt = self.synth(base);
        let n = &name.name;
        match &bt {
            Type::Error => Type::Error,
            Type::Named(id, tname, targs) => {
                let id = *id;
                let map = self.typed.types[id.0 as usize].instance(targs);
                if let (Some(base), "value") = (self.typed.wrapped_base(id), n.as_str()) {
                    let base = base.clone();
                    self.typed.accesses.insert(e.span, Access::Value);
                    return self.narrowed(e).unwrap_or(base);
                }
                if let Some(info) = self.typed.any_record(id) {
                    if let Some(i) = info.fields.iter().position(|f| f.name == *n) {
                        let ty = info.fields[i].ty.subst(&map);
                        if info.fields[i].private && !self.in_file_of(id, name.span) {
                            self.private_member(id, name, "field");
                        }
                        self.typed.accesses.insert(e.span, Access::Field(id, i));
                        self.typed
                            .member_refs
                            .insert(name.span, MemberRef::Field(id, i));
                        return self.narrowed(e).unwrap_or(ty);
                    }
                    if let Some(f) = self.typed.member_func(id, n) {
                        self.typed.member_refs.insert(name.span, MemberRef::Func(f));
                        let decl = self.typed.res.func_decl(self.module, f);
                        if decl.private.is_some() && !self.in_file_of(id, name.span) {
                            self.private_member(id, name, "property");
                        }
                        if decl.head == DeclHead::Property {
                            self.typed.accesses.insert(e.span, Access::Property(f));
                            return match &self.typed.sigs[f.0 as usize] {
                                Some(sig) => sig.ret.clone(),
                                None => Type::Error,
                            };
                        }
                        let b = self.short(base, "x");
                        self.err(
                            Diagnostic::error(
                                name.span,
                                format!("`{n}` is a method; call it with `{b}.{n}(...)`"),
                            )
                            .with_note(format!(
                                "to pass it as a function, write `{tname}.{n}`, which takes the `{tname}` first"
                            )),
                        );
                        return Type::Error;
                    }
                    self.no_member(name, id, "field");
                    return Type::Error;
                }
                if self.typed.contract(id).is_some() {
                    return self.contract_field(e, base, name, id, targs);
                }
                Type::Error
            }
            Type::Date => {
                let part = match n.as_str() {
                    "year" => DatePart::Year,
                    "month" => DatePart::Month,
                    "day" => DatePart::Day,
                    "weekday" => DatePart::Weekday,
                    _ => {
                        self.err(
                            Diagnostic::error(name.span, format!("`Date` has no field `{n}`"))
                                .with_note("a `Date` has `.year`, `.month`, `.day` and `.weekday`"),
                        );
                        return Type::Error;
                    }
                };
                self.typed.accesses.insert(e.span, Access::Date(part));
                Type::Int
            }
            Type::Optional(inner) if matches!(**inner, Type::Named(..) | Type::Date) => {
                self.might_be_none(base, &bt);
                Type::Error
            }
            _ => {
                self.err(Diagnostic::error(
                    name.span,
                    format!("{} has no field `{n}`", article(&bt)),
                ));
                Type::Error
            }
        }
    }

    /// A generic record or enum used with an optional type argument where
    /// one of its fields is `T | None` (`P[int | None]` with
    /// `first: T | None`): Ouro flattens the field to `int | None`, but the
    /// generated code can't, so the type is rejected where it is written.
    fn nested_optionals(&mut self) {
        let mut seen: HashSet<String> = HashSet::new();
        let mut found: Vec<(Span, Type)> = Vec::new();
        for (&span, t) in &self.typed.expr_types {
            found.push((span, t.clone()));
        }
        for (i, t) in self.typed.local_types.iter().enumerate() {
            found.push((self.typed.res.locals[i].span, t.clone()));
        }
        for sig in self.typed.sigs.iter().flatten() {
            for p in &sig.params {
                if let Some(span) = p.span {
                    found.push((span, p.ty.clone()));
                }
            }
        }
        for info in &self.typed.types {
            if let TypeKind::Impl(i) = &info.kind {
                if let Some(c) = i.contract {
                    let name = self.typed.types[c.0 as usize].name.as_str().into();
                    found.push((info.span, Type::Named(c, name, i.args.clone())));
                }
            }
            let fields = match &info.kind {
                TypeKind::Record(r) => r.fields.iter().collect::<Vec<_>>(),
                TypeKind::Enum(e) => e.variants.iter().flat_map(|v| &v.fields).collect(),
                _ => continue,
            };
            for f in fields {
                found.push((f.span, f.ty.clone()));
            }
        }
        found.sort_by_key(|(s, _)| (s.file.0, s.start));
        for (span, t) in found {
            let Some((name, bad)) = self.nests(&t) else {
                continue;
            };
            if seen.insert(name.clone()) && !self.diags.iter().any(|d| d.span == span) {
                self.err(
                    Diagnostic::error(span, format!("`{name}` would hold an optional inside an optional"))
                        .with_label(bad.1, format!("`{}` is `{}`", bad.0, bad.2))
                        .with_note("`T | None` flattens, so a field of that type can't be stored when `T` is itself optional; use a type argument that isn't optional, or make the field `T`"),
                );
            }
        }
    }

    /// The first generic record or enum inside `t` whose field `T | None` is
    /// instantiated with an optional `T`: its shown type, and the field's
    /// name, span and declared type.
    fn nests(&self, t: &Type) -> Option<(String, (String, Span, Type))> {
        match t {
            Type::Optional(i) | Type::List(i) => self.nests(i),
            Type::Tuple(ts) => ts.iter().find_map(|t| self.nests(t)),
            Type::Fn { params, ret, .. } => {
                params.iter().chain([&**ret]).find_map(|t| self.nests(t))
            }
            Type::Named(id, _, args) => {
                if let Some(found) = args.iter().find_map(|a| self.nests(a)) {
                    return Some(found);
                }
                if args.is_empty() {
                    return None;
                }
                let map = self.typed.types[id.0 as usize].instance(args);
                if let Some(c) = self.typed.contract(*id) {
                    for h in &c.hooks {
                        let Some(sig) = &self.typed.sigs[h.func.0 as usize] else {
                            continue;
                        };
                        let bad = sig
                            .params
                            .iter()
                            .find(|p| p.ty.collapses(&map))
                            .map(|p| {
                                (
                                    p.name.clone(),
                                    p.span.unwrap_or(
                                        self.typed.res.func_decl(self.module, h.func).name.span,
                                    ),
                                    p.ty.clone(),
                                )
                            })
                            .or_else(|| {
                                sig.ret.collapses(&map).then(|| {
                                    (
                                        h.name.clone(),
                                        self.typed.res.func_decl(self.module, h.func).name.span,
                                        sig.ret.clone(),
                                    )
                                })
                            });
                        if let Some(bad) = bad {
                            return Some((t.to_string(), bad));
                        }
                    }
                    return None;
                }
                let fields: Vec<&FieldInfo> = if let Some(r) = self.typed.record(*id) {
                    r.fields.iter().collect()
                } else if let Some(e) = self.typed.enum_info(*id) {
                    e.variants.iter().flat_map(|v| &v.fields).collect()
                } else {
                    return None;
                };
                fields
                    .into_iter()
                    .find(|f| f.ty.collapses(&map))
                    .map(|f| (t.to_string(), (f.name.clone(), f.span, f.ty.clone())))
            }
            _ => None,
        }
    }

    /// Top-level values that depend on themselves through a method, a
    /// property or a contract hook. Name-based edges (functions, values)
    /// were checked by the resolver; the type checker knows what `x.m()`,
    /// `x.p` and `rule.hook()` refer to. A hook called through a contract
    /// value could be any implementation of it, so each counts.
    fn member_value_cycles(&mut self, module: &Module) {
        let res = &self.typed.res;
        let n = res.func_locs.len();
        // Innermost declaration containing a span.
        let owner = |span: Span| -> Option<FuncId> {
            (0..n)
                .map(|i| FuncId(i as u32))
                .filter(|&f| {
                    let d = res.func_decl(module, f).span;
                    d.file == span.file && d.start <= span.start && span.end <= d.end
                })
                .min_by_key(|&f| {
                    let d = res.func_decl(module, f).span;
                    d.end - d.start
                })
        };
        // Required or default hook -> every implementation of that hook.
        let mut implementations: HashMap<FuncId, Vec<FuncId>> = HashMap::new();
        for (ci, info) in self.typed.types.iter().enumerate() {
            let TypeKind::Contract(c) = &info.kind else {
                continue;
            };
            for h in &c.hooks {
                let impls = self.typed.types.iter().filter_map(|t| match &t.kind {
                    TypeKind::Impl(i) if i.contract == Some(DefId(ci as u32)) => i
                        .funcs
                        .iter()
                        .find(|(name, _)| *name == h.name)
                        .map(|&(_, f)| f),
                    _ => None,
                });
                implementations.entry(h.func).or_default().extend(impls);
            }
        }
        let mut targets: Vec<(Span, FuncId)> = Vec::new();
        for (&span, m) in &self.typed.member_refs {
            if let MemberRef::Func(f) = m {
                targets.push((span, *f));
            }
        }
        for (&span, a) in &self.typed.accesses {
            if let Access::Property(f) = a {
                targets.push((span, *f));
            }
        }
        let mut extra: Vec<(FuncId, FuncId, Span)> = Vec::new();
        for (span, f) in targets {
            let Some(from) = owner(span) else { continue };
            extra.push((from, f, span));
            for &g in implementations.get(&f).into_iter().flatten() {
                extra.push((from, g, span));
            }
        }
        let known = res.edges.clone();
        let all: Vec<_> = known.iter().copied().chain(extra).collect();
        let d = crate::sema::resolve::value_cycle_diagnostics(res, module, &all, &known);
        self.diags.extend(d);
    }

    /// Whether the record or enum `id` is declared `implements Eq`.
    fn declared_eq(&self, id: DefId) -> bool {
        self.typed.record(id).is_some_and(|r| r.eq)
            || self.typed.enum_info(id).is_some_and(|e| e.eq)
    }

    /// `x.name` reads a private member of record `id` from another file.
    fn private_member(&mut self, id: DefId, name: &Ident, what: &str) {
        let info = &self.typed.types[id.0 as usize];
        let d = Diagnostic::error(
            name.span,
            format!("`{}` is a private {what} of `{}`", name.name, info.name),
        )
        .with_label(info.span, format!("`{}` is declared here", info.name))
        .with_note("a `private` member can only be used in the file that declares its record");
        self.err(d);
    }

    /// "`R` has no field `x`", with a suggestion and the record's
    /// declaration.
    fn no_member(&mut self, name: &Ident, id: DefId, what: &str) {
        let info = &self.typed.types[id.0 as usize];
        let record = self.typed.any_record(id).expect("a record");
        let wrapped = record.base.as_ref().map(|_| "value");
        let candidates = record
            .fields
            .iter()
            .map(|f| f.name.as_str())
            .chain(wrapped)
            .chain(record.funcs.iter().map(|(n, _)| n.as_str()));
        let mut d = Diagnostic::error(
            name.span,
            format!("`{}` has no {what} `{}`", info.name, name.name),
        )
        .with_label(info.span, format!("`{}` is declared here", info.name));
        if let Some(s) = did_you_mean(&name.name, candidates) {
            d = d.with_note(format!("did you mean `{s}`?"));
        } else if let Some(base) = &record.base {
            d = d.with_note(format!(
                "`{}` wraps one `{base}`; read it with `.value`",
                info.name
            ));
        }
        self.err(d);
    }

    /// `x.m(args)` or `Record.m(x, args)`.
    fn method_call(
        &mut self,
        call: &Expr,
        callee: &Expr,
        base: &Expr,
        name: &Ident,
        args: &[Arg],
    ) -> Type {
        self.typed.expr_types.insert(callee.span, Type::Error);
        let call_hint = self.cur_hint.take();
        let n = &name.name;
        let sb = strip_parens(base);
        if let (ExprKind::Name(_), Some(Res::Builtin(Builtin::Date))) =
            (&sb.kind, self.typed.res.uses.get(&sb.span))
        {
            self.typed.expr_types.insert(base.span, Type::Error);
            if n != "of" {
                self.err(
                    Diagnostic::error(name.span, format!("`Date` has no function `{n}`"))
                        .with_note("make a date with `Date.of(year, month, day)`"),
                );
                self.synth_args(args);
                return Type::Error;
            }
            let part = |n: &str| ParamSig {
                name: n.into(),
                span: None,
                ty: Type::Int,
            };
            self.typed.calls.insert(call.span, CallKind::DateOf);
            self.args(
                call,
                "Date.of",
                None,
                &[part("year"), part("month"), part("day")],
                args,
                &mut None,
            );
            return optional(Type::Date);
        }
        // `Record.m(x, ...)`: the receiver is the first argument.
        let on_type = match &strip_parens(base).kind {
            ExprKind::Name(_) => match self.typed.res.uses.get(&strip_parens(base).span) {
                // An implementation, a contract or `Self` is a value here.
                Some(Res::Type(id))
                    if self.typed.imp(*id).is_none() && self.typed.contract(*id).is_none() =>
                {
                    Some(*id)
                }
                _ => None,
            },
            _ => None,
        };
        if let Some(id) = on_type {
            if self.typed.enum_info(id).is_some() {
                self.typed.expr_types.insert(base.span, Type::Error);
                return self.variant_call(call, id, name, args, call_hint, None);
            }
        }
        let mut inst: Vec<Type> = Vec::new();
        let (id, receiver) = match on_type {
            Some(id) => {
                self.typed.expr_types.insert(base.span, Type::Error);
                (id, false)
            }
            None => {
                let bt = self.synth(base);
                match &bt {
                    Type::Error => {
                        self.synth_args(args);
                        return Type::Error;
                    }
                    Type::List(elem) => {
                        let elem = (**elem).clone();
                        return self.list_method(call, callee, base, &elem, name, args, call_hint);
                    }
                    Type::Optional(inner) if matches!(**inner, Type::List(_)) => {
                        self.might_be_none(base, &bt);
                        self.synth_args(args);
                        return Type::Error;
                    }
                    Type::Named(id, _, targs) if self.typed.contract(*id).is_some() => {
                        let (id, targs) = (*id, targs.clone());
                        return self.hook_call(call, base, name, args, id, &targs);
                    }
                    Type::Named(id, _, targs) if self.typed.any_record(*id).is_some() => {
                        inst = targs.clone();
                        (*id, true)
                    }
                    Type::Optional(inner) if matches!(**inner, Type::Named(..)) => {
                        self.might_be_none(base, &bt);
                        self.synth_args(args);
                        return Type::Error;
                    }
                    _ => {
                        let mut d = Diagnostic::error(
                            name.span,
                            format!("{} has no method `{n}`", article(&bt)),
                        );
                        let builtin_type = matches!(
                            bt,
                            Type::Int
                                | Type::Float
                                | Type::Bool
                                | Type::Str
                                | Type::Date
                                | Type::List(_)
                                | Type::Tuple(_)
                        );
                        if builtin_type {
                            d = d.with_note(builtin_method_note(&bt, n));
                        }
                        self.err(d);
                        self.synth_args(args);
                        return Type::Error;
                    }
                }
            }
        };
        let tname = self.typed.types[id.0 as usize].name.clone();
        if self.typed.wrapped_base(id).is_some() && n == "value" {
            let b = if receiver {
                self.short(base, "x")
            } else {
                "x".to_string()
            };
            self.err(Diagnostic::error(
                call.span,
                format!("`value` is the value `{tname}` wraps; read it without parentheses, as in `{b}.value`"),
            ));
            self.synth_args(args);
            return Type::Error;
        }
        let Some(record) = self.typed.any_record(id) else {
            self.err(Diagnostic::error(
                name.span,
                format!("the type alias `{tname}` has no methods"),
            ));
            self.synth_args(args);
            return Type::Error;
        };
        if let Some(i) = record.fields.iter().position(|f| f.name == *n) {
            self.typed
                .member_refs
                .insert(name.span, MemberRef::Field(id, i));
            // A field holding a function is called like one.
            if receiver {
                let map = self.typed.types[id.0 as usize].instance(&inst);
                let fty = self.typed.record(id).unwrap().fields[i].ty.subst(&map);
                if matches!(fty.without_none(), Type::Fn { .. }) {
                    if self.typed.record(id).unwrap().fields[i].private
                        && !self.in_file_of(id, name.span)
                    {
                        self.private_member(id, name, "field");
                    }
                    self.typed
                        .accesses
                        .insert(callee.span, Access::Field(id, i));
                    let t = self.narrowed(callee).unwrap_or(fty);
                    self.typed.expr_types.insert(callee.span, t.clone());
                    return self.call_typed(call, callee, t.clone(), args, |_| {
                        format!("`{n}` is `{t}`, not a function")
                    });
                }
            }
            let b = self.short(base, "x");
            let read = if receiver {
                format!("; read it without parentheses: `{b}.{n}`")
            } else {
                String::new()
            };
            self.err(Diagnostic::error(
                name.span,
                format!("`{n}` is a field of `{tname}`, not a method{read}"),
            ));
            self.synth_args(args);
            return Type::Error;
        }
        let Some(f) = self.typed.member_func(id, n) else {
            self.no_member(name, id, "method");
            self.synth_args(args);
            return Type::Error;
        };
        self.typed.member_refs.insert(name.span, MemberRef::Func(f));
        let decl = self.typed.res.func_decl(self.module, f);
        if decl.private.is_some() && !self.in_file_of(id, name.span) {
            self.private_member(id, name, "method");
        }
        if decl.head == DeclHead::Property {
            let b = if receiver {
                self.short(base, "x")
            } else {
                "x".to_string()
            };
            self.err(Diagnostic::error(
                call.span,
                format!("`{n}` is a property; read it without parentheses, as in `{b}.{n}`"),
            ));
            self.synth_args(args);
            return Type::Error;
        }
        let Some(sig) = self.typed.sigs[f.0 as usize].clone() else {
            self.synth_args(args);
            return Type::Error;
        };
        self.typed
            .calls
            .insert(call.span, CallKind::Method { func: f, receiver });
        let fname = format!("{tname}.{n}");
        let params = if receiver {
            &sig.params[1..]
        } else {
            &sig.params[..]
        };
        self.args(call, &fname, Some(decl.name.span), params, args, &mut None);
        sig.ret
    }

    /// `Record(field=...)`, `Wrapper(value)`, or a type alias (an error).
    fn type_call(&mut self, call: &Expr, id: DefId, args: &[Arg], hint: Option<Type>) -> Type {
        let info = self.typed.types[id.0 as usize].clone();
        match &info.kind {
            TypeKind::Record(record @ RecordInfo { base: None, .. }) => {
                self.typed.calls.insert(call.span, CallKind::Construct(id));
                if info.params.is_empty() {
                    self.record_args(call, id, &info.name, record, args, true, &mut None);
                    return Type::Named(id, info.name.as_str().into(), Vec::new());
                }
                let self_ty = self.generic_self(id, &info.name, &info.params);
                let mut inf = Infer::new(info.params.clone());
                if let Some(h) = &hint {
                    inf.seed(&self_ty, h);
                }
                self.record_args(
                    call,
                    id,
                    &info.name,
                    record,
                    args,
                    true,
                    &mut Some(&mut inf),
                );
                match self.finish_infer(inf, call, &info.name) {
                    Some(targs) => {
                        let map = info.instance(&targs);
                        self.typed.instances.insert(call.span, targs);
                        self_ty.subst(&map)
                    }
                    None => Type::Error,
                }
            }
            TypeKind::Enum(e) => {
                self.synth_args(args);
                let cases: Vec<&str> = e.variants.iter().map(|v| v.name.as_str()).collect();
                let example = cases.first().copied().unwrap_or("Case");
                self.err(
                    Diagnostic::error(
                        call.span,
                        format!("`{}` is an enum, so it can't be called", info.name),
                    )
                    .with_note(format!(
                        "construct one of its cases, as in `{}.{example}`",
                        info.name
                    )),
                );
                Type::Error
            }
            TypeKind::Record(RecordInfo {
                base: Some(base), ..
            }) if base.is_error() => {
                self.synth_args(args);
                Type::Named(id, info.name.as_str().into(), Vec::new())
            }
            TypeKind::Record(RecordInfo {
                base: Some(base), ..
            }) => {
                self.typed.calls.insert(call.span, CallKind::Wrap(id));
                let param = ParamSig {
                    name: "value".into(),
                    span: None,
                    ty: base.clone(),
                };
                self.args(call, &info.name, Some(info.span), &[param], args, &mut None);
                Type::Named(id, info.name.as_str().into(), Vec::new())
            }
            TypeKind::Alias { target } => {
                self.synth_args(args);
                if !target.is_error() {
                    self.err(Diagnostic::error(
                        call.span,
                        format!(
                            "`{}` is a type alias for `{target}`, so it can't be called",
                            info.name
                        ),
                    ));
                }
                Type::Error
            }
            TypeKind::Contract(_) | TypeKind::Impl(_) => {
                self.synth_args(args);
                let what = if matches!(info.kind, TypeKind::Contract(_)) {
                    "a contract"
                } else {
                    "an implementation"
                };
                self.err(
                    Diagnostic::error(
                        call.span,
                        format!("`{}` is {what}, so it can't be called", info.name),
                    )
                    .with_note("call one of its hooks, as in `X.hook(...)`"),
                );
                Type::Error
            }
        }
    }

    /// The named arguments of a constructor (`construct`) or a `replace`
    /// (after its first argument), matched to the record's fields.
    #[allow(clippy::too_many_arguments)]
    fn record_args<'e>(
        &mut self,
        call: &Expr,
        id: DefId,
        rname: &str,
        record: &RecordInfo,
        args: &'e [Arg],
        construct: bool,
        infer: &mut Option<&mut Infer<'e>>,
    ) {
        let rspan = self.typed.types[id.0 as usize].span;
        let outside = !self.in_file_of(id, call.span);
        if construct && outside {
            let private: Vec<String> = record
                .fields
                .iter()
                .filter(|f| f.private)
                .map(|f| format!("`{}`", f.name))
                .collect();
            if !private.is_empty() {
                let what = if private.len() == 1 {
                    "field"
                } else {
                    "fields"
                };
                self.err(
                    Diagnostic::error(
                        call.span,
                        format!("`{rname}` can't be constructed here: it has private {what} {}", private.join(", ")),
                    )
                    .with_label(rspan, format!("`{rname}` is declared here"))
                    .with_note("a record with `private` fields can only be constructed in the file that declares it"),
                );
            }
        }
        let mut filled: Vec<Option<Span>> = vec![None; record.fields.len()];
        let mut suppress_missing = false;
        let positional: Vec<&Arg> = args.iter().filter(|a| a.name.is_none()).collect();
        if let Some(first) = positional.first() {
            suppress_missing = true;
            let example = record
                .fields
                .iter()
                .map(|f| format!("{}=...", f.name))
                .collect::<Vec<_>>()
                .join(", ");
            let message = if construct {
                format!("`{rname}` must be constructed with named fields")
            } else {
                "`replace` takes the fields to change as named arguments".to_string()
            };
            let note = if construct {
                format!("write `{rname}({example})`")
            } else {
                format!(
                    "write `replace(x, {}=...)`",
                    record.fields.first().map_or("field", |f| f.name.as_str())
                )
            };
            self.err(
                Diagnostic::error(first.span, message)
                    .with_primary_label("this argument has no field name")
                    .with_note(note),
            );
        }
        for a in &positional {
            self.synth(&a.value);
        }
        for a in args {
            let Some(kw) = &a.name else { continue };
            match record.fields.iter().position(|f| f.name == kw.name) {
                None => {
                    suppress_missing = true;
                    let mut d = Diagnostic::error(
                        kw.span,
                        format!("`{rname}` has no field named `{}`", kw.name),
                    )
                    .with_label(rspan, format!("`{rname}` is declared here"));
                    if let Some(s) =
                        did_you_mean(&kw.name, record.fields.iter().map(|f| f.name.as_str()))
                    {
                        d = d.with_note(format!("did you mean `{s}`?"));
                    } else if record.funcs.iter().any(|(n, _)| *n == kw.name) {
                        d = d.with_note(format!(
                            "`{}` is computed, not stored, so it can't be given",
                            kw.name
                        ));
                    }
                    self.err(d);
                    self.synth(&a.value);
                }
                Some(i) => {
                    self.typed
                        .member_refs
                        .insert(kw.span, MemberRef::Field(id, i));
                    if !construct && outside && record.fields[i].private {
                        self.private_member(id, kw, "field");
                    }
                    if let Some(first) = filled[i] {
                        suppress_missing = true;
                        self.err(
                            Diagnostic::error(
                                kw.span,
                                format!("field `{}` is given twice", kw.name),
                            )
                            .with_label(first, "first given here"),
                        );
                        self.synth(&a.value);
                    } else {
                        let field = &record.fields[i];
                        match infer {
                            Some(inf) if field.ty.has_params() => {
                                let hint = inf.hint(&field.ty);
                                let lambda = is_lambda(&a.value);
                                let found = (!lambda && !self.needs_expected(&a.value))
                                    .then(|| self.synth_with(&a.value, hint));
                                if let Some(found) = &found {
                                    if !self.unify_arg(inf, &field.ty, found, &a.value) {
                                        filled[i] = Some(a.span);
                                        continue;
                                    }
                                }
                                inf.pending.push(Pending {
                                    expr: &a.value,
                                    found,
                                    pat: field.ty.clone(),
                                    ctx: PendingCtx::Field {
                                        record: rname.to_string(),
                                        field: field.clone(),
                                    },
                                    lambda,
                                });
                            }
                            _ => self.check(
                                &a.value,
                                &field.ty,
                                &Ctx::Field {
                                    record: rname,
                                    field,
                                },
                            ),
                        }
                        filled[i] = Some(a.span);
                    }
                }
            }
        }
        if !construct || suppress_missing {
            return;
        }
        let missing: Vec<&FieldInfo> = record
            .fields
            .iter()
            .zip(&filled)
            .filter(|(f, given)| given.is_none() && f.default.is_none())
            .map(|(f, _)| f)
            .collect();
        if missing.is_empty() {
            return;
        }
        let names: Vec<String> = missing.iter().map(|f| format!("`{}`", f.name)).collect();
        let list = match names.as_slice() {
            [one] => format!("field {one}"),
            [init @ .., last] => format!("fields {} and {last}", init.join(", ")),
            [] => unreachable!(),
        };
        let mut d = Diagnostic::error(call.span, format!("missing {list} in `{rname}(...)`"));
        for f in &missing {
            d = d.with_label(f.span, format!("`{}` has no default", f.name));
        }
        if let Some(opt) = missing.iter().find(|f| f.ty.is_optional()) {
            d = d.with_note(format!(
                "a field of type `{}` still needs a value unless it declares a default; pass `{}=None`, or declare `{}: {} = None`",
                opt.ty, opt.name, opt.name, opt.ty
            ));
        } else {
            d = d.with_note("every field without a default must be given");
        }
        self.err(d);
    }

    /// `replace(record, field=value, ...)`: checked like a constructor.
    fn replace_call(&mut self, call: &Expr, args: &[Arg]) -> Type {
        let usage =
            "`replace` takes a record and the fields to change, as in `replace(inv, total=0)`";
        let Some(first) = args.first().filter(|a| a.name.is_none()) else {
            self.synth_args(args);
            self.err(Diagnostic::error(call.span, usage));
            return Type::Error;
        };
        let bt = self.synth(&first.value);
        let rest = &args[1..];
        match &bt {
            Type::Error => {
                self.synth_args(rest);
                Type::Error
            }
            Type::Named(id, name, targs) if self.typed.record(*id).is_some() => {
                let id = *id;
                let mut record = self.typed.record(id).cloned().unwrap();
                // A generic record's fields, at this value's type arguments.
                let map = self.typed.types[id.0 as usize].instance(targs);
                for f in &mut record.fields {
                    f.ty = f.ty.subst(&map);
                }
                let name = name.to_string();
                self.typed.calls.insert(call.span, CallKind::Replace(id));
                self.record_args(call, id, &name, &record, rest, false, &mut None);
                bt.clone()
            }
            Type::Optional(inner) if matches!(**inner, Type::Named(..)) => {
                self.might_be_none(&first.value, &bt);
                self.synth_args(rest);
                Type::Error
            }
            _ => {
                self.err(
                    Diagnostic::error(
                        first.value.span,
                        format!("`replace` works only on records, not on {}", article(&bt)),
                    )
                    .with_primary_label(format!("this is `{bt}`")),
                );
                self.synth_args(rest);
                Type::Error
            }
        }
    }

    fn builtin_call(&mut self, call: &Expr, b: Builtin, args: &[Arg]) -> Type {
        let name = b.name();
        let checked = |n: &str| ParamSig {
            name: n.into(),
            span: None,
            ty: Type::Int,
        };
        match b {
            Builtin::Replace => self.replace_call(call, args),
            Builtin::Date => {
                self.err(
                    Diagnostic::error(call.span, "`Date` is a type, not a function")
                        .with_note("make a date with `Date.of(year, month, day)`"),
                );
                self.synth_args(args);
                Type::Error
            }
            Builtin::CheckedAdd
            | Builtin::CheckedSub
            | Builtin::CheckedMul
            | Builtin::CheckedDiv
            | Builtin::CheckedMod
            | Builtin::CheckedPow => {
                let names = if b == Builtin::CheckedPow {
                    ["base", "exp"]
                } else {
                    ["a", "b"]
                };
                self.args(
                    call,
                    name,
                    None,
                    &[checked(names[0]), checked(names[1])],
                    args,
                    &mut None,
                );
                optional(Type::Int)
            }
            Builtin::Join => {
                let params = [
                    ParamSig {
                        name: "parts".into(),
                        span: None,
                        ty: Type::List(Box::new(Type::Str)),
                    },
                    ParamSig {
                        name: "sep".into(),
                        span: None,
                        ty: Type::Str,
                    },
                ];
                let parts = args
                    .iter()
                    .find(|a| a.name.as_ref().is_some_and(|n| n.name == "parts"))
                    .or_else(|| args.first().filter(|a| a.name.is_none()));
                if let Some(parts) = parts {
                    let empty = matches!(&parts.value.kind, ExprKind::List(i) if i.is_empty());
                    if !empty {
                        let t = self.synth(&parts.value);
                        match &t {
                            Type::List(e) if **e != Type::Str && !e.is_error() => {
                                self.err(
                                    Diagnostic::error(
                                        parts.value.span,
                                        format!("`join` needs a `list[str]`, found `{t}`"),
                                    )
                                    .with_primary_label(format!("this is `{t}`"))
                                    .with_note("`join` doesn't convert its items; turn them into strings first, as in `join([str(x) for x in xs], \", \")`"),
                                );
                                for a in args.iter().filter(|a| !std::ptr::eq(*a, parts)) {
                                    self.synth(&a.value);
                                }
                                return Type::Str;
                            }
                            Type::Error => {
                                for a in args.iter().filter(|a| !std::ptr::eq(*a, parts)) {
                                    self.synth(&a.value);
                                }
                                return Type::Str;
                            }
                            _ => {}
                        }
                    }
                }
                self.args(call, name, None, &params, args, &mut None);
                Type::Str
            }
            Builtin::Chars | Builtin::ParseInt | Builtin::Split | Builtin::Strip => {
                let str_param = |n: &str| ParamSig {
                    name: n.into(),
                    span: None,
                    ty: Type::Str,
                };
                let (params, ret) = match b {
                    Builtin::Chars => (vec![str_param("s")], Type::List(Box::new(Type::Str))),
                    Builtin::ParseInt => (vec![str_param("s")], optional(Type::Int)),
                    Builtin::Strip => (vec![str_param("s")], Type::Str),
                    _ => (
                        vec![str_param("s"), str_param("sep")],
                        Type::List(Box::new(Type::Str)),
                    ),
                };
                if b == Builtin::Split {
                    let sep = args
                        .iter()
                        .find(|a| a.name.as_ref().is_some_and(|n| n.name == "sep"))
                        .or_else(|| args.get(1).filter(|a| a.name.is_none()));
                    if let Some(sep) = sep {
                        if matches!(&sep.value.kind, ExprKind::Str(t) if t.is_empty()) {
                            self.err(
                                Diagnostic::error(
                                    sep.value.span,
                                    "`split` needs a non-empty separator",
                                )
                                .with_primary_label("this is the empty string")
                                .with_note("to get one string per character, use `chars(s)`"),
                            );
                        }
                    }
                }
                self.args(call, name, None, &params, args, &mut None);
                ret
            }
            Builtin::Exp | Builtin::Log => {
                let params = [ParamSig {
                    name: "x".into(),
                    span: None,
                    ty: Type::Float,
                }];
                self.args(call, name, None, &params, args, &mut None);
                Type::Float
            }
            Builtin::Len => {
                // Positional only, as in Python.
                let Some(arg) = self.one_arg(call, name, args) else {
                    return Type::Int;
                };
                let t = self.synth(arg);
                match t.without_none() {
                    _ if t.is_error() => {}
                    Type::Str | Type::List(_) if t.is_optional() => self.might_be_none(arg, &t),
                    Type::Str | Type::List(_) => {}
                    _ => self.err(
                        Diagnostic::error(
                            arg.span,
                            format!("`len(...)` takes a `str` or a list, not {}", article(&t)),
                        )
                        .with_primary_label(format!("this is `{t}`")),
                    ),
                }
                Type::Int
            }
            Builtin::Sum => match self.list_of(call, b, args, &[Type::Int, Type::Float]) {
                Type::Error => Type::Error,
                t => t,
            },
            Builtin::Max | Builtin::Min if args.len() == 2 => self.min_max_pair(b, args),
            Builtin::Max | Builtin::Min => {
                if args.len() != 1 && !args.iter().any(|a| a.name.is_some()) {
                    self.synth_args(args);
                    let mut d = Diagnostic::error(
                        call.span,
                        format!("`{name}(...)` takes one list or two values"),
                    );
                    if args.len() > 2 {
                        let items: Vec<String> =
                            args.iter().map(|a| self.short(&a.value, "...")).collect();
                        d = d.with_note(format!(
                            "for more than two, write a list: `{name}([{}])` (it returns `int | None`, since a list can be empty)",
                            items.join(", "),
                        ));
                    }
                    self.err(d);
                    return Type::Error;
                }
                match self.list_of(call, b, args, &[Type::Int, Type::Float, Type::Str]) {
                    Type::Error => Type::Error,
                    t => optional(t),
                }
            }
            Builtin::Range => {
                if let Some(kw) = args.iter().find_map(|a| a.name.as_ref()) {
                    self.synth_args(args);
                    self.err(Diagnostic::error(
                        kw.span,
                        "`range(...)` doesn't take keyword arguments",
                    ));
                    return Type::List(Box::new(Type::Int));
                }
                let names: &[&str] = match args.len() {
                    1 => &["stop"],
                    2 => &["start", "stop"],
                    n => {
                        self.synth_args(args);
                        let mut d = Diagnostic::error(
                            call.span,
                            "`range(...)` takes one or two arguments: `range(stop)` or `range(start, stop)`",
                        );
                        if n == 3 {
                            d = d.with_note("a step isn't supported; build the list with a comprehension, as in `[i * 2 for i in range(n)]`");
                        }
                        self.err(d);
                        return Type::List(Box::new(Type::Int));
                    }
                };
                for (a, n) in args.iter().zip(names) {
                    let param = ParamSig {
                        name: (*n).into(),
                        span: None,
                        ty: Type::Int,
                    };
                    self.check(
                        &a.value,
                        &Type::Int,
                        &Ctx::Arg {
                            func: name,
                            param: &param,
                        },
                    );
                }
                Type::List(Box::new(Type::Int))
            }
            Builtin::Print => {
                for a in args {
                    if let Some(kw) = &a.name {
                        self.err(Diagnostic::error(
                            kw.span,
                            "`print` doesn't take keyword arguments",
                        ));
                        self.synth(&a.value);
                        continue;
                    }
                    let t = self.synth(&a.value);
                    if !t.is_printable() {
                        let d = Diagnostic::error(
                            a.value.span,
                            format!("{} value can't be printed", article(&t)),
                        )
                        .with_note(
                            "`print` takes `int`, `float`, `bool`, `str`, and optionals of those",
                        );
                        let d = self.with_value_note(d, &a.value, &t);
                        self.err(d);
                    }
                }
                Type::None
            }
            Builtin::Bool => {
                self.synth_args(args);
                self.err(
                    Diagnostic::error(call.span, "`bool(...)` doesn't exist in Ouro").with_note(
                        "Ouro has no truthiness; compare explicitly, as in `n != 0` or `s != \"\"`",
                    ),
                );
                Type::Bool
            }
            Builtin::Int | Builtin::Float | Builtin::Str => {
                let result = match b {
                    Builtin::Int => Type::Int,
                    Builtin::Float => Type::Float,
                    _ => Type::Str,
                };
                let [arg] = args else {
                    self.synth_args(args);
                    self.err(Diagnostic::error(
                        call.span,
                        format!("`{name}(...)` takes exactly one argument"),
                    ));
                    return result;
                };
                if let Some(kw) = &arg.name {
                    self.synth(&arg.value);
                    self.err(Diagnostic::error(
                        kw.span,
                        format!("`{name}(...)` doesn't take keyword arguments"),
                    ));
                    return result;
                }
                let t = self.synth(&arg.value);
                let accepted = match b {
                    Builtin::Int => matches!(t, Type::Float),
                    Builtin::Float => matches!(t, Type::Int),
                    // Exactly what f-strings and `print` accept.
                    _ => t.is_printable(),
                };
                if accepted || t.is_error() {
                    return result;
                }
                let what = self.describe(&arg.value);
                let d = if t.is_optional() {
                    Diagnostic::error(arg.value.span, format!("{what} might be `None`"))
                        .with_primary_label(format!("this is `{t}`"))
                        .with_note(self.maybe_none_note(&arg.value))
                } else if t == result {
                    Diagnostic::error(arg.value.span, format!("{what} is already {}", article(&t)))
                        .with_note(format!(
                            "`{name}(...)` is only needed to convert another type"
                        ))
                } else if b == Builtin::Int && t == Type::Str {
                    Diagnostic::error(
                        call.span,
                        "parsing a `str` with `int(...)` isn't supported yet",
                    )
                } else {
                    let takes = match b {
                        Builtin::Int => "`float`",
                        Builtin::Float => "`int`",
                        _ => {
                            "`int`, `float`, `bool`, `str`, and optionals of those, like f-strings"
                        }
                    };
                    let mut d = Diagnostic::error(
                        arg.value.span,
                        format!("`{name}(...)` can't convert {}", article(&t)),
                    )
                    .with_primary_label(format!("this is `{t}`"))
                    .with_note(format!("`{name}(...)` takes {takes}"));
                    if t == Type::Bool && b == Builtin::Int {
                        d = d.with_note(format!(
                            "write `1 if {} else 0`",
                            self.short(&arg.value, "b")
                        ));
                    }
                    self.with_value_note(d, &arg.value, &t)
                };
                self.err(d);
                result
            }
        }
    }
}

/// `` a `str` `` / `` an `int` `` / `` an `Invoice` ``.
/// The note for a method call on a built-in type: the free function that
/// does the job, when there is one.
fn builtin_method_note(t: &Type, method: &str) -> String {
    if matches!(t, Type::List(_)) && method == "append" {
        return "lists are immutable; build a new list with `xs + [x]`".into();
    }
    if matches!(t, Type::Date) && matches!(method, "weekday" | "year" | "month" | "day") {
        let like = if method == "year" { "month" } else { "year" };
        return format!("`{method}` is a field, like `{like}`: write `d.{method}`");
    }
    let free = match method {
        "split" => Some("split(s, sep)"),
        "join" => Some("join(parts, sep)"),
        "strip" => Some("strip(s)"),
        "chars" => Some("chars(s)"),
        "len" => Some("len(x)"),
        _ => None,
    };
    match free {
        Some(f) => format!("Ouro has no methods on built-in types; call the function `{f}`"),
        None => "Ouro has no methods on built-in types".into(),
    }
}

fn article(t: &Type) -> String {
    let s = t.to_string();
    let an = if s
        .to_ascii_lowercase()
        .starts_with(['a', 'e', 'i', 'o', 'u'])
    {
        "an"
    } else {
        "a"
    };
    format!("{an} `{s}`")
}

/// `float` or `int`, when `found` and `expected` are those two.
fn conversion(found: &Type, expected: &Type) -> Option<&'static str> {
    match (found, expected.without_none()) {
        (Type::Int, Type::Float) => Some("float"),
        (Type::Float, Type::Int) => Some("int"),
        _ => None,
    }
}

/// Whether a field default is a constant: a literal (a number may be
/// negated) or `None`.
fn is_constant(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Bool(_)
        | ExprKind::None => true,
        ExprKind::Unary {
            op: UnaryOp::Neg,
            operand,
            ..
        } => matches!(
            strip_parens(operand).kind,
            ExprKind::Int(_) | ExprKind::Float(_)
        ),
        ExprKind::Paren(inner) => is_constant(inner),
        _ => false,
    }
}

/// A lambda, maybe in parentheses.
fn is_lambda(e: &Expr) -> bool {
    matches!(strip_parens(e).kind, ExprKind::Lambda(_))
}

fn strip_parens(e: &Expr) -> &Expr {
    match &e.kind {
        ExprKind::Paren(inner) => strip_parens(inner),
        _ => e,
    }
}

/// `[]`, maybe in parentheses.
fn is_empty_list(e: &Expr) -> bool {
    matches!(&strip_parens(e).kind, ExprKind::List(items) if items.is_empty())
}

/// Whether a function type is inside `t`.
fn contains_fn(t: &Type) -> bool {
    match t {
        Type::Fn { .. } => true,
        Type::Optional(t) | Type::List(t) => contains_fn(t),
        Type::Tuple(ts) => ts.iter().any(contains_fn),
        Type::Named(_, _, args) => args.iter().any(contains_fn),
        _ => false,
    }
}

const FN_EQ_NOTE: &str = "functions can't be compared: there is no way to tell whether two functions do the same thing; compare the results of calling them instead";

fn contains_float(t: &Type) -> bool {
    match t {
        Type::Float => true,
        Type::Optional(t) | Type::List(t) => contains_float(t),
        Type::Tuple(ts) => ts.iter().any(contains_float),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::span::FileId;
    use crate::syntax::parser::parse;

    /// All errors (syntax and semantic), as messages in source order.
    /// Warnings (unused names) are tested in [`crate::sema::unused`].
    fn diags(src: &str) -> Vec<String> {
        let out = parse(FileId(0), src);
        let syntax: Vec<Span> = out.diagnostics.iter().map(|d| d.span).collect();
        let (_, sema) = crate::sema::analyze(&out.module, src, &syntax);
        let mut all = out.diagnostics;
        all.extend(sema.into_iter().filter(Diagnostic::is_error));
        all.sort_by_key(|d| d.span.start);
        all.into_iter().map(|d| d.message).collect()
    }

    fn ok(src: &str) {
        let d = diags(src);
        assert!(d.is_empty(), "{d:?}\n{src}");
    }

    fn typed(src: &str) -> Typed {
        let out = parse(FileId(0), src);
        assert!(out.diagnostics.is_empty());
        let (typed, mut d) = crate::sema::analyze(&out.module, src, &[]);
        d.retain(Diagnostic::is_error);
        assert!(
            d.is_empty(),
            "{:?}",
            d.iter().map(|d| &d.message).collect::<Vec<_>>()
        );
        typed
    }

    /// The span of the last `needle` inside the first occurrence of `context`.
    fn span_in(src: &str, context: &str, needle: &str) -> Span {
        let start = src.find(context).expect("context") + context.rfind(needle).expect("needle");
        Span::new(FileId(0), start, start + needle.len())
    }

    #[test]
    fn narrowing_after_early_return() {
        ok("def f(x: int | None) -> int:\n    if x is None:\n        return 0\n    return x + 1\n");
        // Without the return, `x` is still optional after the `if`.
        let d = diags(
            "def f(x: int | None) -> int:\n    if x is None:\n        pass\n    return x + 1\n",
        );
        assert_eq!(d, ["`x` might be `None`"]);
    }

    #[test]
    fn narrowing_inside_branches() {
        ok("def f(x: int | None) -> int:\n    if x is not None:\n        return x\n    return 0\n");
        ok("def f(x: int | None) -> int:\n    if x is None:\n        return 0\n    else:\n        return x\n");
        // The narrowing doesn't leak out of the branch.
        let d = diags(
            "def f(x: int | None) -> int:\n    if x is not None:\n        y = x\n    return x\n",
        );
        assert_eq!(d, ["expected `int`, found `int | None`"]);
        // The `else` of `is not None` sees no narrowing.
        let d = diags("def f(x: int | None) -> int:\n    if x is not None:\n        return 1\n    else:\n        return x\n");
        assert_eq!(d, ["expected `int`, found `int | None`"]);
    }

    #[test]
    fn narrowing_through_and_or_not() {
        ok("def f(x: int | None) -> bool:\n    return x is not None and x > 3\n");
        ok("def f(x: int | None) -> bool:\n    return x is None or x > 3\n");
        ok("def f(x: int | None) -> int:\n    if not x is None:\n        return x\n    return 0\n");
        ok("def f(a: int | None, b: int | None) -> int:\n    if a is not None and b is not None:\n        return a + b\n    return 0\n");
        // `or` gives nothing in its true branch.
        let d = diags("def f(a: int | None, b: int | None) -> int:\n    if a is not None or b is not None:\n        return a\n    return 0\n");
        assert_eq!(d, ["expected `int`, found `int | None`"]);
        // The left side of `and` isn't narrowed by the right.
        let d = diags("def f(x: int | None) -> bool:\n    return x > 3 and x is not None\n");
        assert_eq!(d, ["`x` might be `None`"]);
    }

    #[test]
    fn narrowing_through_elif_and_conditional_expressions() {
        ok("def f(a: int | None, b: int | None) -> int:\n    if a is None:\n        return 0\n    elif b is None:\n        return a\n    return a + b\n");
        ok("def f(x: int | None) -> int:\n    return x if x is not None else 0\n");
        ok("def f(x: int | None) -> int:\n    return 0 if x is None else x\n");
    }

    #[test]
    fn narrowed_uses_are_recorded_as_unwraps() {
        let src =
            "def f(x: int | None) -> int:\n    if x is None:\n        return 0\n    return x\n";
        let t = typed(src);
        let use_span = span_in(src, "return x", "x");
        assert!(t.unwraps.contains(&use_span));
        assert_eq!(t.expr_types[&use_span], Type::Int);
        // The `x` in `x is None` is not narrowed.
        assert!(!t.unwraps.contains(&span_in(src, "if x", "x")));
    }

    #[test]
    fn coercions_are_recorded() {
        let src =
            "def f(n: int) -> int | None:\n    if n > 0:\n        return n\n    return None\n";
        let t = typed(src);
        let opt = optional(Type::Int);
        assert_eq!(t.coercions.get(&span_in(src, "return n", "n")), Some(&opt));
        assert_eq!(
            t.coercions.get(&span_in(src, "return None", "None")),
            Some(&opt)
        );
        let src = "def g(x: int | None) -> None:\n    pass\n\ndef main() -> None:\n    g(5)\n    y = 1 if True else None\n";
        let t = typed(src);
        assert_eq!(t.coercions.get(&span_in(src, "g(5)", "5")), Some(&opt));
        assert_eq!(t.coercions.get(&span_in(src, "= 1 if", "1")), Some(&opt));
        assert_eq!(
            t.expr_types[&span_in(src, "1 if True else None", "1 if True else None")],
            opt
        );
    }

    #[test]
    fn optional_annotations_flatten() {
        let src = "def main() -> None:\n    x: int | None | None = 1\n    y: None | str = None\n";
        let t = typed(src);
        assert_eq!(t.local_types[0], optional(Type::Int));
        assert_eq!(t.local_types[1], optional(Type::Str));
        let d = diags("def f(x: int | str) -> None:\n    pass\n");
        assert_eq!(d, ["only `T | None` unions are supported"]);
    }

    #[test]
    fn optional_widening_in_args_and_returns() {
        ok("def g(x: int | None) -> int | None:\n    return x\n\ndef f() -> int | None:\n    return g(1)\n");
        let d = diags("def g(x: int) -> int:\n    return x\n\ndef f(y: int | None) -> int:\n    return g(y)\n");
        assert_eq!(d, ["expected `int`, found `int | None`"]);
    }

    #[test]
    fn arithmetic_rules() {
        ok("def f(a: int, b: int, x: float, y: float, s: str) -> None:\n    _ = a + b - a * b // a % b ** 2\n    _ = x + y - x * y / x ** y\n    _ = s + s\n    _ = -a\n    _ = -x\n");
        assert_eq!(
            diags("def f(a: int) -> int:\n    return a / 2\n"),
            ["`/` is float division and doesn't work on `int`"]
        );
        assert_eq!(
            diags("def f(a: float) -> float:\n    return a // 2.0\n"),
            ["`//` is integer division and doesn't work on `float`"]
        );
        assert_eq!(
            diags("def f(a: float) -> float:\n    return a + 1\n"),
            ["can't mix `int` and `float` in `+`"]
        );
        assert_eq!(
            diags("def f(a: int) -> float:\n    return a\n"),
            ["expected `float`, found `int`"]
        );
        ok("def f(a: int, x: float) -> float:\n    return float(a) + x + float(int(x))\n");
    }

    #[test]
    fn comparison_and_equality_rules() {
        ok("def f(a: int, s: str, b: bool, x: float, o: int | None) -> bool:\n    return a < 1 and s >= \"a\" and x < 1.0 and a == 1 and s != \"\" and b == True and o == 3 and o != None\n");
        assert_eq!(
            diags("def f(x: float) -> bool:\n    return x == 1.0\n"),
            ["`==` doesn't work on `float`"]
        );
        assert_eq!(
            diags("def f(x: float | None) -> bool:\n    return x != None\n"),
            ["`!=` doesn't work on `float`"]
        );
        assert_eq!(
            diags("def f(a: int) -> bool:\n    return a == \"1\"\n"),
            ["can't compare `int` with `str` using `==`"]
        );
        assert_eq!(
            diags("def f(a: bool) -> bool:\n    return a < True\n"),
            ["`<` doesn't work on `bool`"]
        );
    }

    #[test]
    fn no_truthiness() {
        assert_eq!(
            diags("def f(a: int) -> bool:\n    return a and True\n"),
            ["`and` needs `bool` operands, found `int`"]
        );
        assert_eq!(
            diags("def f(a: str) -> bool:\n    return not a\n"),
            ["`not` needs a `bool`, found `str`"]
        );
        assert_eq!(
            diags("def f(a: int | None) -> int:\n    return 1 if a else 2\n"),
            ["a condition must be `bool`, found `int | None`"]
        );
    }

    #[test]
    fn calls() {
        let src = "def g(a: int, b: str) -> None:\n    pass\n\ndef f() -> None:\n";
        let call = |c: &str| diags(&format!("{src}    {c}\n"));
        assert!(call("g(1, \"x\")").is_empty());
        assert!(call("g(b=\"x\", a=1)").is_empty());
        assert!(call("g(1, b=\"x\")").is_empty());
        assert_eq!(call("g(1)"), ["missing argument `b` in call to `g`"]);
        assert_eq!(
            call("g()"),
            ["missing arguments `a` and `b` in call to `g`"]
        );
        assert_eq!(
            call("g(1, \"x\", 3)"),
            ["`g` takes 2 arguments, but 3 were given"]
        );
        assert_eq!(call("g(1, a=2, b=\"x\")"), ["argument `a` is given twice"]);
        assert_eq!(call("g(1, c=\"x\")"), ["`g` has no parameter named `c`"]);
        assert_eq!(
            call("g(\"x\", 1)"),
            ["expected `int`, found `str`", "expected `str`, found `int`"]
        );
        assert_eq!(
            call("g(1, b=\"x\", 2)"),
            ["positional arguments must come before keyword arguments"]
        );
        assert_eq!(
            call("print(1, 2.0, True, \"s\", None)"),
            ["a `None` value can't be printed"]
        );
        assert_eq!(
            call("_ = checked_add(1, 2.0)"),
            ["expected `int`, found `float`"]
        );
    }

    #[test]
    fn is_none_rules() {
        assert_eq!(
            diags("def f(x: int) -> bool:\n    return x is None\n"),
            ["`x` is `int`, so it can never be None"]
        );
        assert_eq!(
            diags("def f(x: int | None) -> bool:\n    return x is 3\n"),
            ["`is` can only test for `None`"]
        );
        // A misspelled `None` is one diagnostic, and still narrows.
        assert_eq!(
            diags(
                "def f(x: int | None) -> int:\n    if x is Noen:\n        return 0\n    return x\n"
            ),
            ["unknown name `Noen`"]
        );
    }

    #[test]
    fn returns() {
        assert_eq!(
            diags("def f() -> None:\n    return 1\n"),
            ["`f` returns `None`, so this `return` can't have a value"]
        );
        ok("def f() -> None:\n    return None\n");
        ok("def f() -> None:\n    return print(1)\n");
        ok("def f(n: int) -> None:\n    if n > 0:\n        return\n    print(n)\n");
        assert_eq!(
            diags("def f() -> int:\n    return\n"),
            ["this `return` needs a value"]
        );
        assert_eq!(
            diags("def f(n: int) -> int:\n    if n > 0:\n        return 1\n"),
            ["missing `return`: `f` must return `int` on every path"]
        );
        assert_eq!(
            diags("def f() -> int:\n    pass\n"),
            ["missing `return`: `f` must return `int` on every path"]
        );
        ok("def f(n: int) -> int:\n    if n > 0:\n        return 1\n    else:\n        return 2\n");
        assert_eq!(
            diags("def f(n: int) -> int:\n    if n > 0:\n        return 1\n    else:\n        return 2\n    print(n)\n"),
            ["unreachable code"]
        );
        // Only the first unreachable statement of a block is reported.
        assert_eq!(
            diags("def f() -> int:\n    return 1\n    print(1)\n    print(2)\n"),
            ["unreachable code"]
        );
    }

    #[test]
    fn discards() {
        assert_eq!(
            diags("def g() -> int:\n    return 1\n\ndef f() -> None:\n    g()\n"),
            ["the result of this call is not used"]
        );
        ok("def g() -> int:\n    return 1\n\ndef f() -> None:\n    _ = g()\n    print(1)\n");
        assert_eq!(
            diags("def f(x: int) -> None:\n    x\n"),
            ["only a call can be used as a statement"]
        );
        assert_eq!(
            diags("def f() -> None:\n    \"doc\"\n"),
            ["only a call can be used as a statement"]
        );
    }

    #[test]
    fn main_signature() {
        ok("def main() -> None:\n    pass\n");
        ok("def helper() -> int:\n    return 1\n");
        assert_eq!(
            diags("def main() -> int:\n    return 0\n"),
            ["`main` must be declared as `def main() -> None`"]
        );
        assert_eq!(
            diags("def main(n: int) -> None:\n    pass\n"),
            ["`main` must be declared as `def main() -> None`"]
        );
    }

    #[test]
    fn no_cascades() {
        // An unknown name: nothing downstream.
        assert_eq!(
            diags("def f() -> int:\n    x = foo + 1\n    return x * 2.0\n"),
            ["unknown name `foo`"]
        );
        // An unknown type in a signature: nothing downstream.
        assert_eq!(
            diags("def f(x: Foo) -> int:\n    return x + 1\n"),
            ["unknown type `Foo`"]
        );
        // A syntax error node: nothing downstream.
        assert_eq!(
            diags("def f() -> int:\n    x = 1 +\n    return x\n"),
            ["expected an expression, found the end of the line"]
        );
        // A broken statement may or may not return.
        assert_eq!(
            diags("def f() -> int:\n    retrun 1\n"),
            ["expected the end of the line, found `1`"]
        );
        assert_eq!(
            diags("def f(x: int) -> int:\n    returnx\n"),
            ["unknown name `returnx`"]
        );
        // A header error: calls aren't checked against a guessed signature.
        assert_eq!(
            diags("def g(a) -> int:\n    return 1\n\ndef f() -> int:\n    return g(1, 2)\n"),
            ["parameter `a` needs a type annotation, as in `a: int`"]
        );
        // `if x = 3` is reported once.
        assert_eq!(
            diags("def f(x: int) -> None:\n    if x = 3:\n        pass\n"),
            ["use `==` to compare values; `=` binds a name"]
        );
        // Shadowing reports the binding; later uses see the new binding.
        assert_eq!(
            diags("def f(x: int) -> str:\n    x = \"a\"\n    return x\n"),
            ["`x` is already bound"]
        );
    }

    #[test]
    fn independent_errors_are_all_reported() {
        let src = "def f() -> int:\n    return \"a\"\n\ndef g() -> str:\n    return 1\n\ndef h() -> None:\n    x = 1 +\n\ndef k() -> bool:\n    return 1.0 == 2.0\n";
        assert_eq!(
            diags(src),
            [
                "expected `int`, found `str`",
                "expected `str`, found `int`",
                "expected an expression, found the end of the line",
                "`==` doesn't work on `float`",
            ]
        );
    }

    #[test]
    fn smallest_int() {
        let src = "def main() -> None:\n    x = -9223372036854775808\n    print(x)\n";
        let t = typed(src);
        assert_eq!(t.local_types[0], Type::Int);
    }

    const REC: &str = "\
record Line implements Eq:
    name: str
    cents: int
    qty: int = 1
    note: str | None = None

    property total(self) -> int:
        return self.cents * self.qty

    def scaled(self, by: int) -> Line:
        return replace(self, qty=self.qty * by)

record Id(str)
record Count(int)
type Cents = int

";

    fn rec(body: &str) -> Vec<String> {
        diags(&format!(
            "{REC}def f(l: Line, i: Id, c: Count) -> None:\n{body}"
        ))
    }

    #[test]
    fn records_check() {
        ok(&format!("{REC}def f(l: Line) -> int:\n    m = Line(name=\"a\", cents=1)\n    n = replace(m, qty=2, note=None)\n    _ = Line.scaled(n, by=2) == l.scaled(2)\n    return l.total + l.cents + n.qty\n"));
        assert_eq!(
            rec("    _ = Line(name=\"a\")\n"),
            ["missing field `cents` in `Line(...)`"]
        );
        assert_eq!(
            rec("    _ = Line(\"a\", 1)\n"),
            ["`Line` must be constructed with named fields"]
        );
        assert_eq!(
            rec("    _ = Line(name=\"a\", cents=\"1\")\n"),
            ["expected `int`, found `str`"]
        );
        assert_eq!(
            rec("    _ = Line(name=\"a\", cents=1, cent=2)\n"),
            ["`Line` has no field named `cent`"]
        );
        assert_eq!(
            rec("    _ = Line(name=\"a\", cents=1, cents=2)\n"),
            ["field `cents` is given twice"]
        );
        assert_eq!(
            rec("    _ = Line(name=\"a\", cents=1, total=2)\n"),
            ["`Line` has no field named `total`"]
        );
        assert_eq!(
            rec("    _ = replace(l, nme=\"b\")\n"),
            ["`Line` has no field named `nme`"]
        );
        assert_eq!(
            rec("    _ = replace(l, qty=\"b\")\n"),
            ["expected `int`, found `str`"]
        );
        assert_eq!(
            rec("    _ = replace(1, qty=1)\n"),
            ["`replace` works only on records, not on an `int`"]
        );
        assert_eq!(rec("    _ = l.nme\n"), ["`Line` has no field `nme`"]);
        assert_eq!(
            rec("    _ = l.scaled\n"),
            ["`scaled` is a method; call it with `l.scaled(...)`"]
        );
        assert_eq!(
            rec("    _ = l.total()\n"),
            ["`total` is a property; read it without parentheses, as in `l.total`"]
        );
        assert_eq!(
            rec("    _ = l.cents()\n"),
            ["`cents` is a field of `Line`, not a method; read it without parentheses: `l.cents`"]
        );
        assert_eq!(
            rec("    _ = l.scaled(\"2\")\n"),
            ["expected `int`, found `str`"]
        );
        assert_eq!(
            rec("    _ = Line.scaled(l)\n"),
            ["missing argument `by` in call to `Line.scaled`"]
        );
        assert_eq!(
            rec("    _ = Line\n"),
            ["`Line` is a record type, not a value"]
        );
        assert_eq!(rec("    print(l)\n"), ["a `Line` value can't be printed"]);
        // A `T | None` field needs a value unless it has a default.
        assert_eq!(
            diags("record R:\n    a: int | None\n\ndef f() -> R:\n    return R()\n"),
            ["missing field `a` in `R(...)`"]
        );
        ok("record R:\n    a: int | None\n\ndef f() -> R:\n    return R(a=None)\n");
    }

    #[test]
    fn records_are_nominal() {
        let src =
            "record A:\n    x: int\n\nrecord B:\n    x: int\n\ndef f(a: A) -> B:\n    return a\n";
        assert_eq!(diags(src), ["expected `B`, found `A`"]);
    }

    #[test]
    fn record_declarations() {
        assert_eq!(
            diags("record R implements Eq:\n    a: float\n    b: int\n"),
            ["`R` can't implement `Eq`, because field `a` isn't `Eq`"]
        );
        assert_eq!(
            diags("record S:\n    a: int\n\nrecord R implements Eq:\n    s: S | None\n"),
            ["`R` can't implement `Eq`, because field `s` isn't `Eq`"]
        );
        ok("record S implements Eq:\n    a: int\n\nrecord R implements Eq:\n    s: S | None\n    i: Id\n\nrecord Id(str)\n");
        assert_eq!(
            diags("record R implements Ord:\n    a: int\n"),
            ["a record can only implement `Eq` for now"]
        );
        assert_eq!(
            diags("record R:\n    a: int = 1 + 2\n    b: str = f\"x\"\n    c: int = -1\n    d: int = \"x\"\n"),
            [
                "a field default must be a constant: a literal or `None`",
                "a field default must be a constant: a literal or `None`",
                "expected `int`, found `str`",
            ]
        );
        assert_eq!(
            diags("record R:\n    a: int\n    a: str\n"),
            ["`a` is already declared in `R`"]
        );
        assert_eq!(
            diags("record R:\n    a: int\n\n    def m(x: int) -> int:\n        return x\n\n    def n(self: R) -> int:\n        return 1\n\n    property p(self, x: int) -> int:\n        return x\n"),
            [
                "a method's first parameter must be `self`",
                "`self` is written without a type",
                "a property takes only `self`",
            ]
        );
    }

    #[test]
    fn self_containing_records() {
        assert_eq!(
            diags("record N:\n    next: N\n"),
            ["the record `N` would be infinitely large"]
        );
        // Reported once per cycle.
        assert_eq!(
            diags("record A:\n    b: B\n\nrecord B:\n    a: A\n\nrecord C:\n    a: A\n"),
            ["the record `A` would be infinitely large"]
        );
        // Through a record that wraps a value, too; through an optional
        // it's fine.
        assert_eq!(
            diags("record W(N)\n\nrecord N:\n    w: W\n"),
            ["the record `N` would be infinitely large"]
        );
        ok("record N:\n    next: N | None\n");
    }

    #[test]
    fn wrapping_records_check() {
        ok(&format!("{REC}def f(i: Id, c: Count) -> bool:\n    j = Id(\"x\")\n    return i == j and c < Count(3) and i.value == \"x\" and Id(value=\"y\") != i\n"));
        assert_eq!(
            rec("    _ = Count(1) + c\n"),
            ["`+` doesn't work on `Count`"]
        );
        assert_eq!(rec("    s: str = i\n"), ["expected `str`, found `Id`"]);
        assert_eq!(rec("    j: Id = \"x\"\n"), ["expected `Id`, found `str`"]);
        assert_eq!(rec("    _ = Id(1)\n"), ["expected `str`, found `int`"]);
        assert_eq!(rec("    _ = i.raw\n"), ["`Id` has no field `raw`"]);
        assert_eq!(rec("    print(i)\n"), ["an `Id` value can't be printed"]);
        assert_eq!(
            rec("    _ = i == c\n"),
            ["can't compare `Id` with `Count` using `==`"]
        );
        assert_eq!(
            diags("record A(B)\nrecord B(A | None)\n"),
            ["the record `A` is defined in terms of itself"]
        );
        // Methods, properties and `implements Eq`, like any record.
        ok("\
record Cents(int) implements Eq:
    def dollars(self) -> int:
        return self.value // 100

    property even(self) -> bool:
        return self.value % 2 == 0

def f(c: Cents) -> int:
    g = Cents.dollars
    return c.dollars() + g(c) if c.even and c == Cents(2) else 0
");
        assert_eq!(
            diags("record F(float) implements Eq\n"),
            ["`F` can't implement `Eq`, because `float` isn't `Eq`"]
        );
        assert_eq!(
            diags("record V(int):\n    def value(self) -> int:\n        return 1\n"),
            ["`value` is the value `V` wraps, so it can't be declared again"]
        );
        assert_eq!(
            rec("    _ = i.value()\n"),
            ["`value` is the value `Id` wraps; read it without parentheses, as in `i.value`"]
        );
        assert_eq!(rec("    _ = i.size()\n"), ["`Id` has no method `size`"]);
        assert_eq!(
            rec("    match i:\n        case Id(v):\n            pass\n"),
            ["`Id` wraps one value, so it has no pattern"]
        );
        assert_eq!(
            diags("record Id(str)\n\ndef g() -> None raises Id:\n    return None\n"),
            ["`Id` can't be raised"]
        );
    }

    #[test]
    fn aliases_check() {
        ok(&format!(
            "{REC}def f(c: Cents) -> int:\n    x: int = c\n    return x\n"
        ));
        assert_eq!(
            diags("type A = B\ntype B = A\n"),
            ["the type alias `A` refers to itself"]
        );
        assert_eq!(
            diags("type A = int\n\ndef f() -> int:\n    return A(1)\n"),
            ["`A` is a type alias for `int`, so it can't be called"]
        );
        assert_eq!(diags("type A = Nope\n"), ["unknown type `Nope`"]);
    }

    #[test]
    fn field_paths_narrow_and_properties_do_not() {
        let src = "\
record In:
    v: int | None

record R:
    a: int | None
    inner: In | None

    property p(self) -> int | None:
        return self.a

def f(r: R) -> int:
    if r.a is None:
        return 0
    if r.inner is not None and r.inner.v is not None:
        return r.a + r.inner.v
    return r.a
";
        ok(src);
        let t = typed(src);
        assert!(t.unwraps.contains(&span_in(src, "return r.a\n", "r.a")));
        let src = "\
record R:
    a: int | None

    property p(self) -> int | None:
        return self.a

def f(r: R) -> int:
    if r.p is not None:
        return r.p
    return 0
";
        assert_eq!(diags(src), ["expected `int`, found `int | None`"]);
    }

    #[test]
    fn names_and_types_share_a_namespace() {
        assert_eq!(
            diags("record R:\n    a: int\n\ndef R() -> None:\n    pass\n"),
            ["`R` is already defined"]
        );
        assert_eq!(
            diags("record R:\n    a: int\n\ndef f() -> None:\n    R = 1\n"),
            ["`R` is already defined as a record"]
        );
    }

    const SHAPES: &str = "\
enum Shape:
    Circle(radius: int)
    Rect(width: int, height: int)
    Empty

";

    fn shapes(body: &str) -> Vec<String> {
        diags(&format!("{SHAPES}{body}"))
    }

    #[test]
    fn enum_declarations() {
        ok(SHAPES);
        assert_eq!(
            diags("enum E:\n    A\n    A\n"),
            ["`A` is already a case of `E`"]
        );
        assert_eq!(
            diags("enum E:\n    A(x: int, x: int)\n"),
            ["`x` is already a field of `A`"]
        );
        assert_eq!(
            diags("enum E:\n    lower\n"),
            ["the enum case `lower` must start with a capital letter"]
        );
        assert_eq!(
            diags("enum e:\n    A\n"),
            ["the type name `e` must start with a capital letter"]
        );
        assert_eq!(
            diags("record r:\n    a: int\n"),
            ["the type name `r` must start with a capital letter"]
        );
        assert_eq!(
            diags("enum E implements Eq:\n    A(x: float)\n"),
            ["`E` can't implement `Eq`, because field `x` of `A` isn't `Eq`"]
        );
        assert_eq!(
            diags("enum E implements Ord:\n    A\n"),
            ["an enum can only implement `Eq` for now"]
        );
        assert_eq!(
            diags("enum E:\n    A\n\ndef E() -> None:\n    pass\n"),
            ["`E` is already defined"]
        );
    }

    #[test]
    fn enum_construction() {
        ok(&format!("{SHAPES}def f() -> Shape:\n    return Shape.Circle(radius=2)\n\ndef g() -> Shape:\n    return Shape.Rect(1, height=2)\n\ndef h() -> Shape | None:\n    return Shape.Empty\n"));
        assert_eq!(
            shapes("def f() -> Shape:\n    return Shape.Circle(2, 3)\n"),
            ["`Shape.Circle` takes 1 argument, but 2 were given"]
        );
        assert_eq!(
            shapes("def f() -> Shape:\n    return Shape.Circle()\n"),
            ["missing argument `radius` in call to `Shape.Circle`"]
        );
        assert_eq!(
            shapes("def f() -> Shape:\n    return Shape.Circle(radius=\"a\")\n"),
            ["expected `int`, found `str`"]
        );
        assert_eq!(
            shapes("def f() -> Shape:\n    return Shape.Circle\n"),
            ["`Shape.Circle` has a payload, so it must be called"]
        );
        assert_eq!(
            shapes("def f() -> Shape:\n    return Shape.Empty()\n"),
            ["`Shape.Empty` has no payload, so it isn't called"]
        );
        assert_eq!(
            shapes("def f() -> Shape:\n    return Shape.Square\n"),
            ["`Shape` has no case `Square`"]
        );
        assert_eq!(
            shapes("def f() -> Shape:\n    return Shape(1)\n"),
            ["`Shape` is an enum, so it can't be called"]
        );
        assert_eq!(
            shapes("def f() -> Shape:\n    return Shape\n"),
            ["`Shape` is an enum, not a value"]
        );
        assert_eq!(
            shapes("def f() -> Shape:\n    return Circle(radius=1)\n"),
            ["unknown name `Circle`"]
        );
    }

    #[test]
    fn enum_equality() {
        let src = "\
enum A implements Eq:
    X
    Y(n: int)

enum B:
    X

def f(a: A, b: B) -> bool:
    return a == A.X

def g(a: B) -> bool:
    return a == B.X
";
        assert_eq!(diags(src), ["`==` doesn't work on `B`"]);
    }

    #[test]
    fn match_exhaustiveness() {
        ok(&format!("{SHAPES}def f(s: Shape) -> int:\n    match s:\n        case Circle(r):\n            return r\n        case Rect(w, h):\n            return w * h\n        case Empty:\n            return 0\n"));
        assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Circle(r):\n            return r\n        case Empty:\n            return 0\n"),
            ["this `match` doesn't handle every case"]
        );
        // A wildcard handles the rest.
        ok(&format!("{SHAPES}def f(s: Shape) -> int:\n    match s:\n        case Circle(r):\n            return r\n        case _:\n            return 0\n"));
        // Nested patterns: `Rect(1, _)` alone isn't enough.
        assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Rect(1, _):\n            return 1\n        case Circle(_) | Empty:\n            return 0\n"),
            ["this `match` doesn't handle every case"]
        );
        // Guards might fail.
        assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Circle(r) if r > 0:\n            return r\n        case Rect(_, _) | Empty:\n            return 0\n"),
            ["this `match` doesn't handle every case"]
        );
        // Bool and int.
        assert_eq!(
            diags(
                "def f(b: bool) -> int:\n    match b:\n        case True:\n            return 1\n"
            ),
            ["this `match` doesn't handle every case"]
        );
        ok("def f(b: bool) -> int:\n    match b:\n        case True:\n            return 1\n        case False:\n            return 0\n");
        assert_eq!(
            diags("def f(n: int) -> int:\n    match n:\n        case 1:\n            return 1\n"),
            ["this `match` doesn't handle every case"]
        );
    }

    #[test]
    fn match_reachability() {
        assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case _:\n            return 0\n        case Empty:\n            return 1\n"),
            ["this case can never match"]
        );
        assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Empty:\n            return 0\n        case Empty:\n            return 1\n        case _:\n            return 2\n"),
            ["this case can never match"]
        );
        // After a guarded arm the same pattern is still reachable.
        ok(&format!("{SHAPES}def f(s: Shape) -> int:\n    match s:\n        case Circle(r) if r > 1:\n            return 1\n        case Circle(_):\n            return 2\n        case _:\n            return 3\n"));
        // An or-pattern with one live alternative is fine.
        ok(&format!("{SHAPES}def f(s: Shape) -> int:\n    match s:\n        case Empty:\n            return 0\n        case Empty | Circle(_):\n            return 1\n        case Rect(_, _):\n            return 2\n"));
    }

    #[test]
    fn match_optionals() {
        let head = "record R:\n    a: int\n\n";
        ok(&format!("{head}def f(r: R | None) -> int:\n    match r:\n        case None:\n            return 0\n        case x:\n            return x.a\n"));
        // The binding is an `R` only after `None` is handled.
        assert_eq!(
            diags(&format!("{head}def f(r: R | None) -> int:\n    match r:\n        case x:\n            return x.a\n        case None:\n            return 0\n")),
            ["`x` might be `None`", "this case can never match"]
        );
        assert_eq!(
            diags(&format!("{head}def f(r: R | None) -> int:\n    match r:\n        case R(a=1):\n            return 1\n        case None:\n            return 0\n")),
            ["this `match` doesn't handle every case"]
        );
        assert_eq!(
            diags("def f(n: int) -> int:\n    match n:\n        case None:\n            return 0\n        case _:\n            return 1\n"),
            ["this value is never `None`: it is `int`"]
        );
        // The scrutinee path is narrowed inside a non-`None` arm.
        ok(&format!("{head}def f(r: R | None) -> int:\n    match r:\n        case None:\n            return 0\n        case _:\n            return r.a\n"));
    }

    #[test]
    fn pattern_errors() {
        assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Triangle:\n            return 0\n        case _:\n            return 1\n"),
            ["`Shape` has no case `Triangle`"]
        );
        assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Circle:\n            return 0\n        case _:\n            return 1\n"),
            ["`Shape.Circle` has a payload, so its pattern needs parentheses"]
        );
        assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Rect(1):\n            return 0\n        case _:\n            return 1\n"),
            ["`Shape.Rect` has 2 fields, but this pattern has 1"]
        );
        assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Rect(1, 2, 3):\n            return 0\n        case _:\n            return 1\n"),
            ["`Shape.Rect` has 2 fields, but this pattern has more"]
        );
        assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Rect(depth=1):\n            return 0\n        case _:\n            return 1\n"),
            ["`Shape.Rect` has no field named `depth`"]
        );
        assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case 1:\n            return 0\n        case _:\n            return 1\n"),
            ["this pattern is an `int`, but the value being matched is `Shape`"]
        );
        assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Circle(r) | Rect(r, _):\n            return r\n        case Empty:\n            return 1\n"),
            [] as [&str; 0]
        );
        assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Circle(r) | Empty:\n            return 0\n        case _:\n            return 1\n"),
            ["every alternative of an or-pattern must bind the same names"]
        );
        assert_eq!(
            diags("def f(x: float) -> int:\n    match x:\n        case 1.0:\n            return 0\n        case _:\n            return 1\n"),
            ["a `float` can't be used as a pattern"]
        );
        // A binding can't reuse a name that is already visible.
        assert_eq!(
            diags("def f(n: int) -> int:\n    match n:\n        case n:\n            return 0\n"),
            ["`n` is already bound"]
        );
    }

    #[test]
    fn pattern_bindings_have_types() {
        let src = format!("{SHAPES}def f(s: Shape) -> str:\n    match s:\n        case Circle(r):\n            return r\n        case _:\n            return \"x\"\n");
        assert_eq!(diags(&src), ["expected `str`, found `int`"]);
        // `as` binds the matched value; on an optional, the `T`.
        let src = format!("{SHAPES}def f(s: Shape) -> Shape:\n    match s:\n        case Rect(_, _) as r:\n            return r\n        case _:\n            return s\n");
        ok(&src);
    }

    #[test]
    fn match_flow() {
        // Every arm returns: the function returns on every path, and code
        // after the `match` is unreachable.
        ok(&format!("{SHAPES}def f(s: Shape) -> int:\n    match s:\n        case Empty:\n            return 0\n        case _:\n            return 1\n"));
        assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Empty:\n            return 0\n        case _:\n            return 1\n    return 2\n"),
            ["unreachable code"]
        );
        // One arm that falls through: a `return` is missing.
        assert_eq!(
            shapes("def f(s: Shape) -> int:\n    match s:\n        case Empty:\n            pass\n        case _:\n            return 1\n"),
            ["missing `return`: `f` must return `int` on every path"]
        );
        // ...but not in a function that returns `None`.
        ok(&format!("{SHAPES}def f(s: Shape) -> None:\n    match s:\n        case Empty:\n            pass\n        case _:\n            return\n"));
    }

    #[test]
    fn list_and_tuple_patterns() {
        ok("def f(xs: list[int]) -> int:\n    match xs:\n        case []:\n            return 0\n        case [x, *rest]:\n            return x + f(rest)\n");
        ok("def f(xs: list[int]) -> int:\n    match xs:\n        case [] | [_]:\n            return 0\n        case [_, _, *_]:\n            return 1\n");
        assert_eq!(
            diags("def f(xs: list[int]) -> int:\n    match xs:\n        case []:\n            return 0\n        case [_]:\n            return 1\n"),
            ["this `match` doesn't handle every case"]
        );
        assert_eq!(
            diags("def f(xs: list[int]) -> int:\n    match xs:\n        case [*_]:\n            return 0\n        case []:\n            return 1\n"),
            ["this case can never match"]
        );
        assert_eq!(
            diags("def f(xs: list[int]) -> int:\n    match xs:\n        case [\"a\"]:\n            return 0\n        case _:\n            return 1\n"),
            ["this pattern is a `str`, but the value being matched is `int`"]
        );
        assert_eq!(
            diags("def f(n: int) -> int:\n    match n:\n        case [1]:\n            return 0\n        case _:\n            return 1\n"),
            ["this pattern is a list, but the value being matched is `int`"]
        );
        ok("def f(p: tuple[bool, bool]) -> int:\n    match p:\n        case (True, _):\n            return 0\n        case (False, b):\n            return 1 if b else 2\n");
        assert_eq!(
            diags("def f(p: tuple[bool, bool]) -> int:\n    match p:\n        case (True, _):\n            return 0\n        case (False, True):\n            return 1\n"),
            ["this `match` doesn't handle every case"]
        );
        assert_eq!(
            diags("def f(p: tuple[int, int]) -> int:\n    match p:\n        case (a, b, c):\n            return 0\n        case _:\n            return 1\n"),
            ["this pattern is a tuple of 3, but the value being matched is `tuple[int, int]`"]
        );
        // The rest binds a list of the element type.
        assert_eq!(
            diags("def f(xs: list[int]) -> int:\n    match xs:\n        case [x, *rest]:\n            return rest\n        case _:\n            return 0\n"),
            ["expected `int`, found `list[int]`"]
        );
    }

    #[test]
    fn generic_functions() {
        ok("def id[T](x: T) -> T:\n    return x\n\ndef f() -> int:\n    return id(1)\n");
        ok("def id[T](x: T) -> T:\n    return x\n\ndef f() -> str:\n    return id(\"a\")\n");
        ok("def first[T](xs: list[T], d: T) -> T:\n    return d\n\ndef f() -> int:\n    return first([], 3)\n");
        // The result has the instantiated type.
        assert_eq!(
            diags("def id[T](x: T) -> T:\n    return x\n\ndef f() -> str:\n    return id(1)\n"),
            ["expected `str`, found `int`"]
        );
        // Distinct types stay distinct.
        assert_eq!(
            diags("record A(str)\nrecord B(str)\n\ndef same[T](a: T, b: T) -> bool:\n    return True\n\ndef f() -> bool:\n    return same(A(\"x\"), B(\"y\"))\n"),
            ["expected `A`, found `B`"]
        );
        // Widening to an optional is still inference by subtyping.
        ok("def same[T](a: T, b: T) -> T:\n    return a\n\ndef f(x: int | None) -> int | None:\n    return same(x, 1)\n");
        assert_eq!(
            diags("def same[T](a: T, b: T) -> T:\n    return a\n\ndef f() -> int:\n    return same(1, \"a\")\n"),
            ["expected `int`, found `str`"]
        );
        assert_eq!(
            diags("def dup[T, T](a: T) -> T:\n    return a\n"),
            ["the type parameter `T` is declared twice"]
        );
    }

    #[test]
    fn generic_bounds() {
        ok("def eq[T: Eq](a: T, b: T) -> bool:\n    return a == b\n\ndef f() -> bool:\n    return eq(1, 2)\n");
        assert_eq!(
            diags("def eq[T](a: T, b: T) -> bool:\n    return a == b\n"),
            ["`==` doesn't work on `T`"]
        );
        assert_eq!(
            diags("def eq[T: Eq](a: T, b: T) -> bool:\n    return a == b\n\ndef f() -> bool:\n    return eq(1.5, 2.5)\n"),
            ["`float` can't be used for `T`, which must be `Eq`"]
        );
        assert_eq!(
            diags("def eq[T: Ord](a: T) -> T:\n    return a\n"),
            ["the only bound that exists is `Eq`"]
        );
        // A record that isn't `Eq` doesn't satisfy `Eq`, an `Eq` one does.
        let decls = "record A:\n    n: int\n\nrecord B implements Eq:\n    n: int\n\ndef eq[T: Eq](a: T, b: T) -> bool:\n    return a == b\n\n";
        assert_eq!(
            diags(&format!(
                "{decls}def f() -> bool:\n    return eq(A(n=1), A(n=2))\n"
            )),
            ["`A` can't be used for `T`, which must be `Eq`"]
        );
        ok(&format!(
            "{decls}def f() -> bool:\n    return eq(B(n=1), B(n=2))\n"
        ));
    }

    #[test]
    fn generic_types() {
        let page = "record Page[T] implements Eq:\n    items: list[T]\n    n: int\n\n";
        ok(&format!(
            "{page}def f() -> int | None:\n    p = Page(items=[1, 2], n=1)\n    return p.items[0]\n"
        ));
        // Field types are instantiated.
        assert_eq!(
            diags(&format!(
                "{page}def f() -> str:\n    p = Page(items=[1, 2], n=1)\n    return p.items\n"
            )),
            ["expected `str`, found `list[int]`"]
        );
        // Conditional `Eq`.
        ok(&format!(
            "{page}def f() -> bool:\n    return Page(items=[1], n=1) == Page(items=[1], n=2)\n"
        ));
        assert_eq!(
            diags(&format!("{page}def f() -> bool:\n    return Page(items=[1.5], n=1) == Page(items=[1.5], n=2)\n")),
            ["`==` doesn't work on `Page[float]`"]
        );
        // Type arguments are checked.
        assert_eq!(
            diags(&format!("{page}def f(p: Page) -> int:\n    return 1\n")),
            ["`Page` takes 1 type argument, as in `Page[T]`"]
        );
        assert_eq!(
            diags(&format!(
                "{page}def f(p: Page[int, int]) -> int:\n    return 1\n"
            )),
            ["`Page` takes 1 type argument, as in `Page[T]`"]
        );
        assert_eq!(
            diags("def f(p: int[str]) -> int:\n    return 1\n"),
            ["`int` doesn't take type arguments"]
        );
        // Every parameter must be used.
        assert_eq!(
            diags("record Tag[T]:\n    name: str\n"),
            ["the type parameter `T` is never used"]
        );
        assert_eq!(
            diags("enum E[T, U]:\n    A(x: T)\n"),
            ["the type parameter `U` is never used"]
        );
        assert_eq!(
            diags("record R[T]:\n    x: T\n    def m(self) -> int:\n        return 1\n"),
            ["methods on a generic record aren't supported yet: `R` is generic"]
        );
    }

    #[test]
    fn generic_enums() {
        let tree = "enum Tree[T]:\n    Leaf\n    Node(left: Tree[T], value: T, right: Tree[T])\n\n";
        ok(&format!("{tree}def f() -> Tree[int]:\n    return Tree.Node(left=Tree.Leaf, value=1, right=Tree.Leaf)\n"));
        assert_eq!(
            diags(&format!(
                "{tree}def f() -> None:\n    x = Tree.Leaf\n    print(1)\n"
            )),
            ["can't tell what type `T` is in this use of `Tree.Leaf`"]
        );
        ok(&format!("{tree}def size(t: Tree[int]) -> int:\n    match t:\n        case Leaf:\n            return 0\n        case Node(l, v, r):\n            return size(l) + v + size(r)\n"));
        assert_eq!(
            diags(&format!("{tree}def size(t: Tree[int]) -> int:\n    match t:\n        case Leaf:\n            return 0\n")),
            ["this `match` doesn't handle every case"]
        );
        // A user-declared generic outcome takes its type arguments from the
        // context.
        let outcome = "enum Outcome[T, E]:\n    Good(value: T)\n    Bad(error: E)\n\n";
        ok(&format!("{outcome}def f(b: bool) -> Outcome[int, str]:\n    if b:\n        return Outcome.Good(1)\n    return Outcome.Bad(\"no\")\n"));
        assert_eq!(
            diags(&format!(
                "{outcome}def f() -> Outcome[int, str]:\n    return Outcome.Good(\"a\")\n"
            )),
            ["expected `Outcome[int, str]`, found `Outcome[str, str]`"]
        );
        assert_eq!(
            diags(&format!(
                "{outcome}def f() -> int:\n    x = Outcome.Good(1)\n    return 1\n"
            )),
            ["can't tell what type `E` is in this use of `Outcome.Good`"]
        );
        assert_eq!(
            diags(&format!("{outcome}def f(r: Outcome[int, str]) -> str:\n    match r:\n        case Good(v):\n            return v\n        case Bad(e):\n            return e\n")),
            ["expected `str`, found `int`"]
        );
    }

    #[test]
    fn result_ok_and_err_are_removed() {
        assert_eq!(
            diags("def f() -> Result[int, str]:\n    return 1\n"),
            ["`Result` doesn't exist in Ouro"]
        );
        assert_eq!(
            diags("def f() -> int:\n    return Ok(1)\n"),
            ["`Ok` doesn't exist in Ouro"]
        );
        assert_eq!(
            diags("def f() -> int:\n    return Err(\"x\")\n"),
            ["`Err` doesn't exist in Ouro"]
        );
        // A user's own `Ok` case still works.
        ok("enum Status:\n    Ok\n    Bad\n\ndef f() -> Status:\n    return Status.Ok\n");
        assert_eq!(
            diags("enum Status:\n    Bad\n\ndef f(s: Status) -> int:\n    match s:\n        case Ok:\n            return 1\n        case Bad:\n            return 2\n"),
            ["`Status` has no case `Ok`"]
        );
    }

    #[test]
    fn except_clauses() {
        let find = "record Oops:\n    message: str\n\ndef find(n: int) -> str | None:\n    return None\n\ndef parse(s: str) -> int raises Oops:\n    if s == \"\":\n        raise Oops(message=s)\n    return 1\n\n";
        ok(&format!("{find}def f() -> str:\n    s = find(1) except:\n        return \"none\"\n    return s\n"));
        ok(&format!(
            "{find}def f() -> str:\n    s = find(1) except: return \"none\"\n    return s\n"
        ));
        ok(&format!("{find}def f(s: str) -> int raises Oops:\n    n = parse(s) except e:\n        raise e\n    return n + 1\n"));
        // The bound value has the success type.
        assert_eq!(
            diags(&format!(
                "{find}def f() -> int:\n    s = find(1) except: return 0\n    return s\n"
            )),
            ["expected `int`, found `str`"]
        );
        // The error has the error type.
        assert_eq!(
            diags(&format!("{find}def f(s: str) -> int:\n    n = parse(s) except e:\n        return e\n    return n\n")),
            ["expected `int`, found `Oops`"]
        );
        // The block must leave the function.
        assert_eq!(
            diags(&format!(
                "{find}def f() -> str:\n    s = find(1) except:\n        print(1)\n    return s\n"
            )),
            ["the `except` block must leave the function"]
        );
        // A name for an optional's `None` is an error.
        assert_eq!(
            diags(&format!("{find}def f() -> str:\n    s = find(1) except e:\n        return \"\"\n    return s\n")),
            ["`except` on a `T | None` has no error to name"]
        );
        assert_eq!(
            diags("def f(n: int) -> int:\n    x = n except:\n        return 0\n    return x\n"),
            ["`except` needs a call that can raise or a `T | None`, but this is `int`"]
        );
        // An annotation checks the success type.
        ok(&format!("{find}def f() -> str | None:\n    s: str | None = find(1) except: return None\n    return s\n"));
        // `_` ignores the error.
        ok(&format!("{find}def f(s: str) -> int:\n    n = parse(s) except _:\n        return 0\n    return n\n"));
        // A call that can raise is a fine statement only if it returns `None`.
        assert_eq!(
            diags(&format!(
                "{find}def f() -> None raises Oops:\n    parse(\"1\")\n"
            )),
            ["the result of this call is not used"]
        );
    }

    const ERRS: &str = "\
record Oops:
    message: str

enum Bad:
    NotFound(id: int)
    Locked
    Gone

enum Other:
    Locked
    Weird

def boom(n: int) -> int raises Oops:
    raise Oops(message=\"x\")

def multi(n: int) -> int raises Bad | Oops:
    if n > 0:
        raise Bad.Gone
    raise Oops(message=\"y\")

";

    fn errs(body: &str) -> Vec<String> {
        diags(&format!("{ERRS}{body}"))
    }

    fn errs_ok(body: &str) {
        let d = errs(body);
        assert!(d.is_empty(), "{d:?}\n{body}");
    }

    #[test]
    fn raises_and_propagation() {
        errs_ok("def f() -> int raises Oops:\n    return boom(1)\n");
        errs_ok("def f() -> int raises Oops:\n    return boom(1) + boom(2)\n");
        errs_ok("def f() -> str raises Oops:\n    return f\"{boom(1)}\"\n");
        errs_ok("def f(b: bool) -> int raises Oops:\n    return boom(1) if b else 0\n");
        errs_ok("def f() -> None raises Oops:\n    _ = boom(1)\n");
        errs_ok("def f() -> None raises Oops:\n    raise Oops(message=\"a\")\n");
        // undeclared
        assert_eq!(
            errs("def f() -> int:\n    return boom(1)\n"),
            ["`boom` can raise `Oops`, which `f` doesn't declare"]
        );
        assert_eq!(
            errs("def f() -> int:\n    return multi(1)\n"),
            ["`multi` can raise `Bad` and `Oops`, which `f` doesn't declare"]
        );
        assert_eq!(
            errs("def f() -> None:\n    raise Oops(message=\"a\")\n"),
            ["`f` doesn't declare `raises Oops`"]
        );
        assert_eq!(
            errs("def main() -> None:\n    x = boom(1)\n    print(x)\n"),
            ["`boom` can raise `Oops`, which `main` can't pass on"]
        );
        assert_eq!(
            errs("def main() -> None:\n    raise Oops(message=\"a\")\n"),
            ["`main` can't raise"]
        );
        assert_eq!(
            errs("def main() -> None raises Oops:\n    print(1)\n"),
            ["`main` can't raise"]
        );
        // exactness
        assert_eq!(
            errs("def f() -> int raises Oops:\n    return 1\n"),
            ["`f` declares `raises Oops`, but nothing in it raises `Oops`"]
        );
        assert_eq!(
            errs("def f() -> int raises Oops | Bad:\n    return boom(1)\n"),
            ["`f` declares `raises Bad`, but nothing in it raises `Bad`"]
        );
        // type validity
        assert_eq!(
            errs("def f() -> int raises int:\n    return 1\n"),
            ["`int` can't be raised"]
        );
        assert_eq!(
            errs("def f() -> int raises Oops | Oops:\n    return boom(1)\n"),
            ["`Oops` is listed twice in `raises`"]
        );
        assert_eq!(
            errs("def f() -> None:\n    raise \"x\"\n"),
            ["`str` can't be raised"]
        );
        assert_eq!(
            diags("record P[T]:\n    v: T\ndef f[T](x: T) -> int raises P[T]:\n    return 1\n"),
            ["`f` declares `raises P[T]`, but nothing in it raises `P[T]`"]
        );
        assert_eq!(
            errs("record P[T]:\n    v: T\ndef f() -> int raises P[int] | P[int]:\n    raise P(v=1)\n"),
            ["`P[int]` is listed twice in `raises`"]
        );
        assert_eq!(
            diags(
                "record R:\n    v: int\n    property p(self) -> int raises R:\n        return 1\n"
            ),
            ["a property can't raise"]
        );
        // top-level values
        assert_eq!(
            errs("X = boom(1)\n"),
            ["a top-level value can't call `boom`, which can raise `Oops`"]
        );
    }

    #[test]
    fn try_except_rules() {
        // full coverage by type, case, or wildcard
        errs_ok("def f() -> int:\n    try:\n        return boom(1)\n    except Oops as e:\n        return len(e.message)\n");
        errs_ok(
            "def f() -> int:\n    try:\n        return boom(1)\n    except:\n        return 0\n",
        );
        errs_ok("def f() -> int:\n    try:\n        return boom(1)\n    except e:\n        return len(e.message)\n");
        errs_ok("def f() -> int:\n    try:\n        return multi(1)\n    except Oops:\n        return 0\n    except NotFound(id=i):\n        return i\n    except Locked | Gone:\n        return 2\n");
        // partially handled passes up; undeclared is an error with a note
        assert_eq!(
            errs("def f() -> int:\n    try:\n        return multi(1)\n    except Oops:\n        return 0\n    except NotFound(id=i):\n        return i\n"),
            ["`multi` can raise `Bad`, which `f` doesn't declare"]
        );
        errs_ok("def f() -> int raises Bad:\n    try:\n        return multi(1)\n    except Oops:\n        return 0\n    except NotFound(id=i):\n        return i\n");
        // bare raise
        errs_ok("def f() -> int raises Oops:\n    try:\n        return boom(1)\n    except Oops:\n        raise\n");
        assert_eq!(
            errs("def f() -> int raises Oops:\n    raise\n"),
            ["a bare `raise` only works inside an `except` block"]
        );
        // handler errors go outward
        errs_ok("def f() -> int raises Oops:\n    try:\n        return boom(1)\n    except Oops:\n        return boom(2)\n");
        assert_eq!(
            errs("def f() -> int:\n    try:\n        return boom(1)\n    except Oops:\n        return boom(2)\n"),
            ["`boom` can raise `Oops`, which `f` doesn't declare"]
        );
        // nothing raises
        assert_eq!(
            errs("def f() -> int:\n    try:\n        return 1\n    except:\n        return 0\n"),
            ["nothing in this `try` can raise"]
        );
        // pattern errors
        assert_eq!(
            errs("def f() -> int:\n    try:\n        return boom(1)\n    except Bad:\n        return 0\n"),
            ["`Bad` is never raised in this `try`"]
        );
        assert_eq!(
            errs("def f() -> int:\n    try:\n        return boom(1)\n    except Missing:\n        return 0\n"),
            ["no error raised in this `try` has a case `Missing`"]
        );
        assert_eq!(
            errs("def g() -> int raises Bad | Other:\n    if 1 > 0:\n        raise Bad.Gone\n    raise Other.Weird\n\ndef f() -> int:\n    try:\n        return g()\n    except Locked:\n        return 0\n    except _:\n        return 1\n"),
            ["`Locked` is a case of both `Bad` and `Other`"]
        );
        assert_eq!(
            errs("def f() -> int:\n    try:\n        return boom(1)\n    except Oops:\n        return 0\n    except:\n        return 1\n"),
            ["this `except` can never run"]
        );
        assert_eq!(
            errs("def f() -> int:\n    try:\n        return multi(1)\n    except e:\n        return 0\n"),
            ["`e` would be `Bad` or `Oops`; a name can hold only one type"]
        );
        assert_eq!(
            errs("def f() -> int:\n    try:\n        return boom(1)\n    except (Oops, Oops):\n        return 0\n"),
            ["an `except` pattern must match an error: a type, one of its cases, or `_`"]
        );
    }

    #[test]
    fn one_line_except_on_raising_calls() {
        errs_ok("def f() -> int raises Oops:\n    n = boom(1) except e:\n        raise e\n    return n\n");
        errs_ok("def f() -> int:\n    n = boom(1) except:\n        return 0\n    return n\n");
        errs_ok("def f() -> int:\n    n = multi(1) except _:\n        return 0\n    return n\n");
        assert_eq!(
            errs("def f() -> int:\n    n = multi(1) except e:\n        return 0\n    return n\n"),
            ["`e` would be `Bad` or `Oops`; a name can hold only one type"]
        );
        assert_eq!(
            errs("def f() -> int:\n    n = boom(1) except:\n        print(1)\n    return n\n"),
            ["the `except` block must leave the function"]
        );
        // errors take precedence over the optional
        errs_ok("def opt(n: int) -> int | None raises Oops:\n    raise Oops(message=\"x\")\n\ndef f() -> int:\n    a = opt(1) except: return 0\n    b = a except: return 1\n    return b\n");
        // a bare raise doesn't work in the handler of a None
        assert_eq!(
            errs("def g(x: int | None) -> int raises Oops:\n    v = x except:\n        raise\n    return v\n"),
            ["a bare `raise` only works inside an `except` block"]
        );
    }

    const RULES: &str = "record Bad:\n    what: str\n\nrecord Fail:\n    why: str\n\ncontract Rule[S, E]:\n    def check(s: S) -> bool raises E | Bad\n\nmodule Strict implements Rule[int, Fail]:\n    def check(s: int) -> bool raises Fail | Bad:\n        if s > 0:\n            raise Fail(why=\"x\")\n        raise Bad(what=\"x\")\n\nmodule Calm implements Rule[int, None]:\n    def check(s: int) -> bool raises Bad:\n        raise Bad(what=\"x\")\n\nmodule Same implements Rule[int, Bad]:\n    def check(s: int) -> bool raises Bad:\n        raise Bad(what=\"x\")\n\ndef run[S, E](r: Rule[S, E], x: S) -> bool raises E | Bad:\n    return r.check(x)\n\n";

    fn typed_of(src: &str) -> Typed {
        let out = parse(FileId(0), src);
        let syntax: Vec<Span> = out.diagnostics.iter().map(|d| d.span).collect();
        crate::sema::analyze(&out.module, src, &syntax).0
    }

    fn raised(src: &str, needle: &str) -> Option<Vec<String>> {
        let at = src.find(needle).unwrap();
        let t = typed_of(src);
        t.raising_calls
            .iter()
            .find(|(sp, _)| sp.start == at)
            .map(|(_, v)| v.iter().map(|x| x.to_string()).collect())
    }

    #[test]
    fn error_parameter_sets_substitute_and_dedupe() {
        // `E | Bad` at `E := Fail` has both; at `E := Bad` it has one.
        let src = format!("{RULES}def a(x: int) -> bool raises Fail | Bad:\n    return run(Strict, x)\n\ndef b(x: int) -> bool raises Bad:\n    return run(Same, x)\n");
        ok(&src);
        assert_eq!(raised(&src, "run(Strict, x)").unwrap(), ["Fail", "Bad"]);
        assert_eq!(raised(&src, "run(Same, x)").unwrap(), ["Bad"]);
        // `E := None` leaves `Bad` and records no silent call here.
        let src = format!("{RULES}def c(x: int) -> bool raises Bad:\n    return run(Calm, x)\n");
        ok(&src);
        assert_eq!(raised(&src, "run(Calm, x)").unwrap(), ["Bad"]);
    }

    #[test]
    fn error_parameter_none_makes_a_silent_call() {
        let src = "record Fail:\n    why: str\n\ncontract Rule[S, E]:\n    def check(s: S) -> bool raises E\n\nmodule Calm implements Rule[int, None]:\n    def check(s: int) -> bool:\n        return True\n\ndef run[S, E](r: Rule[S, E], x: S) -> bool raises E:\n    return r.check(x)\n\ndef main() -> None:\n    print(run(Calm, 1))\n";
        ok(src);
        let at = src.find("run(Calm, 1)").unwrap();
        let t = typed_of(src);
        assert!(t.silent_calls.iter().any(|sp| sp.start == at));
        assert!(!t.raising_calls.keys().any(|sp| sp.start == at));
    }

    #[test]
    fn generic_error_type_listed_twice() {
        assert_eq!(
            errs("record P[T]:\n    v: T\ndef f() -> int raises P[int] | P[int]:\n    raise P(v=1)\n"),
            ["`P[int]` is listed twice in `raises`"]
        );
        // Different instantiations are different types.
        errs_ok("record P[T]:\n    v: T\ndef f(b: bool) -> int raises P[int] | P[str]:\n    if b:\n        raise P(v=1)\n    raise P(v=\"x\")\n");
    }

    #[test]
    fn contract_raises() {
        let c = "contract Source:\n    def read(n: int) -> int raises Oops\n\nmodule Raiser implements Source:\n    def read(n: int) -> int raises Oops:\n        raise Oops(message=\"x\")\n\nmodule Plain implements Source:\n    def read(n: int) -> int:\n        return n\n\n";
        errs_ok(&format!(
            "{c}def f(s: Source) -> int raises Oops:\n    return s.read(1)\n"
        ));
        assert_eq!(
            errs(&format!(
                "{c}def f(s: Source) -> int:\n    return s.read(1)\n"
            )),
            ["`s.read` can raise `Oops`, which `f` doesn't declare"]
        );
        // a direct call uses the implementation's own set
        errs_ok(&format!("{c}def f() -> int:\n    return Plain.read(1)\n"));
        assert_eq!(
            errs("contract Source:\n    def read(n: int) -> int\n\nmodule Raiser implements Source:\n    def read(n: int) -> int raises Oops:\n        raise Oops(message=\"x\")\n"),
            ["`Raiser.read` can raise `Oops`, which `Source.read` doesn't declare"]
        );
    }

    // ----- functions as values --------------------------------------------

    const FNS: &str = "record Student:\n    name: str\n    total: float\n\n    def average(self) -> float:\n        return self.total / 2.0\n\nrecord Oops:\n    message: str\n\ndef inc(x: int) -> int:\n    return x + 1\n\ndef boom(x: int) -> int raises Oops:\n    raise Oops(message=\"x\")\n\ndef first[T](xs: list[T]) -> T | None:\n    return xs.find(fn(x) => True)\n\n";

    fn fns(body: &str) -> Vec<String> {
        diags(&format!("{FNS}{body}"))
    }

    fn fns_ok(body: &str) {
        let d = fns(body);
        assert!(d.is_empty(), "{d:?}\n{body}");
    }

    #[test]
    fn lambdas_take_their_types_from_the_context() {
        fns_ok("def f() -> int:\n    g: fn(int) -> int = fn(x) => x + 1\n    return g(1)\n");
        fns_ok("def twice(g: fn(int) -> int, x: int) -> int:\n    return g(g(x))\ndef f() -> int:\n    return twice(fn(x) => x * 2, 3)\n");
        fns_ok("def f() -> fn(int) -> int:\n    return fn(x) => x + 1\n");
        fns_ok("def f(xs: list[int]) -> list[int]:\n    return xs.map(fn(x) => x + 1)\n");
        // Written types, and a declared result.
        fns_ok("def f() -> int:\n    g = fn(x: int) -> int => x + 1\n    return g(1)\n");
        // A result that coerces.
        fns_ok("def f() -> int | None:\n    g = fn(x: int) -> int | None => x\n    return g(1)\n");
        assert_eq!(
            fns("def f() -> int:\n    g = fn(x) => x + 1\n    return g(1)\n"),
            ["can't tell the type of the lambda parameter `x`"]
        );
        assert_eq!(
            fns("def f() -> None:\n    g: fn(int) -> int = fn(x: str) => 1\n"),
            ["`x` is declared `str`, but this function is called with `int`"]
        );
        assert_eq!(
            fns("def f() -> None:\n    g: fn(int) -> int = fn(x, y) => x\n"),
            ["this lambda takes 2 parameters, but `fn(int) -> int` takes 1"]
        );
        assert_eq!(
            fns("def f() -> None:\n    g: int = fn(x: int) => x\n"),
            ["expected `int`, found a function"]
        );
        assert_eq!(
            fns("def f() -> None:\n    g: fn(int) -> int = fn(x) => \"a\"\n"),
            ["expected `int`, found `str`"]
        );
    }

    #[test]
    fn lambda_parameters_follow_the_binding_rules() {
        assert_eq!(
            fns("def f(s: int) -> list[int]:\n    return [1].map(fn(s) => s)\n"),
            ["`s` is already bound"]
        );
        // `_` binds nothing, and parameters are never reported unused.
        fns_ok("def f() -> list[int]:\n    return [1, 2].map(fn(_) => 0)\n");
        fns_ok("def f() -> list[int]:\n    return [1, 2].map(fn(x) => 0)\n");
    }

    #[test]
    fn lambdas_infer_what_they_raise() {
        fns_ok(
            "def f(xs: list[int]) -> list[int] raises Oops:\n    return xs.map(fn(x) => boom(x))\n",
        );
        fns_ok("def f(xs: list[int]) -> list[int] raises Oops:\n    return xs.map(boom)\n");
        // A list method raises what its callback raises: nothing here.
        fns_ok("def f(xs: list[int]) -> list[int]:\n    return xs.map(fn(x) => x + 1)\n");
        assert_eq!(
            fns("def f(xs: list[int]) -> list[int]:\n    return xs.map(boom)\n"),
            ["`xs.map` can raise `Oops`, which `f` doesn't declare"]
        );
        assert_eq!(
            fns("def f(xs: list[int]) -> list[int]:\n    return xs.map(fn(x) => boom(x))\n"),
            ["`xs.map` can raise `Oops`, which `f` doesn't declare"]
        );
        // Where a function type is expected, the lambda may raise only what it allows.
        assert_eq!(
            fns("def call(f: fn(int) -> int) -> int:\n    return f(1)\ndef g() -> int:\n    return call(fn(x) => boom(x))\n"),
            ["`boom` can raise `Oops`, which `fn(int) -> int` doesn't allow"]
        );
        fns_ok("def call(f: fn(int) -> int raises Oops) -> int raises Oops:\n    return f(1)\ndef g() -> int raises Oops:\n    return call(fn(x) => boom(x))\n");
        // Raising less is fine.
        fns_ok("def call(f: fn(int) -> int raises Oops) -> int raises Oops:\n    return f(1)\ndef g() -> int raises Oops:\n    return call(inc)\n");
        assert_eq!(
            fns("def call(f: fn(int) -> int) -> int:\n    return f(1)\ndef g() -> int:\n    return call(boom)\n"),
            ["expected `fn(int) -> int`, found `fn(int) -> int raises Oops`"]
        );
        // Calling a function value that raises.
        assert_eq!(
            fns("def call(f: fn(int) -> int raises Oops) -> int:\n    return f(1)\n"),
            ["`f` can raise `Oops`, which `call` doesn't declare"]
        );
    }

    #[test]
    fn functions_and_methods_are_values() {
        fns_ok("def f(xs: list[Student]) -> list[float]:\n    return xs.map(Student.average)\n");
        fns_ok("def f() -> list[int]:\n    return [1].map(inc)\n");
        fns_ok("def f() -> fn(int) -> int:\n    return inc\n");
        assert_eq!(
            fns("def f() -> None:\n    g = first\n"),
            ["`first` is generic, so it can't be used as a value yet"]
        );
        assert_eq!(
            fns("def f() -> None:\n    g = len\n"),
            ["`len` is a built-in function, which can't be used as a value"]
        );
        let d = fns("def f(s: Student) -> None:\n    g = s.average\n");
        assert_eq!(d, ["`average` is a method; call it with `s.average(...)`"]);
    }

    #[test]
    fn function_values_are_called_by_position() {
        fns_ok("def f(g: fn(int) -> int) -> int:\n    return g(1)\n");
        fns_ok("def adder(n: int) -> fn(int) -> int:\n    return fn(x) => x + n\ndef f() -> int:\n    return adder(1)(2)\n");
        fns_ok(
            "record R:\n    check: fn(int) -> bool\ndef f(r: R) -> bool:\n    return r.check(1)\n",
        );
        fns_ok("def f(g: (fn(int) -> int) | None) -> int:\n    if g is not None:\n        return g(1)\n    return 0\n");
        assert_eq!(
            fns("def f(g: fn(int) -> int) -> int:\n    return g(1, 2)\n"),
            ["`g` takes 1 argument, but 2 were given"]
        );
        assert_eq!(
            fns("def f(g: fn(int) -> int) -> int:\n    return g(x=1)\n"),
            ["a function value takes its arguments by position"]
        );
        assert_eq!(
            fns("def f(g: fn(int) -> int) -> int:\n    return g(\"a\")\n"),
            ["expected `int`, found `str`"]
        );
        assert_eq!(
            fns("def f(g: (fn(int) -> int) | None) -> int:\n    return g(1)\n"),
            ["`g` might be `None`"]
        );
        assert_eq!(
            fns("def f(n: int) -> int:\n    return n(1)\n"),
            ["`n` is `int`, not a function"]
        );
    }

    #[test]
    fn function_values_are_not_eq() {
        assert_eq!(
            fns("def f() -> bool:\n    return inc == inc\n"),
            ["`==` doesn't work on `fn(int) -> int`"]
        );
        assert_eq!(
            fns("def f() -> bool:\n    return inc in [inc]\n"),
            ["`in` needs an `Eq` element type, but `list[fn(int) -> int]` isn't `Eq`"]
        );
        assert_eq!(
            fns("def f() -> None:\n    print(inc)\n"),
            ["a `fn(int) -> int` value can't be printed"]
        );
    }

    #[test]
    fn list_method_types() {
        let t = typed(&format!(
            "{FNS}def f(xs: list[int]) -> None:\n    a = xs.map(fn(x) => float(x))\n    b = xs.filter(fn(x) => x > 1)\n    c = xs.fold(\"\", fn(acc, x) => acc + str(x))\n    d = xs.sorted()\n    e = xs.sorted(key=fn(x) => -x)\n    g = xs.any(fn(x) => x > 1)\n    h = xs.all(fn(x) => x > 1)\n    i = xs.find(fn(x) => x > 1)\n    print(len(a) + len(b) + len(d) + len(e))\n    print(c)\n    print(g and h)\n    print(i)\n"
        ));
        let ty = |name: &str| {
            let i = t.res.locals.iter().position(|l| l.name == name).unwrap();
            t.local_types[i].to_string()
        };
        assert_eq!(ty("a"), "list[float]");
        assert_eq!(ty("b"), "list[int]");
        assert_eq!(ty("c"), "str");
        assert_eq!(ty("d"), "list[int]");
        assert_eq!(ty("e"), "list[int]");
        assert_eq!(ty("g"), "bool");
        assert_eq!(ty("h"), "bool");
        assert_eq!(ty("i"), "int | None");
    }

    #[test]
    fn list_method_errors() {
        let body = |m: &str| {
            format!("def f(xs: list[int], ss: list[Student]) -> None:\n    r = {m}\n    print(r)\n")
        };
        assert_eq!(
            fns(&body("xs.filter(fn(x) => x + 1)")),
            [
                "expected `bool`, found `int`",
                "a `list[int]` value can't be printed"
            ]
        );
        assert_eq!(
            fns(&body("ss.sorted(key=fn(s) => s)")),
            ["`sorted` can't order keys of type `Student`"]
        );
        assert_eq!(
            fns(&body("xs.sorted(fn(x) => x)")),
            ["`sorted` takes its key by name: `xs.sorted(key=...)`"]
        );
        assert_eq!(
            fns(&body("xs.sorted(key=fn(x) => x, reverse=True)")),
            ["`sorted` has no parameter named `reverse`"]
        );
        assert_eq!(
            fns(&body("ss.sorted()")),
            ["`sorted()` can't order `Student` values; pass `key=`"]
        );
        assert_eq!(
            fns(&body("xs.sort()")),
            ["a `list[int]` has no method `sort`"]
        );
        assert_eq!(
            fns(&body("xs.fold(fn(a, x) => a)")),
            ["`fold` takes 2 arguments (a starting value and a function), but 1 was given"]
        );
        assert_eq!(
            fns(&body("xs.map(3)")),
            ["`map` takes a function, but this is `int`"]
        );
        assert_eq!(
            fns(&body("xs.map(Student.average)")),
            ["`map` calls this function with a `int`, but it takes a `Student`"]
        );
        // Ordered key types.
        fns_ok("record Rank(int)\ndef f(xs: list[int]) -> None:\n    a = xs.sorted(key=fn(x) => (x, \"a\", 1.5, Rank(x)))\n    print(len(a))\n");
        assert_eq!(
            fns("def f(xs: list[int]) -> None:\n    a = xs.sorted(key=fn(x) => x > 1)\n    print(len(a))\n"),
            ["`sorted` can't order keys of type `bool`"]
        );
        assert_eq!(
            fns("def f(xs: list[int | None]) -> None:\n    a = xs.sorted()\n    print(len(a))\n"),
            ["`sorted()` can't order `int | None` values; pass `key=`"]
        );
    }

    #[test]
    fn fold_takes_its_accumulator_from_the_expected_type() {
        fns_ok("def f(xs: list[int]) -> int | None:\n    best: int | None = xs.fold(None, fn(acc, x) => x)\n    return best\n");
        // Without one it is the starting value's type.
        assert_eq!(
            fns("def f(xs: list[int]) -> None:\n    best = xs.fold(None, fn(acc, x) => x)\n    print(len(xs))\n"),
            ["expected `None`, found `int`"]
        );
        fns_ok(
            "def f(xs: list[float]) -> float:\n    return xs.fold(0.0, fn(acc, x) => acc + x)\n",
        );
    }

    #[test]
    fn generic_functions_take_function_arguments() {
        let g = "def apply_all[T, U](xs: list[T], g: fn(T) -> U) -> list[U]:\n    return xs.map(g)\ndef try_all[E](xs: list[int], g: fn(int) -> int raises E) -> list[int] raises E:\n    return xs.map(g)\n";
        // The lambda's parameter type comes from the other argument.
        fns_ok(&format!(
            "{g}def f() -> list[str]:\n    return apply_all([1, 2], fn(x) => str(x))\n"
        ));
        // `E` is `None` for a callback that raises nothing, so no `raises`.
        fns_ok(&format!(
            "{g}def f() -> list[int]:\n    return try_all([1], fn(x) => x + 1)\n"
        ));
        fns_ok(&format!(
            "{g}def f() -> list[int] raises Oops:\n    return try_all([1], boom)\n"
        ));
        assert_eq!(
            fns(&format!(
                "{g}def f() -> list[int]:\n    return try_all([1], boom)\n"
            )),
            ["`try_all` can raise `Oops`, which `f` doesn't declare"]
        );
        // Nothing determines `T`.
        assert_eq!(
            fns(&format!(
                "{g}def f() -> None:\n    a = apply_all([], fn(x) => 1)\n    print(len(a))\n"
            )),
            ["can't tell the type of the lambda parameter `x`"]
        );
    }

    #[test]
    fn lambdas_at_the_top_level() {
        fns_ok("DOUBLE: fn(int) -> int = fn(x) => x * 2\ndef f() -> int:\n    return DOUBLE(2)\n");
        fns_ok("DOUBLE = fn(x: int) => x * 2\ndef f() -> int:\n    return DOUBLE(2)\n");
        // A top-level lambda may raise: the error is part of its type.
        fns_ok("BAD = fn(x: int) => boom(x)\n");
    }
}
