use crate::pipeline::fmt::doc::{group, text, Doc};
use crate::pipeline::fmt::{hole_index, Formatter};
use crate::pipeline::tree::v;

impl Formatter<'_> {
    pub(crate) fn param(&mut self, p: v::ParamItem) -> Doc {
        let p = match p {
            v::ParamItem::Hole(h) => return self.hole(hole_index(h.text())),
            v::ParamItem::Param(p) => p,
        };
        match (p.ty(), p.default()) {
            (Some(ty), Some(default)) => Doc::Concat(vec![
                self.name_text(p.name()),
                text(": "),
                self.type_expr(ty),
                text(" = "),
                self.expr(default, p.span().end),
            ]),
            (None, Some(default)) => Doc::Concat(vec![
                self.name_text(p.name()),
                text("="),
                self.expr(default, p.span().end),
            ]),
            (Some(ty), None) => Doc::Concat(vec![
                self.name_text(p.name()),
                text(": "),
                self.type_expr(ty),
            ]),
            (None, None) => self.name_text(p.name()),
        }
    }

    pub(crate) fn arg(&mut self, a: v::Arg) -> Doc {
        match a.name() {
            Some(name) => Doc::Concat(vec![
                self.name_text(name),
                text("="),
                self.expr(a.value(), a.span().end),
            ]),
            None => self.expr(a.value(), a.span().end),
        }
    }

    /// A chain of two or more method calls inside brackets: the head, then
    /// each `.name(args)` link, breaking before every `.` if it doesn't fit.
    /// `None` at depth 0 or with fewer than two method calls.
    pub(crate) fn chain(&mut self, e: v::Expr) -> Option<Doc> {
        if self.depth == 0 {
            return None;
        }
        // Walk the spine from the outside in; links come out last-first.
        let mut links: Vec<v::Expr> = Vec::new();
        let mut methods = 0;
        let mut head = e;
        loop {
            match head {
                v::Expr::Call(c) => match c.func() {
                    v::Expr::Attr(a) => {
                        methods += 1;
                        links.push(head);
                        head = a.base();
                    }
                    _ => break,
                },
                v::Expr::Attr(a) => {
                    links.push(head);
                    head = a.base();
                }
                v::Expr::Index(ix) => {
                    links.push(head);
                    head = ix.base();
                }
                _ => break,
            }
        }
        if methods < 2 {
            return None;
        }
        links.reverse();
        let end = e.span().end;
        let mut out = vec![self.expr(head, end)];
        for link in links {
            let le = link.span().end;
            match link {
                v::Expr::Call(c) => {
                    let v::Expr::Attr(a) = c.func() else {
                        unreachable!("chain links are method calls");
                    };
                    let dot = self.find(a.base().span().end, a.name().span().start, ".");
                    self.soft_break_before(dot, &mut out);
                    out.push(text("."));
                    out.push(text(a.name().text()));
                    let args: Vec<v::Arg> = c.args().collect();
                    out.push(self.list(
                        "(",
                        ")",
                        &args,
                        le - 1,
                        le,
                        true,
                        |a| a.span(),
                        |f, a| f.arg(*a),
                    ));
                }
                v::Expr::Attr(a) => {
                    let dot = self.find(a.base().span().end, a.name().span().start, ".");
                    self.all_before(dot, &mut out);
                    out.push(text("."));
                    out.push(text(a.name().text()));
                }
                v::Expr::Index(ix) => {
                    out.push(self.list(
                        "[",
                        "]",
                        &[ix.index()],
                        le - 1,
                        le,
                        false,
                        |i| i.span(),
                        |f, i| f.expr(*i, i.span().end),
                    ));
                }
                _ => unreachable!("chain links are calls, fields or indexes"),
            }
        }
        Some(group(out))
    }
}
