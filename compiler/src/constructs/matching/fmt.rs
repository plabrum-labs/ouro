use crate::pipeline::fmt::doc::{text, Doc};
use crate::pipeline::fmt::*;
use crate::pipeline::tree::ident_hole;
use crate::pipeline::tree::{bool_value, v};

impl Formatter<'_> {
    /// `match subject:` and its `case` arms.
    pub(crate) fn match_stmt(
        &mut self,
        s: v::Stmt,
        scrutinee: v::Expr,
        arms: &[v::Arm],
        limit: usize,
    ) -> Doc {
        let col = column(self.src, s.span().start);
        let mut out = vec![text("match "), self.expr(scrutinee, scrutinee.span().end)];
        out.push(text(":"));
        self.last_end = scrutinee.span().end;
        if let Some(first) = arms.first() {
            self.eol_before(first.span().start, &mut out);
        }
        let mut items = Vec::new();
        let mut first = true;
        for (i, arm) in arms.iter().enumerate() {
            self.leading(arm.span().start, &mut items, &mut first);
            if !first && blank_lines(self.src, self.last_end, arm.span().start) > 0 {
                items.push(Doc::HardLine);
            }
            first = false;
            items.push(Doc::HardLine);
            let next = arms.get(i + 1).map_or(limit, |n| n.span().start);
            match *arm {
                v::Arm::Hole(h) => items.push(self.hole(hole_index(h.text()))),
                v::Arm::Case(c) => items.push(self.arm(c, next)),
            }
        }
        self.trailing_block_comments(col, limit, &mut items);
        out.push(Doc::Indent(items));
        Doc::Concat(out)
    }

    /// `case pattern if guard:` and its body.
    pub(crate) fn arm(&mut self, arm: v::Case, limit: usize) -> Doc {
        let mut out = vec![text("case "), self.pattern(arm.pattern())];
        self.last_end = arm.pattern().span().end;
        if let Some(g) = arm.guard() {
            out.push(text(" if "));
            out.push(self.expr(g, g.span().end));
            self.last_end = g.span().end;
        }
        out.push(text(":"));
        self.body(
            arm.body(),
            column(self.src, arm.span().start),
            limit,
            &mut out,
        );
        Doc::Concat(out)
    }

    /// A pattern on one line; written as it is when a comment is inside it.
    pub(crate) fn pattern(&mut self, p: v::Pattern) -> Doc {
        if self.has_comment_in(p.span()) {
            return self.raw(p.span());
        }
        if let v::Pattern::PCtor(c) = p {
            if c.targs().is_none() && c.args().is_none() && ident_hole(c.name().text()).is_some() {
                return self.name_text(c.name());
            }
        }
        text(self.pattern_text(p))
    }

    pub(crate) fn pattern_text(&self, p: v::Pattern) -> String {
        let join = |ps: &mut dyn Iterator<Item = v::Pattern>, sep: &str| {
            ps.map(|x| self.pattern_text(x))
                .collect::<Vec<_>>()
                .join(sep)
        };
        match p {
            v::Pattern::PWild(_) => "_".into(),
            v::Pattern::PBind(b) => b.name().to_string(),
            v::Pattern::PLit(l) => {
                let src = self.slice(p.span());
                match l.value() {
                    v::Literal::Int(_) | v::Literal::Float(_) => number(src),
                    v::Literal::Str(_) => string(src),
                    v::Literal::Bool(b) => if bool_value(b) { "True" } else { "False" }.into(),
                }
            }
            v::Pattern::PNone(_) => "None".into(),
            v::Pattern::PCtor(c) => {
                let head = match c.targs() {
                    None => c.name().to_string(),
                    Some(ts) => {
                        let ts: Vec<String> = ts.items().map(|t| self.type_text(t)).collect();
                        format!("{}[{}]", c.name(), ts.join(", "))
                    }
                };
                match c.args() {
                    None => head,
                    Some(args) => {
                        let args: Vec<String> = args
                            .items()
                            .map(|a| match a.name() {
                                Some(n) => format!("{}={}", n, self.pattern_text(a.pattern())),
                                None => self.pattern_text(a.pattern()),
                            })
                            .collect();
                        format!("{head}({})", args.join(", "))
                    }
                }
            }
            v::Pattern::POr(o) => join(&mut o.alts(), " | "),
            v::Pattern::PAs(a) => format!("{} as {}", self.pattern_text(a.pattern()), a.name()),
            v::Pattern::PParen(x) => format!("({})", self.pattern_text(x.inner())),
            v::Pattern::PTuple(t) if t.items().len() == 1 => {
                format!("({},)", join(&mut t.items(), ""))
            }
            v::Pattern::PTuple(t) => format!("({})", join(&mut t.items(), ", ")),
            v::Pattern::PList(l) => {
                let mut parts: Vec<String> =
                    l.items().items().map(|x| self.pattern_text(x)).collect();
                if let Some(r) = l.rest() {
                    parts.push(format!("*{}", r.name().map_or("_", |n| n.text())));
                }
                format!("[{}]", parts.join(", "))
            }
            v::Pattern::PError(_) => self.slice(p.span()).to_string(),
        }
    }
}
