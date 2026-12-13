use super::decode::Expansion;
use super::encode::Enc;
use super::expand::{Expander, LibMacro};
use crate::driver::diag::Diagnostic;
use crate::driver::source::PRELUDE_FILE;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::parser::Parser;

impl Expander<'_> {
    fn macro_in(&self, m: usize, name: &str) -> Option<LibMacro> {
        self.lib_macro(m, name).or_else(|| {
            let shipped = self.infos[m].file == PRELUDE_FILE || self.infos[m].library;
            (shipped && ouro_builtins::has_macro(name)).then_some(LibMacro {
                module: m,
                file: self.infos[m].file,
                builtin: true,
            })
        })
    }

    fn derive_of(&self, contract: &str) -> Option<(Ident, LibMacro)> {
        let m = self.cur;
        [Some(m), self.imported_from(m, contract), self.prelude]
            .into_iter()
            .flatten()
            .find_map(|t| {
                let d = self.originals[t]
                    .iter()
                    .find(|d| d.head == DeclHead::Contract && d.name.name == contract)?;
                let word = d.derive.clone()?;
                let lib = self.macro_in(t, &word.name)?;
                Some((word, lib))
            })
    }

    pub(crate) fn derive(&mut self, decls: &mut [Decl]) {
        let own: Vec<(Ident, usize)> = decls
            .iter()
            .filter(|d| d.head == DeclHead::Contract)
            .filter_map(|d| d.derive.clone())
            .filter_map(|w| {
                let lib = self.macro_in(self.cur, &w.name)?;
                (!lib.builtin).then(|| (w.clone(), lib.module))
            })
            .collect();
        for (w, module) in own {
            self.macro_uses.push((w.span, module, w.name));
        }
        for i in 0..decls.len() {
            if !matches!(decls[i].head, DeclHead::Record | DeclHead::Enum) {
                continue;
            }
            let Some(rel) = decls[i].relation.clone() else {
                continue;
            };
            for target in rel.targets() {
                let TypeExprKind::Name { name, args } = &target.kind else {
                    continue;
                };
                let Some((word, lib)) = self.derive_of(&name.name).filter(|_| args.is_empty())
                else {
                    continue;
                };
                let made = self.run_derive(decls, i, &word, &lib, target.span);
                for mut m in made {
                    self_to_type(&mut m, &decls[i]);
                    let written = decls[i]
                        .members
                        .iter()
                        .any(|x| matches!(x, Member::Decl(f) if f.name.name == m.name.name));
                    if !written {
                        decls[i].members.push(Member::Decl(m));
                    }
                }
            }
        }
    }

    fn run_derive(
        &mut self,
        decls: &[Decl],
        i: usize,
        word: &Ident,
        lib: &LibMacro,
        at: Span,
    ) -> Vec<Decl> {
        let ty = decls[i].name.name.clone();
        let mut u = Parser::empty_decl(
            DeclHead::Form,
            at,
            Ident {
                name: ty.clone(),
                span: at,
            },
        );
        u.span = at;
        u.on = Some(Expr {
            kind: ExprKind::Name(ty),
            span: at,
        });
        let marker = Ident {
            name: "derive".into(),
            span: at,
        };
        u.form = Some(FormHead {
            word: marker,
            path: ModPath {
                parts: vec![word.clone()],
                span: at,
            },
        });
        let mut enc = Enc::user();
        let node = enc.decl(&u);
        self.done.push(decls.to_vec());
        let errors = self.diags.len();
        let ran = self.run_lib(lib, word, node, &mut enc, at);
        self.done.pop();
        let Some(ran) = ran else {
            self.derive_failed.insert(decls[i].name.name.clone());
            return Vec::new();
        };
        let x = Expansion {
            macro_name: word.name.clone(),
            code: None,
            at_use: None,
            op_span: None,
            contract: false,
        };
        let made = self.decode(
            &enc,
            at,
            x,
            (!lib.builtin || lib.file != PRELUDE_FILE).then_some(lib.file),
            ran,
            |dec, n| dec.decls(n),
        );
        if self.diags.len() > errors {
            self.derive_failed.insert(decls[i].name.name.clone());
        }
        let (defs, others): (Vec<Decl>, Vec<Decl>) =
            made.into_iter().partition(|d| d.head == DeclHead::Def);
        for d in others {
            self.diags.push(Diagnostic::error(
                d.span,
                format!("the derive macro `{}` returns `def`s only", word.name),
            ));
        }
        defs
    }
}

fn self_to_type(def: &mut Decl, ty: &Decl) {
    for p in def.params.iter_mut().flatten() {
        if let Some(t) = &mut p.ty {
            self_in(t, ty);
        }
    }
    if let Some(t) = &mut def.ret {
        self_in(t, ty);
    }
}

fn self_in(t: &mut TypeExpr, ty: &Decl) {
    match &mut t.kind {
        TypeExprKind::Name { name, args } if name.name == "Self" && args.is_empty() => {
            t.span = ty.name.span;
            let at = |n: &str| Ident {
                name: n.to_string(),
                span: ty.name.span,
            };
            let targs = ty
                .type_params
                .iter()
                .map(|p| TypeExpr {
                    kind: TypeExprKind::Name {
                        name: at(&p.name.name),
                        args: Vec::new(),
                    },
                    span: ty.name.span,
                })
                .collect();
            t.kind = TypeExprKind::Name {
                name: at(&ty.name.name),
                args: targs,
            };
        }
        TypeExprKind::Name { args, .. } => args.iter_mut().for_each(|a| self_in(a, ty)),
        TypeExprKind::Union(ts) => ts.iter_mut().for_each(|a| self_in(a, ty)),
        TypeExprKind::Paren(inner) | TypeExprKind::Param { ty: inner, .. } => self_in(inner, ty),
        TypeExprKind::Fn { params, ret, .. } => {
            params.iter_mut().for_each(|a| self_in(a, ty));
            self_in(ret, ty);
        }
        _ => {}
    }
}
