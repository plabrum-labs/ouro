use crate::constructs::operators::BinOp;
use crate::driver::span::Span;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::typed::OperatorCall;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

impl Gen<'_> {
    /// An operator its left operand's type defines through a contract. A
    /// record that wraps a value is erased, so its method is called
    /// directly, with the operator's location when it can trap.
    pub(crate) fn operator_call(
        &self,
        call: &OperatorCall,
        lt: Type,
        args: &[String],
        span: Span,
    ) -> String {
        if let Some((id, _)) = self.typed.decl_of(&lt) {
            let declared = self
                .typed
                .type_impls
                .get(&id)
                .is_some_and(|is| is.iter().any(|(c, _)| *c == call.contract));
            if let Some(f) = self.typed.member_func(id, call.hook).filter(|_| declared) {
                if self.typed.wrapped_base(id).is_some() {
                    let mut args = args.to_vec();
                    if self.needs_loc(f) {
                        args.push(self.loc(span));
                    }
                    let call = format!("{}({})", self.method_path(f), args.join(", "));
                    let sig = self.typed.sigs[f.0 as usize].as_ref().expect("a signature");
                    return conv(call, &sig.ret, &self.owner_instance(&lt), false, 0);
                }
            }
        }
        let mut args = args.to_vec();
        if self.typed.is_loc_hook(call.contract, call.hook) {
            args.push(if self.needs_loc(self.func) {
                "__loc".to_string()
            } else {
                self.loc(span)
            });
        }
        format!(
            "<{} as {}{}>::{}({})",
            rust_type(&lt, self.typed),
            self.contract_trait(call.contract),
            generics(&call.args, self.typed),
            mangle("f", call.hook),
            args.join(", ")
        )
    }

    pub(crate) fn binary(
        &mut self,
        op: BinOp,
        op_span: Span,
        lhs: v::Expr,
        rhs: v::Expr,
    ) -> String {
        let a = self.expr(lhs);
        let b = self.expr(rhs);
        let lt = self.ty(lhs).clone();
        if matches!(op, BinOp::In | BinOp::NotIn) {
            if let Some(call) = self.typed.operators.get(&op_span) {
                // The hook takes the container first; `a` still runs before `b`.
                let t = self.fresh();
                let found =
                    self.operator_call(call, self.ty(rhs).clone(), &[b, t.clone()], op_span);
                let found = format!("{{ let {t} = {a}; {found} }}");
                return if op == BinOp::In {
                    found
                } else {
                    format!("(!{found})")
                };
            }
        }
        if let Some(call) = self.typed.operators.get(&op_span) {
            return self.operator_call(call, lt, &[a, b], op_span);
        }
        match op {
            BinOp::And => format!("({a} && {b})"),
            BinOp::Or => format!("({a} || {b})"),
            // The right side is the `None` literal; it has no effects.
            BinOp::Is => format!("{a}.is_none()"),
            BinOp::IsNot => format!("{a}.is_some()"),
            BinOp::Eq => format!("({a} == {b})"),
            BinOp::NotEq => format!("({a} != {b})"),
            BinOp::Lt => format!("({a} < {b})"),
            BinOp::LtEq => format!("({a} <= {b})"),
            BinOp::Gt => format!("({a} > {b})"),
            BinOp::GtEq => format!("({a} >= {b})"),
            _ => unreachable!("arithmetic on `{lt}` reached codegen"),
        }
    }
}
