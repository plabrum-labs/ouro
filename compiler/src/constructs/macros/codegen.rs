use ouro_rt::macros::Node;
use ouro_rt::syntax::Kind;

use super::encode::Enc;
use crate::pipeline::ast::*;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::resolve::{FuncId, Item};
use crate::pipeline::sema::types::{DefId, Type};

/// The template a quote's body becomes: one node, or a `stmts`/`decls`
/// node holding several.
pub(crate) fn template(q: &Quote) -> Node {
    let mut enc = Enc::template();
    match &q.body {
        QuoteBody::Expr(e) => enc.expr(e),
        QuoteBody::Arg(a) => enc.arg(a),
        QuoteBody::Arm(a) => enc.arm(a),
        QuoteBody::Stmts(stmts) if stmts.len() == 1 => enc.stmt(&stmts[0]),
        QuoteBody::Stmts(stmts) => {
            let kids = stmts.iter().map(|s| enc.stmt(s)).collect();
            Node::new(Kind::Stmts, "", kids, -(q.kw_span.start as i64) - 1)
        }
        QuoteBody::Decls(items) if items.len() == 1 => enc.member(&items[0]),
        QuoteBody::Decls(items) => {
            let kids = items.iter().map(|m| enc.member(m)).collect();
            Node::new(Kind::Decls, "", kids, -(q.kw_span.start as i64) - 1)
        }
    }
}

fn node_rust(n: &Node) -> String {
    let kids: Vec<String> = n.children.iter().map(node_rust).collect();
    format!(
        "::ouro_rt::macros::Node::new(::ouro_rt::syntax::Kind::{:?}, {}, ::std::vec![{}], {})",
        n.kind,
        str_lit(&n.text),
        kids.join(", "),
        n.at
    )
}

/// The node kind of a `Kind` case: `TName` is `t_name`.
pub(crate) fn wire_kind(case: &str) -> String {
    if case == "NoneLit" {
        return "none".into();
    }
    let mut out = String::new();
    for (i, c) in case.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

impl Gen<'_> {
    pub(crate) fn quote_expr(&mut self, q: &Quote) -> String {
        let t = node_rust(&template(q));
        let holes: Vec<String> = q
            .holes
            .iter()
            .map(|h| {
                let v = self.expr(&h.expr);
                if h.splice {
                    format!(
                        "::ouro_rt::macros::Hole::Many(({v}).as_slice().iter().map(crate::__Quote::node).collect())"
                    )
                } else {
                    format!("::ouro_rt::macros::Hole::One(crate::__Quote::node(&{v}))")
                }
            })
            .collect();
        format!(
            "crate::__from_node(::ouro_rt::macros::fill({t}, ::std::vec![{}]))",
            holes.join(", ")
        )
    }

    fn macros_type_id(&self, name: &str) -> Option<DefId> {
        let m = self.typed.res.macros_module()?;
        match self.typed.res.scopes[m].own.get(name)? {
            Item::Type(id) => Some(*id),
            _ => None,
        }
    }

    /// `__to_node`, `__from_node` and `__Quote`: the `macros` module's
    /// `Syntax` and its views, and the runtime's `Node`.
    pub(crate) fn emit_syntax(&mut self) {
        let typed = self.typed;
        let (Some(id), Some(kind)) = (self.macros_type_id("Syntax"), self.macros_type_id("Kind"))
        else {
            return;
        };
        let syntax = Type::Named(id, "Syntax".into(), Vec::new());
        let r = rust_type(&syntax, typed);
        let k = rust_type(&Type::Named(kind, "Kind".into(), Vec::new()), typed);
        let d = k.replace("::e_Kind", "::d_Kind");
        let cases: Vec<String> = typed
            .enum_info(kind)
            .map(|e| e.variants.iter().map(|v| v.name.clone()).collect())
            .unwrap_or_default();
        let v = |n: &str| mangle("v", n);
        self.line("");
        self.line(&format!("fn __kind_to(k: &{k}) -> &'static str {{"));
        self.line("    match &*k.0 {");
        for c in &cases {
            self.line(&format!(
                "        {d}::c_{c} => {},",
                str_lit(&wire_kind(c))
            ));
        }
        self.line("    }");
        self.line("}");
        self.line(&format!("fn __kind_from(k: &str) -> {k} {{"));
        self.line(&format!("    {k}(::std::rc::Rc::new(match k {{"));
        for c in &cases {
            self.line(&format!(
                "        {} => {d}::c_{c},",
                str_lit(&wire_kind(c))
            ));
        }
        self.line(&format!("        _ => {d}::c_Error,"));
        self.line("    }))");
        self.line("}");
        self.line(&format!(
            "pub(crate) fn __to_node(s: &{r}) -> ::ouro_rt::macros::Node {{"
        ));
        self.line(&format!(
            "    ::ouro_rt::macros::Node {{ kind: ::ouro_rt::syntax::Kind::from_name(__kind_to(&s.0.{})).unwrap_or(::ouro_rt::syntax::Kind::Error), text: s.0.{}.to_string(), children: s.0.{}.as_slice().iter().map(__to_node).collect(), at: s.0.{} }}",
            v("kind"),
            v("text"),
            v("children"),
            v("at")
        ));
        self.line("}");
        let fields = [
            format!("{}: __kind_from(n.kind.name())", v("kind")),
            format!("{}: ::ouro_rt::Str::from(n.text)", v("text")),
            format!(
                "{}: ::ouro_rt::List::from_vec(n.children.into_iter().map(__from_node).collect())",
                v("children")
            ),
            format!("{}: n.at", v("at")),
        ];
        let build = self.build(id, &fields, &[]);
        self.line(&format!(
            "pub(crate) fn __from_node(n: ::ouro_rt::macros::Node) -> {r} {{"
        ));
        self.line(&format!("    {build}"));
        self.line("}");
        self.line("pub(crate) trait __Quote { fn node(&self) -> ::ouro_rt::macros::Node; }");
        let leaf = |kind: &str, text: &str| {
            format!("::ouro_rt::macros::Node::leaf({kind}, {text}, ::ouro_rt::macros::PLAIN)")
        };
        let quote_impl = |ty: &str, body: String| {
            format!("impl __Quote for {ty} {{ fn node(&self) -> ::ouro_rt::macros::Node {{ {body} }} }}")
        };
        self.line(&quote_impl(
            "::ouro_rt::Str",
            leaf("::ouro_rt::macros::PLAIN_STR", "self"),
        ));
        self.line(&quote_impl(
            "i64",
            leaf("::ouro_rt::syntax::Kind::Int", "&self.to_string()"),
        ));
        self.line(&quote_impl(
            "bool",
            leaf(
                "::ouro_rt::syntax::Kind::Bool",
                "if *self { \"True\" } else { \"False\" }",
            ),
        ));
        self.line(&quote_impl(&r, "__to_node(self)".into()));
        self.line(&format!(
            "impl<T: __Quote> __Quote for ::std::option::Option<T> {{ fn node(&self) -> ::ouro_rt::macros::Node {{ match self {{ Some(x) => x.node(), None => {} }} }} }}",
            leaf("::ouro_rt::syntax::Kind::Absent", "\"\"")
        ));
        let Some(m) = typed.res.macros_module() else {
            return;
        };
        let mut views: Vec<(String, DefId)> = typed.res.scopes[m]
            .own
            .iter()
            .filter_map(|(n, i)| match i {
                Item::Type(t) => Some((n.clone(), *t)),
                _ => None,
            })
            .filter(|(_, t)| {
                typed.record(*t).is_some_and(|rec| {
                    rec.fields
                        .iter()
                        .any(|f| f.name == "syntax" && f.ty == syntax)
                })
            })
            .collect();
        views.sort();
        for (n, t) in views {
            let ty = rust_type(&Type::Named(t, n.as_str().into(), Vec::new()), typed);
            self.line(&quote_impl(
                &ty,
                format!("__to_node(&self.0.{})", v("syntax")),
            ));
        }
    }

    /// The end of a macro library: `expand`, which runs a macro by name,
    /// and for a user's library a `main` that serves the compiler.
    pub(crate) fn emit_macro_entry(&mut self, macros: &[(String, FuncId)], shipped: bool) {
        let typed = self.typed;
        let Some(m) = typed.res.macros_module() else {
            return;
        };
        let use_of = item_path(typed, m, &mangle("f", "use_of"));
        self.line("");
        self.line("pub fn expand(name: &str, node: ::ouro_rt::macros::Node) -> ::std::option::Option<::ouro_rt::macros::Node> {");
        self.line("    let nothing = || ::ouro_rt::macros::Node::new(::ouro_rt::syntax::Kind::Decls, \"\", ::std::vec::Vec::new(), -1);");
        self.line("    match name {");
        for (name, f) in macros {
            let fm = typed.res.func_module(*f);
            let path = item_path(typed, fm, &mangle("f", name));
            let call = format!("{path}({use_of}(crate::__from_node(node)))");
            let out = match typed.sigs[f.0 as usize].as_ref().map(|s| &s.ret) {
                Some(Type::None) => format!("{{ {call}; nothing() }}"),
                Some(Type::Optional(_)) => {
                    format!("match {call} {{ Some(s) => crate::__to_node(&s), None => nothing() }}")
                }
                _ => format!("crate::__to_node(&{call})"),
            };
            self.line(&format!(
                "        {} => ::std::option::Option::Some({out}),",
                str_lit(name)
            ));
        }
        self.line("        _ => ::std::option::Option::None,");
        self.line("    }");
        self.line("}");
        if shipped {
            self.line("");
            self.line("pub fn has_macro(name: &str) -> bool {");
            let names: Vec<String> = macros.iter().map(|(n, _)| str_lit(n)).collect();
            self.line(&format!("    matches!(name, {})", names.join(" | ")));
            self.line("}");
        }
        if !shipped {
            self.line("");
            self.line("fn __serve() { ::ouro_rt::macros::serve(expand) }");
            self.line("");
            self.line("fn main() {");
            self.line("    ::ouro_rt::run_main(__serve);");
            self.line("}");
        }
    }
}
