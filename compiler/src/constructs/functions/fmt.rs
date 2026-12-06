use crate::pipeline::ast::*;
use crate::pipeline::fmt::doc::{text, Doc};
use crate::pipeline::fmt::Formatter;

impl Formatter<'_> {
    pub(crate) fn param(&mut self, p: &Param) -> Doc {
        if let Some(default) = &p.default {
            return Doc::Concat(vec![
                text(&p.name.name),
                text("="),
                self.expr(default, p.span.end),
            ]);
        }
        match &p.ty {
            Some(ty) => Doc::Concat(vec![text(&p.name.name), text(": "), self.type_expr(ty)]),
            None => text(&p.name.name),
        }
    }

    pub(crate) fn arg(&mut self, a: &Arg) -> Doc {
        match &a.name {
            Some(name) => Doc::Concat(vec![
                text(&name.name),
                text("="),
                self.expr(&a.value, a.span.end),
            ]),
            None => self.expr(&a.value, a.span.end),
        }
    }
}
