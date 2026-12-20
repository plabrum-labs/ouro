//! `implements Checked`: finding a record's `check` method and validating
//! its signature.

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::codegen::{rust_type, Gen};
use crate::pipeline::sema::checker::{is_constant, is_empty_list, Checker};
use crate::pipeline::sema::info::*;
use crate::pipeline::sema::resolve::FuncId;
use crate::pipeline::sema::typed::{CallKind, ConstCheck};
use crate::pipeline::sema::types::{DefId, Type};
use crate::pipeline::tree::{relation, v, Kind, Node, View};

const WANT: &str = "def check(self) -> None raises Invalid";

impl Checker<'_> {
    /// For each checked record, find its `check` method, report a missing
    /// or wrong one, and fill [`RecordInfo::checked`]. Runs once method
    /// signatures are known.
    pub(crate) fn checked_records(&mut self) {
        let module = self.tree;
        for i in 0..self.typed.res.type_decls.len() {
            let id = DefId(i as u32);
            let decl = self.typed.res.type_parts(module, id);
            let Some(info) = self.typed.any_record(id) else {
                continue;
            };
            let (Some(invalid), Some(rel)) = (info.invalid, relation(decl)) else {
                continue;
            };
            let found = info
                .funcs
                .iter()
                .find(|(n, _)| n == "check")
                .map(|&(_, f)| f);
            let Some(f) = found else {
                if decl.broken().is_none() {
                    self.err(Diagnostic::error(
                        rel.span(),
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
        let decl = self.typed.res.func_parts(self.tree, f);
        let Some(sig) = self.typed.sigs[f.0 as usize].clone() else {
            return false;
        };
        if decl.broken().is_some() {
            return false;
        }
        let problem = if decl.kind() == Kind::Property {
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
            Diagnostic::error(decl.name().span(), format!("`check` must be `{WANT}`"))
                .with_note(problem),
        );
        false
    }

    /// A call that builds record `id` (a constructor, a positional wrap or
    /// `replace`): if the record is checked it raises `Invalid`, and it can't
    /// be made inside the record's own `check`.
    pub(crate) fn checked_build(&mut self, call: v::Expr, id: DefId) {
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
        let v::Expr::Call(c) = call else {
            return;
        };
        let func = c.func();
        let args: &[v::Arg] = &c.args().collect::<Vec<_>>();
        let name = self.typed.types[id.0 as usize].name.clone();
        // `cur_fn` goes stale at top level, where `func` is `None`.
        if check.is_some() && self.func.is_some() && check == self.cur_fn {
            self.err(
                Diagnostic::error(
                    call.span(),
                    format!("`check` can't build a `{name}`; it would run itself"),
                )
                .with_note("build the value outside `check`, or compare the fields directly"),
            );
            return;
        }
        let kind = self.typed.calls.get(&call.span());
        if matches!(kind, Some(CallKind::Construct(_) | CallKind::Wrap(_)))
            && args.iter().all(|a| is_constant(a.value()))
            && self.defaults_constant(id, args)
        {
            let is_wrap = matches!(kind, Some(CallKind::Wrap(_)));
            let mut defaults: Vec<(String, String)> = Vec::new();
            if !is_wrap {
                for (f, d) in self.omitted_defaults(id, args) {
                    defaults.push((f.name.clone(), self.snippet(d.span).to_string()));
                }
            }
            self.typed.const_checks.push(ConstCheck {
                span: call.span(),
                record: id,
                module: call.span().file,
                name,
                defaults,
            });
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

impl Checker<'_> {
    /// The fields of record `id` that a construction with `args` leaves to
    /// their defaults.
    fn omitted_defaults(&self, id: DefId, args: &[v::Arg]) -> Vec<(FieldInfo, Node)> {
        let fields = self.typed.any_record(id).map(|r| r.fields.clone());
        let mut out = Vec::new();
        for (i, f) in fields.unwrap_or_default().into_iter().enumerate() {
            let given = args
                .iter()
                .any(|a| a.name().is_some_and(|n| n.text() == f.name))
                || i < args.iter().take_while(|a| a.name().is_none()).count();
            if let (false, Some(d)) = (given, f.default.clone()) {
                out.push((f, d));
            }
        }
        out
    }

    /// Whether every default the construction uses is a constant, so the
    /// probe program can run `check` on it while compiling.
    fn defaults_constant(&self, id: DefId, args: &[v::Arg]) -> bool {
        self.omitted_defaults(id, args)
            .iter()
            .all(|(_, d)| is_constant(v::Expr::of(d)) || is_empty_list(v::Expr::of(d)))
    }
}

impl Gen<'_> {
    /// `built`, the Rust that makes a value of record `id`: for a checked
    /// record, run its `check` on the finished value and send a failure
    /// outward like any raising call. Other records come back unchanged, and
    /// so does a constant build (its `check` ran while compiling); the probe
    /// program records the checked form of that one instead.
    pub(crate) fn checked_value(&mut self, id: DefId, span: Span, built: String) -> String {
        let Some(check) = self.typed.any_record(id).and_then(|r| r.checked) else {
            return built;
        };
        let t = self.fresh();
        let path = self.method_path(check);
        let run = format!("{{ let {t} = {built}; {path}({t}.clone()).map(move |_| {t}) }}");
        if let Some(i) = self.typed.const_checks.iter().position(|c| c.span == span) {
            if self.probe && !self.probe_runs.iter().any(|(j, _)| *j == i) {
                self.probe_runs.push((i, run));
            }
            return built;
        }
        self.failing(span, run)
    }

    /// The probe program's `main`: one `__probe_i` per constant build, run in
    /// order. Each prints `i ok`, or `i err <message>` from the `Invalid`
    /// that `check` raised, with `\` and newlines escaped.
    pub(crate) fn probes(&mut self) {
        let typed = self.typed;
        let mut runs = std::mem::take(&mut self.probe_runs);
        runs.sort_by_key(|(i, _)| *i);
        for (i, run) in &runs {
            let id = typed.const_checks[*i].record;
            let invalid = typed
                .any_record(id)
                .and_then(|r| r.invalid)
                .expect("a checked record has `Invalid`");
            let name = typed.types[invalid.0 as usize].name.as_str();
            let ty = rust_type(&Type::Named(invalid, name.into(), Vec::new()), typed);
            self.line(&format!("fn __probe_{i}() {{"));
            self.line(&format!("    match {run} {{"));
            self.line(&format!(
                "        ::std::result::Result::Ok(_) => ::std::println!(\"{i} ok\"),"
            ));
            self.line("        ::std::result::Result::Err(__e) => {");
            self.line(&format!(
                "            let __m = <{ty} as crate::__Error>::caught(&__e).expect(\"only `Invalid`\").0.v_message.clone();"
            ));
            self.line(&format!(
                "            ::std::println!(\"{i} err {{}}\", (&*__m).replace('\\\\', \"\\\\\\\\\").replace('\\n', \"\\\\n\"));"
            ));
            self.line("        }");
            self.line("    }");
            self.line("}");
        }
        self.line("fn __probe_main() {");
        for (i, _) in &runs {
            self.line(&format!("    __probe_{i}();"));
        }
        self.line("}");
        self.line("fn main() {");
        self.line("    ::ouro_rt::run_main(__probe_main);");
        self.line("}");
    }
}
