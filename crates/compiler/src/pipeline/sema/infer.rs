//! Type-argument inference for generic calls.

use crate::driver::span::Span;
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::types::{is_subtype, union_of, Type, TypeParamId};
use crate::pipeline::tree::v;

/// An argument waiting for its parameter type to be fully known.
pub(crate) struct Pending<'e> {
    pub(crate) expr: v::Expr<'e>,
    /// `None` for an empty list literal, checked against the instantiated
    /// parameter type instead.
    pub(crate) found: Option<Type>,
    /// The parameter's type, mentioning generic parameters.
    pub(crate) pat: Type,
    pub(crate) ctx: PendingCtx,
    /// A lambda: synthesized in `finish_infer`, with a parameter type that
    /// the other arguments have determined by then.
    pub(crate) lambda: bool,
}

pub(crate) enum PendingCtx {
    Arg { func: String, param: ParamSig },
    Field { record: String, field: FieldInfo },
}

pub(crate) struct Bound {
    pub(crate) id: TypeParamId,
    pub(crate) ty: Type,
    /// The argument that bound it.
    pub(crate) at: Option<Span>,
}

/// Type inference for one generic call: what each generic parameter has
/// been bound to so far.
pub(crate) struct Infer<'e> {
    pub(crate) params: Vec<TypeParamInfo>,
    pub(crate) bound: Vec<Bound>,
    /// Guesses from the type the result is expected to have. An argument's
    /// type wins over a guess unless it fits inside it (`Ok(1)` expected as
    /// `Result[int | None, E]`).
    pub(crate) seeds: Vec<(TypeParamId, Type)>,
    pub(crate) pending: Vec<Pending<'e>>,
    /// An argument of unknown type was seen, which may be why a parameter
    /// is undetermined.
    pub(crate) saw_error: bool,
}

/// Two arguments want one type parameter to be different types.
pub(crate) struct Conflict {
    pub(crate) param: String,
    pub(crate) first: Type,
    pub(crate) first_at: Option<Span>,
    pub(crate) second: Type,
}

impl<'e> Infer<'e> {
    pub(crate) fn new(params: Vec<TypeParamInfo>) -> Infer<'e> {
        Infer {
            params,
            bound: Vec::new(),
            seeds: Vec::new(),
            pending: Vec::new(),
            saw_error: false,
        }
    }

    /// What is known so far, guesses included: the hint for an argument.
    pub(crate) fn partial(&self) -> Vec<(TypeParamId, Type)> {
        // `None` says little about a parameter that the context expects to
        // be optional (`xs.fold(None, ...)` as `int | None`).
        let mut m: Vec<(TypeParamId, Type)> = self
            .bound
            .iter()
            .map(|b| {
                let seed = self.seeds.iter().find(|(id, _)| *id == b.id);
                match seed {
                    Some((_, s)) if b.ty == Type::None && s.is_optional() => (b.id, s.clone()),
                    _ => (b.id, b.ty.clone()),
                }
            })
            .collect();
        for (id, t) in &self.seeds {
            if !m.iter().any(|(p, _)| p == id) {
                m.push((*id, t.clone()));
            }
        }
        m
    }

    /// The final binding of each parameter that has one.
    pub(crate) fn map(&self) -> Vec<(TypeParamId, Type)> {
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

    pub(crate) fn is_param(&self, id: TypeParamId) -> bool {
        self.params.iter().any(|p| p.id == id)
    }

    /// Whether `t` mentions one of the parameters being inferred (as
    /// opposed to a parameter of the enclosing function).
    pub(crate) fn mentions(&self, t: &Type) -> bool {
        match t {
            Type::Param(id, _) => self.is_param(*id),
            Type::Optional(t) | Type::List(t) => self.mentions(t),
            Type::Dict(k, v) => self.mentions(k) || self.mentions(v),
            Type::Tuple(ts) | Type::Union(ts) => ts.iter().any(|t| self.mentions(t)),
            Type::Named(_, _, args) => args.iter().any(|t| self.mentions(t)),
            Type::Fn {
                params,
                ret,
                raises,
                ..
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
    pub(crate) fn hint(&self, ty: &Type) -> Type {
        let mut map = self.partial();
        for p in &self.params {
            if !map.iter().any(|(id, _)| *id == p.id) {
                map.push((p.id, Type::Error));
            }
        }
        ty.subst(&map)
    }

    /// Match the members of the union pattern `ps` against `found`: each
    /// member that isn't an inferred parameter with the member of `found`
    /// it stands for, and the inferred parameter (if any) with what is left
    /// of `found`, `None` included.
    fn split_union<'a>(
        &self,
        ps: &'a [Type],
        found: &Type,
    ) -> (Vec<(&'a Type, Type)>, Option<UnionRest<'a>>) {
        let (mut left, has_none): (Vec<Type>, bool) = match found {
            Type::Union(fs) => (fs.clone(), false),
            Type::Optional(i) => match &**i {
                Type::Union(fs) => (fs.clone(), true),
                i => (vec![i.clone()], true),
            },
            Type::None => (Vec::new(), true),
            f => (vec![f.clone()], false),
        };
        let is_slot = |p: &Type| matches!(p, Type::Param(id, _) if self.is_param(*id));
        let mut pairs = Vec::new();
        for p in ps.iter().filter(|p| !is_slot(p)) {
            if let Some(i) = left.iter().position(|f| same_shape(p, f)) {
                pairs.push((p, left.remove(i)));
            }
        }
        let rest = ps.iter().find(|p| is_slot(p)).and_then(|slot| {
            let mut members = left;
            if has_none {
                members.push(Type::None);
            }
            (!members.is_empty()).then(|| (slot, union_of(members)))
        });
        (pairs, rest)
    }

    /// Guess parameters from the type the result is expected to have.
    pub(crate) fn seed(&mut self, pat: &Type, hint: &Type) {
        match (pat, hint) {
            (Type::Param(id, _), h) if self.is_param(*id) => {
                let itself = matches!(h, Type::Param(q, _) if q == id);
                if !self.seeds.iter().any(|(p, _)| p == id)
                    && !h.is_error()
                    && (itself || !self.mentions(h))
                {
                    self.seeds.push((*id, h.clone()));
                }
            }
            (Type::Optional(p), Type::Optional(h)) => self.seed(p, h),
            (Type::Union(ps), h) => {
                let (pairs, rest) = self.split_union(ps, h);
                for (p, h) in pairs {
                    self.seed(p, &h);
                }
                if let Some((slot, rest)) = rest {
                    self.seed(slot, &rest);
                }
            }
            (p, Type::Optional(h)) if !matches!(p, Type::Param(..)) => self.seed(p, h),
            (Type::List(p), Type::List(h)) => self.seed(p, h),
            (Type::Dict(pk, pv), Type::Dict(hk, hv)) => {
                self.seed(pk, hk);
                self.seed(pv, hv);
            }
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
    pub(crate) fn unify(
        &mut self,
        pat: &Type,
        found: &Type,
        at: Span,
    ) -> Result<(), Box<Conflict>> {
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
            (Type::Dict(pk, pv), Type::Dict(fk, fv)) => {
                self.unify(pk, fk, at)?;
                self.unify(pv, fv, at)
            }
            (Type::Union(ps), f) => {
                let (pairs, rest) = self.split_union(ps, f);
                for (p, f) in pairs {
                    self.unify(p, &f, at)?;
                }
                match rest {
                    Some((slot, rest)) => self.unify(slot, &rest, at),
                    None => Ok(()),
                }
            }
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
                    lends: plends,
                    ..
                },
                Type::Fn {
                    params: fp,
                    ret: fr,
                    raises: fraises,
                    lends: flends,
                    ..
                },
            ) if pp.len() == fp.len() && plends == flends => {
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
                        let target = match left.len() {
                            0 => Type::None,
                            1 => left[0].clone(),
                            _ => union_of(left.into_iter().cloned().collect()),
                        };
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
    pub(crate) fn bind_raises(
        &mut self,
        var: &Type,
        t: &Type,
        at: Span,
    ) -> Result<(), Box<Conflict>> {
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

/// A parameter member of a union pattern and what the found type has left for it.
type UnionRest<'a> = (&'a Type, Type);

/// Whether `found` could be the member `pat` of a union: the same type
/// constructor.
fn same_shape(pat: &Type, found: &Type) -> bool {
    std::mem::discriminant(pat) == std::mem::discriminant(found)
        && match (pat, found) {
            (Type::Named(i, ..), Type::Named(j, ..)) => i == j,
            (Type::Rust(i, _), Type::Rust(j, _)) => i == j,
            _ => true,
        }
}
