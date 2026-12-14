use crate::constructs::operators::BinOp;
use crate::driver::span::Span;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::typed::OperatorCall;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

impl Gen<'_> {
    /// An operator its left operand's type defines through a contract.
    pub(crate) fn operator_call(&self, call: &OperatorCall, lt: Type, args: &[String]) -> String {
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
            return self.operator_call(call, lt, &[a, b]);
        }
        let helper =
            |name: &str, g: &Self| format!("::ouro_rt::{name}({a}, {b}, {})", g.loc(op_span));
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
                Type::Int if op == BinOp::Mul && *self.ty(rhs) == Type::Str => {
                    format!("::ouro_rt::str_repeat(&{b}, {a})")
                }
                Type::Int => match op {
                    BinOp::Add => helper("add", self),
                    BinOp::Sub => helper("sub", self),
                    BinOp::Mul => helper("mul", self),
                    BinOp::FloorDiv => helper("floordiv", self),
                    BinOp::Mod => helper("modulo", self),
                    BinOp::Pow => helper("pow", self),
                    _ => unreachable!("`{}` on int reached codegen", op.as_str()),
                },
                Type::Float => match op {
                    BinOp::Add => format!("({a} + {b})"),
                    BinOp::Sub => format!("({a} - {b})"),
                    BinOp::Mul => format!("({a} * {b})"),
                    BinOp::Div => format!("({a} / {b})"),
                    BinOp::Pow => format!("f64::powf({a}, {b})"),
                    _ => unreachable!("`{}` on float reached codegen", op.as_str()),
                },
                Type::Str if op == BinOp::Mul => format!("::ouro_rt::str_repeat(&{a}, {b})"),
                Type::Str => format!("::ouro_rt::str_concat(&{a}, &{b})"),
                Type::List(_) => format!("::ouro_rt::List::concat(&{a}, &{b})"),
                _ => unreachable!("arithmetic on `{lt}` reached codegen"),
            },
        }
    }
}
