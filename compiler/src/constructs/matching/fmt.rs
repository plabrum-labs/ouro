use crate::pipeline::ast::*;
use crate::pipeline::fmt::doc::{text, Doc};
use crate::pipeline::fmt::*;

impl Formatter<'_> {
    /// `match subject:` and its `case` arms.
    pub(crate) fn match_stmt(
        &mut self,
        s: &Stmt,
        scrutinee: &Expr,
        arms: &[MatchArm],
        limit: usize,
    ) -> Doc {
        let col = column(self.src, s.span.start);
        let mut out = vec![text("match "), self.expr(scrutinee, scrutinee.span.end)];
        out.push(text(":"));
        self.last_end = scrutinee.span.end;
        if let Some(first) = arms.first() {
            self.eol_before(first.span.start, &mut out);
        }
        let mut items = Vec::new();
        let mut first = true;
        for (i, arm) in arms.iter().enumerate() {
            self.leading(arm.span.start, &mut items, &mut first);
            if !first && blank_lines(self.src, self.last_end, arm.span.start) > 0 {
                items.push(Doc::HardLine);
            }
            first = false;
            items.push(Doc::HardLine);
            let next = arms.get(i + 1).map_or(limit, |n| n.span.start);
            match arm.hole() {
                Some(i) => items.push(self.hole(i)),
                None => items.push(self.arm(arm, next)),
            }
        }
        self.trailing_block_comments(col, limit, &mut items);
        out.push(Doc::Indent(items));
        Doc::Concat(out)
    }

    /// `case pattern if guard:` and its body.
    pub(crate) fn arm(&mut self, arm: &MatchArm, limit: usize) -> Doc {
        let mut out = vec![text("case "), self.pattern(&arm.pattern)];
        self.last_end = arm.pattern.span.end;
        if let Some(g) = &arm.guard {
            out.push(text(" if "));
            out.push(self.expr(g, g.span.end));
            self.last_end = g.span.end;
        }
        out.push(text(":"));
        self.body(&arm.body, column(self.src, arm.span.start), limit, &mut out);
        Doc::Concat(out)
    }

    /// A pattern on one line; written as it is when a comment is inside it.
    pub(crate) fn pattern(&mut self, p: &Pattern) -> Doc {
        if self.has_comment_in(p.span) {
            return self.raw(p.span);
        }
        if let PatternKind::Ctor {
            name,
            targs: None,
            args: None,
        } = &p.kind
        {
            if ident_hole(&name.name).is_some() {
                return self.name_text(name);
            }
        }
        text(self.pattern_text(p))
    }

    pub(crate) fn pattern_text(&self, p: &Pattern) -> String {
        let join = |ps: &[Pattern]| {
            ps.iter()
                .map(|x| self.pattern_text(x))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match &p.kind {
            PatternKind::Wildcard => "_".into(),
            PatternKind::Binding(n) => n.name.clone(),
            PatternKind::Literal(lit) => {
                let src = self.slice(p.span);
                match lit {
                    Literal::Int(_) | Literal::Float(_) => number(src),
                    Literal::Str(_) => string(src),
                    Literal::Bool(b) => if *b { "True" } else { "False" }.into(),
                }
            }
            PatternKind::None => "None".into(),
            PatternKind::Ctor { name, targs, args } => {
                let head = match targs {
                    None => name.name.clone(),
                    Some(ts) => {
                        let ts: Vec<String> = ts.iter().map(|t| self.type_text(t)).collect();
                        format!("{}[{}]", name.name, ts.join(", "))
                    }
                };
                match args {
                    None => head,
                    Some(args) => {
                        let args: Vec<String> = args
                            .iter()
                            .map(|a| match &a.name {
                                Some(n) => format!("{}={}", n.name, self.pattern_text(&a.pat)),
                                None => self.pattern_text(&a.pat),
                            })
                            .collect();
                        format!("{head}({})", args.join(", "))
                    }
                }
            }
            PatternKind::Or(alts) => alts
                .iter()
                .map(|x| self.pattern_text(x))
                .collect::<Vec<_>>()
                .join(" | "),
            PatternKind::As { pat, name } => format!("{} as {}", self.pattern_text(pat), name.name),
            PatternKind::Paren(inner) => format!("({})", self.pattern_text(inner)),
            PatternKind::Tuple(items) if items.len() == 1 => {
                format!("({},)", self.pattern_text(&items[0]))
            }
            PatternKind::Tuple(items) => format!("({})", join(items)),
            PatternKind::List { items, rest } => {
                let mut parts: Vec<String> = items.iter().map(|x| self.pattern_text(x)).collect();
                if let Some(r) = rest {
                    parts.push(format!(
                        "*{}",
                        r.name.as_ref().map_or("_", |n| n.name.as_str())
                    ));
                }
                format!("[{}]", parts.join(", "))
            }
            PatternKind::Error => self.slice(p.span).to_string(),
        }
    }
}
