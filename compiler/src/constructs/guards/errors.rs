//! Each endpoint's error list (decision 7 of `docs/plans/guards.md`),
//! worked out after resolution and kept in `DepInfo.errors`.
//!
//! The list holds `ValidationError` if the member decodes input, what its
//! guards, its request-scoped dependencies and `load` raise, `ActionUnavailable`
//! and `ActionDisabled` for `available=` and `disabled=`, and what the handler
//! raises or returns as an error record. The 404 and the 500 are left out.

use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::resolve::FuncId;
use crate::pipeline::sema::types::{DefId, Type};

use crate::constructs::deps::check::{scope_of, DepScope};

/// One error an endpoint can answer with.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct EndpointError {
    pub status: i64,
    pub name: String,
}

/// The library records an endpoint's list can name.
struct Library {
    validation: Option<Type>,
    unavailable: Option<Type>,
    disabled: Option<Type>,
}

impl Checker<'_> {
    /// The `status` default of error record `t`, if it is a record that has one.
    fn error_status(&self, t: &Type) -> Option<i64> {
        let Type::Named(id, _, _) = t else {
            return None;
        };
        let record = self.typed.any_record(*id)?;
        let field = record.fields.iter().find(|f| f.name == "status")?;
        match field.default.as_ref().map(|e| &e.kind) {
            Some(ExprKind::Int(n)) => Some(*n),
            _ => None,
        }
    }

    /// The record `name` of the shipped library module `module`.
    fn library_record(&mut self, module: &str, name: &str) -> Option<Type> {
        let id = (0..self.typed.types.len())
            .map(|i| DefId(i as u32))
            .find(|&d| {
                self.typed.types[d.0 as usize].name == name
                    && self.typed.res.modules[self.typed.res.type_module(d)].name == module
            })?;
        Some(self.named_type(id))
    }

    fn entry(&self, t: &Type) -> Option<EndpointError> {
        let Type::Named(_, name, _) = t else {
            return None;
        };
        Some(EndpointError {
            status: self.error_status(t)?,
            name: name.to_string(),
        })
    }

    /// Fill `DepInfo.errors` for every planned (site, member).
    pub(crate) fn endpoint_errors(&mut self) {
        let keys: Vec<(usize, FuncId)> = self.typed.deps.plans.keys().copied().collect();
        let library = Library {
            validation: self.library_record("json", "ValidationError"),
            unavailable: self.library_record("legacy_web", "ActionUnavailable"),
            disabled: self.library_record("legacy_web", "ActionDisabled"),
        };
        for (site, m) in keys {
            let list = self.member_errors(site, m, &library);
            self.typed.deps.errors.insert((site, m), list);
        }
    }

    fn member_errors(&self, site: usize, m: FuncId, library: &Library) -> Vec<EndpointError> {
        let decl = self.typed.res.func_decl(self.module, m);
        let word = decl.form.as_ref().map_or("", |f| f.word.name.as_str());
        let Some(sig) = self.typed.sigs[m.0 as usize].as_ref() else {
            return Vec::new();
        };
        let mut types: Vec<Type> = Vec::new();
        let has_object = decl
            .params
            .iter()
            .flatten()
            .next()
            .is_some_and(|p| p.ty.is_none() && p.default.is_none());
        let decodes = word == "listing"
            || has_object
            || decl
                .params
                .iter()
                .flatten()
                .filter(|p| p.default.is_none() && p.ty.is_some())
                .zip(&sig.params)
                .any(|(_, s)| !s.ty.is_error() && self.typed.is_json(&s.ty));
        if decodes {
            types.extend(library.validation.clone());
        }
        for g in self.typed.deps.guards.get(&(site, m)).into_iter().flatten() {
            if let Some(s) = &self.typed.sigs[g.0 as usize] {
                types.extend(s.raises.iter().cloned());
            }
        }
        for d in self.typed.deps.plans.get(&(site, m)).into_iter().flatten() {
            let d_decl = self.typed.res.func_decl(self.module, *d);
            if scope_of(d_decl) == Some(DepScope::App) {
                continue;
            }
            if let Some(s) = &self.typed.sigs[d.0 as usize] {
                types.extend(s.raises.iter().cloned());
            }
        }
        if let Some(group) = self.group_of(decl) {
            let load = self
                .typed
                .res
                .func_decl(self.module, group)
                .params
                .iter()
                .flatten()
                .find(|p| p.name.name == "load")
                .and_then(|p| p.default.as_ref());
            if let Some(Type::Fn { raises, .. }) =
                load.and_then(|e| self.typed.expr_types.get(&e.span))
            {
                types.extend(raises.iter().cloned());
            }
        }
        let setting = |name: &str| {
            decl.params
                .iter()
                .flatten()
                .any(|p| p.default.is_some() && p.name.name == name)
        };
        if setting("available") {
            types.extend(library.unavailable.clone());
        }
        if setting("disabled") {
            types.extend(library.disabled.clone());
        }
        types.extend(sig.raises.iter().cloned());
        match &sig.ret {
            Type::Optional(inner) => types.push((**inner).clone()),
            other => types.push(other.clone()),
        }
        let mut out: Vec<EndpointError> = types.iter().filter_map(|t| self.entry(t)).collect();
        out.sort();
        out.dedup();
        out
    }
}
