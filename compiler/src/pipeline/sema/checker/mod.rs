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

mod builtins;
mod calls;
mod decls;
mod exprs;
mod helpers;
mod stmts;
mod types;

pub(crate) const REPEAT_NOTE: &str = "`*` repeats a `str` by an `int`: `\"-\" * 20`";

use std::collections::{HashMap, HashSet};

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::infer::*;
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::resolve::{
    did_you_mean, Builtin, FuncId, Item, LocalId, LocalKind, Res, Resolution,
};
use crate::pipeline::sema::typed::*;
use crate::pipeline::sema::types::{is_subtype, join, optional, DefId, Type, TypeParamId};
use crate::pipeline::sema::Srcs;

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
        in_query: 0,
        query_models: Vec::new(),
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
        listing_ret: None,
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
        let decl = c.typed.res.func_decl(module, f);
        c.decl(f, decl);
    }
    c.resolve_dependencies();
    c.endpoint_errors();
    c.member_value_cycles(module);
    c.nested_optionals();
    c.finish_errors();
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
    pub(crate) module: &'a Module,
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
    /// How many query-method argument lists enclose the expression being
    /// checked: columns are allowed only when it is above zero.
    pub(crate) in_query: u32,
    /// The models of the queries whose method arguments are being checked,
    /// innermost last.
    pub(crate) query_models: Vec<DefId>,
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
    /// The listing being checked, and the returns seen in it.
    pub(crate) listing_ret: Option<crate::constructs::web::listing::ListingRet>,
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
        let methods = "`str` has the methods `contains`, `startswith`, `endswith` and `lower`";
        let free = match method {
            "split" => Some("split(s, sep)"),
            "join" => Some("join(parts, sep)"),
            "strip" => Some("strip(s)"),
            "chars" => Some("chars(s)"),
            _ => None,
        };
        return match free {
            Some(f) => format!("{methods}; for this, call the function `{f}`"),
            None => methods.into(),
        };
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
pub(crate) fn is_constant(e: &Expr) -> bool {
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
pub(crate) fn is_lambda(e: &Expr) -> bool {
    matches!(strip_parens(e).kind, ExprKind::Lambda(_))
}

pub(crate) fn strip_parens(e: &Expr) -> &Expr {
    match &e.kind {
        ExprKind::Paren(inner) => strip_parens(inner),
        _ => e,
    }
}

/// `[]`, maybe in parentheses.
pub(crate) fn is_empty_list(e: &Expr) -> bool {
    matches!(&strip_parens(e).kind, ExprKind::List(items) if items.is_empty())
}

/// Whether a function type is inside `t`.
pub(crate) fn contains_fn(t: &Type) -> bool {
    match t {
        Type::Fn { .. } => true,
        Type::Optional(t) | Type::List(t) => contains_fn(t),
        Type::Tuple(ts) => ts.iter().any(contains_fn),
        Type::Named(_, _, args) => args.iter().any(contains_fn),
        _ => false,
    }
}

pub(crate) const FN_EQ_NOTE: &str = "functions can't be compared: there is no way to tell whether two functions do the same thing; compare the results of calling them instead";

pub(crate) fn contains_float(t: &Type) -> bool {
    match t {
        Type::Float => true,
        Type::Optional(t) | Type::List(t) => contains_float(t),
        Type::Tuple(ts) => ts.iter().any(contains_float),
        _ => false,
    }
}

#[cfg(test)]
pub(crate) mod tests;
