use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::*;

impl Parser<'_> {
    pub(crate) fn binary(lhs: Expr, op: BinOp, op_span: Span, rhs: Expr) -> Expr {
        let span = lhs.span.to(rhs.span);
        Expr {
            kind: ExprKind::Binary {
                op,
                op_span,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            },
            span,
        }
    }

    pub(crate) fn or_expr(&mut self) -> PResult<Expr> {
        self.chain(|p| {
            let mut lhs = p.and_expr()?;
            while p.at(&T::Or) {
                p.deeper()?;
                let op = p.bump().span;
                let rhs = p.and_expr()?;
                lhs = Self::binary(lhs, BinOp::Or, op, rhs);
            }
            Ok(lhs)
        })
    }

    pub(crate) fn and_expr(&mut self) -> PResult<Expr> {
        self.chain(|p| {
            let mut lhs = p.not_expr()?;
            while p.at(&T::And) {
                p.deeper()?;
                let op = p.bump().span;
                let rhs = p.not_expr()?;
                lhs = Self::binary(lhs, BinOp::And, op, rhs);
            }
            Ok(lhs)
        })
    }

    pub(crate) fn not_expr(&mut self) -> PResult<Expr> {
        if !self.at(&T::Not) {
            return self.comparison();
        }
        let op_span = self.bump().span;
        let operand = self.nested(|p| p.not_expr())?;
        Ok(Expr {
            span: op_span.to(operand.span),
            kind: ExprKind::Unary {
                op: UnaryOp::Not,
                op_span,
                operand: Box::new(operand),
            },
        })
    }

    /// If the current token is a comparison operator, consume it.
    pub(crate) fn comparison_op(&mut self) -> Option<(BinOp, Span)> {
        let op = match self.peek() {
            T::EqEq => BinOp::Eq,
            T::NotEq => BinOp::NotEq,
            T::Lt => BinOp::Lt,
            T::LtEq => BinOp::LtEq,
            T::Gt => BinOp::Gt,
            T::GtEq => BinOp::GtEq,
            T::Is => BinOp::Is,
            T::In => BinOp::In,
            T::Not if *self.peek_nth(1) == T::In => {
                let not = self.bump().span;
                let inn = self.bump().span;
                return Some((BinOp::NotIn, not.to(inn)));
            }
            _ => return None,
        };
        let span = self.bump().span;
        if op == BinOp::Is && self.at(&T::Not) {
            let not = self.bump().span;
            return Some((BinOp::IsNot, span.to(not)));
        }
        Some((op, span))
    }

    pub(crate) fn comparison(&mut self) -> PResult<Expr> {
        let lhs = self.bit_or()?;
        let Some((op, op_span)) = self.comparison_op() else {
            return Ok(lhs);
        };
        let rhs = self.bit_or()?;
        if let Some((op2, span2)) = self.comparison_op() {
            let snippet = |e: &Expr| self.src[e.span.start..e.span.end].to_string();
            let (a, b) = (snippet(&lhs), snippet(&rhs));
            let (o1, o2) = (op.as_str(), op2.as_str());
            let note = match self.bit_or() {
                Ok(c) if !(a.clone() + &b + &snippet(&c)).contains('\n') => {
                    let c = snippet(&c);
                    format!("write `{a} {o1} {b} and {b} {o2} {c}`")
                }
                _ => format!("join two comparisons with `and`, as in `a {o1} b and b {o2} c`"),
            };
            self.diags
                .push(Diagnostic::error(span2, "comparisons can't be chained").with_note(note));
            return Err(Recover);
        }
        Ok(Self::binary(lhs, op, op_span, rhs))
    }

    pub(crate) fn bit_or(&mut self) -> PResult<Expr> {
        self.chain(|p| {
            let mut lhs = p.bit_and()?;
            while p.at(&T::Pipe) {
                p.deeper()?;
                let op_span = p.bump().span;
                let rhs = p.bit_and()?;
                lhs = Self::binary(lhs, BinOp::BitOr, op_span, rhs);
            }
            Ok(lhs)
        })
    }

    pub(crate) fn bit_and(&mut self) -> PResult<Expr> {
        self.chain(|p| {
            let mut lhs = p.additive()?;
            while p.at(&T::Amp) {
                p.deeper()?;
                let op_span = p.bump().span;
                let rhs = p.additive()?;
                lhs = Self::binary(lhs, BinOp::BitAnd, op_span, rhs);
            }
            Ok(lhs)
        })
    }

    pub(crate) fn additive(&mut self) -> PResult<Expr> {
        self.chain(|p| {
            let mut lhs = p.multiplicative()?;
            loop {
                let op = match p.peek() {
                    T::Plus => BinOp::Add,
                    T::Minus => BinOp::Sub,
                    _ => return Ok(lhs),
                };
                p.deeper()?;
                let op_span = p.bump().span;
                let rhs = p.multiplicative()?;
                lhs = Self::binary(lhs, op, op_span, rhs);
            }
        })
    }

    pub(crate) fn multiplicative(&mut self) -> PResult<Expr> {
        self.chain(|p| {
            let mut lhs = p.unary()?;
            loop {
                let op = match p.peek() {
                    T::Star => BinOp::Mul,
                    T::Slash => BinOp::Div,
                    T::SlashSlash => BinOp::FloorDiv,
                    T::Percent => BinOp::Mod,
                    _ => return Ok(lhs),
                };
                p.deeper()?;
                let op_span = p.bump().span;
                let rhs = p.unary()?;
                lhs = Self::binary(lhs, op, op_span, rhs);
            }
        })
    }

    pub(crate) fn unary(&mut self) -> PResult<Expr> {
        if self.at(&T::Tilde) {
            let op_span = self.bump().span;
            let operand = self.nested(|p| p.unary())?;
            return Ok(Expr {
                span: op_span.to(operand.span),
                kind: ExprKind::Unary {
                    op: UnaryOp::Invert,
                    op_span,
                    operand: Box::new(operand),
                },
            });
        }
        if !self.at(&T::Minus) {
            return self.power();
        }
        let op_span = self.bump().span;
        // `-9223372036854775808`: the smallest `int`, whose magnitude alone
        // doesn't fit. Only when the minus applies to the literal itself
        // (`-9223372036854775808 ** 2` is `-(9223372036854775808 ** 2)`).
        if self.at(&T::IntMinMagnitude) && !matches!(self.peek_nth(1), T::StarStar) {
            let lit = self.bump().span;
            return Ok(Expr {
                kind: ExprKind::Int(i64::MIN),
                span: op_span.to(lit),
            });
        }
        let operand = self.nested(|p| p.unary())?;
        Ok(Expr {
            span: op_span.to(operand.span),
            kind: ExprKind::Unary {
                op: UnaryOp::Neg,
                op_span,
                operand: Box::new(operand),
            },
        })
    }

    pub(crate) fn power(&mut self) -> PResult<Expr> {
        let base = self.postfix()?;
        if !self.at(&T::StarStar) {
            return Ok(base);
        }
        let op_span = self.bump().span;
        // Right-associative, and the exponent may be negated: `2 ** -1`.
        let exp = self.nested(|p| p.unary())?;
        Ok(Self::binary(base, BinOp::Pow, op_span, exp))
    }
}
