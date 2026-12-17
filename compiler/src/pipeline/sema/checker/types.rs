use super::*;
use crate::pipeline::sema::types::{union_of, Key, Keys};

impl Checker<'_> {
    // ----- signatures and types -------------------------------------------

    /// Lower a type annotation. `quiet` suppresses diagnostics (for headers
    /// that already have a syntax error).
    pub(crate) fn lower(&mut self, t: v::TypeExpr, quiet: bool) -> Type {
        match t {
            v::TypeExpr::TError(_) | v::TypeExpr::THole(_) => Type::Error,
            v::TypeExpr::TNone(_) => Type::None,
            v::TypeExpr::TParen(p) => self.lower(p.inner(), quiet),
            v::TypeExpr::TParam(p) => self.lower(p.ty(), quiet),
            v::TypeExpr::TFn(f) => {
                let params = f.params().items();
                let ps: Vec<Type> = params.clone().map(|p| self.lower(p, quiet)).collect();
                let keys = std::sync::Arc::new(Keys(
                    params
                        .map(|p| match p {
                            v::TypeExpr::TParam(tp) => Key {
                                name: Some(tp.name().text().to_string()),
                                default: tp.default().is_some(),
                            },
                            _ => Key {
                                name: None,
                                default: false,
                            },
                        })
                        .collect(),
                ));
                let r = self.lower(f.ret(), quiet);
                let rs = match f.raises() {
                    Some(r) => self.lower_raises(r, quiet).0,
                    None => Vec::new(),
                };
                if ps.iter().any(Type::is_error) || r.is_error() {
                    return Type::Error;
                }
                Type::func(ps, r, rs)
                    .with_lends(f.lends().is_some())
                    .with_keys(keys)
            }
            v::TypeExpr::TName(tn) => {
                let name = tn.name();
                let args: Vec<v::TypeExpr> = tn.args().collect();
                let args = &args[..];
                if name.text().starts_with(crate::constructs::rust::PREFIX) {
                    return self.lower_rust(t, name, args, quiet);
                }
                match name.text() {
                    "list" | "tuple" | "dict" => return self.lower_container(t, name, args, quiet),
                    _ => {}
                }
                if let Some((_, t)) = self.tparams.iter().rev().find(|(n, _)| *n == name.text()) {
                    let t = t.clone();
                    if !args.is_empty() && !quiet {
                        self.err(Diagnostic::error(
                            args[0].span().to(args[args.len() - 1].span()),
                            format!(
                                "the type parameter `{}` doesn't take type arguments",
                                name.text()
                            ),
                        ));
                    }
                    return t;
                }
                let base = match name.text() {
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
                                t.span(),
                                format!("`{}` doesn't take type arguments", name.text()),
                            ));
                        }
                        Type::Error
                    }
                    None if self
                        .typed
                        .res
                        .type_named(t.span().file, name.text())
                        .is_some() =>
                    {
                        let id = self
                            .typed
                            .res
                            .type_named(t.span().file, name.text())
                            .unwrap();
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
                                    name.span(),
                                    format!("`{}` is not a type", name.text()),
                                );
                                if let Some(h) = hint {
                                    d = d.with_note(format!(
                                        "`{}` is a value of type `{h}`; use that type",
                                        name.text()
                                    ));
                                }
                                self.err(d);
                            }
                            return Type::Error;
                        }
                        self.typed.type_refs.insert(name.span(), id);
                        let nparams = self.typed.types[id.0 as usize].params.len();
                        let targs: Vec<Type> = args.iter().map(|&a| self.lower(a, quiet)).collect();
                        if nparams != targs.len() {
                            if !quiet {
                                let msg = if nparams == 0 {
                                    format!("`{}` doesn't take type arguments", name.text())
                                } else {
                                    let names: Vec<&str> = self.typed.types[id.0 as usize]
                                        .params
                                        .iter()
                                        .map(|p| p.name.as_str())
                                        .collect();
                                    format!(
                                        "`{}` takes {nparams} type argument{}, as in `{}[{}]`",
                                        name.text(),
                                        if nparams == 1 { "" } else { "s" },
                                        name.text(),
                                        names.join(", ")
                                    )
                                };
                                self.err(Diagnostic::error(t.span(), msg));
                            }
                            return Type::Error;
                        }
                        if targs.iter().any(Type::is_error) {
                            return Type::Error;
                        }
                        if !quiet {
                            let spans: Vec<Span> = args.iter().map(|a| a.span()).collect();
                            self.error_args(id, &targs, &spans);
                        }
                        match self.named_type(id) {
                            Type::Named(i, n, _) => Type::Named(i, n, targs),
                            other => other,
                        }
                    }
                    None => {
                        if !quiet {
                            let d = if name.text() == "set" {
                                Diagnostic::error(
                                    name.span(),
                                    format!("`{}` types aren't supported yet", name.text()),
                                )
                            } else {
                                if name.text() == "Result" {
                                    self.err(
                                        Diagnostic::error(
                                            name.span(),
                                            "`Result` doesn't exist in Ouro",
                                        )
                                        .with_note("declare what a function can raise: `def f(...) -> T raises E:`"),
                                    );
                                    return Type::Error;
                                }
                                let mut d = Diagnostic::error(
                                    name.span(),
                                    format!("unknown type `{}`", name.text()),
                                );
                                let builtins = [
                                    "int", "float", "bool", "str", "None", "list", "tuple", "dict",
                                ];
                                let m = self.typed.res.module_of_file(t.span().file);
                                let scope = &self.typed.res.scopes[m];
                                let user = scope
                                    .own
                                    .iter()
                                    .chain(&scope.imported)
                                    .filter(|(_, i)| matches!(i, Item::Type(_)))
                                    .map(|(n, _)| n.as_str());
                                if let Some(s) =
                                    did_you_mean(name.text(), builtins.into_iter().chain(user))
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
            v::TypeExpr::TUnion(u) => {
                let tys: Vec<Type> = u.members().map(|p| self.lower(p, quiet)).collect();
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
                    let others: Vec<&Type> = members
                        .iter()
                        .flat_map(|m| match m {
                            Type::Union(ms) => ms.iter().collect(),
                            m => vec![m],
                        })
                        .filter(|m| !self.is_record_or_enum(m))
                        .collect();
                    if others.len() > 1 {
                        if !quiet {
                            self.err(
                                Diagnostic::error(
                                    t.span(),
                                    format!(
                                        "a union holds at most one type that isn't a record or enum, but this one has `{}` and `{}`",
                                        others[0], others[1]
                                    ),
                                )
                                .with_note("a union combines records and enums, as in `Circle | Square`, plus at most one other type, as in `int | ParseError`; `T | None` works for any `T`"),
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

    fn is_record_or_enum(&self, t: &Type) -> bool {
        matches!(t, Type::Named(id, ..)
            if self.typed.any_record(*id).is_some() || self.typed.enum_info(*id).is_some())
    }

    /// `list[T]`, `dict[K, V]` and `tuple[A, B, ...]`.
    pub(crate) fn lower_container(
        &mut self,
        t: v::TypeExpr,
        name: v::Name,
        args: &[v::TypeExpr],
        quiet: bool,
    ) -> Type {
        let tys: Vec<Type> = args.iter().map(|&a| self.lower(a, quiet)).collect();
        let problem = match (name.text(), tys.len()) {
            ("list", 1) | ("tuple", 2..) | ("dict", 2) => None,
            ("dict", _) => Some("`dict` takes a key type and a value type, as in `dict[str, int]`"),
            ("list", 0) => Some("`list` needs an element type, as in `list[int]`"),
            ("list", _) => Some("`list` takes one element type, as in `list[int]`"),
            (_, 0) => Some("`tuple` needs its element types, as in `tuple[int, str]`"),
            _ => Some("a tuple has at least two elements, as in `tuple[int, str]`"),
        };
        if let Some(p) = problem {
            if !quiet {
                self.err(Diagnostic::error(t.span(), p));
            }
            return Type::Error;
        }
        if tys.iter().any(Type::is_error) {
            return Type::Error;
        }
        if name.text() == "list" {
            Type::List(Box::new(tys.into_iter().next().unwrap()))
        } else if name.text() == "dict" {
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
