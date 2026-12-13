use super::*;
use crate::pipeline::sema::types::{union_of, Key, Keys};

impl Checker<'_> {
    // ----- signatures and types -------------------------------------------

    /// Lower a type annotation. `quiet` suppresses diagnostics (for headers
    /// that already have a syntax error).
    pub(crate) fn lower(&mut self, t: &TypeExpr, quiet: bool) -> Type {
        match &t.kind {
            TypeExprKind::Error | TypeExprKind::Hole(_) => Type::Error,
            TypeExprKind::None => Type::None,
            TypeExprKind::Paren(inner) | TypeExprKind::Param { ty: inner, .. } => {
                self.lower(inner, quiet)
            }
            TypeExprKind::Fn {
                params,
                ret,
                raises,
                lends,
            } => {
                let ps: Vec<Type> = params.iter().map(|p| self.lower(p, quiet)).collect();
                let keys = std::sync::Arc::new(Keys(
                    params
                        .iter()
                        .map(|p| match &p.kind {
                            TypeExprKind::Param { name, default, .. } => Key {
                                name: Some(name.name.clone()),
                                default: default.is_some(),
                            },
                            _ => Key {
                                name: None,
                                default: false,
                            },
                        })
                        .collect(),
                ));
                let r = self.lower(ret, quiet);
                let rs = match raises {
                    Some(r) => self.lower_raises(r, quiet).0,
                    None => Vec::new(),
                };
                if ps.iter().any(Type::is_error) || r.is_error() {
                    return Type::Error;
                }
                Type::func(ps, r, rs)
                    .with_lends(lends.is_some())
                    .with_keys(keys)
            }
            TypeExprKind::Name { name, args } => {
                if name.name.starts_with(crate::constructs::rust::PREFIX) {
                    return self.lower_rust(t, name, args, quiet);
                }
                match name.name.as_str() {
                    "list" | "tuple" | "dict" => return self.lower_container(t, name, args, quiet),
                    _ => {}
                }
                if let Some((_, t)) = self.tparams.iter().rev().find(|(n, _)| *n == name.name) {
                    let t = t.clone();
                    if !args.is_empty() && !quiet {
                        self.err(Diagnostic::error(
                            args[0].span.to(args[args.len() - 1].span),
                            format!(
                                "the type parameter `{}` doesn't take type arguments",
                                name.name
                            ),
                        ));
                    }
                    return t;
                }
                let base = match name.name.as_str() {
                    "int" => Some(Type::Int),
                    "float" => Some(Type::Float),
                    "bool" => Some(Type::Bool),
                    "str" => Some(Type::Str),
                    "Date" => Some(Type::Date),
                    "DateTime" => Some(Type::DateTime),
                    _ => None,
                };
                match base {
                    Some(ty) if args.is_empty() => ty,
                    Some(_) => {
                        if !quiet {
                            self.err(Diagnostic::error(
                                t.span,
                                format!("`{}` doesn't take type arguments", name.name),
                            ));
                        }
                        Type::Error
                    }
                    None if self.typed.res.type_named(t.span.file, &name.name).is_some() => {
                        let id = self.typed.res.type_named(t.span.file, &name.name).unwrap();
                        if let TypeKind::Impl(i) = &self.typed.types[id.0 as usize].kind {
                            if !quiet {
                                let hint = i.contract.map(|c| {
                                    Type::Named(
                                        c,
                                        self.typed.types[c.0 as usize].name.as_str().into(),
                                        i.args.clone(),
                                    )
                                });
                                let mut d = Diagnostic::error(
                                    name.span,
                                    format!("`{}` is not a type", name.name),
                                );
                                if let Some(h) = hint {
                                    d = d.with_note(format!(
                                        "`{}` is a value of type `{h}`; use that type",
                                        name.name
                                    ));
                                }
                                self.err(d);
                            }
                            return Type::Error;
                        }
                        self.typed.type_refs.insert(name.span, id);
                        let nparams = self.typed.types[id.0 as usize].params.len();
                        let targs: Vec<Type> = args.iter().map(|a| self.lower(a, quiet)).collect();
                        if nparams != targs.len() {
                            if !quiet {
                                let msg = if nparams == 0 {
                                    format!("`{}` doesn't take type arguments", name.name)
                                } else {
                                    let names: Vec<&str> = self.typed.types[id.0 as usize]
                                        .params
                                        .iter()
                                        .map(|p| p.name.as_str())
                                        .collect();
                                    format!(
                                        "`{}` takes {nparams} type argument{}, as in `{}[{}]`",
                                        name.name,
                                        if nparams == 1 { "" } else { "s" },
                                        name.name,
                                        names.join(", ")
                                    )
                                };
                                self.err(Diagnostic::error(t.span, msg));
                            }
                            return Type::Error;
                        }
                        if targs.iter().any(Type::is_error) {
                            return Type::Error;
                        }
                        if !quiet {
                            let spans: Vec<Span> = args.iter().map(|a| a.span).collect();
                            self.error_args(id, &targs, &spans);
                        }
                        match self.named_type(id) {
                            Type::Named(i, n, _) => Type::Named(i, n, targs),
                            other => other,
                        }
                    }
                    None => {
                        if !quiet {
                            let d = if name.name == "set" {
                                Diagnostic::error(
                                    name.span,
                                    format!("`{}` types aren't supported yet", name.name),
                                )
                            } else {
                                if name.name == "Result" {
                                    self.err(
                                        Diagnostic::error(
                                            name.span,
                                            "`Result` doesn't exist in Ouro",
                                        )
                                        .with_note("declare what a function can raise: `def f(...) -> T raises E:`"),
                                    );
                                    return Type::Error;
                                }
                                let mut d = Diagnostic::error(
                                    name.span,
                                    format!("unknown type `{}`", name.name),
                                );
                                let builtins = [
                                    "int", "float", "bool", "str", "None", "list", "tuple", "dict",
                                ];
                                let m = self.typed.res.module_of_file(t.span.file);
                                let scope = &self.typed.res.scopes[m];
                                let user = scope
                                    .own
                                    .iter()
                                    .chain(&scope.imported)
                                    .filter(|(_, i)| matches!(i, Item::Type(_)))
                                    .map(|(n, _)| n.as_str());
                                if let Some(s) =
                                    did_you_mean(&name.name, builtins.into_iter().chain(user))
                                {
                                    d = d.with_note(format!("did you mean `{s}`?"));
                                }
                                d
                            };
                            self.err(d);
                        }
                        Type::Error
                    }
                }
            }
            TypeExprKind::Union(parts) => {
                let tys: Vec<Type> = parts.iter().map(|p| self.lower(p, quiet)).collect();
                if tys.iter().any(Type::is_error) {
                    return Type::Error;
                }
                let mut members: Vec<Type> = Vec::new();
                let mut has_none = false;
                for ty in tys {
                    match ty {
                        Type::None => has_none = true,
                        Type::Optional(inner) => {
                            has_none = true;
                            members.push(*inner);
                        }
                        ty => members.push(ty),
                    }
                }
                let value = if members.len() > 1 {
                    if let Some(bad) = members.iter().find(|m| !self.is_union_member(m)) {
                        if !quiet {
                            self.err(
                                Diagnostic::error(
                                    t.span,
                                    format!("`{bad}` can't be part of a union"),
                                )
                                .with_note("a union combines records and enums, as in `Circle | Square`, and may add `None`; `T | None` works for any `T`"),
                            );
                        }
                        return Type::Error;
                    }
                    Some(union_of(members))
                } else {
                    members.pop()
                };
                match value {
                    Some(v) if has_none => optional(v),
                    Some(v) => v,
                    None => Type::None,
                }
            }
        }
    }

    /// Whether `t` can be a member of `A | B`: a record or an enum.
    fn is_union_member(&self, t: &Type) -> bool {
        match t {
            Type::Union(ms) => ms.iter().all(|m| self.is_union_member(m)),
            Type::Named(id, ..) => {
                self.typed.any_record(*id).is_some() || self.typed.enum_info(*id).is_some()
            }
            _ => false,
        }
    }

    /// `list[T]`, `dict[K, V]` and `tuple[A, B, ...]`.
    pub(crate) fn lower_container(
        &mut self,
        t: &TypeExpr,
        name: &Ident,
        args: &[TypeExpr],
        quiet: bool,
    ) -> Type {
        let tys: Vec<Type> = args.iter().map(|a| self.lower(a, quiet)).collect();
        let problem = match (name.name.as_str(), tys.len()) {
            ("list", 1) | ("tuple", 2..) | ("dict", 2) => None,
            ("dict", _) => Some("`dict` takes a key type and a value type, as in `dict[str, int]`"),
            ("list", 0) => Some("`list` needs an element type, as in `list[int]`"),
            ("list", _) => Some("`list` takes one element type, as in `list[int]`"),
            (_, 0) => Some("`tuple` needs its element types, as in `tuple[int, str]`"),
            _ => Some("a tuple has at least two elements, as in `tuple[int, str]`"),
        };
        if let Some(p) = problem {
            if !quiet {
                self.err(Diagnostic::error(t.span, p));
            }
            return Type::Error;
        }
        if tys.iter().any(Type::is_error) {
            return Type::Error;
        }
        if name.name == "list" {
            Type::List(Box::new(tys.into_iter().next().unwrap()))
        } else if name.name == "dict" {
            let mut it = tys.into_iter();
            let (k, v) = (it.next().unwrap(), it.next().unwrap());
            Type::Dict(Box::new(k), Box::new(v))
        } else {
            Type::Tuple(tys)
        }
    }

    /// The type a declared type name stands for.
    pub(crate) fn named_type(&mut self, id: DefId) -> Type {
        match &self.typed.types[id.0 as usize].kind {
            TypeKind::Alias { .. } => self.alias_target(id),
            _ => Type::Named(
                id,
                self.typed.types[id.0 as usize].name.as_str().into(),
                Vec::new(),
            ),
        }
    }
}
