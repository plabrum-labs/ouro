use crate::driver::diag::Diagnostic;
use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::resolve::{FuncId, Res};
use crate::pipeline::sema::typed::{Access, CallKind};
use crate::pipeline::tree::v;

impl Checker<'_> {
    pub(crate) fn note_stub(&mut self, id: FuncId, decl: v::DeclParts) {
        let Some(dots) = decl.stub().map(|s| s.span()) else {
            return;
        };
        let owner = self.typed.res.func_locs[id.0 as usize].owner;
        let name = match owner {
            Some(o) => format!(
                "{}.{}",
                self.typed.types[o.0 as usize].name,
                decl.name().text()
            ),
            None => decl.name().text().to_string(),
        };
        if let Some(o) = owner {
            let implemented = self.typed.imp(o).is_some()
                || self.typed.type_impls.get(&o).is_some_and(|cs| {
                    cs.iter().any(|(c, _)| {
                        self.typed.contract(*c).is_some_and(|info| {
                            info.hooks.iter().any(|h| h.name == decl.name().text())
                        })
                    })
                });
            if implemented {
                self.err(Diagnostic::error(
                    dots,
                    format!("`{name}` implements a contract's hook, so it needs a body, not `...`"),
                ));
            }
        }
        self.typed.stubs.insert(id, name);
    }

    /// Every call or reference to a stub, after all bodies are checked.
    pub(crate) fn stub_uses(&mut self) {
        if self.typed.stubs.is_empty() {
            return;
        }
        let uses = self.typed.res.uses.iter().filter_map(|(s, r)| match r {
            Res::Func(f) => Some((*s, *f)),
            _ => None,
        });
        let calls = self.typed.calls.iter().filter_map(|(s, c)| match c {
            CallKind::Method { func, .. } | CallKind::ImplHook(func) => Some((*s, *func)),
            _ => None,
        });
        let accesses = self.typed.accesses.iter().filter_map(|(s, a)| match a {
            Access::Property(f) | Access::Method(f) => Some((*s, *f)),
            _ => None,
        });
        let mut found: Vec<_> = uses
            .chain(calls)
            .chain(accesses)
            .filter_map(|(s, f)| self.typed.stubs.get(&f).map(|n| (s, n.clone())))
            .collect();
        found.sort_by_key(|(s, _)| (s.file, s.start));
        found.dedup_by_key(|(s, _)| (s.file, s.start));
        for (span, name) in found {
            self.err(
                Diagnostic::error(span, format!("`{name}` is declared but not written yet"))
                    .with_note("its body is `...`: write the body before calling it"),
            );
        }
    }
}
