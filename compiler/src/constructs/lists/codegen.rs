use crate::driver::span::Span;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::typed::*;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

impl Gen<'_> {
    /// `[elem for x in xs if p for y in ys]` as one iterator chain (see the
    /// module docs).
    pub(crate) fn comprehension(
        &mut self,
        e: v::Expr,
        elem: v::Expr,
        clauses: &[v::Clause],
    ) -> String {
        match self.ty(e).clone() {
            Type::List(t) => self.comp_list(e, elem, clauses, &t),
            Type::Dict(k, v) => {
                let pairs = self.comp_list(e, elem, clauses, &Type::Tuple(vec![*k, *v]));
                format!("::ouro_rt::Dict::from_list(&{pairs})")
            }
            _ => unreachable!("a comprehension's type is a list or a dict"),
        }
    }

    /// The list of the elements of a comprehension, of element type `t`.
    fn comp_list(&mut self, e: v::Expr, elem: v::Expr, clauses: &[v::Clause], t: &Type) -> String {
        // Each `for` with the `if`s that follow it.
        let mut groups: Vec<CompGroup> = Vec::new();
        for c in clauses {
            match *c {
                v::Clause::CompFor(f) => groups.push(CompGroup {
                    target: f.target(),
                    iter: f.iter(),
                    filters: Vec::new(),
                }),
                v::Clause::CompIf(i) => groups
                    .last_mut()
                    .expect("a comprehension starts with `for`")
                    .filters
                    .push(i.cond()),
            }
        }
        if expr_raises(e, self.typed) {
            return self.comp_loops(&groups, elem, t);
        }
        // The chain wraps user expressions in closures, which a failing call
        // can't leave (`return`/`break` don't cross a closure): none of them
        // contain one, or this comprehension would be lowered as loops.
        let chain = self.comp_chain(&groups, 0, elem);
        format!(
            "::std::iter::Iterator::collect::<::ouro_rt::List<{}>>({chain})",
            rust_type(t, self.typed)
        )
    }

    /// A comprehension with a failing call inside: nested `for` loops that
    /// push into a vector, so errors leave through `return`/`break`.
    pub(crate) fn comp_loops(&mut self, groups: &[CompGroup], elem: v::Expr, t: &Type) -> String {
        let mut code = String::new();
        for g in groups {
            let var = rust_pattern(g.target);
            let iter = self.comp_iter(g.iter);
            code.push_str(&format!(
                "for {var} in ::std::iter::IntoIterator::into_iter({iter}) {{ "
            ));
            for &f in &g.filters {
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
    pub(crate) fn comp_chain(&mut self, groups: &[CompGroup], j: usize, elem: v::Expr) -> String {
        let g = &groups[j];
        let var = rust_pattern(g.target);
        // Names bound by this `for` and later ones aren't captured.
        let later: Vec<Span> = groups[j..]
            .iter()
            .flat_map(|g| g.target.names())
            .map(|n| n.span())
            .collect();
        let iter = self.comp_iter(g.iter);
        let mut chain = format!("::std::iter::IntoIterator::into_iter({iter})");
        for &f in &g.filters {
            let captures = self.captures(&[f], &later);
            let body = self.expr(f);
            chain = format!(
                "::std::iter::Iterator::filter({chain}, {{ {captures}move |{var}: &_| {body} }})"
            );
        }
        let (method, body_exprs, body) = if j + 1 == groups.len() {
            ("map", vec![elem], self.expr(elem))
        } else {
            let mut exprs: Vec<v::Expr> = Vec::new();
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

    /// What a `for` goes through: the list, or the `items()` of an `Iterable`.
    fn comp_iter(&mut self, iter: v::Expr) -> String {
        let code = self.expr(iter);
        match self.typed.iterables.get(&iter.span()) {
            Some(call) => self.operator_call(call, self.ty(iter).clone(), &[code], iter.span()),
            None => code,
        }
    }

    /// `xs.map(f)` and the other list methods.
    pub(crate) fn list_method(
        &mut self,
        m: ListMethod,
        span: Span,
        func: v::Expr,
        args: &[v::Arg],
    ) -> String {
        let v::Expr::Attr(attr) = func else {
            unreachable!("a list method call's callee is a field access")
        };
        let base = attr.base();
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
            let init = self.expr(args[0].value());
            let f = self.expr(args[1].value());
            return self.failing(
                span,
                format!("::ouro_rt::list_fold(&{recv}, {init}, &*({f}).0)"),
            );
        }
        let f = self.expr(args[0].value());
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
}

/// The Rust pattern that binds what `target` binds.
fn rust_pattern(target: v::Target) -> String {
    match target {
        v::Target::Name(n) => mangle("v", n.text()),
        v::Target::Discard(_) => "_".into(),
        v::Target::Targets(items) => {
            let parts: Vec<String> = items.items().map(rust_pattern).collect();
            format!("({})", parts.join(", "))
        }
    }
}
