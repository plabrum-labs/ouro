use crate::pipeline::codegen::*;
use crate::pipeline::sema::exhaust::{Ctor, TPat, TPatKind};
use crate::pipeline::sema::flow;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

impl Gen<'_> {
    /// A `match` is a labeled block: the subject is evaluated once, then
    /// each arm in turn tests its pattern (and guard) and, if they hold,
    /// runs its body and leaves the block. The checker has proved that some
    /// arm matches, so falling off the end is unreachable.
    ///
    /// Patterns can't be written as Rust patterns, because an Ouro enum or
    /// record sits behind an `Rc`. Each pattern becomes a list of tests on
    /// the subject (`&&`-ed together) and a list of bindings.
    pub(crate) fn match_stmt(&mut self, scrutinee: v::Expr, arms: &[v::Case]) {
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
                .get(&arm.span())
                .expect("a checked arm has a pattern");
            let alts = if has_binds(tp) {
                expand_or(tp)
            } else {
                vec![tp.clone()]
            };
            for alt in &alts {
                self.arm_alt(alt, &subject, arm.guard(), arm.body(), &label);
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
            .all(|a| flow::block_flow(a.body(), &none) == flow::Flow::Exits)
        {
            self.line("::std::unreachable!();");
        }
    }

    /// The tests (all must hold) and bindings (name, value) that match the
    /// Rust value `subject` against `tp`. A test never reads a field before
    /// an earlier test has checked its case.
    pub(crate) fn pat_code(
        &self,
        tp: &TPat,
        subject: &str,
        conds: &mut Vec<String>,
        binds: &mut Vec<(crate::pipeline::sema::resolve::LocalId, String)>,
    ) {
        match &tp.kind {
            TPatKind::Wild => {}
            TPatKind::Bind(id) => binds.push((*id, format!("{subject}.clone()"))),
            TPatKind::Rest(id) => {
                let rest = &self.typed.local_types[id.0 as usize];
                binds.push((*id, relayout(format!("{subject}.clone()"), &tp.ty, rest)));
            }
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
                Ctor::Member(i) => {
                    let Type::Union(ts) = &tp.ty else {
                        unreachable!("a member pattern matches a union")
                    };
                    let u = format!("::ouro_rt::U{}::M{i}", ts.len());
                    conds.push(format!("::std::matches!(&{subject}, {u}(_))"));
                    if !matches!(subs[0].kind, TPatKind::Wild) {
                        let inner = format!(
                            "(match &{subject} {{ {u}(__x) => __x.clone(), _ => ::std::unreachable!() }})"
                        );
                        self.pat_code(&subs[0], &inner, conds, binds);
                    }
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
}
