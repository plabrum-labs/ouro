use super::*;

impl Checker<'_> {
    pub(crate) fn err(&mut self, d: Diagnostic) {
        self.diags.push(d);
    }

    pub(crate) fn snippet(&self, span: Span) -> &str {
        &(self.srcs)(span.file)[span.start..span.end]
    }

    /// Whether `span` is in the file that declares type `id`.
    pub(crate) fn in_file_of(&self, id: DefId, span: Span) -> bool {
        self.typed.types[id.0 as usize].span.file == span.file
    }

    /// `` `x` `` for short expressions, "this value" otherwise.
    pub(crate) fn describe(&self, e: v::Expr) -> String {
        let s = self.snippet(e.span());
        if s.chars().count() <= 30 && !s.contains('\n') {
            format!("`{s}`")
        } else {
            "this value".into()
        }
    }

    /// The snippet, or `fallback` if it is too long to quote.
    pub(crate) fn short(&self, e: v::Expr, fallback: &str) -> String {
        let s = self.snippet(e.span());
        if s.chars().count() <= 30 && !s.contains('\n') {
            s.to_string()
        } else {
            fallback.to_string()
        }
    }

    /// Whether `e` is a call of the `str` method `find`.
    pub(crate) fn is_find(&self, e: v::Expr) -> bool {
        matches!(
            self.typed.calls.get(&strip_parens(e).span()),
            Some(CallKind::StrMethod(StrMethod::Find))
        )
    }

    pub(crate) fn maybe_none_note(&self, e: v::Expr) -> String {
        const BIND: &str = "bind it to a name and check it with `is not None` first";
        let e = strip_parens(e);
        match e {
            v::Expr::Name(n) => format!(
                "check it first with `if {n} is not None:`, or return early with `if {n} is None:`"
            ),
            v::Expr::Call(_) if self.is_find(e) => {
                "`find` returns `None` when the text is absent, not -1; check it with `is None` or `is not None`".to_string()
            }
            v::Expr::Slice(_) => format!("slicing a list or string never gives `None`; {BIND}"),
            v::Expr::Index(_) => {
                format!("indexing a list gives `None` when the index is out of range; {BIND}")
            }
            v::Expr::Call(c)
                if matches!(
                    self.typed.res.uses.get(&c.func().span()),
                    Some(Res::Builtin(Builtin::Max | Builtin::Min))
                ) =>
            {
                format!("`max` and `min` give `None` for an empty list; {BIND}")
            }
            v::Expr::Attr(a)
                if self
                    .typed
                    .accesses
                    .get(&e.span())
                    .is_some_and(|a| matches!(a, Access::Property(_))) =>
            {
                let n = a.name().text();
                let s = self.short(e, "...");
                format!("`{n}` is a property, so it is computed again on every access and checking it doesn't narrow it; bind it to a name first, as in `{n} = {s}`, and check that")
            }
            v::Expr::Attr(_) if self.path_of(e).is_some() => {
                let s = self.short(e, "...");
                format!("check it first with `if {s} is not None:`, or return early with `if {s} is None:`")
            }
            _ => BIND.into(),
        }
    }
}
