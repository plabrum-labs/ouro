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
        if let Type::Named(id, ..) = &lt {
            if let Some(f) = self.typed.member_func(*id, call.hook) {
                if self.typed.wrapped_base(*id).is_some() {
                    let mut args = args.to_vec();
                    if self.needs_loc(f) {
                        args.push(self.loc(span));
                    }
                    return format!("{}({})", self.method_path(f), args.join(", "));
                }
            }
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
            BinOp::In | BinOp::NotIn => {
                let found = match self.ty(rhs) {
                    Type::Dict(..) => format!("::ouro_rt::Dict::contains(&{b}, &{a})"),
                    _ => format!("::ouro_rt::member(&{a}, &{b})"),
                };
                if op == BinOp::In {
                    found
                } else {
                    format!("(!{found})")
                }
            }
            BinOp::BitOr => format!("::ouro_rt::Dict::merge(&{a}, &{b})"),
            BinOp::Lt => format!("({a} < {b})"),
            BinOp::LtEq => format!("({a} <= {b})"),
            BinOp::Gt => format!("({a} > {b})"),
            BinOp::GtEq => format!("({a} >= {b})"),
            _ => match lt {
                _ if *self.ty(rhs) == Type::Str && op == BinOp::Mul => {
                    format!("::ouro_rt::str_repeat(&{b}, {a})")
                }
                Type::Str if op == BinOp::Mul => format!("::ouro_rt::str_repeat(&{a}, {b})"),
                Type::Str => format!("::ouro_rt::str_concat(&{a}, &{b})"),
                Type::List(_) => format!("::ouro_rt::List::concat(&{a}, &{b})"),
                _ => unreachable!("arithmetic on `{lt}` reached codegen"),
            },
        }
    }
}
