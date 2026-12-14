use crate::pipeline::ast::*;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::typed::DictMethod;
use crate::pipeline::sema::types::*;

impl Gen<'_> {
    /// `{k: v, ...}`.
    pub(crate) fn dict_literal(&mut self, e: &Expr, items: &[Expr]) -> String {
        let Type::Dict(k, v) = self.ty(e).clone() else {
            unreachable!("a dict literal's type is a dict")
        };
        let pairs: Vec<String> = items
            .iter()
            .map(|item| {
                let ExprKind::Tuple(kv) = &item.kind else {
                    unreachable!("a dict's pair is a tuple of two")
                };
                let (key, value) = (&kv[0], &kv[1]);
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

    /// `get`, an `Option<V>` from a lookup, as `V | None`.
    pub(crate) fn absent_or(&self, elem: Type, get: String) -> String {
        match elem {
            // `T | None` with a generic `T` that may be optional.
            Type::Param(..) => format!("::ouro_rt::Nullable::canon({get})"),
            // `(T | None) | None` is `T | None`.
            Type::Optional(_) => format!("{get}.flatten()"),
            // `None | None` is `None`.
            Type::None => format!("{{ let _ = {get}; }}"),
            _ => get,
        }
    }

    /// `d.get(k)` and the other dict methods; the receiver is evaluated
    /// before the arguments.
    pub(crate) fn dict_method(&mut self, m: DictMethod, func: &Expr, args: &[Arg]) -> String {
        let ExprKind::Field { base, .. } = &func.kind else {
            unreachable!("a dict method call's callee is a field access")
        };
        let v = match self.ty(base) {
            Type::Dict(_, v) => (**v).clone(),
            _ => unreachable!("a dict method on a dict"),
        };
        let recv = self.expr(base);
        let vals: Vec<String> = args.iter().map(|a| self.expr(&a.value)).collect();
        match m {
            DictMethod::Get => {
                let t = self.fresh();
                let get = format!("::ouro_rt::Dict::get(&{t}, &{})", vals[0]);
                let get = self.absent_or(v, get);
                format!("{{ let {t} = {recv}; {get} }}")
            }
            DictMethod::Set => {
                format!("::ouro_rt::Dict::set(&{recv}, {}, {})", vals[0], vals[1])
            }
            DictMethod::Without => format!("::ouro_rt::Dict::without(&{recv}, &{})", vals[0]),
            DictMethod::Keys => format!("::ouro_rt::Dict::keys(&{recv})"),
            DictMethod::Values => format!("::ouro_rt::Dict::values(&{recv})"),
            DictMethod::Items => format!("::ouro_rt::Dict::items(&{recv})"),
        }
    }
}
