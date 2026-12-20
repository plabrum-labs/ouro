use std::collections::HashMap;

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::checker::strip_parens;
use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::infer::Infer;
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::resolve::Res;
use crate::pipeline::sema::resolve::{did_you_mean, FuncId};
use crate::pipeline::sema::typed::{Access, CallKind, MemberRef};
use crate::pipeline::sema::types::{DefId, Type};
use crate::pipeline::tree::v;

impl Checker<'_> {
    /// The cases of an enum, with their payload fields, and whether it
    /// declares `implements Eq`.
    pub(crate) fn enum_info(
        &mut self,
        decl: v::DeclParts,
        index: usize,
        members: &HashMap<(usize, usize), FuncId>,
    ) -> EnumInfo {
        let mut info = EnumInfo::default();
        let mut seen: HashMap<&str, Span> = HashMap::new();
        for var in decl.variants().items() {
            let vname = var.name();
            if let Some(&first) = seen.get(vname.text()) {
                self.err(
                    Diagnostic::error(
                        vname.span(),
                        format!("`{}` is already a case of `{}`", vname, decl.name().text()),
                    )
                    .with_label(first, "first declared here"),
                );
                continue;
            }
            seen.insert(vname.text(), vname.span());
            self.check_capitalized(vname, "enum case");
            let mut fields: Vec<FieldInfo> = Vec::new();
            for f in var.fields().items() {
                if let Some(first) = fields.iter().find(|x| x.name == f.name().text()) {
                    let first = first.span;
                    self.err(
                        Diagnostic::error(
                            f.name().span(),
                            format!("`{}` is already a field of `{}`", f.name(), vname),
                        )
                        .with_label(first, "first declared here"),
                    );
                    continue;
                }
                let ty = self.lower(f.ty(), false);
                fields.push(FieldInfo {
                    name: f.name().text().to_string(),
                    span: f.name().span(),
                    ty,
                    default: None,
                    private: false,
                });
            }
            info.variants.push(VariantInfo {
                name: vname.text().to_string(),
                span: vname.span(),
                fields,
                broken: var.broken().is_some(),
            });
        }
        for (m, member) in decl.members().items().enumerate() {
            let v::Member::Decl(d) = member else { continue };
            let dname = d.parts().name();
            if let Some(first) = seen.get(dname.text()) {
                self.err(
                    Diagnostic::error(
                        dname.span(),
                        format!(
                            "`{}` is already declared in `{}`",
                            dname,
                            decl.name().text()
                        ),
                    )
                    .with_label(*first, "first declared here"),
                );
                continue;
            }
            if let Some(&f) = members.get(&(index, m)) {
                info.funcs.push((dname.text().to_string(), f));
            }
        }
        (info.eq, _, info.json) = self.relation(decl, "enum");
        info
    }

    /// The enum `e` names, when `e` is a bare type name (`Shape` in
    /// `Shape.Circle`).
    pub(crate) fn enum_type_name(&self, e: v::Expr) -> Option<DefId> {
        let e = strip_parens(e);
        if !matches!(e, v::Expr::Name(_)) {
            return None;
        }
        match self.typed.res.uses.get(&e.span()) {
            Some(Res::Type(id)) if self.typed.enum_info(*id).is_some() => Some(*id),
            _ => None,
        }
    }

    /// "`Shape` has no case `Foo`", with a suggestion.
    pub(crate) fn no_variant(&mut self, id: DefId, name: v::Name) {
        let info = &self.typed.types[id.0 as usize];
        let e = self.typed.enum_info(id).expect("an enum");
        let mut d = Diagnostic::error(
            name.span(),
            format!("`{}` has no case `{}`", info.name, name.text()),
        )
        .with_label(info.span, format!("`{}` is declared here", info.name));
        let elsewhere: Vec<&str> = self
            .typed
            .types
            .iter()
            .filter(|t| t.name != info.name)
            .filter(|t| matches!(&t.kind, TypeKind::Enum(o) if o.variants.iter().any(|v| v.name == name.text())))
            .map(|t| t.name.as_str())
            .collect();
        if matches!(name.text(), "Ok" | "Err") {
            d = d
                .with_note("`Ok` and `Err` don't exist in Ouro; handle errors with `try`/`except`");
        } else if let Some(s) =
            did_you_mean(name.text(), e.variants.iter().map(|v| v.name.as_str()))
        {
            d = d.with_note(format!("did you mean `{s}`?"));
        } else if let [other] = elsewhere.as_slice() {
            d = d.with_note(format!(
                "`{}` is a case of `{other}`, not of `{}`",
                name.text(),
                info.name
            ));
        } else {
            let all: Vec<String> = e.variants.iter().map(|v| format!("`{}`", v.name)).collect();
            d = d.with_note(format!("its cases are {}", all.join(", ")));
        }
        self.err(d);
    }

    /// `Shape.Empty`: a case without a payload, as a value.
    pub(crate) fn variant_value(&mut self, e: v::Expr, id: DefId, name: v::Name) -> Type {
        let hint = self.cur_hint.take();
        let tname = self.typed.types[id.0 as usize].name.clone();
        let tparams = self.typed.types[id.0 as usize].params.clone();
        let self_ty = self.generic_self(id, &tname, &tparams);
        let info = self.typed.enum_info(id).expect("an enum").clone();
        let Some(i) = info.variants.iter().position(|v| v.name == name.text()) else {
            self.no_variant(id, name);
            return Type::Error;
        };
        self.typed
            .member_refs
            .insert(name.span(), MemberRef::Variant(id, i));
        let v = &info.variants[i];
        if !v.fields.is_empty() {
            let fields: Vec<String> = v.fields.iter().map(|f| format!("{}=...", f.name)).collect();
            let d = Diagnostic::error(
                e.span(),
                format!(
                    "`{tname}.{}` has a payload, so it must be called",
                    name.text()
                ),
            )
            .with_label(v.span, format!("`{}` is declared here", v.name))
            .with_note(format!(
                "write `{tname}.{}({})`",
                name.text(),
                fields.join(", ")
            ));
            self.err(d);
            return Type::Error;
        }
        self.typed.accesses.insert(e.span(), Access::Variant(id, i));
        if tparams.is_empty() {
            return self_ty;
        }
        let mut inf = Infer::new(tparams.clone());
        if let Some(h) = &hint {
            inf.seed(&self_ty, h);
        }
        match self.finish_infer(inf, e, &format!("{tname}.{}", name.text())) {
            Some(targs) => {
                let map = self.typed.types[id.0 as usize].instance(&targs);
                self.typed.instances.insert(e.span(), targs);
                self_ty.subst(&map)
            }
            None => Type::Error,
        }
    }

    /// `Shape.Circle(radius=2.0)` (or `Ok(x)`, with `case` given): a case
    /// with a payload, constructed.
    pub(crate) fn variant_call(
        &mut self,
        call: v::Expr,
        id: DefId,
        name: v::Name,
        args: &[v::Arg],
        hint: Option<Type>,
        case: Option<usize>,
    ) -> Type {
        let tname = self.typed.types[id.0 as usize].name.clone();
        let tparams = self.typed.types[id.0 as usize].params.clone();
        let self_ty = self.generic_self(id, &tname, &tparams);
        let info = self.typed.enum_info(id).expect("an enum");
        let found = case.or_else(|| info.variants.iter().position(|v| v.name == name.text()));
        let Some(i) = found else {
            self.no_variant(id, name);
            self.synth_args(args);
            return Type::Error;
        };
        let v = info.variants[i].clone();
        self.typed
            .member_refs
            .insert(name.span(), MemberRef::Variant(id, i));
        let shown = if case.is_some() {
            name.text().to_string()
        } else {
            format!("{tname}.{}", name.text())
        };
        if v.broken {
            self.synth_args(args);
            return Type::Error;
        }
        if v.fields.is_empty() {
            self.synth_args(args);
            self.err(
                Diagnostic::error(
                    call.span(),
                    format!("`{shown}` has no payload, so it isn't called"),
                )
                .with_label(v.span, format!("`{}` is declared here", v.name))
                .with_note(format!("write `{shown}`")),
            );
            return Type::Error;
        }
        self.typed
            .calls
            .insert(call.span(), CallKind::Variant(id, i));
        let params: Vec<ParamSig> = v
            .fields
            .iter()
            .map(|f| ParamSig {
                name: f.name.clone(),
                span: Some(f.span),
                ty: f.ty.clone(),
            })
            .collect();
        if tparams.is_empty() {
            self.args(call, &shown, Some(v.span), &params, args, &mut None);
            return self_ty;
        }
        let mut inf = Infer::new(tparams);
        if let Some(h) = &hint {
            inf.seed(&self_ty, h);
        }
        self.args(
            call,
            &shown,
            Some(v.span),
            &params,
            args,
            &mut Some(&mut inf),
        );
        match self.finish_infer(inf, call, &shown) {
            Some(targs) => {
                let map = self.typed.types[id.0 as usize].instance(&targs);
                self.typed.instances.insert(call.span(), targs);
                self_ty.subst(&map)
            }
            None => Type::Error,
        }
    }
}
