//! The bidirectional type checker, with narrowing, and the discard rule.
//!
//! Output is a set of side tables keyed by node spans ([`Typed`]). Every
//! expression node has a distinct span (a parent's span always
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

mod builtins;
mod calls;
mod decls;
mod exprs;
mod helpers;
mod stmts;
mod types;

pub(crate) const REPEAT_NOTE: &str = "`*` repeats a `str` by an `int`: `\"-\" * 20`";

use std::collections::{HashMap, HashSet};

use crate::constructs::operators::UnaryOp;
use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::infer::*;
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::resolve::{
    did_you_mean, Builtin, FuncId, Item, LocalId, LocalKind, Res, Resolution,
};
use crate::pipeline::sema::typed::*;
use crate::pipeline::sema::types::{is_subtype, join, optional, DefId, Type, TypeParamId};
use crate::pipeline::sema::Srcs;
pub(crate) use crate::pipeline::tree::{
    bin_op, cases, head_span, implemented, int_value, is_bare, kw_span, member_name, relation,
    strip_parens, type_name, unary_op, v, Kind, Node,
};

/// `syntax_errors` are the positions of the parser's diagnostics: the flow
/// analyses (unreachable code, missing `return`) skip any function that
/// contains one, because parser recovery can drop or join statements and
/// make paths look different from what was written.
pub fn check<'a>(
    tree: &'a [Node],
    src: Srcs<'a>,
    res: Resolution,
    syntax_errors: &'a [Span],
) -> (Typed, Vec<Diagnostic>) {
    super::types::set_qualified_names(res.qualified_type_names(tree));
    let mut c = Checker {
        tree,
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
        outside_fn: "a top-level value",
        lend_ok: None,
        lend_cleanup: HashSet::new(),
        in_cleanup: false,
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
    c.checked_records();
    c.contracts();
    c.macro_decls();
    c.type_contracts();
    c.error_params();
    c.field_defaults();
    for i in 0..c.typed.res.func_locs.len() {
        let f = FuncId(i as u32);
        let decl = c.typed.res.func_parts(tree, f);
        c.decl(f, decl);
    }
    c.member_value_cycles();
    c.nested_optionals();
    c.finish_errors();
    c.stub_uses();
    let mut error_types: Vec<Type> = c.error_set.iter().cloned().collect();
    error_types.sort_by_key(|t| (t.def_id(), t.to_string()));
    c.typed.error_types = error_types;
    c.close_loc_fns();
    (c.typed, c.diags)
}

/// A narrowable path: a local, or a chain of stored fields (or wrapped
/// `.value`s) starting at one. Properties are never part of a path.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Path {
    root: LocalId,
    fields: Vec<String>,
}

/// Narrowing facts: these paths have these (non-optional) types.
pub(crate) type Facts = Vec<(Path, Type)>;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum AliasState {
    Todo,
    Active,
    Done,
}

/// What one function's body raises and calls, in terms of its own type
/// parameters.
#[derive(Default)]
pub(crate) struct FnErrs {
    /// Error types mentioning type parameters.
    pub(crate) open: Vec<Type>,
    /// Calls with type arguments (the callee and its parameters' bindings).
    pub(crate) calls: Vec<(FuncId, Vec<(TypeParamId, Type)>)>,
}

pub(crate) struct FuncCtx {
    pub(crate) name: String,
    pub(crate) name_span: Span,
    pub(crate) ret: Type,
    pub(crate) ret_span: Option<Span>,
    pub(crate) raises: Vec<Type>,
    pub(crate) raises_spans: Vec<Span>,
    /// Declared error types something in the body can raise.
    pub(crate) used: HashSet<Type>,
    pub(crate) is_main: bool,
    /// The `raises` clause is fixed elsewhere (contract hook, inherited).
    pub(crate) exempt: bool,
    /// The body calls something whose signature is unknown, which may raise.
    pub(crate) unsure: bool,
    /// `Some(true)` for a lending `def`, `Some(false)` when `lends` is
    /// written where it isn't allowed, `None` otherwise.
    pub(crate) lends: Option<bool>,
}

/// Where an expected type came from, for mismatch messages.
pub(crate) enum Ctx<'a> {
    Arg {
        func: &'a str,
        param: &'a ParamSig,
    },
    Field {
        record: &'a str,
        field: &'a FieldInfo,
    },
    Return,
    /// The value of a `yield`.
    Yield,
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

pub(crate) struct Checker<'a> {
    pub(crate) tree: &'a [Node],
    pub(crate) srcs: Srcs<'a>,
    pub(crate) syntax_errors: &'a [Span],
    /// Whether the current function contains a syntax error. Parser
    /// recovery may have dropped an `is None` check, so "might be `None`"
    /// is not reported there.
    pub(crate) damaged: bool,
    /// Expression statements of unknown type (see [`flow`]).
    pub(crate) unknown_stmts: HashSet<Span>,
    pub(crate) typed: Typed,
    pub(crate) diags: Vec<Diagnostic>,
    /// Narrowing facts in force, innermost last. Blocks truncate it on exit.
    pub(crate) narrow: Facts,
    pub(crate) func: Option<FuncCtx>,
    /// What stands in place of a function while `func` is `None`.
    pub(crate) outside_fn: &'static str,
    /// The one call that may lend: the call of a `with` or of a
    /// `return g(...)` in a lending function.
    pub(crate) lend_ok: Option<Span>,
    /// Statements of the current lending function that run after its `yield`.
    pub(crate) lend_cleanup: HashSet<Span>,
    /// The statement being checked runs after the `yield`.
    pub(crate) in_cleanup: bool,
    /// Top-level values whose type inference has started.
    value_started: HashSet<FuncId>,
    /// `x = <T | None>` bindings already reported as used without handling
    /// `None`; later uses stay quiet.
    none_reported: HashSet<LocalId>,
    /// Progress of expanding each type alias (indexed by [`DefId`]).
    pub(crate) alias_state: Vec<AliasState>,
    /// The next generic parameter id.
    next_param: u32,
    /// The generic parameters in scope while lowering annotations.
    pub(crate) tparams: Vec<(String, Type)>,
    /// The expected type of the expression `synth` is about to check, set
    /// by `check` for constructor calls to infer their type arguments from.
    pub(crate) hint: Option<Type>,
    /// `hint` as seen by the expression being synthesized.
    pub(crate) cur_hint: Option<Type>,
    /// Error sites collected by the enclosing `try` bodies and one-line
    /// `except` expressions of the current function, innermost last.
    pub(crate) frames: Vec<Vec<crate::constructs::errors::raises::Raised>>,
    /// The error types the enclosing handler blocks are handling (for a
    /// bare `raise`); `None` for a handler of a `None`.
    pub(crate) handlers: Vec<Option<Vec<Type>>>,
    /// A pattern in an `except` arm was a syntax error.
    pub(crate) pat_broken: bool,
    pub(crate) error_set: HashSet<Type>,
    /// Whether `error_params` is final, so error arguments can be checked
    /// as types are lowered.
    pub(crate) errors_ready: bool,
    /// Lowering type declarations (fields), not function signatures.
    pub(crate) in_types: bool,
    /// The function whose body is being checked.
    pub(crate) cur_fn: Option<FuncId>,
    /// The error types and generic calls of each function body, for
    /// [`Checker::finish_errors`].
    pub(crate) fn_errs: HashMap<FuncId, FnErrs>,
    /// Type arguments at (maybe) error positions seen before then.
    pub(crate) pending_error_args: Vec<(DefId, Vec<Type>, Vec<Span>, bool)>,
    /// Spans of type arguments already checked.
    pub(crate) error_args_seen: HashSet<Span>,
    /// The substitution of the contract a hook call went through, by call.
    pub(crate) hook_maps: HashMap<Span, Vec<(TypeParamId, Type)>>,
}

pub(crate) const NO_TRUTHINESS: &str =
    "Ouro has no truthiness: conditions and `and`/`or`/`not` operands must be `bool`";

/// `` a `str` `` / `` an `int` `` / `` an `Invoice` ``.
/// The note for a method call on a built-in type: the free function that
/// does the job, when there is one.
pub(crate) fn builtin_method_note(t: &Type, method: &str) -> String {
    if matches!(t, Type::List(_)) && method == "append" {
        return "lists are immutable; build a new list with `xs + [x]`".into();
    }
    if matches!(t, Type::Date) && matches!(method, "weekday" | "year" | "month" | "day") {
        let like = if method == "year" { "month" } else { "year" };
        return format!("`{method}` is a field, like `{like}`: write `d.{method}`");
    }
    if matches!(t, Type::Str) {
        return "`str` has the methods `contains`, `startswith`, `endswith`, `find`, `lower`, `upper`, `strip`, `chars`, `split`, `join`, `replace`, `removeprefix` and `removesuffix`".into();
    }
    match method {
        "join" => "`join` is a method of the separator: `\", \".join(parts)`".into(),
        "split" | "strip" | "chars" => {
            format!("`{method}` is a method of `str`: `s.{method}(...)`")
        }
        "len" => "Ouro has no methods on built-in types; call the function `len(x)`".into(),
        _ => "Ouro has no methods on built-in types".into(),
    }
}

pub(crate) fn article(t: &Type) -> String {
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

impl Checker<'_> {
    /// `float` or `int`, when `found` and `expected` are those two.
    pub(crate) fn conversion(&self, found: &Type, expected: &Type) -> Option<&'static str> {
        let (t, e) = (&self.typed, expected.without_none());
        if t.is_int(found) && t.is_float(e) {
            Some("float")
        } else if t.is_float(found) && t.is_int(e) {
            Some("int")
        } else {
            None
        }
    }

    pub(crate) fn contains_float(&self, t: &Type) -> bool {
        match t {
            _ if self.typed.is_float(t) => true,
            Type::Optional(t) | Type::List(t) => self.contains_float(t),
            Type::Dict(k, v) => self.contains_float(k) || self.contains_float(v),
            Type::Tuple(ts) | Type::Union(ts) => ts.iter().any(|t| self.contains_float(t)),
            _ => false,
        }
    }
}

/// Whether a field default is a constant: a literal (a number may be
/// negated) or `None`.
pub(crate) fn is_constant(e: v::Expr) -> bool {
    match e {
        v::Expr::Int(_)
        | v::Expr::Float(_)
        | v::Expr::Str(_)
        | v::Expr::Bool(_)
        | v::Expr::NoneLit(_) => true,
        v::Expr::Unary(u) if unary_op(u) == UnaryOp::Neg => matches!(
            strip_parens(u.operand()),
            v::Expr::Int(_) | v::Expr::Float(_)
        ),
        v::Expr::Paren(p) => is_constant(p.inner()),
        _ => false,
    }
}

/// A lambda, maybe in parentheses.
pub(crate) fn is_lambda(e: v::Expr) -> bool {
    matches!(strip_parens(e), v::Expr::Lambda(_))
}

/// `[]`, maybe in parentheses.
pub(crate) fn is_empty_list(e: v::Expr) -> bool {
    matches!(strip_parens(e), v::Expr::List(l) if l.items().len() == 0)
}

/// Whether a function type is inside `t`.
pub(crate) fn contains_fn(t: &Type) -> bool {
    match t {
        Type::Fn { .. } => true,
        Type::Optional(t) | Type::List(t) => contains_fn(t),
        Type::Dict(k, v) => contains_fn(k) || contains_fn(v),
        Type::Tuple(ts) | Type::Union(ts) => ts.iter().any(contains_fn),
        Type::Named(_, _, args) => args.iter().any(contains_fn),
        _ => false,
    }
}

pub(crate) const FN_EQ_NOTE: &str = "functions can't be compared: there is no way to tell whether two functions do the same thing; compare the results of calling them instead";

#[cfg(test)]
pub(crate) mod tests;
