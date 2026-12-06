use crate::pipeline::ast::*;
use crate::pipeline::fmt::doc::{text, Doc};
use crate::pipeline::fmt::Formatter;

impl Formatter<'_> {
    /// `model User(table="users"):` and its fields, one per line.
    pub(crate) fn model(&mut self, d: &Decl, limit: usize) -> Doc {
        let mut out = self.form_header_doc(d);
        out.push(text(":"));
        self.members_body(d, limit, &mut out);
        Doc::Concat(out)
    }
}
