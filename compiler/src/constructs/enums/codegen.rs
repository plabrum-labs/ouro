use crate::pipeline::codegen::*;
use crate::pipeline::sema::types::{DefId, Type};

impl Gen<'_> {
    /// An enum: a wrapper around an `Rc` of the Rust enum (with
    /// `PartialEq` when it implements `Eq`).
    pub(crate) fn enum_decl(&mut self, id: DefId) {
        let typed = self.typed;
        let name = &typed.types[id.0 as usize].name;
        let info = typed.enum_info(id).expect("an enum");
        let derive = if info.eq {
            "#[derive(Clone, PartialEq)]"
        } else {
            "#[derive(Clone)]"
        };
        let (e, d) = (mangle("e", name), mangle("d", name));
        let params = &typed.types[id.0 as usize].params;
        let (decl_gen, use_gen) = (
            generic_params(params, false, typed),
            generic_params(params, false, typed),
        );
        self.line(derive);
        let walk = drop_walk(typed, id);
        let field = rc_field(walk.is_some(), &format!("{d}{use_gen}"));
        self.line(&format!(
            "pub(crate) struct {e}{decl_gen}(pub(crate) {field});"
        ));
        self.line(&format!(
            "impl{decl_gen} ::ouro_rt::Nullable for {e}{decl_gen} {{}}"
        ));
        if let Some(walk) = walk {
            self.drop_impl(id, &e, &decl_gen, &walk);
        }
        self.line(derive);
        self.line(&format!("pub(crate) enum {d}{decl_gen} {{"));
        for v in &info.variants {
            let case = mangle("c", &v.name);
            if v.fields.is_empty() {
                self.line(&format!("    {case},"));
            } else {
                let fields: Vec<String> = v
                    .fields
                    .iter()
                    .map(|f| format!("{}: {}", mangle("v", &f.name), rust_type(&f.ty, typed)))
                    .collect();
                self.line(&format!("    {case} {{ {} }},", fields.join(", ")));
            }
        }
        self.line("}");
        if !info.funcs.is_empty() {
            let bounded = generic_params(params, true, typed);
            self.methods(&e, &info.funcs, (&bounded, &decl_gen));
            self.type_contract_impls(id, &e, &bounded, &decl_gen);
        }
    }

    /// `e_E(Rc::new(d_E::c_Case { fields }))`.
    pub(crate) fn build_variant(
        &self,
        id: DefId,
        i: usize,
        fields: &[String],
        targs: &[Type],
    ) -> String {
        let name = &self.typed.types[id.0 as usize].name;
        let info = self.typed.enum_info(id).expect("an enum");
        let case = mangle("c", &info.variants[i].name);
        let m = self.typed.res.type_module(id);
        let d = format!(
            "{}{}",
            item_path(self.typed, m, &mangle("d", name)),
            turbofish(targs, self.typed)
        );
        let body = if info.variants[i].fields.is_empty() {
            format!("{d}::{case}")
        } else {
            format!("{d}::{case} {{ {} }}", fields.join(", "))
        };
        format!(
            "{}({}({body}))",
            item_path(self.typed, m, &mangle("e", name)),
            self.rc_new(id)
        )
    }
}
