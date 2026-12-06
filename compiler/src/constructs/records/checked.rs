//! `implements Checked`: finding a record's `check` method and validating
//! its signature.

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::{DeclHead, Expr, ExprKind};
use crate::pipeline::codegen::Gen;
use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::resolve::FuncId;
use crate::pipeline::sema::types::{DefId, Type};

const WANT: &str = "def check(self) -> None raises Invalid";

impl Checker<'_> {
    /// For each checked record, find its `check` method, report a missing
    /// or wrong one, and fill [`RecordInfo::checked`]. Runs once method
    /// signatures are known.
    pub(crate) fn checked_records(&mut self) {
        let module = self.module;
        for i in 0..self.typed.res.type_decls.len() {
            let id = DefId(i as u32);
            let decl = self.typed.res.type_decl(module, id);
            let Some(info) = self.typed.any_record(id) else {
                continue;
            };
            let (Some(invalid), Some(rel)) = (info.invalid, &decl.relation) else {
                continue;
            };
            let found = info
                .funcs
                .iter()
                .find(|(n, _)| n == "check")
                .map(|&(_, f)| f);
            let Some(f) = found else {
                if !decl.header_error {
                    self.err(Diagnostic::error(
                        rel.span,
                        format!("a record that implements `Checked` needs `{WANT}`"),
                    ));
                }
                continue;
            };
            if self.check_signature(f, invalid) {
                if let TypeKind::Record(info) = &mut self.typed.types[i].kind {
                    info.checked = Some(f);
                }
            }
        }
    }

    /// Whether `check` is `def check(self) -> None raises Invalid`; reports
    /// what is wrong if not.
    fn check_signature(&mut self, f: FuncId, invalid: DefId) -> bool {
        let decl = self.typed.res.func_decl(self.module, f);
        let Some(sig) = self.typed.sigs[f.0 as usize].clone() else {
            return false;
        };
        if decl.header_error {
            return false;
        }
        let problem = if decl.head == DeclHead::Property {
            Some("it is a property, but it must be a method (`def`)")
        } else if sig.params.len() != 1 {
            Some("it must take only `self`")
        } else if sig.ret != Type::None {
            Some("it must return `None`")
        } else if sig.raises.is_empty() {
            Some("it must declare `raises Invalid`")
        } else if sig.raises.len() != 1 || sig.raises[0].def_id() != Some(invalid) {
            Some("it must raise exactly `Invalid` from `checks`")
        } else {
            None
        };
        let Some(problem) = problem else {
            return true;
        };
        self.err(
            Diagnostic::error(decl.name.span, format!("`check` must be `{WANT}`"))
                .with_note(problem),
        );
        false
    }

    /// A call that builds record `id` (a constructor, a positional wrap or
    /// `replace`): if the record is checked it raises `Invalid`, and it can't
    /// be made inside the record's own `check`.
    pub(crate) fn checked_build(&mut self, call: &Expr, id: DefId) {
        let Some(info) = self.typed.any_record(id) else {
            return;
        };
        let Some(invalid) = info.invalid else {
            return;
        };
        let check = info
            .funcs
            .iter()
            .find(|(n, _)| n == "check")
            .map(|&(_, f)| f);
        let ExprKind::Call { func, .. } = &call.kind else {
            return;
        };
        let name = self.typed.types[id.0 as usize].name.clone();
        // `cur_fn` goes stale at top level, where `func` is `None`.
        if check.is_some() && self.func.is_some() && check == self.cur_fn {
            self.err(
                Diagnostic::error(
                    call.span,
                    format!("`check` can't build a `{name}`; it would run itself"),
                )
                .with_note("build the value outside `check`, or compare the fields directly"),
            );
            return;
        }
        let invalid_name = self.typed.types[invalid.0 as usize].name.clone();
        let raises = vec![Type::Named(
            invalid,
            invalid_name.as_str().into(),
            Vec::new(),
        )];
        self.call_raises(call, func, raises, false);
    }
}

impl Gen<'_> {
    /// `built`, the Rust that makes a value of record `id`: for a checked
    /// record, run its `check` on the finished value and send a failure
    /// outward like any raising call. Other records come back unchanged.
    pub(crate) fn checked_value(&mut self, id: DefId, span: Span, built: String) -> String {
        let Some(check) = self.typed.any_record(id).and_then(|r| r.checked) else {
            return built;
        };
        let t = self.fresh();
        let path = self.method_path(check);
        let run = format!("{{ let {t} = {built}; {path}({t}.clone()).map(move |_| {t}) }}");
        self.failing(span, run)
    }
}
