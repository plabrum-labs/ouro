use crate::pipeline::ast::*;
use crate::pipeline::fmt::doc::{group, text, Doc};
use crate::pipeline::fmt::Formatter;

impl Formatter<'_> {
    pub(crate) fn param(&mut self, p: &Param) -> Doc {
        match (&p.ty, &p.default) {
            (Some(ty), Some(default)) => Doc::Concat(vec![
                self.name_text(&p.name),
                text(": "),
                self.type_expr(ty),
                text(" = "),
                self.expr(default, p.span.end),
            ]),
            (None, Some(default)) => Doc::Concat(vec![
                self.name_text(&p.name),
                text("="),
                self.expr(default, p.span.end),
            ]),
            (Some(ty), None) => Doc::Concat(vec![
                self.name_text(&p.name),
                text(": "),
                self.type_expr(ty),
            ]),
            (None, None) => self.name_text(&p.name),
        }
    }

    pub(crate) fn arg(&mut self, a: &Arg) -> Doc {
        match &a.name {
            Some(name) => Doc::Concat(vec![
                self.name_text(name),
                text("="),
                self.expr(&a.value, a.span.end),
            ]),
            None => self.expr(&a.value, a.span.end),
        }
    }

    /// A chain of two or more method calls inside brackets: the head, then
    /// each `.name(args)` link, breaking before every `.` if it doesn't fit.
    /// `None` at depth 0 or with fewer than two method calls.
    pub(crate) fn chain(&mut self, e: &Expr) -> Option<Doc> {
        if self.depth == 0 {
            return None;
        }
        // Walk the spine from the outside in; links come out last-first.
        let mut links: Vec<&Expr> = Vec::new();
        let mut methods = 0;
        let mut head = e;
        loop {
            match &head.kind {
                ExprKind::Call { func, .. } => match &func.kind {
                    ExprKind::Field { base, .. } => {
                        methods += 1;
                        links.push(head);
                        head = base;
                    }
                    _ => break,
                },
                ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => {
                    links.push(head);
                    head = base;
                }
                _ => break,
            }
        }
        if methods < 2 {
            return None;
        }
        links.reverse();
        let end = e.span.end;
        let mut out = vec![self.expr(head, end)];
        for link in links {
            let le = link.span.end;
            match &link.kind {
                ExprKind::Call { func, args } => {
                    let ExprKind::Field { base, name } = &func.kind else {
                        unreachable!("chain links are method calls");
                    };
                    let dot = self.find(base.span.end, name.span.start, ".");
                    self.soft_break_before(dot, &mut out);
                    out.push(text("."));
                    out.push(text(&name.name));
                    out.push(self.list(
                        "(",
                        ")",
                        args,
                        le - 1,
                        le,
                        true,
                        |a| a.span,
                        |f, a| f.arg(a),
                    ));
                }
                ExprKind::Field { base, name } => {
                    let dot = self.find(base.span.end, name.span.start, ".");
                    self.all_before(dot, &mut out);
                    out.push(text("."));
                    out.push(text(&name.name));
                }
                ExprKind::Index { index, .. } => {
                    out.push(self.list(
                        "[",
                        "]",
                        std::slice::from_ref(&**index),
                        le - 1,
                        le,
                        false,
                        |i| i.span,
                        |f, i| f.expr(i, i.span.end),
                    ));
                }
                _ => unreachable!("chain links are calls, fields or indexes"),
            }
        }
        Some(group(out))
    }
}
