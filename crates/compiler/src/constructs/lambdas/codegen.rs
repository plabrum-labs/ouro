use crate::driver::span::Span;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::types::Type;
use crate::pipeline::tree::v;

impl Gen<'_> {
    /// `fn(x, y: T) -> R => body` as a closure that owns clones of the
    /// locals it uses. Its body's failing calls return `Err` from the
    /// closure.
    pub(crate) fn lambda(&mut self, e: v::Expr, l: v::Lambda) -> String {
        let Type::Fn { params, ret, .. } = self.ty(e).clone() else {
            unreachable!("a lambda has a function type")
        };
        let spans: Vec<Span> = l.params().items().map(|p| p.name_span()).collect();
        let mut caps = self.captures(&[l.body()], &spans);
        if uses_self(l.body(), self.typed) {
            caps.push_str("let this = this.clone(); ");
        }
        let saved_targets = std::mem::replace(&mut self.targets, vec![None]);
        let saved_caught = std::mem::take(&mut self.caught);
        let saved_tail = std::mem::replace(&mut self.tail, false);
        let saved_lambda = std::mem::replace(&mut self.in_lambda, true);
        let body = self.expr(l.body());
        self.in_lambda = saved_lambda;
        self.targets = saved_targets;
        self.caught = saved_caught;
        self.tail = saved_tail;
        let ps: Vec<String> = l
            .params()
            .items()
            .zip(&params)
            .map(|(p, t)| {
                let n = if p.name() == "_" {
                    "_".to_string()
                } else {
                    mangle("v", &p.name())
                };
                format!("{n}: {}", rust_type(t, self.typed))
            })
            .collect();
        let rt = rust_type(&ret, self.typed);
        let dyn_ty = fn_dyn(&params, &ret, false, self.typed);
        format!(
            "{{ {caps}::ouro_rt::Func::<{dyn_ty}>(::std::rc::Rc::new(move |{}| -> ::std::result::Result<{rt}, crate::__Raised> {{ ::std::result::Result::Ok({body}) }})) }}",
            ps.join(", ")
        )
    }
}
