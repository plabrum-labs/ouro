//! Typed AST → Rust source.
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
//! **Values**: `int` is `i64`, `str`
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

pub(crate) use crate::constructs::strings::codegen::str_lit;
use crate::driver::span::{SourceFile, SourceMap, Span};
use crate::pipeline::ast::*;
use crate::pipeline::sema::exhaust::{TPat, TPatKind};
use crate::pipeline::sema::resolve::{Builtin, FuncId, LocalId, Res};
use crate::pipeline::sema::typed::{Access, CallKind, DatePart, ExceptKind};
use crate::pipeline::sema::types::{DefId, Type, TypeParamId};
use crate::pipeline::sema::Typed;

/// Generate the Rust source of a whole program (one crate root) from a
/// checked program with no errors. The path of each file is what runtime
/// errors print.
pub fn generate(module: &Module, typed: &Typed, map: &SourceMap) -> String {
    crate::driver::stack::with_large_stack(|| generate_here(module, typed, map, false))
}

/// The probe program: the same items as [`generate`], with a `main` that
/// runs the `check` of every constant checked build and prints `i ok` or
/// `i err <message>` (newlines and backslashes in the message escaped) for
/// site `i`. It needs no entry `main`.
pub struct Probe {
    pub rust: String,
    /// Site `i` is `typed.const_checks[i]`: its file and the span of the call.
    pub sites: Vec<(crate::driver::span::FileId, Span)>,
}

/// Generate the probe program for a checked program with no errors.
pub fn generate_probe(module: &Module, typed: &Typed, map: &SourceMap) -> Probe {
    let rust = crate::driver::stack::with_large_stack(|| generate_here(module, typed, map, true));
    let sites = typed
        .const_checks
        .iter()
        .map(|c| (c.module, c.span))
        .collect();
    Probe { rust, sites }
}

/// A macro library: the program's items, its `Syntax` conversions, and an
/// `expand` that runs `macros` by name. `shipped`: the built-in macros,
/// linked into the compiler (no `main`).
pub fn generate_macro_library(
    module: &Module,
    typed: &Typed,
    map: &SourceMap,
    macros: Vec<(String, FuncId)>,
    shipped: bool,
) -> String {
    crate::driver::stack::with_large_stack(|| {
        generate_with(module, typed, map, false, Some((macros, shipped)))
    })
}

fn generate_here(module: &Module, typed: &Typed, map: &SourceMap, probe: bool) -> String {
    generate_with(module, typed, map, probe, None)
}

fn generate_with(
    module: &Module,
    typed: &Typed,
    map: &SourceMap,
    probe: bool,
    macro_lib: Option<(Vec<(String, FuncId)>, bool)>,
) -> String {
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
        pass_with: false,
        lend_rets: Vec::new(),
        extra_arg: None,
        probe,
        probe_runs: Vec::new(),
        json: Vec::new(),
        json_decoded: Vec::new(),
        macro_lib,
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

mod drop;
mod exprs;
mod helpers;
mod mangle;
mod stmts;
mod types;

pub(crate) use drop::*;
pub(crate) use helpers::*;
pub(crate) use mangle::item_path;
pub use mangle::mangle;
pub use types::rust_type;
pub(crate) use types::*;

pub(crate) struct Gen<'a> {
    pub(crate) module: &'a Module,
    pub(crate) typed: &'a Typed,
    map: &'a SourceMap,
    /// The module being generated.
    cur: usize,
    pub(crate) file: &'a SourceFile,
    pub(crate) out: String,
    pub(crate) indent: usize,
    /// Counter for `__tN` temporaries.
    tmp: usize,
    /// The function being generated.
    pub(crate) func: FuncId,
    /// Whether the current function contains a self tail call (and so is
    /// wrapped in `loop`).
    pub(crate) tail: bool,
    /// Where an error goes, innermost last: `None` leaves the function,
    /// `Some(label)` leaves that labeled block (a `try` body or a one-line
    /// `except` expression) with the error as its value.
    pub(crate) targets: Vec<Option<String>>,
    /// The variable holding the error each enclosing handler caught (for a
    /// bare `raise`); `None` for the handler of a `None`.
    pub(crate) caught: Vec<Option<String>>,
    /// The next call is a `return g(...)` in a lending function: it passes
    /// `__with` on and gives back its `Result` as is.
    pub(crate) pass_with: bool,
    /// The `__retN` variables of the `with` blocks being generated, innermost
    /// last: a `return` in the block stores its value there.
    pub(crate) lend_rets: Vec<String>,
    /// An argument `ordered_call` adds after the others (`__with`).
    pub(crate) extra_arg: Option<String>,
    /// Writing the probe program: a constant checked build is also recorded
    /// in `probe_runs`, and the program ends in a probe `main`.
    pub(crate) probe: bool,
    /// For each constant build seen, its index in `const_checks` and the
    /// Rust of its checked build (a `Result`).
    pub(crate) probe_runs: Vec<(usize, String)>,
    /// The concrete types `encode` and `decode` are called on or reach,
    /// in the order found; each gets `__json_enc_N` and `__json_dec_N`.
    pub(crate) json: Vec<Type>,
    /// The numbers in `json` that `decode` is called on directly: only they
    /// get a `__json_decode_N` (which raises `ValidationError`).
    pub(crate) json_decoded: Vec<usize>,
    /// Writing a macro library: its macros, and whether it is the built-in one.
    pub(crate) macro_lib: Option<(Vec<(String, FuncId)>, bool)>,
}

impl Gen<'_> {
    pub(crate) fn line(&mut self, s: &str) {
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
        self.out.push_str(s);
        self.out.push('\n');
    }

    /// Whether the current function can raise (it returns a `Result`).
    pub(crate) fn fallible(&self) -> bool {
        self.typed.sigs[self.func.0 as usize]
            .as_ref()
            .is_some_and(|s| !s.raises.is_empty())
    }

    /// Leave the current error target with error `e` (a Rust expression of
    /// type `__Raised`), as an expression of type `!`.
    pub(crate) fn propagate(&self, e: &str) -> String {
        match self.targets.last() {
            Some(Some(label)) => format!("break {label} ::std::result::Result::Err({e})"),
            _ => format!("return ::std::result::Result::Err({e})"),
        }
    }

    /// `rhs`, a call that can raise, as its success value; the error goes to
    /// the current target.
    pub(crate) fn failing(&self, span: Span, rhs: String) -> String {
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

    pub(crate) fn fresh(&mut self) -> String {
        self.tmp += 1;
        format!("__t{}", self.tmp)
    }

    pub(crate) fn loc(&self, span: Span) -> String {
        if span.file == crate::driver::source::PRELUDE_FILE {
            let (line, col) = self.file.line_col(0);
            return format!("&::ouro_rt::Loc {{ file: __FILE, line: {line}, col: {col} }}");
        }
        // Code a macro wrote is in the macro's file.
        let file = self.map.file(span.file);
        let (line, col) = file.line_col(span.start);
        let path = if file.path == self.file.path {
            "__FILE".to_string()
        } else {
            str_lit(&file.path)
        };
        format!("&::ouro_rt::Loc {{ file: {path}, line: {line}, col: {col} }}")
    }

    pub(crate) fn ty(&self, e: &Expr) -> &Type {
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
            self.file = if file == crate::driver::source::PRELUDE_FILE {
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
        self.file = self.map.file(typed.res.modules[0].file);
        self.emit_web();
        self.emit_json();
        if typed.uses_syntax || self.macro_lib.is_some() {
            self.emit_syntax();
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
        if self.probe {
            self.probes();
            return;
        }
        if let Some((macros, shipped)) = self.macro_lib.take() {
            self.emit_macro_entry(&macros, shipped);
            return;
        }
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
                DeclHead::Macro if self.macro_lib.is_none() => {}
                DeclHead::Def | DeclHead::Value | DeclHead::Macro => {
                    let f = (0..res.func_locs.len())
                        .map(|f| FuncId(f as u32))
                        .find(|&f| res.func_locs[f.0 as usize].decl == i && res.is_top_level(f))
                        .expect("every function has an id");
                    self.line("");
                    self.func = f;
                    if decl.head == DeclHead::Value {
                        self.value(decl);
                    } else if res.modules[m].name == "legacy_web" && decl.name.name == "handle" {
                        self.web_handle(decl);
                    } else if res.modules[m].name == "legacy_web" && decl.name.name == "serve" {
                        self.web_serve(decl);
                    } else if res.modules[m].library
                        && res.modules[m].name == "legacy_orm"
                        && crate::constructs::orm::codegen::is_orm_stub(&decl.name.name)
                    {
                        self.orm_stub(decl);
                    } else if res.modules[m].library
                        && res.modules[m].name == "json"
                        && crate::constructs::json::value::is_value_stub(&decl.name.name)
                    {
                        self.json_value_stub(decl);
                    } else {
                        self.decl(decl);
                    }
                }
                DeclHead::Record => {
                    let id = (0..res.type_decls.len())
                        .find(|&t| res.type_decls[t] == i)
                        .map(|t| DefId(t as u32))
                        .expect("every record has an id");
                    // `Query` is the runtime's type, not a generated struct.
                    if !types::is_orm_query(self.typed, id) {
                        self.line("");
                        self.record(id);
                    }
                }
                DeclHead::Enum => {
                    let id = (0..res.type_decls.len())
                        .find(|&t| res.type_decls[t] == i)
                        .map(|t| DefId(t as u32))
                        .expect("every enum has an id");
                    self.line("");
                    self.enum_decl(id);
                }
                DeclHead::Impl => {
                    let id = (0..res.type_decls.len())
                        .find(|&t| res.type_decls[t] == i)
                        .map(|t| DefId(t as u32))
                        .expect("every implementation has an id");
                    self.line("");
                    self.ext_impl_decl(id);
                }
                DeclHead::Contract | DeclHead::Module | DeclHead::Posting => {
                    let id = (0..res.type_decls.len())
                        .find(|&t| res.type_decls[t] == i)
                        .map(|t| DefId(t as u32))
                        .expect("every contract and module has an id");
                    if crate::constructs::macros::unroll::is_type_contract(decl) {
                        self.line("");
                        self.type_contract_trait(id);
                        continue;
                    }
                    self.line("");
                    if decl.head == DeclHead::Contract {
                        self.contract_decl(id);
                    } else {
                        self.impl_decl(id);
                    }
                }
                DeclHead::Hole => {}
                DeclHead::Form => {
                    if crate::constructs::orm::resolve::is_model(decl) {
                        self.orm_model(i);
                    }
                    if crate::constructs::deps::is_dependency(decl)
                        && res.scopes[m].forms.contains("dependency")
                    {
                        let f = (0..res.func_locs.len())
                            .map(|f| FuncId(f as u32))
                            .find(|&f| res.func_locs[f.0 as usize].decl == i && res.is_top_level(f))
                            .expect("every dependency has an id");
                        self.line("");
                        self.dependency_decl(decl, f);
                    }
                    if crate::constructs::web::check::is_group(decl)
                        && res.scopes[m].forms.contains("group")
                    {
                        let f = (0..res.func_locs.len())
                            .map(|f| FuncId(f as u32))
                            .find(|&f| res.func_locs[f.0 as usize].decl == i && res.is_top_level(f))
                            .expect("every group has an id");
                        self.line("");
                        self.func = f;
                        self.web_group(decl, f);
                    }
                }
                DeclHead::Type | DeclHead::Property => {}
            }
        }
        if self.is_json_library(m) {
            self.line("");
            self.json_builtin_impls();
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

    /// The constructor for the `Rc` field of type `id`'s wrapper.
    pub(crate) fn rc_new(&self, id: DefId) -> &'static str {
        if drop_walk(self.typed, id).is_some() {
            "::ouro_rt::Link::new"
        } else {
            "::std::rc::Rc::new"
        }
    }

    /// `impl Drop` for a wrapper of a type that holds itself: freeing the
    /// last reference walks the chain in a loop (see `ouro_rt::Link`).
    pub(crate) fn drop_impl(&mut self, id: DefId, name: &str, gen: &str, walk: &str) {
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

    /// A record's methods and properties: associated functions of `r`.
    pub(crate) fn methods(&mut self, r: &str, funcs: &[(String, FuncId)], gen: (&str, &str)) {
        let typed = self.typed;
        self.line(&format!("impl{} {r}{} {{", gen.0, gen.1));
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
}

#[cfg(test)]
mod tests;
