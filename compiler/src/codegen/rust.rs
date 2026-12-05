//! Typed AST → Rust source, as `architecture.md` ("Lowering to Rust")
//! describes.
//!
//! Codegen runs only on a module with no errors, so it never sees
//! [`Type::Error`], `Error` nodes, or a function without a body.
//!
//! **Names.** Every Ouro name gets a prefix, so it can never be a Rust
//! keyword, collide with `main`, or start with the `__` reserved for names
//! the compiler introduces (`__FILE`, `__t0`, ...): functions become
//! `f_<name>` and locals `v_<name>`. A name with non-ASCII letters is
//! escaped (see [`mangle`]). Runtime items are always written with an
//! absolute path (`::ouro_rt::add`), so no Ouro name can shadow them.
//!
//! Enums become `e_<Name>`, a tuple struct around an `Rc` of the Rust enum
//! `d_<Name>` whose variants are `c_<Case>`; the `Rc` makes recursive enums
//! finite and clones cheap. A `match` becomes a labeled block that tries
//! each arm in order (see [`Gen::match_stmt`]).
//!
//! Records become `r_<Name>` (a tuple struct around an `Rc` of the field
//! struct `d_<Name>`), and their methods and properties associated
//! functions of `r_<Name>`, so a method name can't collide with anything.
//!
//! **Values** follow the table in `architecture.md`: `int` is `i64`, `str`
//! is `::ouro_rt::Str` (`Rc<str>`), `None` is `()`, `T | None` is
//! `Option<T>`, `list[T]` is `::ouro_rt::List<T>` (`Rc<[T]>`),
//! `tuple[A, B]` is `(A, B)`, a record is `r_<Name>`, and a record that
//! wraps a value (`record R(Base)`) is erased to `Base`; its methods and
//! properties are associated functions of an empty struct `r_<Name>`. Every use of a local or a field clones it (an `Rc`
//! increment at most).
//!
//! **Comprehensions** become one iterator chain: each `for` goes through
//! its list with `filter` for each `if` after it, and every `for` but the
//! last is a `flat_map` over the rest. Every closure is a `move` closure
//! that owns clones of the locals it uses, made just before it, so no
//! closure borrows anything and nested iterators can outlive the closure
//! call that made them.
//!
//! **Traps.** Each operation that can fail at run time gets a static
//! `::ouro_rt::Loc` with the Ouro file, line, and column of its operator.

use std::fmt::Write as _;

use crate::sema::check::{Access, CallKind, DatePart, ExceptKind, ListMethod};
use crate::sema::exhaust::{Ctor, TPat, TPatKind};
use crate::sema::flow;
use crate::sema::resolve::{Builtin, FuncId, LocalId, Res};
use crate::sema::types::{DefId, Type, TypeParamId};
use crate::sema::Typed;
use crate::span::{SourceFile, SourceMap, Span};
use crate::syntax::ast::*;

/// Generate the Rust source of a whole program (one crate root) from a
/// checked program with no errors. The path of each file is what runtime
/// errors print.
pub fn generate(module: &Module, typed: &Typed, map: &SourceMap) -> String {
    crate::stack::with_large_stack(|| generate_here(module, typed, map))
}

fn generate_here(module: &Module, typed: &Typed, map: &SourceMap) -> String {
    let mut g = Gen {
        module,
        typed,
        map,
        cur: 0,
        file: map.file(typed.res.modules[0].file),
        out: String::new(),
        indent: 0,
        tmp: 0,
        func: FuncId(0),
        tail: false,
        targets: Vec::new(),
        caught: Vec::new(),
    };
    g.program();
    g.out
}

/// Whether the program has an entry `main` (codegen needs it to make a
/// program).
pub fn has_main(typed: &Typed) -> bool {
    typed.res.main_func().is_some()
}

/// The Rust module of Ouro module `m`: unique by index.
fn module_name(typed: &Typed, m: usize) -> String {
    let name: String = typed.res.modules[m]
        .name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("m{m}_{name}")
}

/// The absolute Rust path of item `name` (already mangled) of module `m`.
fn item_path(typed: &Typed, m: usize, name: &str) -> String {
    format!("crate::{}::{name}", module_name(typed, m))
}

/// The Rust name for an Ouro name, with `prefix` (`f` or `v`).
///
/// ASCII names are `prefix_name`. Other names are `prefixu_...` with `_`
/// written as `__` and every other non-ASCII-alphanumeric character as
/// `_x<hex>x`, so two different Ouro names never meet.
pub fn mangle(prefix: &str, name: &str) -> String {
    if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return format!("{prefix}_{name}");
    }
    let mut s = format!("{prefix}u_");
    for c in name.chars() {
        match c {
            '_' => s.push_str("__"),
            c if c.is_ascii_alphanumeric() => s.push(c),
            c => {
                let _ = write!(s, "_x{:x}x", c as u32);
            }
        }
    }
    s
}

/// The Rust type for an Ouro type. A record that wraps a value is erased
/// to the value's type.
pub fn rust_type(t: &Type, typed: &Typed) -> String {
    match t {
        Type::Int => "i64".into(),
        Type::Float => "f64".into(),
        Type::Bool => "bool".into(),
        Type::Str => "::ouro_rt::Str".into(),
        Type::Date => "::ouro_rt::Date".into(),
        Type::None => "()".into(),
        Type::Optional(t) => format!("::std::option::Option<{}>", rust_type(t, typed)),
        Type::List(t) => format!("::ouro_rt::List<{}>", rust_type(t, typed)),
        Type::Tuple(ts) => {
            let ts: Vec<String> = ts.iter().map(|t| rust_type(t, typed)).collect();
            format!("({},)", ts.join(", "))
        }
        Type::Named(id, name, args) => match typed.wrapped_base(*id) {
            Some(base) => rust_type(base, typed),
            None => {
                let prefix = if typed.enum_info(*id).is_some() {
                    "e"
                } else if typed.contract(*id).is_some() {
                    "c"
                } else {
                    "r"
                };
                let path = item_path(typed, typed.res.type_module(*id), &mangle(prefix, name));
                format!("{path}{}", generics(args, typed))
            }
        },
        Type::Param(_, name) => mangle("t", name),
        Type::Fn { params, ret, .. } => format!("::ouro_rt::Func<{}>", fn_dyn(params, ret, typed)),
        Type::Error => {
            unreachable!("type `{t}` reached codegen")
        }
    }
}

/// `dyn Fn(A, B) -> Result<R, __Raised>`: every function value returns a
/// `Result`, whatever it raises, so function types that differ only in
/// `raises` share one representation.
fn fn_dyn(params: &[Type], ret: &Type, typed: &Typed) -> String {
    let ps: Vec<String> = params.iter().map(|p| rust_type(p, typed)).collect();
    format!(
        "dyn ::std::ops::Fn({}) -> ::std::result::Result<{}, crate::__Raised>",
        ps.join(", "),
        rust_type(ret, typed)
    )
}

type TMap = [(TypeParamId, Type)];

/// `t` as generic code sees it: parameters replaced without flattening, so
/// `T | None` at `T = int | None` is `Option<Option<i64>>`.
fn generic_subst(t: &Type, map: &TMap) -> Type {
    match t {
        Type::Param(id, _) => map
            .iter()
            .find(|(p, _)| p == id)
            .map_or_else(|| t.clone(), |(_, a)| a.clone()),
        Type::Optional(i) => Type::Optional(Box::new(generic_subst(i, map))),
        Type::List(i) => Type::List(Box::new(generic_subst(i, map))),
        Type::Tuple(ts) => Type::Tuple(ts.iter().map(|t| generic_subst(t, map)).collect()),
        Type::Named(id, n, args) => Type::Named(
            *id,
            n.clone(),
            args.iter().map(|t| generic_subst(t, map)).collect(),
        ),
        Type::Fn {
            params,
            ret,
            raises,
        } => Type::Fn {
            params: params.iter().map(|t| generic_subst(t, map)).collect(),
            ret: Box::new(generic_subst(ret, map)),
            raises: raises.clone(),
        },
        _ => t.clone(),
    }
}

/// Whether a value of declared type `d` differs between generic code and
/// the flattened value at instance `map`: a `T | None` with `T` optional.
fn needs_conv(d: &Type, map: &TMap) -> bool {
    match d {
        Type::Optional(i) => {
            if let Type::Param(p, _) = &**i {
                if let Some((_, a)) = map.iter().find(|(q, _)| q == p) {
                    if matches!(a, Type::Optional(_) | Type::None) {
                        return true;
                    }
                }
            }
            needs_conv(i, map)
        }
        Type::List(i) => needs_conv(i, map),
        Type::Tuple(ts) => ts.iter().any(|t| needs_conv(t, map)),
        _ => false,
    }
}

/// Convert `code`, a value of declared type `d`, between the flattened
/// value (`to_generic = false`: from generic code to outside) and the
/// generic representation, where `T | None` at an optional `T` is a nested
/// `Option<Option<..>>`. Flattening drops one layer; the other direction
/// wraps a present value in `Some`.
fn conv(code: String, d: &Type, map: &TMap, to_generic: bool, depth: usize) -> String {
    if !needs_conv(d, map) {
        return code;
    }
    let c = format!("__c{depth}");
    match d {
        Type::Optional(i) => {
            if let Type::Param(p, _) = &**i {
                match map.iter().find(|(q, _)| q == p).map(|(_, a)| a) {
                    Some(Type::Optional(_)) => {
                        return if to_generic {
                            format!(
                                "::std::option::Option::map({code}, ::std::option::Option::Some)"
                            )
                        } else {
                            format!("::std::option::Option::flatten({code})")
                        };
                    }
                    Some(Type::None) => {
                        return if to_generic {
                            format!("{{ let _: () = {code}; ::std::option::Option::None }}")
                        } else {
                            format!("{{ let _: ::std::option::Option<()> = {code}; }}")
                        };
                    }
                    _ => {}
                }
            }
            format!(
                "::std::option::Option::map({code}, |{c}| {})",
                conv(c.clone(), i, map, to_generic, depth + 1)
            )
        }
        Type::List(i) => format!(
            "::ouro_rt::List::map(&{code}, |{c}| {})",
            conv(c.clone(), i, map, to_generic, depth + 1)
        ),
        Type::Tuple(ts) => {
            let parts: Vec<String> = ts
                .iter()
                .enumerate()
                .map(|(i, t)| conv(format!("{c}.{i}"), t, map, to_generic, depth + 1))
                .collect();
            format!("{{ let {c} = {code}; ({},) }}", parts.join(", "))
        }
        _ => code,
    }
}

/// The instance map of generic type `t` (a record, enum or contract type).
fn type_map(typed: &Typed, t: &Type) -> Vec<(TypeParamId, Type)> {
    match t {
        Type::Named(id, _, args) => typed.types[id.0 as usize].instance(args),
        _ => Vec::new(),
    }
}

/// `::<A, B>` for type arguments, or nothing when there are none.
fn turbofish(args: &[Type], typed: &Typed) -> String {
    if args.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = args.iter().map(|a| rust_type(a, typed)).collect();
    format!("::<{}>", parts.join(", "))
}

/// `<A, B>` for type arguments, or nothing when there are none.
fn generics(args: &[Type], typed: &Typed) -> String {
    if args.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = args.iter().map(|a| rust_type(a, typed)).collect();
    format!("<{}>", parts.join(", "))
}

/// The parameters of contract `id` that no constant or hook mentions except
/// through the contract itself (an error type used only in `raises`): the
/// struct holds a marker for each.
fn phantom_params(id: DefId, typed: &Typed) -> Vec<usize> {
    let Some(info) = typed.contract(id) else {
        return Vec::new();
    };
    let mut tys: Vec<&Type> = info.consts.iter().map(|k| &k.ty).collect();
    for h in &info.hooks {
        if let Some(sig) = &typed.sigs[h.func.0 as usize] {
            tys.extend(sig.params.iter().map(|p| &p.ty));
            tys.push(&sig.ret);
        }
    }
    typed.types[id.0 as usize]
        .params
        .iter()
        .enumerate()
        .filter(|(_, p)| !tys.iter().any(|t| t.mentions(p.id)))
        .map(|(k, _)| k)
        .collect()
}

/// The declared generic parameters of a Rust item: `<t_T: Clone, ...>`.
/// `eq`: also require `PartialEq` of the parameters declared `T: Eq`.
fn generic_params(
    params: &[crate::sema::check::TypeParamInfo],
    bounds: bool,
    typed: &Typed,
) -> String {
    if params.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = params
        .iter()
        .map(|p| {
            let n = mangle("t", &p.name);
            // A type parameter that stands for an error type can be raised
            // and caught through the program's `__Error` trait.
            let err = if typed.error_params.contains(&p.id) {
                " + crate::__Error"
            } else {
                ""
            };
            match (bounds, p.eq) {
                (false, _) => n,
                (true, true) => {
                    format!("{n}: Clone + PartialEq + 'static + ::ouro_rt::Nullable{err}")
                }
                (true, false) => format!("{n}: Clone + 'static + ::ouro_rt::Nullable{err}"),
            }
        })
        .collect();
    format!("<{}>", parts.join(", "))
}

/// Statements that push, onto `out`, an `Rc` of every value of the type
/// `own` (the type being declared, at its own parameters) held directly in
/// `expr` (a reference to a value of type `t`): through the value itself,
/// `T | None`, list elements and tuple items.
fn link_walk(
    t: &Type,
    expr: &str,
    own: DefId,
    group: &[DefId],
    depth: usize,
    typed: &Typed,
) -> String {
    match t {
        Type::Named(id, _, args) => {
            if let Some(base) = typed.wrapped_base(*id) {
                return link_walk(base, expr, own, group, depth, typed);
            }
            if group.contains(id) {
                let reap = item_path(
                    typed,
                    typed.res.type_module(*id),
                    &mangle("z", &typed.types[id.0 as usize].name),
                );
                return format!(
                    "{{ let __r = ({expr}).0.rc(); out.push(::std::boxed::Box::new(move |out| {reap}(__r, out))); }}"
                );
            }
            let own_params = &typed.types[own.0 as usize].params;
            let same = *id == own
                && args.len() == own_params.len()
                && args
                    .iter()
                    .zip(own_params)
                    .all(|(a, p)| matches!(a, Type::Param(_, n) if **n == *p.name));
            if same {
                format!("out.push(({expr}).0.rc());")
            } else {
                String::new()
            }
        }
        Type::Optional(inner) => {
            let x = format!("__x{depth}");
            let body = link_walk(inner, &x, own, group, depth + 1, typed);
            if body.is_empty() {
                return body;
            }
            format!("if let ::std::option::Option::Some({x}) = {expr} {{ {body} }}")
        }
        Type::List(inner) => {
            let x = format!("__x{depth}");
            let body = link_walk(inner, &x, own, group, depth + 1, typed);
            if body.is_empty() {
                return body;
            }
            format!("for {x} in ({expr}).freed_on_drop() {{ {body} }}")
        }
        Type::Tuple(ts) => ts
            .iter()
            .enumerate()
            .map(|(i, t)| link_walk(t, &format!("(&({expr}).{i})"), own, group, depth, typed))
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

/// The body of the closure given to `Link::release` for type `id`, or `None`
/// when the type never holds itself (so it keeps the plain `Rc`).
fn drop_walk(typed: &Typed, id: DefId) -> Option<String> {
    let group = drop_group(typed, id);
    let d = mangle("d", &typed.types[id.0 as usize].name);
    let mut arms = Vec::new();
    if let Some(info) = typed.enum_info(id) {
        for v in &info.variants {
            let mut binds = Vec::new();
            let mut body = Vec::new();
            for (i, f) in v.fields.iter().enumerate() {
                let w = link_walk(&f.ty, &format!("__f{i}"), id, &group, 0, typed);
                if !w.is_empty() {
                    binds.push(format!("{}: __f{i}", mangle("v", &f.name)));
                    body.push(w);
                }
            }
            if !body.is_empty() {
                arms.push(format!(
                    "{d}::{} {{ {}, .. }} => {{ {} }}",
                    mangle("c", &v.name),
                    binds.join(", "),
                    body.join(" ")
                ));
            }
        }
        if arms.is_empty() {
            return None;
        }
        Some(format!(
            "match d {{ {} #[allow(unreachable_patterns)] _ => {{}} }}",
            arms.iter().map(|a| format!("{a},")).collect::<String>()
        ))
    } else {
        let info = typed.record(id)?;
        for f in &info.fields {
            let w = link_walk(
                &f.ty,
                &format!("(&d.{})", mangle("v", &f.name)),
                id,
                &group,
                0,
                typed,
            );
            if !w.is_empty() {
                arms.push(w);
            }
        }
        if arms.is_empty() {
            return None;
        }
        Some(arms.join(" "))
    }
}

/// The types that hold each other with `id`, when that is more than `id`
/// alone: those reachable from `id` through fields that can reach `id`
/// again. Empty when `id` or any of them is generic (such a type keeps the
/// plain self-recursion handling).
fn drop_group(typed: &Typed, id: DefId) -> Vec<DefId> {
    fn held(t: &Type, typed: &Typed, out: &mut Vec<DefId>) {
        match t {
            Type::Named(id, _, _) => match typed.wrapped_base(*id) {
                Some(base) => held(base, typed, out),
                None => out.push(*id),
            },
            Type::Optional(inner) | Type::List(inner) => held(inner, typed, out),
            Type::Tuple(ts) => ts.iter().for_each(|t| held(t, typed, out)),
            _ => {}
        }
    }
    let edges = |id: DefId| -> Vec<DefId> {
        let mut out = Vec::new();
        if let Some(info) = typed.enum_info(id) {
            for v in &info.variants {
                for f in &v.fields {
                    held(&f.ty, typed, &mut out);
                }
            }
        } else if let Some(info) = typed.record(id) {
            for f in &info.fields {
                held(&f.ty, typed, &mut out);
            }
        }
        out.retain(|t| typed.enum_info(*t).is_some() || typed.record(*t).is_some());
        out
    };
    let reach = |from: DefId| -> Vec<DefId> {
        let mut seen: Vec<DefId> = Vec::new();
        let mut todo = edges(from);
        while let Some(t) = todo.pop() {
            if !seen.contains(&t) {
                seen.push(t);
                todo.extend(edges(t));
            }
        }
        seen
    };
    let group: Vec<DefId> = reach(id)
        .into_iter()
        .filter(|&t| t == id || reach(t).contains(&id))
        .collect();
    let plain = |t: &DefId| typed.types[t.0 as usize].params.is_empty();
    if group.len() > 1 && group.iter().all(plain) {
        group
    } else {
        Vec::new()
    }
}

/// `type` of the `Rc` field of a wrapper: a [`::ouro_rt::Link`] for a type
/// that holds itself, else a plain `Rc`.
fn rc_field(recursive: bool, d: &str) -> String {
    if recursive {
        format!("::ouro_rt::Link<{d}>")
    } else {
        format!("::std::rc::Rc<{d}>")
    }
}

/// A Rust string literal for `s`. `{:?}` on a `str` escapes exactly what a
/// Rust literal needs.
fn str_lit(s: &str) -> String {
    format!("{s:?}")
}

struct Gen<'a> {
    module: &'a Module,
    typed: &'a Typed,
    map: &'a SourceMap,
    /// The module being generated.
    cur: usize,
    file: &'a SourceFile,
    out: String,
    indent: usize,
    /// Counter for `__tN` temporaries.
    tmp: usize,
    /// The function being generated.
    func: FuncId,
    /// Whether the current function contains a self tail call (and so is
    /// wrapped in `loop`).
    tail: bool,
    /// Where an error goes, innermost last: `None` leaves the function,
    /// `Some(label)` leaves that labeled block (a `try` body or a one-line
    /// `except` expression) with the error as its value.
    targets: Vec<Option<String>>,
    /// The variable holding the error each enclosing handler caught (for a
    /// bare `raise`); `None` for the handler of a `None`.
    caught: Vec<Option<String>>,
}

impl Gen<'_> {
    fn line(&mut self, s: &str) {
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
        self.out.push_str(s);
        self.out.push('\n');
    }

    /// `crate::__Raised::Ek` for error type `t`.
    fn raised_variant(&self, t: &Type) -> String {
        let k = self
            .typed
            .error_types
            .iter()
            .position(|e| e == t)
            .expect("an error type is registered");
        format!("crate::__Raised::E{k}")
    }

    /// Whether the current function can raise (it returns a `Result`).
    fn fallible(&self) -> bool {
        self.typed.sigs[self.func.0 as usize]
            .as_ref()
            .is_some_and(|s| !s.raises.is_empty())
    }

    /// Leave the current error target with error `e` (a Rust expression of
    /// type `__Raised`), as an expression of type `!`.
    fn propagate(&self, e: &str) -> String {
        match self.targets.last() {
            Some(Some(label)) => format!("break {label} ::std::result::Result::Err({e})"),
            _ => format!("return ::std::result::Result::Err({e})"),
        }
    }

    /// `rhs`, a call that can raise, as its success value; the error goes to
    /// the current target.
    fn failing(&self, span: Span, rhs: String) -> String {
        if self.typed.silent_calls.contains(&span) {
            // Its error type is `None`: it can't fail.
            return format!(
                "match {rhs} {{ ::std::result::Result::Ok(__v) => __v, ::std::result::Result::Err(_) => ::std::unreachable!() }}"
            );
        }
        if !self.typed.raising_calls.contains_key(&span) {
            return rhs;
        }
        let p = self.propagate("__e");
        format!(
            "match {rhs} {{ ::std::result::Result::Ok(__v) => __v, ::std::result::Result::Err(__e) => {p} }}"
        )
    }

    fn fresh(&mut self) -> String {
        self.tmp += 1;
        format!("__t{}", self.tmp)
    }

    fn loc(&self, span: Span) -> String {
        let (line, col) = self.file.line_col(span.start);
        format!("&::ouro_rt::Loc {{ file: __FILE, line: {line}, col: {col} }}")
    }

    fn ty(&self, e: &Expr) -> &Type {
        self.typed
            .expr_types
            .get(&e.span)
            .unwrap_or_else(|| panic!("no type for expression at {:?}", e.span))
    }

    fn program(&mut self) {
        self.line("// Generated by the Ouro compiler. Do not edit.");
        self.line("#![allow(warnings, clippy::all)]");
        let typed = self.typed;
        for m in 0..typed.res.modules.len() {
            self.cur = m;
            // The prelude has no source file; it has nothing that traps.
            let file = typed.res.modules[m].file;
            self.file = if file == crate::sema::modules::PRELUDE_FILE {
                self.map.file(typed.res.modules[0].file)
            } else {
                self.map.file(file)
            };
            self.line("");
            self.line(&format!("pub(crate) mod {} {{", module_name(typed, m)));
            self.indent += 1;
            self.module_body(m);
            self.indent -= 1;
            self.line("}");
        }
        {
            self.line("");
            self.line("/// Every error type of the program: all fallible functions share it.");
            self.line("#[derive(Clone)]");
            self.line("pub(crate) enum __Raised {");
            for (i, t) in typed.error_types.iter().enumerate() {
                let ty = rust_type(t, typed);
                self.line(&format!("    E{i}({ty}),"));
            }
            self.line("}");
            // How generic code raises and catches a value of an error type
            // parameter: one implementation per error type.
            self.line("");
            self.line("pub(crate) trait __Error: ::std::clone::Clone + Sized {");
            self.line("    fn raise(self) -> crate::__Raised;");
            self.line("    fn caught(r: &crate::__Raised) -> ::std::option::Option<Self>;");
            self.line("}");
            for (i, t) in typed.error_types.iter().enumerate() {
                let ty = rust_type(t, typed);
                self.line(&format!("impl crate::__Error for {ty} {{"));
                self.line(&format!(
                    "    fn raise(self) -> crate::__Raised {{ crate::__Raised::E{i}(self) }}"
                ));
                self.line("    fn caught(r: &crate::__Raised) -> ::std::option::Option<Self> {");
                self.line(&format!(
                    "        match r {{ crate::__Raised::E{i}(v) => ::std::option::Option::Some(v.clone()), _ => ::std::option::Option::None }}"
                ));
                self.line("    }");
                self.line("}");
            }
            // `None` raises nothing.
            self.line("impl crate::__Error for () {");
            self.line("    fn raise(self) -> crate::__Raised { ::std::unreachable!() }");
            self.line("    fn caught(_: &crate::__Raised) -> ::std::option::Option<Self> { ::std::option::Option::None }");
            self.line("}");
        }
        self.line("");
        self.line("fn main() {");
        let entry = typed
            .res
            .entry
            .expect("a program with `main` has an entry module");
        let main = item_path(typed, entry, &mangle("f", "main"));
        self.line(&format!("    ::ouro_rt::run_main({main});"));
        self.line("}");
    }

    fn module_body(&mut self, m: usize) {
        let path = str_lit(&self.file.path);
        self.line(&format!("pub(crate) const __FILE: &str = {path};"));
        let module = self.module;
        let res = &self.typed.res;
        for i in res.modules[m].decls.clone() {
            let decl = &module.decls[i];
            match decl.head {
                DeclHead::Def | DeclHead::Value => {
                    let f = (0..res.func_locs.len())
                        .map(|f| FuncId(f as u32))
                        .find(|&f| res.func_locs[f.0 as usize].decl == i && res.is_top_level(f))
                        .expect("every function has an id");
                    self.line("");
                    self.func = f;
                    if decl.head == DeclHead::Value {
                        self.value(decl);
                    } else {
                        self.decl(decl);
                    }
                }
                DeclHead::Record => {
                    let id = (0..res.type_decls.len())
                        .find(|&t| res.type_decls[t] == i)
                        .map(|t| DefId(t as u32))
                        .expect("every record has an id");
                    self.line("");
                    self.record(id);
                }
                DeclHead::Enum => {
                    let id = (0..res.type_decls.len())
                        .find(|&t| res.type_decls[t] == i)
                        .map(|t| DefId(t as u32))
                        .expect("every enum has an id");
                    self.line("");
                    self.enum_decl(id);
                }
                DeclHead::Contract | DeclHead::Module | DeclHead::Posting => {
                    let id = (0..res.type_decls.len())
                        .find(|&t| res.type_decls[t] == i)
                        .map(|t| DefId(t as u32))
                        .expect("every contract and module has an id");
                    self.line("");
                    if decl.head == DeclHead::Contract {
                        self.contract_decl(id);
                    } else {
                        self.impl_decl(id);
                    }
                }
                DeclHead::Type | DeclHead::Property => {}
            }
        }
    }

    /// A top-level value: a thread-local cell, filled on first use, and an
    /// accessor `g_name()` that returns a clone. (`Rc` is not `Sync`, so it
    /// can't be a plain static.)
    fn value(&mut self, decl: &Decl) {
        let sig = self.typed.sigs[self.func.0 as usize]
            .clone()
            .expect("a checked value has a type");
        let t = rust_type(&sig.ret, self.typed);
        let name = &decl.name.name;
        let (cell, get) = (mangle("s", name), mangle("g", name));
        self.tail = false;
        let init = self.expr(decl.init.as_ref().expect("a value has an initializer"));
        self.line("thread_local! {");
        self.line(&format!(
            "    static {cell}: ::std::cell::OnceCell<{t}> = const {{ ::std::cell::OnceCell::new() }};"
        ));
        self.line("}");
        self.line(&format!("pub(crate) fn {get}() -> {t} {{"));
        self.line(&format!(
            "    {cell}.with(|c| c.get_or_init(|| {init}).clone())"
        ));
        self.line("}");
    }

    /// An enum: a wrapper around an `Rc` of the Rust enum (with
    /// `PartialEq` when it implements `Eq`).
    fn enum_decl(&mut self, id: DefId) {
        let typed = self.typed;
        let name = &typed.types[id.0 as usize].name;
        let info = typed.enum_info(id).expect("an enum");
        let derive = if info.eq {
            "#[derive(Clone, PartialEq)]"
        } else {
            "#[derive(Clone)]"
        };
        let (e, d) = (mangle("e", name), mangle("d", name));
        let params = &typed.types[id.0 as usize].params;
        let (decl_gen, use_gen) = (
            generic_params(params, false, typed),
            generic_params(params, false, typed),
        );
        self.line(derive);
        let walk = drop_walk(typed, id);
        let field = rc_field(walk.is_some(), &format!("{d}{use_gen}"));
        self.line(&format!(
            "pub(crate) struct {e}{decl_gen}(pub(crate) {field});"
        ));
        self.line(&format!(
            "impl{decl_gen} ::ouro_rt::Nullable for {e}{decl_gen} {{}}"
        ));
        if let Some(walk) = walk {
            self.drop_impl(id, &e, &decl_gen, &walk);
        }
        self.line(derive);
        self.line(&format!("pub(crate) enum {d}{decl_gen} {{"));
        for v in &info.variants {
            let case = mangle("c", &v.name);
            if v.fields.is_empty() {
                self.line(&format!("    {case},"));
            } else {
                let fields: Vec<String> = v
                    .fields
                    .iter()
                    .map(|f| format!("{}: {}", mangle("v", &f.name), rust_type(&f.ty, typed)))
                    .collect();
                self.line(&format!("    {case} {{ {} }},", fields.join(", ")));
            }
        }
        self.line("}");
    }

    /// The constructor for the `Rc` field of type `id`'s wrapper.
    fn rc_new(&self, id: DefId) -> &'static str {
        if drop_walk(self.typed, id).is_some() {
            "::ouro_rt::Link::new"
        } else {
            "::std::rc::Rc::new"
        }
    }

    /// `impl Drop` for a wrapper of a type that holds itself: freeing the
    /// last reference walks the chain in a loop (see `ouro_rt::Link`).
    fn drop_impl(&mut self, id: DefId, name: &str, gen: &str, walk: &str) {
        let in_group = !drop_group(self.typed, id).is_empty();
        let tname = &self.typed.types[id.0 as usize].name;
        self.line(&format!("impl{gen} ::std::ops::Drop for {name}{gen} {{"));
        self.line("    fn drop(&mut self) {");
        if in_group {
            let z = mangle("z", tname);
            self.line(&format!("        self.0.release_group({z});"));
        } else {
            self.line(&format!("        self.0.release(|d, out| {{ {walk} }});"));
        }
        self.line("    }");
        self.line("}");
        if in_group {
            // Frees one value of a group of types that hold each other.
            let d = mangle("d", tname);
            let z = mangle("z", tname);
            self.line(&format!(
                "pub(crate) fn {z}(rc: ::std::rc::Rc<{d}>, out: &mut ::ouro_rt::Work) {{"
            ));
            self.line(&format!(
                "    if let ::std::result::Result::Ok(d) = ::std::rc::Rc::try_unwrap(rc) {{ let d = &d; {walk} }}"
            ));
            self.line("}");
        }
    }

    /// `e_E(Rc::new(d_E::c_Case { fields }))`.
    fn build_variant(&self, id: DefId, i: usize, fields: &[String], targs: &[Type]) -> String {
        let name = &self.typed.types[id.0 as usize].name;
        let info = self.typed.enum_info(id).expect("an enum");
        let case = mangle("c", &info.variants[i].name);
        let m = self.typed.res.type_module(id);
        let d = format!(
            "{}{}",
            item_path(self.typed, m, &mangle("d", name)),
            turbofish(targs, self.typed)
        );
        let body = if info.variants[i].fields.is_empty() {
            format!("{d}::{case}")
        } else {
            format!("{d}::{case} {{ {} }}", fields.join(", "))
        };
        format!(
            "{}({}({body}))",
            item_path(self.typed, m, &mangle("e", name)),
            self.rc_new(id)
        )
    }

    /// A record's structs (with `PartialEq` when it implements `Eq`) and an
    /// `impl` holding its methods and properties.
    fn record(&mut self, id: DefId) {
        let typed = self.typed;
        let name = &typed.types[id.0 as usize].name;
        let info = typed.any_record(id).expect("a record");
        if info.base.is_some() {
            // Erased: only its methods and properties need a home.
            if !info.funcs.is_empty() {
                let r = mangle("r", name);
                self.line(&format!("pub(crate) struct {r};"));
                self.methods(&r, &info.funcs);
            }
            return;
        }
        let derive = if info.eq {
            "#[derive(Clone, PartialEq)]"
        } else {
            "#[derive(Clone)]"
        };
        let (r, d) = (mangle("r", name), mangle("d", name));
        let params = &typed.types[id.0 as usize].params;
        let gen = generic_params(params, false, typed);
        self.line(derive);
        let walk = drop_walk(typed, id);
        let field = rc_field(walk.is_some(), &format!("{d}{gen}"));
        self.line(&format!("pub(crate) struct {r}{gen}(pub(crate) {field});"));
        self.line(&format!("impl{gen} ::ouro_rt::Nullable for {r}{gen} {{}}"));
        if let Some(walk) = walk {
            self.drop_impl(id, &r, &gen, &walk);
        }
        self.line(derive);
        self.line(&format!("pub(crate) struct {d}{gen} {{"));
        for f in &info.fields {
            let line = format!(
                "    pub(crate) {}: {},",
                mangle("v", &f.name),
                rust_type(&f.ty, typed)
            );
            self.line(&line);
        }
        self.line("}");
        if !info.funcs.is_empty() {
            self.methods(&r, &info.funcs);
        }
    }

    /// A record's methods and properties: associated functions of `r`.
    fn methods(&mut self, r: &str, funcs: &[(String, FuncId)]) {
        let typed = self.typed;
        self.line(&format!("impl {r} {{"));
        self.indent += 1;
        for (i, &(_, f)) in funcs.iter().enumerate() {
            if i > 0 {
                self.line("");
            }
            self.func = f;
            let decl = typed.res.func_decl(self.module, f);
            self.decl(decl);
        }
        self.indent -= 1;
        self.line("}");
    }

    /// A contract: a struct of constants and function pointers, one per
    /// hook, each taking the struct itself first. A default hook is a
    /// generic function `k_C__hook` that implementations point at unless
    /// they override it.
    fn contract_decl(&mut self, id: DefId) {
        let typed = self.typed;
        let info = typed.contract(id).expect("a contract");
        let name = &typed.types[id.0 as usize].name;
        let params = &typed.types[id.0 as usize].params;
        let gen = generic_params(params, false, typed);
        let c = mangle("c", name);
        self.line("#[derive(Clone)]");
        self.line(&format!("pub(crate) struct {c}{gen} {{"));
        for k in &info.consts {
            let line = format!(
                "    pub(crate) {}: {},",
                mangle("v", &k.name),
                rust_type(&k.ty, typed)
            );
            self.line(&line);
        }
        for h in &info.hooks {
            let sig = typed.sigs[h.func.0 as usize]
                .as_ref()
                .expect("a checked hook has a signature");
            let mut args = vec![format!("&{c}{gen}")];
            args.extend(sig.params.iter().map(|p| rust_type(&p.ty, typed)));
            let ret = rust_type(&sig.ret, typed);
            let ret = if sig.raises.is_empty() {
                ret
            } else {
                format!("::std::result::Result<{ret}, crate::__Raised>")
            };
            let line = format!(
                "    pub(crate) {}: fn({}) -> {},",
                mangle("w", &h.name),
                args.join(", "),
                ret
            );
            self.line(&line);
        }
        for k in phantom_params(id, typed) {
            let t = mangle("t", &params[k].name);
            self.line(&format!(
                "    pub(crate) __ph{k}: ::std::marker::PhantomData<fn() -> {t}>,"
            ));
        }
        self.line("}");
        self.line(&format!("impl{gen} ::ouro_rt::Nullable for {c}{gen} {{}}"));
        for h in &info.hooks {
            if h.required {
                continue;
            }
            self.line("");
            self.func = h.func;
            let decl = typed.res.func_decl(self.module, h.func);
            let fname = mangle("k", &format!("{name}.{}", h.name));
            self.decl_named(decl, fname, Some(format!("&{c}{gen}")));
        }
    }

    /// An implementation: its hooks as functions taking the contract value
    /// first, a function `i_X` that builds the contract value, and for a
    /// `posting` the function `p_X` behind `X.descriptor`.
    fn impl_decl(&mut self, id: DefId) {
        let typed = self.typed;
        let imp = typed.imp(id).expect("an implementation");
        let cid = imp
            .contract
            .expect("a checked implementation has a contract");
        let me = &typed.types[id.0 as usize].name;
        let cname = &typed.types[cid.0 as usize].name;
        let cm = typed.res.type_module(cid);
        let cty = rust_type(
            &Type::Named(cid, cname.as_str().into(), imp.args.clone()),
            typed,
        );
        let cinfo = typed.contract(cid).expect("a contract");
        for (hook, f) in &imp.funcs {
            self.line("");
            self.func = *f;
            let decl = typed.res.func_decl(self.module, *f);
            self.decl_named(
                decl,
                mangle("j", &format!("{me}.{hook}")),
                Some(format!("&{cty}")),
            );
        }
        self.line("");
        self.line(&format!("pub(crate) fn {}() -> {cty} {{", mangle("i", me)));
        self.indent += 1;
        self.line(&format!("{} {{", item_path(typed, cm, &mangle("c", cname))));
        let decl = typed.res.type_decl(self.module, id);
        for k in &cinfo.consts {
            let Some(&(_, m)) = imp.consts.iter().find(|(n, _)| *n == k.name) else {
                continue;
            };
            let Member::Const(c) = &decl.members[m] else {
                continue;
            };
            self.tail = false;
            let v = self.expr(&c.value);
            self.line(&format!("    {}: {v},", mangle("v", &k.name)));
        }
        for k in phantom_params(cid, typed) {
            self.line(&format!("    __ph{k}: ::std::marker::PhantomData,"));
        }
        for h in &cinfo.hooks {
            let target = if imp.funcs.iter().any(|(n, _)| *n == h.name) {
                let j = mangle("j", &format!("{me}.{}", h.name));
                let hsig = typed.sigs[h.func.0 as usize]
                    .as_ref()
                    .expect("a checked hook has a signature");
                let map = typed.types[cid.0 as usize].instance(&imp.args);
                // An infallible implementation of a fallible hook is
                // adapted to return `Ok`.
                let wrap_ok = !hsig.raises.is_empty()
                    && typed.sigs
                        [imp.funcs.iter().find(|(n, _)| *n == h.name).unwrap().1 .0 as usize]
                        .as_ref()
                        .is_some_and(|s| s.raises.is_empty());
                let impl_fallible = !hsig.raises.is_empty() && !wrap_ok;
                if hsig.params.iter().any(|p| needs_conv(&p.ty, &map))
                    || needs_conv(&hsig.ret, &map)
                    || wrap_ok
                {
                    // The contract's field holds the generic representation;
                    // the implementation takes and returns flattened values.
                    let params: Vec<String> = hsig
                        .params
                        .iter()
                        .enumerate()
                        .map(|(i, p)| {
                            format!("__a{i}: {}", rust_type(&generic_subst(&p.ty, &map), typed))
                        })
                        .collect();
                    let args: Vec<String> = hsig
                        .params
                        .iter()
                        .enumerate()
                        .map(|(i, p)| conv(format!("__a{i}"), &p.ty, &map, false, 0))
                        .collect();
                    let call = format!("{j}(__t, {})", args.join(", "));
                    let ret = rust_type(&generic_subst(&hsig.ret, &map), typed);
                    let ok = ::std::string::String::from("::std::result::Result::Ok");
                    let (ret, body) = if wrap_ok {
                        (
                            format!("::std::result::Result<{ret}, crate::__Raised>"),
                            format!("{ok}({})", conv(call, &hsig.ret, &map, true, 0)),
                        )
                    } else if impl_fallible {
                        (
                            format!("::std::result::Result<{ret}, crate::__Raised>"),
                            format!(
                                "match {call} {{ {ok}(__v) => {ok}({}), ::std::result::Result::Err(__e) => ::std::result::Result::Err(__e) }}",
                                conv("__v".into(), &hsig.ret, &map, true, 0)
                            ),
                        )
                    } else {
                        (ret, conv(call, &hsig.ret, &map, true, 0))
                    };
                    format!("|__t: &{cty}, {}| -> {ret} {{ {body} }}", params.join(", "))
                } else {
                    j
                }
            } else {
                format!(
                    "{}{}",
                    item_path(typed, cm, &mangle("k", &format!("{cname}.{}", h.name))),
                    turbofish(&imp.args, typed)
                )
            };
            self.line(&format!("    {}: {target},", mangle("w", &h.name)));
        }
        self.line("}");
        self.indent -= 1;
        self.line("}");
        if imp.posting {
            let (did, dty) = self.descriptor_of(id);
            let i = mangle("i", me);
            let fields = [
                format!("{}: {i}().{}.clone()", mangle("v", "id"), mangle("v", "id")),
                format!("{}: {i}()", mangle("v", "rule")),
            ];
            let built = self.build(did, &fields, &imp.args);
            self.line("");
            self.line(&format!(
                "pub(crate) fn {}() -> {} {{",
                mangle("p", me),
                rust_type(&dty, typed)
            ));
            self.line(&format!("    {built}"));
            self.line("}");
        }
    }

    /// The `PostingDescriptor` record of a `posting` and its type.
    fn descriptor_of(&self, imp: DefId) -> (DefId, Type) {
        let typed = self.typed;
        let info = typed.imp(imp).expect("an implementation");
        let cm = typed.res.type_module(info.contract.expect("a contract"));
        let Some(crate::sema::resolve::Item::Type(did)) =
            typed.res.scopes[cm].own.get("PostingDescriptor").copied()
        else {
            unreachable!("a checked posting has a descriptor record")
        };
        let name = &typed.types[did.0 as usize].name;
        (
            did,
            Type::Named(did, name.as_str().into(), info.args.clone()),
        )
    }

    fn decl(&mut self, decl: &Decl) {
        self.decl_named(decl, mangle("f", &decl.name.name), None);
    }

    /// A function named `name`. `this`: the type of the hook's first
    /// parameter, the contract value itself (see `contract_decl`).
    fn decl_named(&mut self, decl: &Decl, name: String, this: Option<String>) {
        let sig = self.typed.sigs[self.func.0 as usize]
            .clone()
            .expect("a checked function has a signature");
        let body = decl.body.as_ref().expect("a checked function has a body");
        self.tail = block_has_tail_call(body, self.func, self.typed);
        let mutable = if self.tail { "mut " } else { "" };
        let params: Vec<String> = this
            .iter()
            .map(|t| format!("this: {t}"))
            .chain(sig.params.iter().map(|p| {
                let t = rust_type(&p.ty, self.typed);
                format!("{mutable}{}: {t}", mangle("v", &p.name))
            }))
            .collect();
        let fallible = !sig.raises.is_empty();
        let ret = rust_type(&sig.ret, self.typed);
        let ret = if fallible {
            format!("::std::result::Result<{ret}, crate::__Raised>")
        } else {
            ret
        };
        let gen = generic_params(&sig.tparams, true, self.typed);
        // An error type with type parameters (`RuleFailed[E]`) is raised and
        // caught through the `__Error` trait, which the item must require.
        let wh = match self.typed.error_bounds.get(&self.func) {
            Some(ts) => {
                let mut ts: Vec<String> = ts
                    .iter()
                    .map(|t| format!("{}: crate::__Error", rust_type(t, self.typed)))
                    .collect();
                ts.sort();
                format!(" where {}", ts.join(", "))
            }
            None => String::new(),
        };
        self.targets.clear();
        self.caught.clear();
        self.line(&format!(
            "pub(crate) fn {name}{gen}({}) -> {ret}{wh} {{",
            params.join(", ")
        ));
        self.indent += 1;
        if self.tail {
            self.line("'__tail: loop {");
            self.indent += 1;
            self.block_stmts(body);
            if sig.ret == Type::None {
                self.line(if fallible {
                    "return ::std::result::Result::Ok(());"
                } else {
                    "return;"
                });
            }
            self.indent -= 1;
            self.line("}");
        } else {
            self.block_stmts(body);
            if fallible && sig.ret == Type::None {
                self.line("::std::result::Result::Ok(())");
            }
        }
        self.indent -= 1;
        self.line("}");
    }

    fn block_stmts(&mut self, block: &Block) {
        for s in &block.stmts {
            self.stmt(s);
        }
    }

    fn block(&mut self, block: &Block) {
        self.indent += 1;
        self.block_stmts(block);
        self.indent -= 1;
    }

    fn stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Let {
                target,
                value,
                except,
                ..
            } => {
                let v = match except {
                    Some(ex)
                        if matches!(self.typed.excepts[&value.span], ExceptKind::Raised { .. }) =>
                    {
                        self.except_raised(value, ex)
                    }
                    Some(ex) => {
                        let v = self.expr(value);
                        self.except_expr(value, v, ex)
                    }
                    None => self.expr(value),
                };
                match target {
                    BindTarget::Name(ident) => {
                        let id = self.typed.res.bindings[&ident.span];
                        let t = rust_type(&self.typed.local_types[id.0 as usize], self.typed);
                        let name = mangle("v", &ident.name);
                        self.line(&format!("let {name}: {t} = {v};"));
                    }
                    BindTarget::Discard(_) => self.line(&format!("let _ = {v};")),
                }
            }
            StmtKind::Return(None) if self.fallible() => {
                self.line("return ::std::result::Result::Ok(());")
            }
            StmtKind::Return(None) => self.line("return;"),
            StmtKind::Raise(value) => {
                let e = match value {
                    Some(v) => {
                        let t = self.typed.raises_at[&stmt.span].clone();
                        let v = self.expr(v);
                        if !t.is_closed() {
                            format!(
                                "<{} as crate::__Error>::raise({v})",
                                rust_type(&t, self.typed)
                            )
                        } else {
                            format!("{}({v})", self.raised_variant(&t))
                        }
                    }
                    None => {
                        let c = self
                            .caught
                            .last()
                            .cloned()
                            .flatten()
                            .expect("a bare `raise` is inside a handler");
                        format!("{c}.clone()")
                    }
                };
                let p = self.propagate("__e");
                self.line(&format!("{{ let __e = {e}; {p}; }}"));
            }
            StmtKind::Try { body, arms, .. } => self.try_stmt(stmt, body, arms),
            StmtKind::Return(Some(e)) => self.return_value(e),
            StmtKind::If {
                branches,
                else_body,
            } => {
                for (i, b) in branches.iter().enumerate() {
                    let c = self.expr(&b.cond);
                    if i == 0 {
                        self.line(&format!("if {c} {{"));
                    } else {
                        self.line(&format!("}} else if {c} {{"));
                    }
                    self.block(&b.body);
                }
                if let Some(body) = else_body {
                    self.line("} else {");
                    self.block(body);
                }
                self.line("}");
            }
            StmtKind::Pass => {}
            StmtKind::Expr(e) => {
                let v = self.expr(e);
                self.line(&format!("{v};"));
            }
            StmtKind::Match { scrutinee, arms } => self.match_stmt(scrutinee, arms),
            StmtKind::Error => unreachable!("error statement reached codegen"),
        }
    }

    /// `match e { Ok(v) => v, Err(err) => { block } }`, or the same on
    /// `Some`/`None`. The block leaves the function, so it needs no value.
    fn except_expr(&mut self, value: &Expr, subject: String, ex: &Except) -> String {
        let kind = self.typed.excepts[&value.span].clone();
        // The block's statements are generated into a scratch buffer.
        let saved = std::mem::take(&mut self.out);
        let saved_indent = self.indent;
        self.indent = 0;
        self.block_stmts(&ex.block);
        let body = std::mem::replace(&mut self.out, saved);
        self.indent = saved_indent;
        let body = body.replace('\n', " ");
        match kind {
            ExceptKind::Raised { .. } => unreachable!("lowered by except_raised"),
            ExceptKind::Optional => format!(
                "match {subject} {{ ::std::option::Option::Some(__ok) => __ok, ::std::option::Option::None => {{ {body} }} }}"
            ),
        }
    }

    /// A one-line `except` on a call that can raise: the whole right-hand
    /// side runs in a labeled block that every error leaves with `Err`.
    fn except_raised(&mut self, value: &Expr, ex: &Except) -> String {
        let ExceptKind::Raised { types } = self.typed.excepts[&value.span].clone() else {
            unreachable!("checked as raised")
        };
        let n = self.fresh().trim_start_matches("__t").to_string();
        let label = format!("'__x{n}");
        let c = format!("__c{n}");
        self.targets.push(Some(label.clone()));
        let v = self.expr(value);
        self.targets.pop();
        let bind = match ex.binding.as_ref().filter(|b| b.name != "_") {
            Some(b) if types.len() == 1 => {
                let id = self.typed.res.bindings[&b.span];
                let t = rust_type(&self.typed.local_types[id.0 as usize], self.typed);
                if !types[0].is_closed() {
                    format!(
                        "let {}: {t} = <{} as crate::__Error>::caught(&{c}).unwrap();",
                        mangle("v", &b.name),
                        rust_type(&types[0], self.typed)
                    )
                } else {
                    format!(
                        "let {}: {t} = match &{c} {{ {}(__x) => __x.clone(), _ => ::std::unreachable!() }};",
                        mangle("v", &b.name),
                        self.raised_variant(&types[0])
                    )
                }
            }
            _ => String::new(),
        };
        let saved = std::mem::take(&mut self.out);
        let saved_indent = self.indent;
        self.indent = 0;
        self.caught.push(Some(c.clone()));
        self.block_stmts(&ex.block);
        self.caught.pop();
        let body = std::mem::replace(&mut self.out, saved);
        self.indent = saved_indent;
        let body = body.replace('\n', " ");
        format!(
            "match ({label}: {{ ::std::result::Result::Ok::<_, crate::__Raised>({v}) }}) {{ ::std::result::Result::Ok(__v) => __v, ::std::result::Result::Err({c}) => {{ {bind} {body} }} }}"
        )
    }

    /// `try:` body and `except` arms. The body is a labeled block that
    /// evaluates to `Err(error)` when something in it raises; the handlers
    /// then test the error against each arm in turn, like a `match`.
    fn try_stmt(&mut self, stmt: &Stmt, body: &Block, arms: &[ExceptArm]) {
        let info = self.typed.tries[&stmt.span].clone();
        let n = self.fresh().trim_start_matches("__t").to_string();
        let (label, r, c, h) = (
            format!("'__try{n}"),
            format!("__r{n}"),
            format!("__c{n}"),
            format!("'__h{n}"),
        );
        self.line(&format!(
            "let {r}: ::std::result::Result<(), crate::__Raised> = {label}: {{"
        ));
        self.indent += 1;
        self.targets.push(Some(label));
        self.block_stmts(body);
        self.targets.pop();
        self.line("::std::result::Result::Ok(())");
        self.indent -= 1;
        self.line("};");
        self.line(&format!("if let ::std::result::Result::Err({c}) = {r} {{"));
        self.indent += 1;
        self.line(&format!("{h}: {{"));
        self.indent += 1;
        self.caught.push(Some(c.clone()));
        // Clauses for error parameters run after those for concrete types.
        let mut param_alts: Vec<(&ExceptArm, &Type, &TPat)> = Vec::new();
        for (arm, alts) in arms.iter().zip(&info.arms) {
            for (t, tp) in alts {
                if !t.is_closed() {
                    param_alts.push((arm, t, tp));
                    continue;
                }
                let ty = rust_type(t, self.typed);
                let s = format!("__s{n}");
                self.line(&format!("if let {}(__v) = &{c} {{", self.raised_variant(t)));
                self.indent += 1;
                self.line(&format!("let {s}: {ty} = __v.clone();"));
                let alts = if has_binds(tp) {
                    expand_or(tp)
                } else {
                    vec![tp.clone()]
                };
                for alt in &alts {
                    self.arm_alt(alt, &s, arm.guard.as_ref(), &arm.body, &h);
                }
                self.indent -= 1;
                self.line("}");
            }
        }
        for (arm, t, tp) in &param_alts {
            let ty = rust_type(t, self.typed);
            let s = format!("__s{n}");
            self.line(&format!(
                "if let ::std::option::Option::Some({s}) = <{ty} as crate::__Error>::caught(&{c}) {{"
            ));
            self.indent += 1;
            let alts = if has_binds(tp) {
                expand_or(tp)
            } else {
                vec![(*tp).clone()]
            };
            for alt in &alts {
                self.arm_alt(alt, &s, arm.guard.as_ref(), &arm.body, &h);
            }
            self.indent -= 1;
            self.line("}");
        }
        self.caught.pop();
        if info.covered.len() < info.types.len() {
            let p = self.propagate(&format!("{c}.clone()"));
            self.line(&format!("{p};"));
        } else {
            self.line("::std::unreachable!();");
        }
        self.indent -= 1;
        self.line("}");
        self.indent -= 1;
        self.line("}");
        let none = std::collections::HashSet::new();
        if flow::stmt_flow(stmt, &none) == flow::Flow::Exits {
            self.line("::std::unreachable!();");
        }
    }

    /// If `subject` matches `tp` (and the guard holds), bind its names, run
    /// `body` and leave the labeled block `label`.
    fn arm_alt(
        &mut self,
        tp: &TPat,
        subject: &str,
        guard: Option<&Expr>,
        body: &Block,
        label: &str,
    ) {
        let mut conds = Vec::new();
        let mut binds = Vec::new();
        self.pat_code(tp, subject, &mut conds, &mut binds);
        let cond = if conds.is_empty() {
            "true".to_string()
        } else {
            conds.join(" && ")
        };
        self.line(&format!("if {cond} {{"));
        self.indent += 1;
        for (id, value) in &binds {
            let local = self.typed.res.local(*id);
            let name = mangle("v", &local.name);
            let t = rust_type(&self.typed.local_types[id.0 as usize], self.typed);
            self.line(&format!("let {name}: {t} = {value};"));
        }
        if let Some(g) = guard {
            let c = self.expr(g);
            self.line(&format!("if {c} {{"));
            self.indent += 1;
        }
        self.block_stmts(body);
        self.line(&format!("break {label};"));
        if guard.is_some() {
            self.indent -= 1;
            self.line("}");
        }
        self.indent -= 1;
        self.line("}");
    }

    /// `return e`. A self call in tail position (`e` itself, or an arm of a
    /// conditional expression in tail position) becomes a jump back to the
    /// top of the function's loop; a conditional expression with such an
    /// arm is lowered to an `if` whose branches each return.
    fn return_value(&mut self, e: &Expr) {
        // In a function that can raise, a self call inside a `try` body is an
        // ordinary call, so the `try` still sees its errors.
        let in_try = self.fallible() && self.targets.iter().any(Option::is_some);
        if self.tail && !in_try {
            let inner = strip_parens(e);
            if let Some(args) = is_self_call(inner, self.func, self.typed) {
                self.tail_call(args);
                return;
            }
            if let ExprKind::Cond {
                then,
                cond,
                otherwise,
            } = &inner.kind
            {
                // A self call has exactly the return type, so the
                // conditional (and any parentheses) needs no coercion of
                // its own; each arm carries its own.
                if expr_has_tail_call(inner, self.func, self.typed)
                    && !self.typed.coercions.contains_key(&e.span)
                    && !self.typed.coercions.contains_key(&inner.span)
                {
                    let c = self.expr(cond);
                    self.line(&format!("if {c} {{"));
                    self.indent += 1;
                    self.return_value(then);
                    self.indent -= 1;
                    self.line("} else {");
                    self.indent += 1;
                    self.return_value(otherwise);
                    self.indent -= 1;
                    self.line("}");
                    return;
                }
            }
        }
        let v = self.expr(e);
        if self.fallible() {
            self.line(&format!("return ::std::result::Result::Ok({v});"));
        } else {
            self.line(&format!("return {v};"));
        }
    }

    /// Evaluate every argument into a temporary (in source order), assign
    /// them to the parameters, and start the loop again.
    fn tail_call(&mut self, args: &[Arg]) {
        let sig = self.typed.sigs[self.func.0 as usize].clone().unwrap();
        let names: Vec<&str> = sig.params.iter().map(|p| p.name.as_str()).collect();
        let order = arg_order(&names, args);
        self.line("{");
        self.indent += 1;
        let mut temps = Vec::new();
        for a in args {
            let t = self.fresh();
            let v = self.expr(&a.value);
            self.line(&format!("let {t} = {v};"));
            temps.push(t);
        }
        for (param, &arg) in names.iter().zip(&order) {
            let p = mangle("v", param);
            self.line(&format!("{p} = {};", temps[arg]));
        }
        self.line("continue '__tail;");
        self.indent -= 1;
        self.line("}");
    }

    // ----- match -------------------------------------------------------------

    /// A `match` is a labeled block: the subject is evaluated once, then
    /// each arm in turn tests its pattern (and guard) and, if they hold,
    /// runs its body and leaves the block. The checker has proved that some
    /// arm matches, so falling off the end is unreachable.
    ///
    /// Patterns can't be written as Rust patterns, because an Ouro enum or
    /// record sits behind an `Rc`. Each pattern becomes a list of tests on
    /// the subject (`&&`-ed together) and a list of bindings.
    fn match_stmt(&mut self, scrutinee: &Expr, arms: &[MatchArm]) {
        let subject = self.fresh();
        let label = format!("'__m{}", self.fresh().trim_start_matches("__t"));
        let v = self.expr(scrutinee);
        self.line(&format!("let {subject} = {v};"));
        self.line(&format!("{label}: {{"));
        self.indent += 1;
        for arm in arms {
            let tp = self
                .typed
                .arms
                .get(&arm.span)
                .expect("a checked arm has a pattern");
            let alts = if has_binds(tp) {
                expand_or(tp)
            } else {
                vec![tp.clone()]
            };
            for alt in &alts {
                self.arm_alt(alt, &subject, arm.guard.as_ref(), &arm.body, &label);
            }
        }
        self.line("::std::unreachable!();");
        self.indent -= 1;
        // The `;` keeps a `match` at the end of a function from being its
        // value.
        self.line("};");
        // rustc can't see that every arm leaves the function.
        let none = std::collections::HashSet::new();
        if arms
            .iter()
            .all(|a| flow::block_flow(&a.body, &none) == flow::Flow::Exits)
        {
            self.line("::std::unreachable!();");
        }
    }

    /// The tests (all must hold) and bindings (name, value) that match the
    /// Rust value `subject` against `tp`. A test never reads a field before
    /// an earlier test has checked its case.
    fn pat_code(
        &self,
        tp: &TPat,
        subject: &str,
        conds: &mut Vec<String>,
        binds: &mut Vec<(crate::sema::resolve::LocalId, String)>,
    ) {
        match &tp.kind {
            TPatKind::Wild => {}
            TPatKind::Bind(id) => binds.push((*id, format!("{subject}.clone()"))),
            TPatKind::As(inner, id) => {
                binds.push((*id, format!("{subject}.clone()")));
                self.pat_code(inner, subject, conds, binds);
            }
            TPatKind::Or(alts) => {
                // Alternatives that bind nothing: one test.
                let tests: Vec<String> = alts
                    .iter()
                    .map(|alt| {
                        let mut c = Vec::new();
                        self.pat_code(alt, subject, &mut c, &mut Vec::new());
                        if c.is_empty() {
                            "true".to_string()
                        } else {
                            format!("({})", c.join(" && "))
                        }
                    })
                    .collect();
                conds.push(format!("({})", tests.join(" || ")));
            }
            TPatKind::Ctor(ctor, subs) => match ctor {
                Ctor::None => {
                    if tp.ty != Type::None {
                        conds.push(format!("{subject}.is_none()"));
                    }
                }
                Ctor::Some => {
                    conds.push(format!("{subject}.is_some()"));
                    let inner = format!("{subject}.clone().unwrap()");
                    self.pat_code(&subs[0], &inner, conds, binds);
                }
                Ctor::Nil => conds.push(format!("{subject}.is_empty()")),
                Ctor::Cons => {
                    conds.push(format!("!{subject}.is_empty()"));
                    if !matches!(subs[0].kind, TPatKind::Wild) {
                        let head = format!("({subject}).as_slice()[0].clone()");
                        self.pat_code(&subs[0], &head, conds, binds);
                    }
                    if !matches!(subs[1].kind, TPatKind::Wild) {
                        let tail = format!("({subject}).rest()");
                        self.pat_code(&subs[1], &tail, conds, binds);
                    }
                }
                Ctor::Tuple(_) => {
                    for (i, sub) in subs.iter().enumerate() {
                        if !matches!(sub.kind, TPatKind::Wild) {
                            let item = format!("({subject}).{i}.clone()");
                            self.pat_code(sub, &item, conds, binds);
                        }
                    }
                }
                Ctor::Bool(b) => conds.push(format!("({subject} == {b})")),
                Ctor::Int(n) => conds.push(format!("({subject} == ({n}i64))")),
                Ctor::Str(v) => conds.push(format!("(&*{subject} == {})", str_lit(v))),
                Ctor::Variant(id, i) => {
                    let typed = self.typed;
                    let name = &typed.types[id.0 as usize].name;
                    let info = typed.enum_info(*id).expect("an enum");
                    let v = &info.variants[*i];
                    let m = typed.res.type_module(*id);
                    let (d, case) = (
                        item_path(typed, m, &mangle("d", name)),
                        mangle("c", &v.name),
                    );
                    let shape = if v.fields.is_empty() {
                        format!("{d}::{case}")
                    } else {
                        format!("{d}::{case} {{ .. }}")
                    };
                    conds.push(format!("::std::matches!(&*({subject}).0, {shape})"));
                    for (f, sub) in v.fields.iter().zip(subs) {
                        if matches!(sub.kind, TPatKind::Wild) {
                            continue;
                        }
                        let field = mangle("v", &f.name);
                        let value = format!(
                            "(match &*({subject}).0 {{ {d}::{case} {{ {field}: __x, .. }} => __x.clone(), _ => ::std::unreachable!() }})"
                        );
                        let value = conv(value, &f.ty, &type_map(typed, &tp.ty), false, 0);
                        self.pat_code(sub, &value, conds, binds);
                    }
                }
                Ctor::Record(id) => {
                    let typed = self.typed;
                    let info = typed.record(*id).expect("a record");
                    for (f, sub) in info.fields.iter().zip(subs) {
                        if matches!(sub.kind, TPatKind::Wild) {
                            continue;
                        }
                        let value = format!("({subject}).0.{}.clone()", mangle("v", &f.name));
                        let value = conv(value, &f.ty, &type_map(typed, &tp.ty), false, 0);
                        self.pat_code(sub, &value, conds, binds);
                    }
                }
            },
        }
    }

    // ----- expressions -----------------------------------------------------

    /// A Rust expression for `e`, including any coercion the checker
    /// recorded at `e`.
    fn expr(&mut self, e: &Expr) -> String {
        let mut raw = self.raw(e);
        if self.typed.unwraps.contains(&e.span) {
            // The checker proved this value is not `None` here.
            raw = format!("{raw}.unwrap()");
        }
        match self.typed.coercions.get(&e.span) {
            None => raw,
            Some(to) => {
                let from = self.ty(e).clone();
                coerce(raw, &from, to)
            }
        }
    }

    fn raw(&mut self, e: &Expr) -> String {
        match &e.kind {
            ExprKind::Int(v) => format!("({v}i64)"),
            ExprKind::Float(v) => {
                format!("f64::from_bits({:#x}u64)", v.to_bits())
            }
            ExprKind::Str(s) => format!("::ouro_rt::Str::from({})", str_lit(s)),
            ExprKind::Bool(b) => b.to_string(),
            ExprKind::None => "()".into(),
            ExprKind::FStr(parts) => {
                let mut s = String::from("{ let mut __s = ::std::string::String::new(); ");
                for p in parts {
                    match p {
                        FStrPart::Lit { value, .. } => {
                            let _ = write!(s, "__s.push_str({}); ", str_lit(value));
                        }
                        FStrPart::Expr(x, None) => {
                            let v = self.expr(x);
                            let _ = write!(s, "::ouro_rt::Show::show(&{v}, &mut __s); ");
                        }
                        FStrPart::Expr(x, Some(spec)) => {
                            // Numbers right-align by default, text left-aligns.
                            let left = match spec.align {
                                Some(a) => a == Align::Left,
                                None => *self.ty(x) == Type::Str,
                            };
                            let v = self.expr(x);
                            let func = if spec.precision.is_some() {
                                "show_spec_fixed"
                            } else {
                                "show_spec"
                            };
                            let _ = write!(
                                s,
                                "::ouro_rt::{func}(&{v}, &::ouro_rt::Spec {{ left: {left}, zero: {}, width: {}u64, grouping: {}, precision: {}u32 }}, &mut __s); ",
                                spec.zero,
                                spec.width.unwrap_or(0),
                                spec.grouping,
                                spec.precision.unwrap_or(0),
                            );
                        }
                    }
                }
                s.push_str("::ouro_rt::Str::from(__s) }");
                s
            }
            ExprKind::Name(name) => match self.typed.res.uses.get(&e.span) {
                Some(&Res::Value(f)) => self.value_ref(f),
                Some(&Res::Type(id)) => self.contract_value(id),
                Some(&Res::Func(f)) => self.func_value(f, self.func_path(f)),
                _ => format!("{}.clone()", mangle("v", name)),
            },
            ExprKind::Field { .. }
                if matches!(
                    self.typed.res.uses.get(&e.span),
                    Some(Res::Value(_) | Res::Type(_) | Res::Func(_))
                ) =>
            {
                match self.typed.res.uses.get(&e.span) {
                    Some(&Res::Value(f)) => self.value_ref(f),
                    Some(&Res::Type(id)) => self.contract_value(id),
                    Some(&Res::Func(f)) => self.func_value(f, self.func_path(f)),
                    _ => unreachable!(),
                }
            }
            ExprKind::Field { base, name } => {
                if let Access::Variant(id, i) = self.typed.accesses[&e.span] {
                    let targs = self.instance(e.span);
                    return self.build_variant(id, i, &[], &targs);
                }
                if let Access::Descriptor(imp) = self.typed.accesses[&e.span] {
                    let me = &self.typed.types[imp.0 as usize].name;
                    let m = self.typed.res.type_module(imp);
                    return format!("{}()", item_path(self.typed, m, &mangle("p", me)));
                }
                if let Access::Method(f) = self.typed.accesses[&e.span] {
                    return self.func_value(f, self.method_path(f));
                }
                let b = self.expr(base);
                match self.typed.accesses[&e.span] {
                    Access::ContractConst(cid, i) => {
                        let k = &self.typed.contract(cid).expect("a contract").consts[i];
                        format!("({b}).{}.clone()", mangle("v", &k.name))
                    }
                    Access::Descriptor(_) => unreachable!("handled above"),
                    Access::Field(..) => {
                        let read = format!("({b}).0.{}.clone()", mangle("v", &name.name));
                        let bt = self.ty(base);
                        let map = type_map(self.typed, bt);
                        match bt {
                            Type::Named(id, ..) => {
                                let declared = self
                                    .typed
                                    .record(*id)
                                    .and_then(|r| r.fields.iter().find(|f| f.name == name.name));
                                match declared {
                                    Some(f) => conv(read, &f.ty, &map, false, 0),
                                    None => read,
                                }
                            }
                            _ => read,
                        }
                    }
                    Access::Value => b,
                    Access::Date(part) => match part {
                        DatePart::Year => format!("({b}).year()"),
                        DatePart::Month => format!("({b}).month()"),
                        DatePart::Day => format!("({b}).day()"),
                        DatePart::Weekday => format!("({b}).weekday()"),
                    },
                    Access::Property(f) => {
                        let callee = self.method_path(f);
                        format!("{callee}({b})")
                    }
                    Access::Variant(..) => unreachable!("handled above"),
                    Access::Method(_) => unreachable!("handled above"),
                }
            }
            ExprKind::Lambda(l) => self.lambda(e, l),
            ExprKind::Paren(inner) => self.expr(inner),
            ExprKind::Call { func, args } => self.call(e, func, args),
            ExprKind::Unary {
                op,
                op_span,
                operand,
            } => {
                // `-5` is a literal, not a negation that could trap.
                if let (UnaryOp::Neg, ExprKind::Int(v)) = (op, &strip_parens(operand).kind) {
                    if let Some(n) = v.checked_neg() {
                        if !self.typed.coercions.contains_key(&operand.span) {
                            return format!("({n}i64)");
                        }
                    }
                }
                let v = self.expr(operand);
                match (op, self.ty(operand)) {
                    (UnaryOp::Not, _) => format!("(!{v})"),
                    (UnaryOp::Neg, Type::Int) => {
                        format!("::ouro_rt::neg({v}, {})", self.loc(*op_span))
                    }
                    (UnaryOp::Neg, _) => format!("(-{v})"),
                }
            }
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
                let c = self.expr(cond);
                let a = self.expr(then);
                let b = self.expr(otherwise);
                format!("(if {c} {{ {a} }} else {{ {b} }})")
            }
            ExprKind::List(items) => {
                let Type::List(elem) = self.ty(e).clone() else {
                    unreachable!("a list literal's type is a list")
                };
                let vals: Vec<String> = items.iter().map(|i| self.expr(i)).collect();
                format!(
                    "::ouro_rt::List::<{}>::from_vec(::std::vec![{}])",
                    rust_type(&elem, self.typed),
                    vals.join(", ")
                )
            }
            ExprKind::Tuple(items) => {
                let vals: Vec<String> = items.iter().map(|i| self.expr(i)).collect();
                format!("({},)", vals.join(", "))
            }
            ExprKind::Comprehension { elem, clauses } => self.comprehension(e, elem, clauses),
            ExprKind::Index { base, index } => {
                let Type::List(elem) = self.ty(base).clone() else {
                    unreachable!("indexing a non-list reached codegen")
                };
                let b = self.expr(base);
                let i = self.expr(index);
                let get = format!("::ouro_rt::List::get(&{b}, {i})");
                match *elem {
                    // `T | None` with a generic `T` that may be optional.
                    Type::Param(..) => format!("::ouro_rt::Nullable::canon({get})"),
                    // `(T | None) | None` is `T | None`.
                    Type::Optional(_) => format!("{get}.flatten()"),
                    // `None | None` is `None`.
                    Type::None => format!("{{ let _ = {get}; }}"),
                    _ => get,
                }
            }
            ExprKind::Error => {
                unreachable!("unsupported expression reached codegen")
            }
        }
    }

    /// A function value for `def` or method `f`, whose Rust function is at
    /// `path`: a closure that calls it.
    fn func_value(&mut self, f: FuncId, path: String) -> String {
        let sig = self.typed.sigs[f.0 as usize].clone().expect("a signature");
        let params: Vec<Type> = sig.params.iter().map(|p| p.ty.clone()).collect();
        let names: Vec<String> = (0..params.len()).map(|i| format!("__a{i}")).collect();
        let typed_names: Vec<String> = names
            .iter()
            .zip(&params)
            .map(|(n, t)| format!("{n}: {}", rust_type(t, self.typed)))
            .collect();
        let call = format!("{path}({})", names.join(", "));
        let body = if sig.raises.is_empty() {
            format!("::std::result::Result::Ok({call})")
        } else {
            call
        };
        let dyn_ty = fn_dyn(&params, &sig.ret, self.typed);
        format!(
            "::ouro_rt::Func::<{dyn_ty}>(::std::rc::Rc::new(|{}| {body}))",
            typed_names.join(", ")
        )
    }

    /// `fn(x, y: T) -> R => body` as a closure that owns clones of the
    /// locals it uses. Its body's failing calls return `Err` from the
    /// closure.
    fn lambda(&mut self, e: &Expr, l: &Lambda) -> String {
        let Type::Fn { params, ret, .. } = self.ty(e).clone() else {
            unreachable!("a lambda has a function type")
        };
        let spans: Vec<Span> = l.params.iter().map(|p| p.name.span).collect();
        let mut caps = self.captures(&[&l.body], &spans);
        if uses_self(&l.body, self.typed) {
            caps.push_str("let this = this.clone(); ");
        }
        let saved_targets = std::mem::replace(&mut self.targets, vec![None]);
        let saved_caught = std::mem::take(&mut self.caught);
        let saved_tail = std::mem::replace(&mut self.tail, false);
        let body = self.expr(&l.body);
        self.targets = saved_targets;
        self.caught = saved_caught;
        self.tail = saved_tail;
        let ps: Vec<String> = l
            .params
            .iter()
            .zip(&params)
            .map(|(p, t)| {
                let n = if p.name.name == "_" {
                    "_".to_string()
                } else {
                    mangle("v", &p.name.name)
                };
                format!("{n}: {}", rust_type(t, self.typed))
            })
            .collect();
        let rt = rust_type(&ret, self.typed);
        let dyn_ty = fn_dyn(&params, &ret, self.typed);
        format!(
            "{{ {caps}::ouro_rt::Func::<{dyn_ty}>(::std::rc::Rc::new(move |{}| -> ::std::result::Result<{rt}, crate::__Raised> {{ ::std::result::Result::Ok({body}) }})) }}",
            ps.join(", ")
        )
    }

    /// `[elem for x in xs if p for y in ys]` as one iterator chain (see the
    /// module docs).
    fn comprehension(&mut self, e: &Expr, elem: &Expr, clauses: &[CompClause]) -> String {
        let Type::List(t) = self.ty(e).clone() else {
            unreachable!("a comprehension's type is a list")
        };
        // Each `for` with the `if`s that follow it.
        let mut groups: Vec<CompGroup> = Vec::new();
        for c in clauses {
            match c {
                CompClause::For { target, iter, .. } => groups.push(CompGroup {
                    target,
                    iter,
                    filters: Vec::new(),
                }),
                CompClause::If { cond, .. } => groups
                    .last_mut()
                    .expect("a comprehension starts with `for`")
                    .filters
                    .push(cond),
            }
        }
        if expr_raises(e, self.typed) {
            return self.comp_loops(&groups, elem, &t);
        }
        // The chain wraps user expressions in closures, which a failing call
        // can't leave (`return`/`break` don't cross a closure): none of them
        // contain one, or this comprehension would be lowered as loops.
        let chain = self.comp_chain(&groups, 0, elem);
        format!(
            "::std::iter::Iterator::collect::<::ouro_rt::List<{}>>({chain})",
            rust_type(&t, self.typed)
        )
    }

    /// A comprehension with a failing call inside: nested `for` loops that
    /// push into a vector, so errors leave through `return`/`break`.
    fn comp_loops(&mut self, groups: &[CompGroup], elem: &Expr, t: &Type) -> String {
        let mut code = String::new();
        for g in groups {
            let var = match g.target {
                CompTarget::Name(n) => mangle("v", &n.name),
                CompTarget::Discard(_) => "_".into(),
            };
            let iter = self.expr(g.iter);
            code.push_str(&format!(
                "for {var} in ::std::iter::IntoIterator::into_iter({iter}) {{ "
            ));
            for f in &g.filters {
                let c = self.expr(f);
                code.push_str(&format!("if !({c}) {{ continue; }} "));
            }
        }
        let e = self.expr(elem);
        code.push_str(&format!("__out.push({e}); "));
        for _ in groups {
            code.push_str("} ");
        }
        format!(
            "{{ let mut __out: ::std::vec::Vec<{}> = ::std::vec::Vec::new(); {code}::ouro_rt::List::from_vec(__out) }}",
            rust_type(t, self.typed)
        )
    }

    /// The iterator for `groups[j..]`, then the element.
    fn comp_chain(&mut self, groups: &[CompGroup], j: usize, elem: &Expr) -> String {
        let g = &groups[j];
        let var = match g.target {
            CompTarget::Name(n) => mangle("v", &n.name),
            CompTarget::Discard(_) => "_".into(),
        };
        // Names bound by this `for` and later ones aren't captured.
        let later: Vec<Span> = groups[j..]
            .iter()
            .filter_map(|g| match g.target {
                CompTarget::Name(n) => Some(n.span),
                CompTarget::Discard(_) => None,
            })
            .collect();
        let iter = self.expr(g.iter);
        let mut chain = format!("::std::iter::IntoIterator::into_iter({iter})");
        for f in &g.filters {
            let captures = self.captures(&[f], &later);
            let body = self.expr(f);
            chain = format!(
                "::std::iter::Iterator::filter({chain}, {{ {captures}move |{var}: &_| {body} }})"
            );
        }
        let (method, body_exprs, body) = if j + 1 == groups.len() {
            ("map", vec![elem], self.expr(elem))
        } else {
            let mut exprs: Vec<&Expr> = Vec::new();
            for g in &groups[j + 1..] {
                exprs.push(g.iter);
                exprs.extend(g.filters.iter().copied());
            }
            exprs.push(elem);
            ("flat_map", exprs, self.comp_chain(groups, j + 1, elem))
        };
        let captures = self.captures(&body_exprs, &later);
        format!("::std::iter::Iterator::{method}({chain}, {{ {captures}move |{var}| {body} }})")
    }

    /// `let v_a = v_a.clone(); ...` for each local used in `exprs` that is
    /// bound outside them and not at one of `exclude`: what a closure over
    /// `exprs` must own.
    fn captures(&self, exprs: &[&Expr], exclude: &[Span]) -> String {
        let mut ids: Vec<LocalId> = Vec::new();
        for e in exprs {
            local_uses(e, self.typed, &mut ids);
        }
        let inside = |span: Span| {
            exclude.contains(&span)
                || exprs
                    .iter()
                    .any(|e| e.span.start <= span.start && span.end <= e.span.end)
        };
        let mut names: Vec<String> = Vec::new();
        for id in ids {
            let local = self.typed.res.local(id);
            let name = mangle("v", &local.name);
            if !inside(local.span) && !names.contains(&name) {
                names.push(name);
            }
        }
        names
            .iter()
            .map(|n| format!("let {n} = {n}.clone(); "))
            .collect()
    }

    fn binary(&mut self, op: BinOp, op_span: Span, lhs: &Expr, rhs: &Expr) -> String {
        let a = self.expr(lhs);
        let b = self.expr(rhs);
        let lt = self.ty(lhs).clone();
        let helper =
            |name: &str, g: &Self| format!("::ouro_rt::{name}({a}, {b}, {})", g.loc(op_span));
        match op {
            BinOp::And => format!("({a} && {b})"),
            BinOp::Or => format!("({a} || {b})"),
            // The right side is the `None` literal; it has no effects.
            BinOp::Is => format!("{a}.is_none()"),
            BinOp::IsNot => format!("{a}.is_some()"),
            BinOp::Eq => format!("({a} == {b})"),
            BinOp::NotEq => format!("({a} != {b})"),
            BinOp::In => format!("::ouro_rt::member(&{a}, &{b})"),
            BinOp::NotIn => format!("(!::ouro_rt::member(&{a}, &{b}))"),
            BinOp::Lt => format!("({a} < {b})"),
            BinOp::LtEq => format!("({a} <= {b})"),
            BinOp::Gt => format!("({a} > {b})"),
            BinOp::GtEq => format!("({a} >= {b})"),
            _ => match lt {
                Type::Int if op == BinOp::Mul && *self.ty(rhs) == Type::Str => {
                    format!("::ouro_rt::str_repeat(&{b}, {a})")
                }
                Type::Int => match op {
                    BinOp::Add => helper("add", self),
                    BinOp::Sub => helper("sub", self),
                    BinOp::Mul => helper("mul", self),
                    BinOp::FloorDiv => helper("floordiv", self),
                    BinOp::Mod => helper("modulo", self),
                    BinOp::Pow => helper("pow", self),
                    _ => unreachable!("`{}` on int reached codegen", op.as_str()),
                },
                Type::Float => match op {
                    BinOp::Add => format!("({a} + {b})"),
                    BinOp::Sub => format!("({a} - {b})"),
                    BinOp::Mul => format!("({a} * {b})"),
                    BinOp::Div => format!("({a} / {b})"),
                    BinOp::Pow => format!("f64::powf({a}, {b})"),
                    _ => unreachable!("`{}` on float reached codegen", op.as_str()),
                },
                Type::Str if op == BinOp::Mul => format!("::ouro_rt::str_repeat(&{a}, {b})"),
                Type::Str => format!("::ouro_rt::str_concat(&{a}, &{b})"),
                Type::List(_) => format!("::ouro_rt::List::concat(&{a}, &{b})"),
                _ => unreachable!("arithmetic on `{lt}` reached codegen"),
            },
        }
    }

    /// `r_Record::f_name`: the Rust path of a method or property.
    fn method_path(&self, f: FuncId) -> String {
        let owner = self.typed.res.func_locs[f.0 as usize]
            .owner
            .expect("a method has an owner");
        let record = &self.typed.types[owner.0 as usize].name;
        let name = &self.typed.res.func_decl(self.module, f).name.name;
        let m = self.typed.res.type_module(owner);
        format!(
            "{}::{}",
            item_path(self.typed, m, &mangle("r", record)),
            mangle("f", name)
        )
    }

    /// The Rust path of top-level function `f`.
    fn func_path(&self, f: FuncId) -> String {
        let name = &self.typed.res.func_decl(self.module, f).name.name;
        item_path(
            self.typed,
            self.typed.res.func_module(f),
            &mangle("f", name),
        )
    }

    /// `X` (an implementation) or `Self` (in a default hook) used as a
    /// value: the contract value.
    fn contract_value(&self, id: DefId) -> String {
        if self.typed.contract(id).is_some() {
            return "this.clone()".into();
        }
        let name = &self.typed.types[id.0 as usize].name;
        let m = self.typed.res.type_module(id);
        format!("{}()", item_path(self.typed, m, &mangle("i", name)))
    }

    /// A read of top-level value `f`.
    fn value_ref(&self, f: FuncId) -> String {
        let name = &self.typed.res.func_decl(self.module, f).name.name;
        format!(
            "{}()",
            item_path(
                self.typed,
                self.typed.res.func_module(f),
                &mangle("g", name)
            )
        )
    }

    /// The type arguments a generic call or construction was checked with.
    fn instance(&self, span: Span) -> Vec<Type> {
        self.typed.instances.get(&span).cloned().unwrap_or_default()
    }

    fn call(&mut self, call: &Expr, func: &Expr, args: &[Arg]) -> String {
        if let Some(&kind) = self.typed.calls.get(&call.span) {
            return self.special_call(kind, call.span, func, args);
        }
        let res = self.typed.res.uses.get(&func.span).copied();
        match res {
            Some(Res::Func(id)) => {
                let sig = self.typed.sigs[id.0 as usize].clone().unwrap();
                let names: Vec<&str> = sig.params.iter().map(|p| p.name.as_str()).collect();
                let name = format!(
                    "{}{}",
                    self.func_path(id),
                    turbofish(&self.instance(call.span), self.typed)
                );
                let map: Vec<(TypeParamId, Type)> = sig
                    .tparams
                    .iter()
                    .zip(self.instance(call.span))
                    .map(|(p, t)| (p.id, t))
                    .collect();
                let decl: Vec<Type> = sig.params.iter().map(|p| p.ty.clone()).collect();
                let v = self.ordered_call(&name, None, &names, args, Some((&decl, &map)));
                let v = self.failing(call.span, v);
                conv(v, &sig.ret, &map, false, 0)
            }
            Some(Res::Builtin(b)) => self.builtin(call, b, args),
            _ => unreachable!("call of a non-function reached codegen"),
        }
    }

    /// Construction, wrapping a value, method calls and `replace`.
    fn special_call(&mut self, kind: CallKind, span: Span, func: &Expr, args: &[Arg]) -> String {
        match kind {
            CallKind::Wrap(_) => self.expr(&args[0].value),
            CallKind::FnValue => {
                let t = self.fresh();
                let f = self.expr(func);
                let mut vals = Vec::new();
                for a in args {
                    vals.push(self.expr(&a.value));
                }
                let call = self.failing(span, format!("({t}.0)({})", vals.join(", ")));
                format!("{{ let {t} = {f}; {call} }}")
            }
            CallKind::ListMethod(m) => self.list_method(m, span, func, args),
            CallKind::DateOf => self.ordered_call(
                "::ouro_rt::Date::of",
                None,
                &["year", "month", "day"],
                args,
                None,
            ),
            CallKind::Variant(id, i) => {
                let typed = self.typed;
                let v = &typed.enum_info(id).expect("an enum").variants[i];
                // Fields in argument order: Rust evaluates a struct
                // literal's fields in the order written.
                let mut parts = Vec::new();
                let mut positional = 0;
                let map = typed.types[id.0 as usize].instance(&self.instance(span));
                for a in args {
                    let field = match &a.name {
                        Some(n) => n.name.clone(),
                        None => {
                            let f = v.fields[positional].name.clone();
                            positional += 1;
                            f
                        }
                    };
                    let value = self.expr(&a.value);
                    let declared = &v.fields.iter().find(|f| f.name == field).unwrap().ty;
                    let value = conv(value, declared, &map, true, 0);
                    parts.push(format!("{}: {value}", mangle("v", &field)));
                }
                self.build_variant(id, i, &parts, &self.instance(span))
            }
            CallKind::Method { func: f, receiver } => {
                let sig = self.typed.sigs[f.0 as usize].clone().unwrap();
                let callee = self.method_path(f);
                let ExprKind::Field { base, .. } = &func.kind else {
                    unreachable!("a method call's callee is a field access")
                };
                if receiver {
                    let names: Vec<&str> =
                        sig.params[1..].iter().map(|p| p.name.as_str()).collect();
                    let recv = self.expr(base);
                    let v = self.ordered_call(&callee, Some(recv), &names, args, None);
                    self.failing(span, v)
                } else {
                    let names: Vec<&str> = sig.params.iter().map(|p| p.name.as_str()).collect();
                    let v = self.ordered_call(&callee, None, &names, args, None);
                    self.failing(span, v)
                }
            }
            CallKind::ImplHook(f) => {
                let sig = self.typed.sigs[f.0 as usize].clone().unwrap();
                let owner = self.typed.res.func_locs[f.0 as usize]
                    .owner
                    .expect("a hook has an owner");
                let me = &self.typed.types[owner.0 as usize].name;
                let hook = &self.typed.res.func_decl(self.module, f).name.name;
                let m = self.typed.res.type_module(owner);
                let callee = item_path(self.typed, m, &mangle("j", &format!("{me}.{hook}")));
                let ExprKind::Field { base, .. } = &func.kind else {
                    unreachable!("a hook call's callee is a field access")
                };
                let recv = format!("&{}", self.expr(base));
                let names: Vec<&str> = sig.params.iter().map(|p| p.name.as_str()).collect();
                let v = self.ordered_call(&callee, Some(recv), &names, args, None);
                self.failing(span, v)
            }
            CallKind::Hook => {
                let ExprKind::Field { base, name } = &func.kind else {
                    unreachable!("a hook call's callee is a field access")
                };
                let Type::Named(cid, ..) = self.ty(base).clone() else {
                    unreachable!("a hook is called on a contract value")
                };
                let hook = self
                    .typed
                    .contract(cid)
                    .and_then(|c| c.hooks.iter().find(|h| h.name == name.name))
                    .expect("a checked hook exists");
                let sig = self.typed.sigs[hook.func.0 as usize].clone().unwrap();
                let names: Vec<&str> = sig.params.iter().map(|p| p.name.as_str()).collect();
                let t = self.fresh();
                let map = type_map(self.typed, self.ty(base));
                let decl: Vec<Type> = sig.params.iter().map(|p| p.ty.clone()).collect();
                let recv = self.expr(base);
                let call = self.ordered_call(
                    &format!("({t}.{})", mangle("w", &name.name)),
                    Some(format!("&{t}")),
                    &names,
                    args,
                    Some((&decl, &map)),
                );
                let call = self.failing(span, call);
                let call = conv(call, &sig.ret, &map, false, 0);
                format!("{{ let {t} = {recv}; {call} }}")
            }
            CallKind::Construct(id) => {
                // Fields in argument order (Rust evaluates a struct
                // literal's fields in the order written), then defaults.
                let typed = self.typed;
                let info = typed.record(id).expect("a record");
                let mut parts = Vec::new();
                let mut given = vec![false; info.fields.len()];
                let map = typed.types[id.0 as usize].instance(&self.instance(span));
                for a in args {
                    let name = &a.name.as_ref().expect("named field").name;
                    let i = info.fields.iter().position(|f| f.name == *name).unwrap();
                    given[i] = true;
                    let v = self.expr(&a.value);
                    let v = conv(v, &info.fields[i].ty, &map, true, 0);
                    parts.push(format!("{}: {v}", mangle("v", name)));
                }
                for (f, given) in info.fields.iter().zip(given) {
                    if !given {
                        let default = f.default.as_ref().expect("a missing field has a default");
                        let v = self.expr(default);
                        parts.push(format!("{}: {v}", mangle("v", &f.name)));
                    }
                }
                self.build(id, &parts, &self.instance(span))
            }
            CallKind::Replace(id) => {
                let typed = self.typed;
                let info = typed.record(id).expect("a record");
                let t = self.fresh();
                let map = type_map(typed, self.ty(&args[0].value));
                let base = self.expr(&args[0].value);
                let mut parts = Vec::new();
                let mut given = vec![false; info.fields.len()];
                for a in &args[1..] {
                    let name = &a.name.as_ref().expect("named field").name;
                    let i = info.fields.iter().position(|f| f.name == *name).unwrap();
                    given[i] = true;
                    let v = self.expr(&a.value);
                    let v = conv(v, &info.fields[i].ty, &map, true, 0);
                    parts.push(format!("{}: {v}", mangle("v", name)));
                }
                for (f, given) in info.fields.iter().zip(given) {
                    if !given {
                        let n = mangle("v", &f.name);
                        parts.push(format!("{n}: {t}.0.{n}.clone()"));
                    }
                }
                let built = self.build(id, &parts, &[]);
                format!("{{ let {t} = {base}; {built} }}")
            }
        }
    }

    /// `xs.map(f)` and the other list methods.
    fn list_method(&mut self, m: ListMethod, span: Span, func: &Expr, args: &[Arg]) -> String {
        let ExprKind::Field { base, .. } = &func.kind else {
            unreachable!("a list method call's callee is a field access")
        };
        let recv = self.expr(base);
        let elem = match self.ty(base) {
            Type::List(t) => (**t).clone(),
            _ => unreachable!("a list method on a non-list"),
        };
        let name = match m {
            ListMethod::Sorted => {
                return format!("::ouro_rt::list_sorted(&{recv})");
            }
            ListMethod::Map => "map",
            ListMethod::Filter => "filter",
            ListMethod::Fold => "fold",
            ListMethod::SortedBy => "sorted_by",
            ListMethod::Any => "any",
            ListMethod::All => "all",
            ListMethod::Find => "find",
        };
        if m == ListMethod::Fold {
            let init = self.expr(&args[0].value);
            let f = self.expr(&args[1].value);
            return self.failing(
                span,
                format!("::ouro_rt::list_fold(&{recv}, {init}, &*({f}).0)"),
            );
        }
        let f = self.expr(&args[0].value);
        let call = self.failing(span, format!("::ouro_rt::list_{name}(&{recv}, &*({f}).0)"));
        if m != ListMethod::Find {
            return call;
        }
        // `(T | None) | None` is `T | None`.
        match elem {
            Type::Param(..) => format!("::ouro_rt::Nullable::canon({call})"),
            Type::Optional(_) => format!("({call}).flatten()"),
            Type::None => format!("{{ let _ = {call}; }}"),
            _ => call,
        }
    }

    /// `r_R(Rc::new(d_R { fields }))`.
    fn build(&self, id: DefId, fields: &[String], targs: &[Type]) -> String {
        let name = &self.typed.types[id.0 as usize].name;
        let m = self.typed.res.type_module(id);
        format!(
            "{}({}({}{} {{ {} }}))",
            item_path(self.typed, m, &mangle("r", name)),
            self.rc_new(id),
            item_path(self.typed, m, &mangle("d", name)),
            turbofish(targs, self.typed),
            fields.join(", ")
        )
    }

    /// `callee(receiver, args...)` with the arguments in parameter order.
    /// Keyword arguments out of order are evaluated into temporaries first,
    /// so evaluation stays in source order (receiver first), as in Python.
    ///
    /// `generic`: the declared parameter types and the instance, when the
    /// callee is generic: arguments are converted to its representation.
    fn ordered_call(
        &mut self,
        callee: &str,
        receiver: Option<String>,
        params: &[&str],
        args: &[Arg],
        generic: Option<(&[Type], &TMap)>,
    ) -> String {
        let order = arg_order(params, args);
        let in_order = order.iter().enumerate().all(|(i, &a)| i == a);
        let arg_value = |this: &mut Self, ai: usize| {
            let v = this.expr(&args[ai].value);
            match (generic, order.iter().position(|&x| x == ai)) {
                (Some((decl, map)), Some(pi)) => conv(v, &decl[pi], map, true, 0),
                _ => v,
            }
        };
        if in_order {
            let mut vals: Vec<String> = receiver.into_iter().collect();
            for ai in 0..args.len() {
                vals.push(arg_value(self, ai));
            }
            return format!("{callee}({})", vals.join(", "));
        }
        let mut s = String::from("{ ");
        let mut temps = Vec::new();
        let recv = receiver.map(|r| {
            let t = self.fresh();
            let _ = write!(s, "let {t} = {r}; ");
            t
        });
        for ai in 0..args.len() {
            let t = self.fresh();
            let v = arg_value(self, ai);
            let _ = write!(s, "let {t} = {v}; ");
            temps.push(t);
        }
        let vals: Vec<&str> = recv
            .iter()
            .map(String::as_str)
            .chain(order.iter().map(|&i| temps[i].as_str()))
            .collect();
        let _ = write!(s, "{callee}({}) }}", vals.join(", "));
        s
    }

    fn builtin(&mut self, call: &Expr, b: Builtin, args: &[Arg]) -> String {
        match b {
            Builtin::Date => unreachable!("`Date(...)` reached codegen"),
            Builtin::Print => {
                let vals: Vec<String> = args
                    .iter()
                    .map(|a| format!("&{} as &dyn ::ouro_rt::Show", self.expr(&a.value)))
                    .collect();
                format!("::ouro_rt::print(&[{}])", vals.join(", "))
            }
            Builtin::Int => {
                let v = self.expr(&args[0].value);
                format!("::ouro_rt::float_to_int({v}, {})", self.loc(call.span))
            }
            Builtin::Float => {
                let v = self.expr(&args[0].value);
                format!("({v} as f64)")
            }
            Builtin::Str => {
                let v = self.expr(&args[0].value);
                format!("::ouro_rt::to_str(&{v})")
            }
            Builtin::CheckedAdd
            | Builtin::CheckedSub
            | Builtin::CheckedMul
            | Builtin::CheckedDiv
            | Builtin::CheckedMod => {
                let callee = format!("::ouro_rt::{}", b.name());
                self.ordered_call(&callee, None, &["a", "b"], args, None)
            }
            Builtin::CheckedPow => {
                self.ordered_call("::ouro_rt::checked_pow", None, &["base", "exp"], args, None)
            }
            Builtin::Join => {
                self.ordered_call("::ouro_rt::join", None, &["parts", "sep"], args, None)
            }
            Builtin::Chars => self.ordered_call("::ouro_rt::chars", None, &["s"], args, None),
            Builtin::Split => {
                self.ordered_call("::ouro_rt::split", None, &["s", "sep"], args, None)
            }
            Builtin::Exp => self.ordered_call("f64::exp", None, &["x"], args, None),
            Builtin::Log => self.ordered_call("f64::ln", None, &["x"], args, None),
            Builtin::Strip => self.ordered_call("::ouro_rt::strip", None, &["s"], args, None),
            Builtin::ParseInt => {
                self.ordered_call("::ouro_rt::parse_int", None, &["s"], args, None)
            }
            Builtin::Len => {
                let v = self.expr(&args[0].value);
                match self.ty(&args[0].value) {
                    Type::Str => format!("::ouro_rt::str_len(&{v})"),
                    _ => format!("::ouro_rt::List::len(&{v})"),
                }
            }
            Builtin::Sum => {
                let v = self.expr(&args[0].value);
                match self.ty(call) {
                    Type::Int => format!("::ouro_rt::sum_int(&{v}, {})", self.loc(call.span)),
                    _ => format!("::ouro_rt::sum_float(&{v})"),
                }
            }
            Builtin::Max | Builtin::Min if args.len() == 2 => {
                let a = self.expr(&args[0].value);
                let c = self.expr(&args[1].value);
                format!("::ouro_rt::{}2({a}, {c})", b.name())
            }
            Builtin::Max | Builtin::Min => {
                let v = self.expr(&args[0].value);
                format!("::ouro_rt::{}(&{v})", b.name())
            }
            Builtin::Range => {
                let vals: Vec<String> = args.iter().map(|a| self.expr(&a.value)).collect();
                match vals.as_slice() {
                    [stop] => format!("::ouro_rt::range(0i64, {stop})"),
                    [start, stop] => format!("::ouro_rt::range({start}, {stop})"),
                    _ => unreachable!("`range` with {} arguments reached codegen", vals.len()),
                }
            }
            Builtin::Bool => unreachable!("`bool(...)` reached codegen"),
            Builtin::Replace => unreachable!("`replace` is a special call"),
        }
    }
}

/// One `for` of a comprehension and the `if`s after it.
struct CompGroup<'a> {
    target: &'a CompTarget,
    iter: &'a Expr,
    filters: Vec<&'a Expr>,
}

/// Whether `e` contains a call that can raise.
fn expr_raises(e: &Expr, typed: &Typed) -> bool {
    let go = |x: &Expr| expr_raises(x, typed);
    match &e.kind {
        ExprKind::Call { func, args } => {
            typed.raising_calls.contains_key(&e.span)
                || go(func)
                || args.iter().any(|a| go(&a.value))
        }
        ExprKind::Field { base, .. } | ExprKind::Paren(base) => go(base),
        ExprKind::Unary { operand, .. } => go(operand),
        ExprKind::Index { base: a, index: b } | ExprKind::Binary { lhs: a, rhs: b, .. } => {
            go(a) || go(b)
        }
        ExprKind::Cond {
            then,
            cond,
            otherwise,
        } => go(then) || go(cond) || go(otherwise),
        ExprKind::FStr(parts) => parts.iter().any(|p| match p {
            FStrPart::Expr(x, _) => go(x),
            FStrPart::Lit { .. } => false,
        }),
        ExprKind::List(items) | ExprKind::Tuple(items) => items.iter().any(go),
        ExprKind::Comprehension { elem, clauses } => {
            go(elem)
                || clauses.iter().any(|c| match c {
                    CompClause::For { iter: x, .. } | CompClause::If { cond: x, .. } => go(x),
                })
        }
        // Creating a closure can't fail; its body's failing calls return
        // from the closure.
        ExprKind::Lambda(_) => false,
        ExprKind::Name(_)
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Bool(_)
        | ExprKind::None
        | ExprKind::Error => false,
    }
}

/// Whether `e` (a lambda body) uses `Self` in a default hook, which is the
/// reference `this` a closure must own.
fn uses_self(e: &Expr, typed: &Typed) -> bool {
    let mut found = false;
    walk(e, &mut |x| {
        if matches!(x.kind, ExprKind::Name(_))
            && matches!(typed.res.uses.get(&x.span), Some(Res::Type(id)) if typed.contract(*id).is_some())
        {
            found = true;
        }
    });
    found
}

/// Call `f` on `e` and every expression inside it, lambda bodies included.
fn walk(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    match &e.kind {
        ExprKind::Call { func, args } => {
            walk(func, f);
            for a in args {
                walk(&a.value, f);
            }
        }
        ExprKind::Field { base, .. } | ExprKind::Paren(base) => walk(base, f),
        ExprKind::Unary { operand, .. } => walk(operand, f),
        ExprKind::Index { base: a, index: b } | ExprKind::Binary { lhs: a, rhs: b, .. } => {
            walk(a, f);
            walk(b, f);
        }
        ExprKind::Cond {
            then,
            cond,
            otherwise,
        } => {
            walk(then, f);
            walk(cond, f);
            walk(otherwise, f);
        }
        ExprKind::FStr(parts) => {
            for p in parts {
                if let FStrPart::Expr(x, _) = p {
                    walk(x, f);
                }
            }
        }
        ExprKind::List(items) | ExprKind::Tuple(items) => {
            for i in items {
                walk(i, f);
            }
        }
        ExprKind::Comprehension { elem, clauses } => {
            for c in clauses {
                match c {
                    CompClause::For { iter: x, .. } | CompClause::If { cond: x, .. } => walk(x, f),
                }
            }
            walk(elem, f);
        }
        ExprKind::Lambda(l) => walk(&l.body, f),
        ExprKind::Name(_)
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Bool(_)
        | ExprKind::None
        | ExprKind::Error => {}
    }
}

/// Every local used in `e`, in order (with repeats).
fn local_uses(e: &Expr, typed: &Typed, out: &mut Vec<LocalId>) {
    let mut go = |x: &Expr| local_uses(x, typed, out);
    match &e.kind {
        ExprKind::Name(_) => {
            if let Some(Res::Local(id)) = typed.res.uses.get(&e.span) {
                out.push(*id);
            }
        }
        ExprKind::Call { func, args } => {
            go(func);
            for a in args {
                go(&a.value);
            }
        }
        ExprKind::Field { base, .. } | ExprKind::Paren(base) => go(base),
        ExprKind::Unary { operand, .. } => go(operand),
        ExprKind::Index { base: a, index: b } | ExprKind::Binary { lhs: a, rhs: b, .. } => {
            go(a);
            go(b);
        }
        ExprKind::Cond {
            then,
            cond,
            otherwise,
        } => {
            go(then);
            go(cond);
            go(otherwise);
        }
        ExprKind::FStr(parts) => {
            for p in parts {
                if let FStrPart::Expr(x, _) = p {
                    go(x);
                }
            }
        }
        ExprKind::List(items) | ExprKind::Tuple(items) => items.iter().for_each(go),
        ExprKind::Comprehension { elem, clauses } => {
            for c in clauses {
                match c {
                    CompClause::For { iter: x, .. } | CompClause::If { cond: x, .. } => go(x),
                }
            }
            go(elem);
        }
        ExprKind::Lambda(l) => go(&l.body),
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Bool(_)
        | ExprKind::None
        | ExprKind::Error => {}
    }
}

/// Wrap `raw` (of type `from`) into the wider type `to`: into `T | None`,
/// and through lists, tuples and optionals of those (covariance).
fn coerce(raw: String, from: &Type, to: &Type) -> String {
    if from == to {
        return raw;
    }
    match (from, to) {
        (Type::None, Type::Optional(_)) => {
            format!("{{ let _: () = {raw}; ::std::option::Option::None }}")
        }
        (Type::Optional(a), Type::Optional(b)) => format!(
            "::std::option::Option::map({raw}, |__c| {})",
            coerce("__c".into(), a, b)
        ),
        // In generic code `T` may be optional itself: keep `T | None` flat.
        (Type::Param(..), Type::Optional(b)) if from == &**b => {
            format!("::ouro_rt::Nullable::canon(::std::option::Option::Some({raw}))")
        }
        (_, Type::Optional(b)) => {
            format!("::std::option::Option::Some({})", coerce(raw, from, b))
        }
        (Type::List(a), Type::List(b)) => format!(
            "::ouro_rt::List::map(&{raw}, |__c| {})",
            coerce("__c".into(), a, b)
        ),
        (Type::Tuple(a), Type::Tuple(b)) => {
            let parts: Vec<String> = a
                .iter()
                .zip(b)
                .enumerate()
                .map(|(i, (a, b))| coerce(format!("__c.{i}"), a, b))
                .collect();
            format!("{{ let __c = {raw}; ({},) }}", parts.join(", "))
        }
        _ => raw,
    }
}

/// For each parameter, the index of the argument that fills it. The
/// checker has already matched arguments to parameters by Python's rules.
fn arg_order(params: &[&str], args: &[Arg]) -> Vec<usize> {
    params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            args.iter()
                .position(|a| a.name.as_ref().is_some_and(|n| n.name == *p))
                .unwrap_or(i)
        })
        .collect()
}

fn strip_parens(e: &Expr) -> &Expr {
    match &e.kind {
        ExprKind::Paren(inner) => strip_parens(inner),
        _ => e,
    }
}

fn is_self_call<'e>(e: &'e Expr, func: FuncId, typed: &Typed) -> Option<&'e [Arg]> {
    let ExprKind::Call { func: callee, args } = &e.kind else {
        return None;
    };
    match typed.res.uses.get(&callee.span) {
        Some(Res::Func(id)) if *id == func => Some(args),
        _ => None,
    }
}

/// Whether `e`, in `return` position, has a self call in tail position:
/// `e` itself, or (recursively) an arm of a conditional expression.
fn expr_has_tail_call(e: &Expr, func: FuncId, typed: &Typed) -> bool {
    let e = strip_parens(e);
    if is_self_call(e, func, typed).is_some() {
        return true;
    }
    match &e.kind {
        ExprKind::Cond {
            then, otherwise, ..
        } => expr_has_tail_call(then, func, typed) || expr_has_tail_call(otherwise, func, typed),
        _ => false,
    }
}

fn block_has_tail_call(block: &Block, func: FuncId, typed: &Typed) -> bool {
    block.stmts.iter().any(|s| match &s.kind {
        StmtKind::Return(Some(e)) => expr_has_tail_call(e, func, typed),
        StmtKind::If {
            branches,
            else_body,
        } => {
            branches
                .iter()
                .any(|b| block_has_tail_call(&b.body, func, typed))
                || else_body
                    .as_ref()
                    .is_some_and(|b| block_has_tail_call(b, func, typed))
        }
        StmtKind::Match { arms, .. } => arms
            .iter()
            .any(|a| block_has_tail_call(&a.body, func, typed)),
        _ => false,
    })
}

/// Whether the pattern binds any name.
fn has_binds(tp: &TPat) -> bool {
    match &tp.kind {
        TPatKind::Bind(_) | TPatKind::As(..) => true,
        TPatKind::Wild => false,
        TPatKind::Ctor(_, subs) | TPatKind::Or(subs) => subs.iter().any(has_binds),
    }
}

/// The pattern as a list of alternatives with no or-pattern inside.
fn expand_or(tp: &TPat) -> Vec<TPat> {
    match &tp.kind {
        TPatKind::Or(alts) => alts.iter().flat_map(expand_or).collect(),
        TPatKind::As(inner, id) => expand_or(inner)
            .into_iter()
            .map(|p| TPat {
                kind: TPatKind::As(Box::new(p), *id),
                ty: tp.ty.clone(),
            })
            .collect(),
        TPatKind::Ctor(c, subs) => {
            let mut out: Vec<Vec<TPat>> = vec![Vec::new()];
            for sub in subs {
                let options = expand_or(sub);
                out = out
                    .into_iter()
                    .flat_map(|prefix| {
                        options.iter().map(move |o| {
                            let mut p = prefix.clone();
                            p.push(o.clone());
                            p
                        })
                    })
                    .collect();
            }
            out.into_iter()
                .map(|subs| TPat {
                    kind: TPatKind::Ctor(c.clone(), subs),
                    ty: tp.ty.clone(),
                })
                .collect()
        }
        TPatKind::Wild | TPatKind::Bind(_) => vec![tp.clone()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mangling_is_injective_and_safe() {
        assert_eq!(mangle("f", "type"), "f_type");
        assert_eq!(mangle("v", "self"), "v_self");
        assert_eq!(mangle("f", "main"), "f_main");
        assert_eq!(mangle("v", "é"), "vu__xe9x");
        assert_eq!(mangle("v", "a_é"), "vu_a___xe9x");
        assert_ne!(mangle("v", "é_xe9x"), mangle("v", "éé"));
    }
}
