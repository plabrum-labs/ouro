use crate::pipeline::codegen::*;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

impl Gen<'_> {
    /// `{k: v, ...}`.
    pub(crate) fn dict_literal(&mut self, e: v::Expr, items: &[v::Expr]) -> String {
        let Type::Dict(k, v) = self.ty(e).clone() else {
            unreachable!("a dict literal's type is a dict")
        };
        let pairs: Vec<String> = items
            .iter()
            .map(|&item| {
                let v::Expr::Tuple(kv) = item else {
                    unreachable!("a dict's pair is a tuple of two")
                };
                let mut kv = kv.items();
                let (key, value) = (kv.next().unwrap(), kv.next().unwrap());
                format!("({}, {})", self.expr(key), self.expr(value))
            })
            .collect();
        format!(
            "::ouro_rt::Dict::<{}, {}>::from_vec(::std::vec![{}])",
            rust_type(&k, self.typed),
            rust_type(&v, self.typed),
            pairs.join(", ")
        )
    }
}
