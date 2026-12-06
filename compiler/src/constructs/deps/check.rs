//! Checker rules for a `dependency` declaration: typed parameters, a required
//! return type, the `scope=` setting, and where `lends` and `raises` may be.

use crate::driver::diag::Diagnostic;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::info::{FuncSig, ParamSig};
use crate::pipeline::sema::resolve::FuncId;
use crate::pipeline::sema::types::Type;

use super::is_dependency;

/// How long a dependency's value lives, as written in `scope=`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DepScope {
    App,
    Request,
}

const SCOPE_NOTE: &str = "write `scope=Scope.App` or `scope=Scope.Request`";

/// The `scope=` of `decl`: `Request` if it isn't written, `None` if what is
/// written isn't `Scope.App` or `Scope.Request` (reported by
/// `dependency_settings`).
pub(crate) fn scope_of(decl: &Decl) -> Option<DepScope> {
    let Some(setting) = decl
        .params
        .iter()
        .flatten()
        .find(|p| p.default.is_some() && p.name.name == "scope")
    else {
        return Some(DepScope::Request);
    };
    let default = setting.default.as_ref()?;
    let ExprKind::Field { base, name } = &default.kind else {
        return None;
    };
    if !matches!(&base.kind, ExprKind::Name(n) if n == "Scope") {
        return None;
    }
    match name.name.as_str() {
        "App" => Some(DepScope::App),
        "Request" => Some(DepScope::Request),
        _ => None,
    }
}

impl Checker<'_> {
    /// The type of a dependency's name used as a value: `deps.Dependency`.
    pub(crate) fn dependency_value(&mut self, f: FuncId) -> Option<Type> {
        let decl = self.typed.res.func_decl(self.module, f);
        if !is_dependency(decl) {
            return None;
        }
        let m = self.typed.res.func_module(f);
        let id = self.typed.res.scopes[m].dependency_type?;
        Some(self.named_type(id))
    }

    /// The signature of a `dependency`: its parameters (what it needs), what
    /// it provides, and whether it lends.
    pub(crate) fn dependency_signature(&mut self, f: FuncId, decl: &Decl) {
        let mut params: Vec<ParamSig> = Vec::new();
        let mut bound: Vec<&Param> = Vec::new();
        for p in decl.params.iter().flatten() {
            if p.default.is_some() {
                continue;
            }
            let ty = match &p.ty {
                Some(t) => self.lower(t, false),
                None => {
                    self.err(
                        Diagnostic::error(
                            p.name.span,
                            format!("the parameter `{}` has no type", p.name.name),
                        )
                        .with_note(
                            "a dependency's parameters are the dependencies it needs, by type: `name: Type`",
                        ),
                    );
                    Type::Error
                }
            };
            params.push(ParamSig {
                name: p.name.name.clone(),
                span: Some(p.name.span),
                ty,
            });
            bound.push(p);
        }
        for (p, sig) in bound.iter().zip(&params) {
            if let Some(&id) = self.typed.res.bindings.get(&p.name.span) {
                self.typed.local_types[id.0 as usize] = sig.ty.clone();
            }
        }
        let ret = match &decl.ret {
            Some(t) => self.lower(t, false),
            None => {
                if !decl.header_error {
                    self.err(
                        Diagnostic::error(decl.name.span, "a dependency needs a return type")
                            .with_note(
                                "the return type is what it provides: `dependency db(...) -> Database:`",
                            ),
                    );
                }
                Type::Error
            }
        };
        let scope = scope_of(decl);
        if let (Some(span), Some(DepScope::App)) = (decl.lends, scope) {
            self.err(
                Diagnostic::error(span, "an app-scoped dependency can't lend")
                    .with_primary_label("`lends` needs request scope")
                    .with_note(
                        "cleanup at shutdown isn't supported yet; use `scope=Scope.Request` or drop `lends`",
                    ),
            );
        }
        let (raises, raises_spans, raises_span) = self.def_raises(f.0 as usize, decl, false);
        if scope == Some(DepScope::Request) {
            for (t, &span) in raises.iter().zip(&raises_spans) {
                self.check_raised(t, span);
            }
        }
        self.typed.sigs[f.0 as usize] = Some(FuncSig {
            params,
            ret,
            lends: decl.lends.is_some(),
            tparams: Vec::new(),
            raises,
            raises_spans,
            raises_span,
            raises_inherited: false,
        });
    }

    /// The settings of a `dependency`: only `scope=`.
    pub(crate) fn dependency_settings(&mut self, decl: &Decl) {
        self.func = None;
        self.narrow.clear();
        for p in decl.params.iter().flatten() {
            let Some(default) = &p.default else { continue };
            if p.name.name != "scope" {
                self.unknown_setting(p, "dependency", &["scope"]);
                continue;
            }
            let t = self.synth(default);
            if !t.is_error() && scope_of(decl).is_none() {
                self.err(
                    Diagnostic::error(
                        default.span,
                        "`scope=` must be `Scope.App` or `Scope.Request`",
                    )
                    .with_note(SCOPE_NOTE),
                );
            }
        }
    }
}
