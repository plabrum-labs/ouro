use crate::driver::span::Span;
use crate::pipeline::codegen::{generic_params, mangle, rust_type, Gen};
use crate::pipeline::sema::info::FuncSig;
use crate::pipeline::tree::v;

impl Gen<'_> {
    /// The Rust function an `extern def` stands for: one typed call into
    /// the runtime module named like the file (`orm.ouro` is `ouro_rt::orm`).
    pub(crate) fn extern_decl(&mut self, decl: v::DeclParts, sig: &FuncSig, name: &str) {
        let module = &self.typed.res.modules[self.typed.res.func_module(self.func)].name;
        let module = module.trim_matches(['<', '>']);
        let loc = self.needs_loc(self.func);
        let mut params: Vec<String> = sig
            .params
            .iter()
            .map(|p| {
                let t = rust_type(&p.ty, self.typed);
                format!("{}: {t}", mangle("v", &p.name))
            })
            .collect();
        let mut args: Vec<String> = sig.params.iter().map(|p| mangle("v", &p.name)).collect();
        if loc {
            params.push("__loc: &::ouro_rt::Loc".into());
            args.push("__loc".into());
        }
        let gen = generic_params(&sig.tparams, true, self.typed);
        let mut ret = rust_type(&sig.ret, self.typed);
        if !sig.raises.is_empty() {
            ret = format!("::std::result::Result<{ret}, crate::__Raised>");
        }
        self.line(&format!(
            "pub(crate) fn {name}{gen}({}) -> {ret} {{ ::ouro_rt::{module}::{}({}) }}",
            params.join(", "),
            decl.name().text(),
            args.join(", ")
        ));
    }

    pub(crate) fn needs_loc(&self, f: crate::pipeline::sema::resolve::FuncId) -> bool {
        self.typed.loc_fns.contains(&f)
    }

    /// Whether `__loc` is in scope: a lambda may outlive the call, so it names its own locations.
    pub(crate) fn has_loc(&self) -> bool {
        self.needs_loc(self.func) && !self.in_lambda
    }

    /// The hidden location argument of a call through a contract's trait.
    pub(crate) fn hook_loc_arg(
        &mut self,
        contract: crate::pipeline::sema::types::DefId,
        hook: &str,
        span: Span,
    ) {
        if self.typed.is_loc_hook(contract, hook) {
            self.push_loc_arg(span);
        }
    }

    /// The hidden location argument of a method call, after any other.
    pub(crate) fn loc_arg(&mut self, f: crate::pipeline::sema::resolve::FuncId, span: Span) {
        if self.needs_loc(f) {
            self.push_loc_arg(span);
        }
    }

    fn push_loc_arg(&mut self, span: Span) {
        let loc = if self.has_loc() {
            "__loc".to_string()
        } else {
            self.loc(span)
        };
        self.extra_arg = Some(match self.extra_arg.take() {
            Some(other) => format!("{other}, {loc}"),
            None => loc,
        });
    }
}
