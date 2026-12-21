use crate::pipeline::codegen::Gen;
use crate::pipeline::codegen::{
    conv, drop_walk, fn_dyn, generic_params, item_path, mangle, rc_field, rust_type, turbofish,
};
use crate::pipeline::sema::types::{DefId, Type};
use crate::pipeline::tree::v;
use ouro_syntax::View;

/// The parameters of record `id` that no field mentions: the struct holds a
/// marker for each.
fn marker_params(id: DefId, typed: &crate::pipeline::sema::typed::Typed) -> Vec<usize> {
    let Some(info) = typed.any_record(id) else {
        return Vec::new();
    };
    typed.types[id.0 as usize]
        .params
        .iter()
        .enumerate()
        .filter(|(_, p)| !info.fields.iter().any(|f| f.ty.mentions(p.id)))
        .map(|(k, _)| k)
        .collect()
}

fn self_type(id: DefId, typed: &crate::pipeline::sema::typed::Typed) -> Type {
    let info = &typed.types[id.0 as usize];
    let args = info
        .params
        .iter()
        .map(|p| Type::Param(p.id, p.name.as_str().into()))
        .collect();
    Type::Named(id, info.name.as_str().into(), args)
}

impl Gen<'_> {
    /// A record's structs (`PartialEq` calls its `eq` when it implements
    /// `Eq`) and an `impl` holding its methods and properties.
    pub(crate) fn record(&mut self, id: DefId) {
        let typed = self.typed;
        let name = &typed.types[id.0 as usize].name;
        let info = typed.any_record(id).expect("a record");
        if info.base.is_some() {
            // Erased: only its methods and properties need a home.
            if !info.funcs.is_empty() {
                let r = mangle("r", name);
                let params = &typed.types[id.0 as usize].params;
                let gen = generic_params(params, false, typed);
                if params.is_empty() {
                    self.line(&format!("pub(crate) struct {r};"));
                } else {
                    let ph: Vec<String> = params
                        .iter()
                        .map(|p| {
                            format!(
                                "::std::marker::PhantomData<fn() -> {}>",
                                mangle("t", &p.name)
                            )
                        })
                        .collect();
                    self.line(&format!("pub(crate) struct {r}{gen}({});", ph.join(", ")));
                }
                let bounded = generic_params(params, true, typed);
                self.methods(&r, &info.funcs, (&bounded, &gen));
                if !params.is_empty() || typed.is_value_type(id) {
                    let erased = rust_type(&self_type(id, typed), typed);
                    self.type_contract_impls(id, &r, (&bounded, &bounded), &gen, Some(&erased));
                }
            }
            return;
        }
        let derive = "#[derive(Clone)]";
        let (r, d) = (mangle("r", name), mangle("d", name));
        let params = &typed.types[id.0 as usize].params;
        let gen = generic_params(params, false, typed);
        self.line(derive);
        let walk = drop_walk(typed, id);
        let field = rc_field(walk.is_some(), &format!("{d}{gen}"));
        self.line(&format!("pub(crate) struct {r}{gen}(pub(crate) {field});"));
        self.line(&format!("impl{gen} ::ouro_rt::Nullable for {r}{gen} {{}}"));
        if let Some(walk) = walk {
            self.drop_impl(id, &r, &gen, &walk);
        }
        self.line(derive);
        self.line(&format!("pub(crate) struct {d}{gen} {{"));
        for f in &info.fields {
            let line = format!(
                "    pub(crate) {}: {},",
                mangle("v", &f.name),
                rust_type(&f.ty, typed)
            );
            self.line(&line);
        }
        for k in marker_params(id, typed) {
            let t = mangle("t", &params[k].name);
            self.line(&format!(
                "    pub(crate) __ph{k}: ::std::marker::PhantomData<fn() -> {t}>,"
            ));
        }
        self.line("}");
        if !params.is_empty() {
            self.generic_defaults(id, &r, &gen);
        }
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
                self.methods(&r, &others, (&bounded, &gen));
            }
            if !eq_funcs.is_empty() {
                self.methods(&r, &eq_funcs, (&eq_bounded, &gen));
            }
            self.type_contract_impls(id, &r, (&bounded, &eq_bounded), &gen, None);
            self.show_impl(id, &r, &bounded, &gen);
            if info.eq {
                self.partial_eq_impl(&r, &eq_bounded, &gen);
            }
            let ord_params = if info.eq { &eq_bounded } else { &bounded };
            self.ord_impls(id, &r, ord_params, &gen, info.eq);
        }
    }

    /// The defaults of a generic record's fields, as functions of its `impl`:
    /// a default's type can name the record's parameters, which a
    /// construction site fills with its own type arguments.
    fn generic_defaults(&mut self, id: DefId, r: &str, gen: &str) {
        let typed = self.typed;
        let info = typed.record(id).expect("a record");
        let bounded = generic_params(&typed.types[id.0 as usize].params, true, typed);
        let with_default: Vec<_> = info.fields.iter().filter(|f| f.default.is_some()).collect();
        if with_default.is_empty() {
            return;
        }
        self.line(&format!("impl{bounded} {r}{gen} {{"));
        self.indent += 1;
        for f in with_default {
            let default = f.default.as_ref().expect("a default");
            let v = self.expr(v::Expr::of(default));
            let t = rust_type(&f.ty, typed);
            self.line(&format!(
                "pub(crate) fn {}() -> {t} {{ {v} }}",
                Self::default_fn(&f.name)
            ));
        }
        self.indent -= 1;
        self.line("}");
    }

    /// The function of a generic record's `impl` that makes `field`'s default.
    pub(crate) fn default_fn(field: &str) -> String {
        format!("__default_{}", mangle("v", field))
    }

    /// `Record.field`: the `Field` record of the shipped `orm` module, with
    /// the field's name and a function that reads it.
    pub(crate) fn field_ref(&mut self, e: v::Expr, record: DefId, i: usize) -> String {
        let Type::Named(field, _, targs) = self.ty(e).clone() else {
            unreachable!("a field reference is a `Field`")
        };
        let f = &self.typed.record(record).expect("a record").fields[i];
        let inst = self.instance(e.span());
        let map = self.typed.types[record.0 as usize].instance(&inst);
        let row = Type::Named(
            record,
            self.typed.types[record.0 as usize].name.as_str().into(),
            inst,
        );
        let f_ty = f.ty.subst(&map);
        let read = format!("(__a0).0.{}.clone()", mangle("v", &f.name));
        let read = conv(read, &f.ty, &map, false, 0);
        let func = format!(
            "::ouro_rt::Func::<{}>(::std::rc::Rc::new(|__a0: {}| ::std::result::Result::Ok({read})))",
            fn_dyn(std::slice::from_ref(&row), &f_ty, false, self.typed),
            rust_type(&row, self.typed)
        );
        let fields = [
            format!(
                "{}: ::ouro_rt::Str::from({})",
                mangle("v", "name"),
                crate::constructs::strings::codegen::str_lit(&f.name)
            ),
            format!("{}: {func}", mangle("v", "read")),
        ];
        self.build(field, &fields, &targs)
    }

    /// `r_R(Rc::new(d_R { fields }))`.
    pub(crate) fn build(&self, id: DefId, fields: &[String], targs: &[Type]) -> String {
        let mut fields = fields.to_vec();
        for k in marker_params(id, self.typed) {
            fields.push(format!("__ph{k}: ::std::marker::PhantomData"));
        }
        let name = &self.typed.types[id.0 as usize].name;
        let m = self.typed.res.type_module(id);
        format!(
            "{}({}({}{} {{ {} }}))",
            item_path(self.typed, m, &mangle("r", name)),
            self.rc_new(id),
            item_path(self.typed, m, &mangle("d", name)),
            turbofish(targs, self.typed),
            fields.join(", ")
        )
    }
}
