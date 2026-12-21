use crate::pipeline::codegen::*;
use crate::pipeline::sema::types::{DefId, Type};

impl Gen<'_> {
    /// An enum: a wrapper around an `Rc` of the Rust enum (`PartialEq` calls
    /// its `eq` when it implements `Eq`).
    pub(crate) fn enum_decl(&mut self, id: DefId) {
        let typed = self.typed;
        let name = &typed.types[id.0 as usize].name;
        let info = typed.enum_info(id).expect("an enum");
        let derive = "#[derive(Clone)]";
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
            let eq_params: Vec<_> = params
                .iter()
                .cloned()
                .map(|mut p| {
                    p.eq = true;
                    p
                })
                .collect();
            let eq_bounded = generic_params(&eq_params, true, typed);
            let (eq_funcs, others): (Vec<_>, Vec<_>) = info
                .funcs
                .iter()
                .cloned()
                .partition(|(n, _)| info.eq && n == "eq");
            if !others.is_empty() {
                self.methods(&e, &others, (&bounded, &decl_gen));
            }
            if !eq_funcs.is_empty() {
                self.methods(&e, &eq_funcs, (&eq_bounded, &decl_gen));
            }
            self.type_contract_impls(id, &e, (&bounded, &eq_bounded), &decl_gen, None);
            self.show_impl(id, &e, &bounded, &decl_gen);
            if info.eq {
                self.partial_eq_impl(&e, &eq_bounded, &decl_gen);
            }
            let ord_params = if info.eq { &eq_bounded } else { &bounded };
            self.ord_impls(id, &e, ord_params, &decl_gen, info.eq);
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
