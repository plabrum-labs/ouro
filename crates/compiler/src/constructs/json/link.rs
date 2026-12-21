//! What the compiler writes for the library's `Json` contract: the
//! implementations for the built-in types, which link to the `*_to_json` and
//! `*_from_json` functions of `json.ouro`, and the field checks of records
//! that wrap a value (`checked_at`), which can't be a trait impl because such
//! a record has the representation of its base.

use crate::driver::span::Span;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::resolve::FuncId;
use crate::pipeline::sema::types::{optional, union_of, DefId, Type, TypeParamId};
use crate::pipeline::tree::v;

impl Gen<'_> {
    pub(crate) fn is_json_library(&self, m: usize) -> bool {
        let module = &self.typed.res.modules[m];
        module.library && module.name == "json"
    }

    fn traps_at_caller(&self, f: FuncId) -> bool {
        let decl = self.typed.res.func_parts(self.tree, f);
        decl.name().text() == "encode"
            && self
                .typed
                .res
                .modules
                .iter()
                .any(|m| m.library && m.name == "json" && m.file == decl.name().span().file)
    }

    /// A call of `encode` reports a trap in the text it writes (`nan`) at the
    /// user's call.
    pub(crate) fn at_caller(&self, f: FuncId, span: Span, call: String) -> String {
        if !self.traps_at_caller(f) {
            return call;
        }
        let loc = self.loc(span);
        format!(
            "{{ let __p = ::ouro_rt::json::enter({loc}); let __r = {call}; ::ouro_rt::json::leave(__p); __r }}"
        )
    }

    fn json_fn(&self, name: &str) -> String {
        let m = self
            .typed
            .res
            .type_module(self.typed.res.library_item("json", "Json").expect("json"));
        item_path(self.typed, m, &mangle("f", name))
    }

    pub(crate) fn json_builtin_impls(&mut self) {
        let Some(cid) = self.typed.res.library_item("json", "Json") else {
            return;
        };
        let typed = self.typed;
        let info = typed.contract(cid).expect("a contract");
        let trait_path = self.contract_trait(cid);
        let scalars = [
            (typed.bool(), "bool"),
            (typed.int(), "int"),
            (typed.float(), "float"),
            (typed.str(), "str"),
            (Type::Date, "date"),
            (Type::DateTime, "datetime"),
        ];
        let mut targets: Vec<(String, String, String, String)> = scalars
            .iter()
            .map(|(t, n)| {
                (
                    String::new(),
                    rust_type(t, typed),
                    (*n).to_string(),
                    String::new(),
                )
            })
            .collect();
        let bound = format!("t_T: Clone + 'static + ::ouro_rt::Nullable + {trait_path}");
        targets.push((
            format!("<{bound}>"),
            "::ouro_rt::List<t_T>".into(),
            "list".into(),
            "::<t_T>".into(),
        ));
        targets.push((
            format!("<{bound}>"),
            "::ouro_rt::Dict<::ouro_rt::Str, t_T>".into(),
            "dict".into(),
            "::<t_T>".into(),
        ));
        targets.push((
            format!("<{bound}>"),
            "::std::option::Option<t_T>".into(),
            "option".into(),
            "::<t_T>".into(),
        ));
        for (params, ty, stem, turbofish) in targets {
            self.line(&format!("impl{params} {trait_path} for {ty} {{"));
            for h in &info.hooks {
                let sig = self.trait_sig(cid, h, &[]);
                let sigp = typed.sigs[h.func.0 as usize].as_ref().expect("a signature");
                let args: Vec<String> = sigp.params.iter().map(|p| mangle("v", &p.name)).collect();
                let call = match h.name.as_str() {
                    "to_json" => format!("{}{turbofish}", self.json_fn(&format!("{stem}_to_json"))),
                    "from_json" => {
                        format!("{}{turbofish}", self.json_fn(&format!("{stem}_from_json")))
                    }
                    "encode" => format!("{}::<Self>", self.json_fn("encode_via")),
                    "decode" => format!("{}::<Self>", self.json_fn("decode_via")),
                    other => unreachable!("the Json hook `{other}`"),
                };
                let mut call = format!("{call}({})", args.join(", "));
                if h.name == "from_json" && stem == "option" {
                    let t = Type::Param(TypeParamId(u32::MAX - 1), "T".into());
                    let problems = typed.res.library_item("json", "Problems").expect("json");
                    let problems = Type::Named(problems, "Problems".into(), Vec::new());
                    let decoded = union_of(vec![t.clone(), problems.clone()]);
                    let laid = Type::Union(vec![optional(t), problems]);
                    call = relayout(call, &optional(decoded), &laid);
                }
                self.line(&format!("    {sig} {{ {call} }}"));
            }
            self.line("}");
        }
    }

    /// Whether `f` is the library function `name` of `json`.
    pub(crate) fn is_json_fn(&self, f: crate::pipeline::sema::resolve::FuncId, name: &str) -> bool {
        let m = self.typed.res.func_module(f);
        self.is_json_library(m) && self.typed.res.func_parts(self.tree, f).name().text() == name
    }

    /// `checked_at(decoded, path)`: when the decoded type holds a record that
    /// wraps a value and has a `check`, run the checks on what decoded and
    /// turn each failure into a problem at its path.
    pub(crate) fn json_checked_call(&mut self, call: v::Expr, args: &[v::Arg]) -> String {
        let decoded = self.expr(args[0].value());
        let path = self.expr(args[1].value());
        let t = self
            .instance(call.span())
            .into_iter()
            .next()
            .expect("`checked_at` has a type argument");
        let typed = self.typed;
        let (Some(problem_id), Some(problems_id)) = (
            typed.res.library_item("json", "Problem"),
            typed.res.library_item("json", "Problems"),
        ) else {
            return decoded;
        };
        let Some(body) = self.json_checks(&t, "__v", "&*__path", problem_id, 0) else {
            return format!("{{ let __d = {decoded}; let _ = {path}; __d }}");
        };
        let problem_ty = rust_type(
            &Type::Named(problem_id, "Problem".into(), Vec::new()),
            typed,
        );
        let problems_ty = Type::Named(problems_id, "Problems".into(), Vec::new());
        let normal = union_of(vec![t.clone(), problems_ty.clone()]);
        let laid = Type::Union(vec![t, problems_ty]);
        let problems = self.build(
            problems_id,
            &["v_items: ::ouro_rt::List::from_vec(__out)".to_string()],
            &[],
        );
        let checked = format!(
            "{{ let __d = {}; let __path = {path}; match &__d {{ ::ouro_rt::U2::M0(__v) => {{ let mut __out: ::std::vec::Vec<{problem_ty}> = ::std::vec::Vec::new(); {body} if __out.is_empty() {{ __d.clone() }} else {{ ::ouro_rt::U2::M1({problems}) }} }} _ => __d.clone() }} }}",
            relayout(decoded, &normal, &laid)
        );
        relayout(checked, &laid, &normal)
    }

    /// Statements that run the checks of the value `val` (a reference to a
    /// `t`) and push a `Problem` at `path` (a `&str`) for each failure; `None`
    /// when no part of `t` has a check.
    fn json_checks(
        &mut self,
        t: &Type,
        val: &str,
        path: &str,
        problem_id: DefId,
        depth: usize,
    ) -> Option<String> {
        match t {
            Type::Optional(inner) => {
                let x = format!("__o{depth}");
                let body = self.json_checks(inner, &x, path, problem_id, depth + 1)?;
                Some(format!(
                    "if let ::std::option::Option::Some({x}) = {val} {{ {body} }}"
                ))
            }
            Type::List(inner) => {
                let (i, x, q) = (
                    format!("__i{depth}"),
                    format!("__x{depth}"),
                    format!("__q{depth}"),
                );
                let item_path = format!("&*{q}");
                let body = self.json_checks(inner, &x, &item_path, problem_id, depth + 1)?;
                Some(format!(
                    "for ({i}, {x}) in ::ouro_rt::List::as_slice({val}).iter().enumerate() {{ let {q} = ::std::format!(\"{{}}[{{}}]\", {path}, {i}); {body} }}"
                ))
            }
            Type::Dict(_, inner) => {
                let (k, x, q) = (
                    format!("__k{depth}"),
                    format!("__x{depth}"),
                    format!("__q{depth}"),
                );
                let item_path = format!("&*{q}");
                let body = self.json_checks(inner, &x, &item_path, problem_id, depth + 1)?;
                Some(format!(
                    "for ({k}, {x}) in ::ouro_rt::Dict::as_slice({val}).iter() {{ let {q} = ::std::format!(\"{{}}.{{}}\", {path}, {k}); {body} }}"
                ))
            }
            Type::Named(id, ..) => {
                let typed = self.typed;
                let info = typed.any_record(*id)?;
                let base = info.base.clone()?;
                let own = info.checked.zip(info.invalid);
                let inner = self.json_checks(&base, val, path, problem_id, depth + 1);
                let Some((check, invalid)) = own else {
                    return inner;
                };
                let iname = typed.types[invalid.0 as usize].name.clone();
                let inv = rust_type(
                    &Type::Named(invalid, iname.as_str().into(), Vec::new()),
                    typed,
                );
                let check_path = self.method_path(check);
                let problem = self.build(
                    problem_id,
                    &[
                        format!("v_path: ::ouro_rt::Str::from({path})"),
                        "v_message: __i.0.v_message.clone()".to_string(),
                    ],
                    &[],
                );
                let n = format!("__n{depth}");
                let inner = inner.unwrap_or_default();
                Some(format!(
                    "let {n} = __out.len(); {inner} if __out.len() == {n} {{ if let ::std::result::Result::Err(__e) = {check_path}(({val}).clone()) {{ if let ::std::option::Option::Some(__i) = <{inv} as crate::__Error>::caught(&__e) {{ __out.push({problem}); }} }} }}"
                ))
            }
            _ => None,
        }
    }
}
