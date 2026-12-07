//! `impl Gen` for guards: the `Guard(_id=..)` a name in `guards=` becomes, and
//! the calls a handler makes, after its dependencies are created and before
//! `load`. A guard that raises ends the handler like any raised error.

use crate::constructs::web::codegen::FAIL;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::resolve::FuncId;

impl Gen<'_> {
    /// The value of guard `f` named in a `guards=` list.
    pub(crate) fn guard_ref(&self, f: FuncId) -> String {
        let id = (0..self.typed.types.len())
            .map(|i| crate::pipeline::sema::types::DefId(i as u32))
            .find(|&d| {
                self.typed.types[d.0 as usize].name == "Guard"
                    && self.typed.res.modules[self.typed.res.type_module(d)].name == "legacy_web"
            })
            .expect("a program with guards has the web module");
        self.build(id, &[format!("{}: {}i64", mangle("v", "_id"), f.0)], &[])
    }

    /// Run `guards` in order with their injected arguments.
    pub(crate) fn web_guards(&mut self, plan: &[FuncId], guards: &[FuncId]) {
        for &g in guards {
            let sig = self.typed.sigs[g.0 as usize]
                .clone()
                .expect("a checked guard has a signature");
            let args: Vec<String> = sig
                .params
                .iter()
                .map(|p| self.dep_arg(plan, &p.ty))
                .collect();
            let call = format!("{}({})", self.func_path(g), args.join(", "));
            if sig.raises.is_empty() {
                self.line(&format!("{call};"));
            } else {
                self.line(&format!(
                    "match {call} {{ ::std::result::Result::Ok(_) => {{}} ::std::result::Result::Err(__e) => {FAIL} }}"
                ));
            }
        }
    }
}
