use super::names::camel;
use crate::driver::diag::Diagnostic;
use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::info::FieldInfo;
use crate::pipeline::sema::types::DefId;

impl Checker<'_> {
    /// Fields that share one wire object (a record's, or one variant's) can't
    /// get the same name under `Names.Camel`.
    pub(crate) fn check_json(&mut self, id: DefId) {
        let mut groups: Vec<Vec<FieldInfo>> = Vec::new();
        if let Some(info) = self.typed.any_record(id) {
            if info.json.is_some() && info.base.is_none() {
                groups.push(info.fields.clone());
            }
        } else if let Some(info) = self.typed.enum_info(id) {
            if info.json.is_some() {
                groups.extend(info.variants.iter().map(|v| v.fields.clone()));
            }
        }
        for group in &groups {
            self.check_wire_clashes(group);
        }
    }

    fn check_wire_clashes(&mut self, fields: &[FieldInfo]) {
        for (i, b) in fields.iter().enumerate() {
            let wire = camel(&b.name);
            let Some(a) = fields[..i].iter().find(|a| camel(&a.name) == wire) else {
                continue;
            };
            self.err(
                Diagnostic::error(
                    b.span,
                    format!(
                        "fields `{}` and `{}` both go on the wire as `{wire}` with `Names.Camel`",
                        a.name, b.name
                    ),
                )
                .with_label(a.span, format!("`{}` is declared here", a.name)),
            );
        }
    }
}
