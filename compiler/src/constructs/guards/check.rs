//! Reading a `guards=` list and checking the functions in it.

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::resolve::{FuncId, Res};
use crate::pipeline::sema::types::Type;

use crate::constructs::deps::DepList;

const LIST_NOTE: &str = "write the guards' names in square brackets: `guards=[signed_in, admin]`";

impl Checker<'_> {
    /// The `Guard` record of the shipped `web` module.
    fn guard_type(&mut self) -> Option<Type> {
        let id = (0..self.typed.types.len())
            .map(|i| crate::pipeline::sema::types::DefId(i as u32))
            .find(|&d| {
                self.typed.types[d.0 as usize].name == "Guard"
                    && self.typed.res.modules[self.typed.res.type_module(d)].name == "legacy_web"
            })?;
        Some(self.named_type(id))
    }

    /// Note the names in the literal `guards=` list `e`: each has the type
    /// `Guard` where it is type-checked (see [`Checker::guard_value`]).
    pub(crate) fn mark_guard_names(&mut self, e: &Expr) {
        if let ExprKind::List(items) = &e.kind {
            for item in items {
                self.typed.deps.guard_names.insert(item.span);
            }
        }
    }

    /// The type of top-level `def` `f` named at `span` in a `guards=` list.
    pub(crate) fn guard_value(&mut self, span: Span, f: FuncId) -> Option<Type> {
        if !self.typed.deps.guard_names.contains(&span) {
            return None;
        }
        self.typed.sigs[f.0 as usize].as_ref()?;
        self.guard_type()
    }

    /// A `guards=` list written as `e`; mistakes are reported. `check` is
    /// whether `e` has not been type-checked yet.
    pub(crate) fn guard_list(&mut self, e: &Expr, check: bool) -> Option<DepList> {
        let ExprKind::List(items) = &e.kind else {
            if check {
                self.synth(e);
            }
            self.err(
                Diagnostic::error(e.span, "`guards=` must be a literal list")
                    .with_primary_label("not a list written out here")
                    .with_note(
                        "the compiler reads the names to work out what each endpoint needs; no variable, call or `+`",
                    )
                    .with_note(LIST_NOTE),
            );
            return None;
        };
        if check {
            self.mark_guard_names(e);
        }
        let mut list = DepList::new();
        for item in items {
            if check {
                self.synth(item);
            }
            let named = match self.typed.res.uses.get(&item.span).copied() {
                Some(Res::Func(f)) => {
                    let decl = self.typed.res.func_decl(self.module, f);
                    (decl.head == DeclHead::Def && decl.form.is_none()).then_some(f)
                }
                _ => None,
            };
            match named {
                Some(f) => {
                    self.check_guard(f);
                    list.push((f, item.span));
                }
                None => {
                    if !self
                        .typed
                        .expr_types
                        .get(&item.span)
                        .is_some_and(|t| t.is_error())
                    {
                        self.err(
                            Diagnostic::error(item.span, "this isn't a function")
                                .with_primary_label("not a top-level `def`")
                                .with_note(LIST_NOTE),
                        );
                    }
                }
            }
        }
        Some(list)
    }

    /// The rules for guard `f`, reported once however many lists name it.
    fn check_guard(&mut self, f: FuncId) {
        if !self.typed.deps.guards_checked.insert(f) {
            return;
        }
        let decl = self.typed.res.func_decl(self.module, f);
        let name = decl.name.name.clone();
        let Some(sig) = self.typed.sigs[f.0 as usize].clone() else {
            return;
        };
        if !sig.ret.is_error() && sig.ret != Type::None {
            self.err(
                Diagnostic::error(
                    decl.name.span,
                    format!("the guard `{name}` must return `None`"),
                )
                .with_primary_label(format!("returns `{}`", sig.ret))
                .with_note("a guard refuses by raising an error; it has no value to give back"),
            );
        }
        for p in decl.params.iter().flatten() {
            if p.ty.is_none() {
                self.err(
                    Diagnostic::error(
                        p.name.span,
                        format!("the guard parameter `{}` has no type", p.name.name),
                    )
                    .with_note("a guard's parameters are injected by type: `name: Type`"),
                );
            } else if p.default.is_some() {
                self.err(
                    Diagnostic::error(
                        p.name.span,
                        format!("the guard parameter `{}` has a default", p.name.name),
                    )
                    .with_note("every parameter of a guard is injected, so none has a default"),
                );
            }
        }
        for (t, &span) in sig.raises.iter().zip(&sig.raises_spans) {
            self.check_raised(t, span);
        }
    }
}
