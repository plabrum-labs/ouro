//! The side tables the checker produces, keyed by AST spans, that codegen and
//! the editor read.

use std::collections::{HashMap, HashSet};

use crate::driver::span::{FileId, Span};
use crate::pipeline::sema::exhaust::TPat;
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::resolve::{FuncId, Resolution};
use crate::pipeline::sema::types::{optional, DefId, Type, TypeParamId};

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
    /// `Record.field` outside a call: a `Field[Record, T]` for the field's
    /// record and index.
    FieldRef(DefId, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatePart {
    Year,
    Month,
    Day,
    Weekday,
}

/// What a call does, when it isn't a plain function or built-in call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallKind {
    /// `Invoice(id=..., ...)`
    Construct(DefId),
    /// `InvoiceId("inv-1")`
    Wrap(DefId),
    /// `inv.m(x)` (`receiver`) or `Invoice.m(inv, x)`.
    Method { func: FuncId, receiver: bool },
    /// `replace(inv, f=v)` on a record.
    Replace(DefId),
    /// `session.add(...)`, `session.update(...)` or `session.delete(...)` on
    /// the `orm` library's `Session`, on rows of this model.
    Session(crate::constructs::orm::session::SessionOp, DefId),
    /// `q.where(...)` and the other methods of an `orm` `Query`: the model
    /// of the query, unless it was narrowed to one column by `select`.
    Query(crate::constructs::orm::query::QueryOp, Option<DefId>),
    /// `Date.of(y, m, d)`
    DateOf,
    /// `DateTime.of(y, mo, d, h, mi, s, offset_minutes)`
    DateTimeOf,
    /// `Shape.Circle(radius=2.0)`: case `.1` of enum `.0` with a payload.
    Variant(DefId, usize),
    /// `X.hook(args)` where module `X` defines `hook` itself: a direct call.
    ImplHook(FuncId),
    /// `rule.hook(args)`, `X.hook(args)` (a default `X` doesn't override)
    /// or `Self.hook(args)`: the call goes through the contract value.
    Hook,
    /// `x.hook(args)` with `x: T`, or `T.hook(args)`, through the bound
    /// `T: contract`.
    BoundHook {
        hook: FuncId,
        contract: DefId,
        args: Vec<Type>,
        tparam: String,
        receiver: bool,
    },
    /// `x.hook(args)` where an implementation outside `x`'s type gives it
    /// the hook (`5.sql_value()`).
    TypeHook {
        hook: FuncId,
        contract: DefId,
        args: Vec<Type>,
    },
    /// `f(x)` where `f` is a function value (a local, a field, a call
    /// result).
    FnValue,
    /// `xs.map(f)` and the other list methods.
    ListMethod(ListMethod),
    /// `d.get(k)`, `d.set(k, v)` and the other `dict` methods.
    DictMethod(DictMethod),
    /// `s.contains(x)` and the other `str` methods.
    StrMethod(StrMethod),
}

/// An operator whose left operand's type defines it through a contract
/// (`Lt[O, R]`): the call codegen makes.
#[derive(Clone, Debug)]
pub struct OperatorCall {
    pub contract: DefId,
    pub args: Vec<Type>,
    pub hook: &'static str,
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

/// The methods of `dict[K, V]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DictMethod {
    Get,
    Set,
    Without,
    Keys,
    Values,
    Items,
}

impl DictMethod {
    pub fn from_name(name: &str) -> Option<DictMethod> {
        Some(match name {
            "get" => DictMethod::Get,
            "set" => DictMethod::Set,
            "without" => DictMethod::Without,
            "keys" => DictMethod::Keys,
            "values" => DictMethod::Values,
            "items" => DictMethod::Items,
            _ => return None,
        })
    }

    /// The parameter names; a key is `k` and a value `v`.
    pub fn params(self) -> &'static [&'static str] {
        match self {
            DictMethod::Get | DictMethod::Without => &["k"],
            DictMethod::Set => &["k", "v"],
            DictMethod::Keys | DictMethod::Values | DictMethod::Items => &[],
        }
    }
}

/// The methods of `str`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrMethod {
    Contains,
    StartsWith,
    EndsWith,
    Lower,
    Upper,
    Strip,
    Chars,
    Split,
    Join,
    Replace,
    RemovePrefix,
    RemoveSuffix,
    Find,
}

impl StrMethod {
    pub fn from_name(name: &str) -> Option<StrMethod> {
        Some(match name {
            "contains" => StrMethod::Contains,
            "startswith" => StrMethod::StartsWith,
            "endswith" => StrMethod::EndsWith,
            "lower" => StrMethod::Lower,
            "upper" => StrMethod::Upper,
            "strip" => StrMethod::Strip,
            "chars" => StrMethod::Chars,
            "split" => StrMethod::Split,
            "join" => StrMethod::Join,
            "replace" => StrMethod::Replace,
            "removeprefix" => StrMethod::RemovePrefix,
            "removesuffix" => StrMethod::RemoveSuffix,
            "find" => StrMethod::Find,
            _ => return None,
        })
    }

    /// The parameter names (all `str` except `join`'s list) and the result.
    pub fn signature(self) -> (&'static [&'static str], Type) {
        let strs = Type::List(Box::new(Type::Str));
        match self {
            StrMethod::Contains | StrMethod::StartsWith | StrMethod::EndsWith => {
                (&["x"], Type::Bool)
            }
            StrMethod::Lower | StrMethod::Upper | StrMethod::Strip => (&[], Type::Str),
            StrMethod::Chars => (&[], strs),
            StrMethod::Split => (&["sep"], strs),
            StrMethod::Join => (&["parts"], Type::Str),
            StrMethod::Replace => (&["old", "new"], Type::Str),
            StrMethod::RemovePrefix => (&["prefix"], Type::Str),
            StrMethod::RemoveSuffix => (&["suffix"], Type::Str),
            StrMethod::Find => (&["x"], Type::Optional(Box::new(Type::Int))),
        }
    }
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
    /// The program builds `Syntax` values (a `quote:`, or the macro host).
    pub uses_syntax: bool,
    /// Records, enums, aliases, contracts and implementations, indexed by
    /// [`DefId`].
    pub types: Vec<TypeInfo>,
    /// Each type name in an annotation that names a declared type.
    pub type_refs: HashMap<Span, DefId>,
    /// Each `rust.T` annotation, with the type it names.
    pub rust_refs: HashMap<Span, Type>,
    /// Library functions that take a hidden trailing location.
    pub loc_fns: HashSet<FuncId>,
    /// Functions declared with `...`, and the name messages use.
    pub stubs: HashMap<FuncId, String>,
    /// Direct calls inside library functions: (caller, callee).
    pub lib_calls: Vec<(FuncId, FuncId)>,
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
    /// Generic parameters declared `T: Ord`.
    pub param_ord: HashSet<TypeParamId>,
    /// The contracts a generic parameter is bound to (`T: Model[K]`), with
    /// their type arguments.
    pub param_contracts: HashMap<TypeParamId, Vec<(DefId, Vec<Type>)>>,
    /// The contracts for types a record or enum implements, with their type
    /// arguments in terms of its own parameters (`implements Lt[V, Condition]`).
    pub type_impls: HashMap<DefId, Vec<(DefId, Vec<Type>)>>,
    /// Operators resolved to a contract hook, keyed by the operator's span.
    pub operators: HashMap<Span, OperatorCall>,
    /// The type arguments each generic call or construction was
    /// instantiated with, keyed by the call's span.
    pub instances: HashMap<Span, Vec<Type>>,
    /// The bindings of the `except` clauses: the type of the success value.
    pub excepts: HashMap<Span, ExceptKind>,
    /// Every error type used in a `raises` clause or a `raise`, sorted.
    pub error_types: Vec<Type>,
    /// Calls that can raise: the call's span to the callee's error types.
    pub raising_calls: HashMap<Span, Vec<Type>>,
    /// Constructor and wrap calls of a checked record whose explicit
    /// arguments are all constants. They don't raise; the compiler runs
    /// their `check` while compiling.
    pub const_checks: Vec<ConstCheck>,
    /// The same calls keyed by the span of the callee's name (`f` in
    /// `f(x)`, `m` in `x.m(y)`), for the editor.
    pub raising_callees: HashMap<Span, Vec<Type>>,
    /// Calls whose callee can fail in general but whose error set is empty
    /// here (an error type argument is `None`): they can't raise.
    pub silent_calls: HashSet<Span>,
    /// Calls of lending functions that are allowed: the call of a `with`, or
    /// of a `return g(...)` in a lending function.
    pub lent_calls: HashSet<Span>,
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
    /// Each `group` declaration's `load`.
    pub groups: HashMap<FuncId, crate::constructs::web::GroupInfo>,
    /// `dependencies=` layers, `Router(...)` call sites and each member's
    /// creation plan per site.
    pub deps: crate::constructs::deps::DepInfo,
    /// Each `listing` whose body returns a query: where its rows come from.
    /// Each `listing`'s `sort=` columns, in order, when it returns a query.
    pub listing_sorts: HashMap<FuncId, Vec<crate::constructs::orm::columns::ColumnRef>>,
    /// Each `listing`'s `filters=` columns with their filter kinds, in order.
    pub listing_filters: HashMap<
        FuncId,
        Vec<(
            crate::constructs::orm::columns::ColumnRef,
            crate::constructs::web::listing_filters::FilterSpec,
        )>,
    >,
    pub listing_searches: HashMap<FuncId, Vec<crate::constructs::orm::columns::ColumnRef>>,
    pub listing_sources: HashMap<FuncId, crate::constructs::web::ListingSource>,
    /// Each `model` declaration's table, id type and relationships, by the
    /// model's type.
    pub models: HashMap<DefId, crate::constructs::orm::model::ModelInfo>,
    /// Each column reference (`Post.author.name`, `Post.posted_at.desc`) in a
    /// query method's arguments, by the span of the whole reference.
    pub columns: HashMap<Span, crate::constructs::orm::columns::ColumnRef>,
    /// The relationship paths each `.load(...)` call loads, by the span of
    /// the call. Each is a `ColumnRef` whose `field` is a relationship.
    pub loads: HashMap<Span, Vec<crate::constructs::orm::columns::ColumnRef>>,
    /// Each read of a relationship on a model value (`post.author`): the
    /// span of the read, the model and the relationship's name.
    pub relation_reads: HashMap<Span, (DefId, String)>,
    /// The calls of `encode` and `decode` that leave out `names`, which then
    /// is `Names.AsWritten`.
    pub default_names: HashSet<Span>,
    /// The default of each parameter that has one, by the span of its name.
    pub param_defaults: HashMap<Span, crate::pipeline::ast::Expr>,
    /// The parameters (name, and the key in `param_defaults`) a call
    /// left out, by call span: the caller evaluates their defaults.
    pub omitted: HashMap<Span, Vec<(String, Span)>>,
    /// For a call through a function value, the argument that fills each
    /// parameter, or `None` where the parameter takes its default.
    pub value_args: HashMap<Span, Vec<Option<usize>>>,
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

/// A checked record built from constants: its `check` runs at compile time.
#[derive(Clone, Debug, PartialEq)]
pub struct ConstCheck {
    /// The whole call.
    pub span: Span,
    /// The record being built.
    pub record: DefId,
    /// The file the call is in.
    pub module: FileId,
    /// The record's name, for messages.
    pub name: String,
    /// Fields filled from their default: field name and default source text.
    pub defaults: Vec<(String, String)>,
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

    /// Whether `t` can go on the wire as JSON: scalars, dates, optionals and
    /// lists of `Json`, records and enums that implement `Json`, records
    /// wrapping a `Json` value, and type parameters. Tuples and functions
    /// are not.
    pub fn is_json(&self, t: &Type) -> bool {
        match t {
            Type::Int | Type::Float | Type::Str | Type::Bool | Type::Date | Type::DateTime => true,
            Type::Error | Type::Param(..) => true,
            Type::None | Type::Tuple(_) | Type::Union(_) | Type::Fn { .. } | Type::Rust(..) => {
                false
            }
            Type::Optional(t) | Type::List(t) => self.is_json(t),
            Type::Dict(k, v) => **k == Type::Str && self.is_json(v),
            Type::Named(id, _, args) => {
                let own = match &self.types[id.0 as usize].kind {
                    TypeKind::Record(r) => match &r.base {
                        Some(base) => self.is_json(base),
                        None => r.json.is_some(),
                    },
                    TypeKind::Enum(e) => e.json.is_some(),
                    TypeKind::Alias { .. } => true,
                    TypeKind::Contract(_) | TypeKind::Impl(_) => false,
                };
                own && args.iter().all(|a| self.is_json(a))
            }
        }
    }

    /// Whether `<` works on `t`: `int`, `float`, `str`, `Date`, `DateTime`
    /// and `T: Ord` parameters.
    pub fn is_ord(&self, t: &Type) -> bool {
        t.is_ord(&|p| self.param_ord.contains(&p))
    }

    /// Whether `print`, `str()` and f-strings accept `t`.
    pub fn is_printable(&self, t: &Type) -> bool {
        t.is_printable_with(&|p| self.param_ord.contains(&p))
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
            Type::Dict(k, v) => Type::Dict(Box::new(self.erase(k)), Box::new(self.erase(v))),
            Type::Tuple(ts) => Type::Tuple(ts.iter().map(|t| self.erase(t)).collect()),
            Type::Union(ts) => Type::Union(ts.iter().map(|t| self.erase(t)).collect()),
            Type::Fn {
                params,
                ret,
                raises,
                lends,
                keys,
            } => Type::Fn {
                params: params.iter().map(|t| self.erase(t)).collect(),
                ret: Box::new(self.erase(ret)),
                raises: raises.clone(),
                lends: *lends,
                keys: keys.clone(),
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
        let funcs = match &self.types[id.0 as usize].kind {
            TypeKind::Record(r) => &r.funcs,
            TypeKind::Enum(e) => &e.funcs,
            _ => return None,
        };
        funcs.iter().find(|(n, _)| n == name).map(|&(_, f)| f)
    }
}
