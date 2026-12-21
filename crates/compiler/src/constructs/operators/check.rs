use crate::constructs::operators::{BinOp, UnaryOp};
use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::known::Known;
use crate::pipeline::sema::typed::OperatorCall;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

const NO_BITWISE: &str = "Ouro has no bitwise operators: `&`, `|` and `~` are for types that define them with the contracts `BitAnd`, `BitOr` and `Invert`; for `bool`, write `and`, `or` and `not`";

/// What checking the operands of an operator found.
enum Operands {
    Defined(Type),
    Builtin(Type, Type),
}

/// The `core` contract through which a type defines `op`.
pub(crate) fn operator_contract(op: BinOp) -> Option<Known> {
    Some(match op {
        BinOp::Add => Known::Add,
        BinOp::Sub => Known::Sub,
        BinOp::Mul => Known::Mul,
        BinOp::Div => Known::Div,
        BinOp::FloorDiv => Known::FloorDiv,
        BinOp::Mod => Known::Mod,
        BinOp::Pow => Known::Pow,
        BinOp::Eq => Known::Equals,
        BinOp::NotEq => Known::NotEquals,
        BinOp::Lt => Known::Lt,
        BinOp::LtEq => Known::Le,
        BinOp::Gt => Known::Gt,
        BinOp::GtEq => Known::Ge,
        BinOp::BitAnd => Known::BitAnd,
        BinOp::BitOr => Known::BitOr,
        _ => return None,
    })
}

impl Checker<'_> {
    /// The facts that hold when `cond` is true, and when it is false.
    pub(crate) fn facts(&self, cond: v::Expr) -> (Facts, Facts) {
        if let Some((op, _, lhs, rhs)) =
            crate::constructs::macros::check::logic_of(cond, &self.typed.res.expansions)
        {
            return self.logic_facts(op, lhs, rhs);
        }
        match cond {
            v::Expr::Paren(p) => self.facts(p.inner()),
            v::Expr::Unary(u) if unary_op(u) == UnaryOp::Not => {
                let (t, f) = self.facts(u.operand());
                (f, t)
            }
            v::Expr::Binary(b) => match bin_op(b) {
                op @ (BinOp::And | BinOp::Or) => self.logic_facts(op, b.lhs(), b.rhs()),
                op @ (BinOp::Is | BinOp::IsNot) => {
                    let Some(fact) = self.none_test(b.lhs(), b.rhs()) else {
                        return (Vec::new(), Vec::new());
                    };
                    if op == BinOp::IsNot {
                        (vec![fact], Vec::new())
                    } else {
                        (Vec::new(), vec![fact])
                    }
                }
                _ => (Vec::new(), Vec::new()),
            },
            _ => (Vec::new(), Vec::new()),
        }
    }

    fn logic_facts(&self, op: BinOp, lhs: v::Expr, rhs: v::Expr) -> (Facts, Facts) {
        if op == BinOp::And {
            let (mut t, _) = self.facts(lhs);
            t.extend(self.facts(rhs).0);
            (t, Vec::new())
        } else {
            let (_, mut f) = self.facts(lhs);
            f.extend(self.facts(rhs).1);
            (Vec::new(), f)
        }
    }

    pub(crate) fn logic_pending(&self, e: v::Expr) -> bool {
        crate::constructs::macros::check::logic_of(e, &self.typed.res.expansions).is_some()
    }

    /// For `x is None` where `x` is a path (a local, or stored fields from
    /// one) of type `T | None` here: `(x, T)`.
    ///
    /// A right side of unknown type (`x is Noen`) counts as `None`, so the
    /// mistake doesn't also cost the narrowing.
    pub(crate) fn none_test(&self, lhs: v::Expr, rhs: v::Expr) -> Option<(Path, Type)> {
        if !self.is_none_literal(rhs) {
            return None;
        }
        let lhs = strip_parens(lhs);
        let path = self.path_of(lhs)?;
        match self.typed.expr_types.get(&lhs.span())? {
            Type::Optional(t) => Some((path, (**t).clone())),
            _ => None,
        }
    }

    /// The narrowed type of the path `e` reads, recording the unwrap.
    pub(crate) fn narrowed(&mut self, e: v::Expr) -> Option<Type> {
        let path = self.path_of(e)?;
        let t = self
            .narrow
            .iter()
            .rev()
            .find(|(p, _)| *p == path)
            .map(|(_, t)| t.clone())?;
        self.typed.unwraps.insert(e.span());
        Some(t)
    }

    /// The result of the unary operator `known` on `t`, if `t` defines it.
    fn unary_contract(&mut self, known: Known, op_span: Span, t: &Type) -> Option<Type> {
        let (c, args) = self.known_impl(known, t)?;
        self.insert_operator(
            op_span,
            OperatorCall {
                contract: c,
                args: args.clone(),
                hook: known.hook(),
            },
            t,
        );
        Some(args.into_iter().next().unwrap_or(Type::Error))
    }

    pub(crate) fn unary(&mut self, op: UnaryOp, op_span: Span, operand: v::Expr) -> Type {
        let t = self.synth(operand);
        let known = match op {
            UnaryOp::Neg => Some(Known::Neg),
            UnaryOp::Invert => Some(Known::Invert),
            UnaryOp::Not => None,
        };
        if !t.is_error() && !t.is_optional() {
            if let Some(r) = known.and_then(|k| self.unary_contract(k, op_span, &t)) {
                return r;
            }
        }
        match (op, &t) {
            (_, Type::Error) => Type::Error,
            (UnaryOp::Not, b) if self.typed.is_bool(b) => t,
            (UnaryOp::Neg, Type::Optional(_)) => {
                self.might_be_none(operand, &t);
                Type::Error
            }
            (UnaryOp::Invert, _) => {
                self.err(
                    Diagnostic::error(op_span, format!("`~` doesn't work on {}", article(&t)))
                        .with_note(NO_BITWISE),
                );
                Type::Error
            }
            (UnaryOp::Neg, _) => {
                self.err(
                    Diagnostic::error(op_span, format!("can't negate {}", article(&t)))
                        .with_label(operand.span(), format!("this is `{t}`")),
                );
                Type::Error
            }
            (UnaryOp::Not, _) => {
                self.err(
                    Diagnostic::error(operand.span(), format!("`not` needs a `bool`, found `{t}`"))
                        .with_note(NO_TRUTHINESS),
                );
                self.typed.bool()
            }
        }
    }

    pub(crate) fn binary(&mut self, op: BinOp, op_span: Span, lhs: v::Expr, rhs: v::Expr) -> Type {
        match op {
            BinOp::And | BinOp::Or => {
                self.bool_operand(op, lhs);
                let (t, f) = self.facts(lhs);
                let mark = self.narrow.len();
                // `x is not None and x > 3`: the right side sees the left's facts.
                self.narrow.extend(if op == BinOp::And { t } else { f });
                self.bool_operand(op, rhs);
                self.narrow.truncate(mark);
                self.typed.bool()
            }
            BinOp::Is | BinOp::IsNot => {
                let lt = self.synth(lhs);
                let rt = self.synth(rhs);
                if !self.is_none_literal(rhs) {
                    self.err(
                        Diagnostic::error(
                            op_span,
                            format!("`{}` can only test for `None`", op.as_str()),
                        )
                        .with_note(format!(
                            "write `{} None`, or compare values with `{}`",
                            op.as_str(),
                            if op == BinOp::Is { "==" } else { "!=" }
                        )),
                    );
                    return self.typed.bool();
                }
                if !lt.is_error() && !rt.is_error() && !lt.is_optional() {
                    let what = self.describe(lhs);
                    let msg = if lt == Type::None {
                        format!("{what} is always `None`")
                    } else {
                        format!("{what} is `{lt}`, so it can never be None")
                    };
                    let mut d = Diagnostic::error(lhs.span(), msg);
                    let narrowed = self.typed.unwraps.contains(&strip_parens(lhs).span());
                    if narrowed {
                        d = d.with_note(format!(
                            "{what} is declared as `{}`, but an earlier check means it can't be `None` here",
                            optional(lt.clone())
                        ));
                    } else {
                        d = d.with_note("only a value of type `T | None` can be `None`");
                    }
                    self.err(d);
                }
                self.typed.bool()
            }
            BinOp::In | BinOp::NotIn => {
                let lt = self.synth(lhs);
                let rt = self.synth(rhs);
                if !rt.is_error() && !rt.is_optional() {
                    if let Some(args) = self.record_operator(Known::Contains, op_span, &rt) {
                        if let Type::Dict(k, _) = &rt {
                            self.require_key(rhs.span(), k);
                        }
                        if self.contains_bounds_hold(op, op_span, &rt) {
                            self.contained(op, op_span, (lhs, &lt), (rhs, &rt), args.first());
                        }
                        return self.typed.bool();
                    }
                }
                match &rt {
                    Type::Error => {}
                    Type::Optional(inner) if matches!(**inner, Type::List(_) | Type::Dict(..)) => {
                        self.might_be_none(rhs, &rt);
                    }
                    _ => self.err(
                        Diagnostic::error(
                            rhs.span(),
                            format!(
                                "`{}` needs a list or a dict on the right, found `{rt}`",
                                op.as_str()
                            ),
                        )
                        .with_primary_label(format!("this is `{rt}`")),
                    ),
                }
                self.typed.bool()
            }
            BinOp::Eq | BinOp::NotEq => {
                let (lt, rt) = match self.operator_operands(op, op_span, lhs, rhs) {
                    Operands::Defined(t) => return t,
                    Operands::Builtin(lt, rt) => (lt, rt),
                };
                for (call, other) in [(lhs, rhs), (rhs, lhs)] {
                    let minus_one = matches!(
                        strip_parens(other),
                        v::Expr::Unary(u) if unary_op(u) == UnaryOp::Neg
                            && matches!(strip_parens(u.operand()), v::Expr::Int(i) if int_value(i) == 1)
                    );
                    if minus_one && self.is_find(call) {
                        self.err(
                            Diagnostic::error(other.span(), "`find` never returns -1")
                                .with_note("`find` returns `None` when the text is absent; check it with `is None` or `is not None`"),
                        );
                        return self.typed.bool();
                    }
                }
                let Some(j) = join(&lt, &rt) else {
                    self.err(
                        Diagnostic::error(
                            op_span,
                            format!("can't compare `{lt}` with `{rt}` using `{}`", op.as_str()),
                        )
                        .with_label(lhs.span(), format!("this is `{lt}`"))
                        .with_label(rhs.span(), format!("this is `{rt}`")),
                    );
                    return self.typed.bool();
                };
                if self.typed.is_float(j.without_none()) {
                    self.err(
                        Diagnostic::error(op_span, format!("`{}` doesn't work on `float`", op.as_str()))
                            .with_note("`float` values can't be compared for equality, because `nan == nan` is false")
                            .with_note("compare with `<` or `>`, or check that the difference is within a tolerance, as in `a - b < 0.001 and b - a < 0.001`"),
                    );
                    return self.typed.bool();
                }
                if !self.typed.is_eq(&j) {
                    let mut d = Diagnostic::error(
                        op_span,
                        format!("`{}` doesn't work on `{j}`", op.as_str()),
                    );
                    if self.contains_float(&j) {
                        d = d.with_note("`float` values can't be compared for equality, because `nan == nan` is false, so lists and tuples holding them can't be either");
                    } else if contains_fn(&j) {
                        d = d.with_note(FN_EQ_NOTE);
                    } else if matches!(j.without_none(), Type::Named(id, ..) if self.typed.contract(*id).is_some())
                    {
                        d = d.with_note(
                            "contract values are never `Eq`; compare their `id`s instead",
                        );
                    } else if j.has_params() {
                        d = d.with_note("a generic type can only be compared when it is declared `Eq`; write the bound on the parameter, as in `def f[T: Eq](...)`");
                    } else if let Type::Named(id, name, ..) = j.without_none() {
                        if self.declared_eq(*id) {
                            d = d.with_note(format!(
                                "`{name}` is `Eq` only when its type arguments are, and one of the arguments of `{j}` isn't"
                            ));
                        } else if self.typed.record(*id).is_some() {
                            d = d.with_note(format!(
                                "`{name}` doesn't implement `Eq`; declare it as `record {name} implements Eq:` to compare its values field by field"
                            ));
                        } else if self.typed.enum_info(*id).is_some() {
                            d = d.with_note(format!(
                                "`{name}` doesn't implement `Eq`; declare it as `enum {name} implements Eq:` to compare its values, or use `match` to inspect one"
                            ));
                        }
                    }
                    self.err(d);
                    return self.typed.bool();
                }
                for (side, t) in [(lhs, &lt), (rhs, &rt)] {
                    if *t != j && !j.is_error() {
                        self.typed.coercions.insert(side.span(), j.clone());
                    }
                }
                self.typed.bool()
            }
            BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq => {
                let (lt, rt) = match self.operator_operands(op, op_span, lhs, rhs) {
                    Operands::Defined(t) => return t,
                    Operands::Builtin(lt, rt) => (lt, rt),
                };
                // A record wrapping an unknown type is unknown too.
                if self.typed.erase(&lt).is_error() || self.typed.erase(&rt).is_error() {
                    return self.typed.bool();
                }
                for (side, t) in [(lhs, &lt), (rhs, &rt)] {
                    if t.is_optional() {
                        self.might_be_none(side, t);
                        return self.typed.bool();
                    }
                }
                match (&lt, &rt) {
                    _ if lt == rt && self.typed.is_ord(&lt) => {}
                    _ if self.conversion(&lt, &rt).is_some() => {
                        self.mixed(op, lhs, &lt, rhs);
                    }
                    _ if lt == rt => self.err(Diagnostic::error(
                        op_span,
                        format!("`{}` doesn't work on `{lt}`", op.as_str()),
                    )),
                    _ => self.err(
                        Diagnostic::error(
                            op_span,
                            format!("can't compare `{lt}` with `{rt}` using `{}`", op.as_str()),
                        )
                        .with_label(lhs.span(), format!("this is `{lt}`"))
                        .with_label(rhs.span(), format!("this is `{rt}`")),
                    ),
                }
                self.typed.bool()
            }
            BinOp::BitAnd | BinOp::BitOr => match self.operator_operands(op, op_span, lhs, rhs) {
                Operands::Defined(t) => {
                    if let Type::Dict(k, _) = &t {
                        self.require_key(op_span, k);
                    }
                    t
                }
                Operands::Builtin(lt, rt) => {
                    if !lt.is_error() && !rt.is_error() {
                        self.err(
                            Diagnostic::error(
                                op_span,
                                format!("`{}` doesn't work on {}", op.as_str(), article(&lt)),
                            )
                            .with_note(NO_BITWISE),
                        );
                    }
                    Type::Error
                }
            },
            _ => self.arith(op, op_span, lhs, rhs),
        }
    }

    /// Whether the implementation of `Contains` that `rt` gets has its
    /// bounds met; an element that isn't `Eq` says why.
    fn contains_bounds_hold(&mut self, op: BinOp, op_span: Span, rt: &Type) -> bool {
        let Some(c) = self.typed.res.known(Known::Contains) else {
            return true;
        };
        let Some(m) = self.typed.ext_matches(rt, c).into_iter().next() else {
            return true;
        };
        match self.ext_bounds(&m) {
            Ok(()) => true,
            Err(failed) if failed.2 == crate::constructs::contracts::Bound::Eq => {
                self.eq_element_error(op, op_span, rt, &failed.0);
                false
            }
            Err(_) => {
                self.report_ext_bounds(&m, op_span, rt);
                false
            }
        }
    }

    /// `in` on a container whose element type `elem` isn't `Eq`.
    fn eq_element_error(&mut self, op: BinOp, op_span: Span, rt: &Type, elem: &Type) {
        let float = self.typed.is_float(elem.without_none());
        let mut d = Diagnostic::error(
            op_span,
            format!(
                "`{}` needs an `Eq` element type, but `{rt}` isn't `Eq`",
                op.as_str()
            ),
        );
        if float {
            d = d.with_note(
                "`float` values can't be compared for equality, because `nan == nan` is false",
            );
        } else if self.contains_float(elem) {
            d = d.with_note("`float` values can't be compared for equality, because `nan == nan` is false, so lists and tuples holding them can't be either");
        } else if contains_fn(elem) {
            d = d.with_note(FN_EQ_NOTE);
        } else if matches!(elem.without_none(), Type::Named(id, ..) if self.typed.contract(*id).is_some())
        {
            d = d.with_note("contract values are never `Eq`; compare their `id`s instead");
        } else if elem.has_params() {
            d = d.with_note("a generic type can only be compared when it is declared `Eq`; write the bound on the parameter, as in `def f[T: Eq](...)`");
        } else if let Type::Named(id, name, ..) = elem.without_none() {
            if self.typed.record(*id).is_some() {
                d = d.with_note(format!(
                    "`{name}` doesn't implement `Eq`; declare it as `record {name} implements Eq:` to compare its values field by field"
                ));
            } else if self.typed.enum_info(*id).is_some() {
                d = d.with_note(format!(
                    "`{name}` doesn't implement `Eq`; declare it as `enum {name} implements Eq:` to compare its values, or use `match` to inspect one"
                ));
            }
        }
        self.err(d);
    }

    /// `x in c` where `c`'s type implements `Contains[I]`: `x` must fit `I`.
    fn contained(
        &mut self,
        op: BinOp,
        op_span: Span,
        (lhs, lt): (v::Expr, &Type),
        (rhs, rt): (v::Expr, &Type),
        operand: Option<&Type>,
    ) {
        let Some(operand) = operand.filter(|o| !o.is_error() && !lt.is_error()) else {
            return;
        };
        if !is_subtype(lt, operand) {
            self.err(
                Diagnostic::error(
                    op_span,
                    format!("can't test `{lt}` against `{rt}` using `{}`", op.as_str()),
                )
                .with_label(lhs.span(), format!("this is `{lt}`"))
                .with_label(rhs.span(), format!("this is `{rt}`"))
                .with_note(format!("`{rt}` contains `{operand}` values")),
            );
        } else if lt != operand {
            self.typed.coercions.insert(lhs.span(), operand.clone());
        }
    }

    /// Both operands of a comparison or `&`/`|`: their types when `lhs`'s
    /// type doesn't define the operator (the built-in rules apply), or the
    /// result type of the contract's hook.
    fn operator_operands(
        &mut self,
        op: BinOp,
        op_span: Span,
        lhs: v::Expr,
        rhs: v::Expr,
    ) -> Operands {
        let known = operator_contract(op).expect("an operator with a contract");
        let hook = known.hook();
        if is_empty_list(lhs) {
            let (lt, rt) = self.synth_pair(lhs, rhs);
            return Operands::Builtin(lt, rt);
        }
        let lt = self.synth(lhs);
        let Some((c, args)) = self.known_impl(known, &lt) else {
            let rt = if matches!(op, BinOp::Eq | BinOp::NotEq) {
                self.synth_hinted(rhs, &lt)
            } else {
                self.synth(rhs)
            };
            return Operands::Builtin(lt, rt);
        };
        if let Some(m) = self.typed.ext_matches(&lt, c).into_iter().next() {
            self.report_ext_bounds(&m, op_span, &lt);
        }
        let [operand, result] = &args[..] else {
            self.synth(rhs);
            return Operands::Defined(Type::Error);
        };
        let rt = self.synth_hinted(rhs, operand);
        if !rt.is_error() && !operand.is_error() {
            if is_subtype(&rt, operand) {
                if rt != *operand {
                    self.typed.coercions.insert(rhs.span(), operand.clone());
                }
            } else {
                self.err(
                    Diagnostic::error(
                        op_span,
                        format!("can't use `{}` on `{lt}` and `{rt}`", op.as_str()),
                    )
                    .with_label(lhs.span(), format!("this is `{lt}`"))
                    .with_label(rhs.span(), format!("this is `{rt}`"))
                    .with_note(format!(
                        "`{}` on `{lt}` takes `{operand}` on the right",
                        op.as_str()
                    )),
                );
            }
        }
        self.insert_operator(
            op_span,
            OperatorCall {
                contract: c,
                args: args.clone(),
                hook,
            },
            &lt,
        );
        Operands::Defined(result.clone())
    }

    /// `None`, or an expression of unknown type (already reported) standing
    /// where `None` probably was. Call after `rhs` has been synthesized.
    pub(crate) fn is_none_literal(&self, rhs: v::Expr) -> bool {
        let r = strip_parens(rhs);
        matches!(r, v::Expr::NoneLit(_))
            || self
                .typed
                .expr_types
                .get(&rhs.span())
                .is_some_and(Type::is_error)
    }

    pub(crate) fn bool_operand(&mut self, op: BinOp, e: v::Expr) {
        let t = self.synth(e);
        if !t.is_error() && !self.typed.is_bool(&t) {
            self.err(
                Diagnostic::error(
                    e.span(),
                    format!("`{}` needs `bool` operands, found `{t}`", op.as_str()),
                )
                .with_note(NO_TRUTHINESS),
            );
        }
    }

    /// "can't mix `int` and `float`", pointing at the `int` side.
    pub(crate) fn mixed(&mut self, op: BinOp, lhs: v::Expr, lt: &Type, rhs: v::Expr) {
        let (int_side, float_side) = if self.typed.is_int(lt) {
            (lhs, rhs)
        } else {
            (rhs, lhs)
        };
        let i = self.short(int_side, "...");
        let f = self.short(float_side, "...");
        self.err(
            Diagnostic::error(int_side.span(), format!("can't mix `int` and `float` in `{}`", op.as_str()))
                .with_primary_label("this is `int`")
                .with_label(float_side.span(), "this is `float`")
                .with_note(format!(
                    "Ouro doesn't convert between them automatically; write `float({i})`, or `int({f})` to truncate"
                )),
        );
    }

    pub(crate) fn arith(&mut self, op: BinOp, op_span: Span, lhs: v::Expr, rhs: v::Expr) -> Type {
        let (lt, rt) = if op == BinOp::Add {
            self.synth_pair(lhs, rhs)
        } else {
            (self.synth(lhs), self.synth(rhs))
        };
        if lt.is_error() || rt.is_error() {
            return Type::Error;
        }
        for (side, t) in [(lhs, &lt), (rhs, &rt)] {
            if t.is_optional() {
                self.might_be_none(side, t);
                return Type::Error;
            }
        }
        let known = operator_contract(op).expect("an arithmetic operator has a contract");
        let Some((c, args)) = self.known_impl(known, &lt) else {
            self.arith_error(op, op_span, (lhs, &lt), (rhs, &rt), None);
            return Type::Error;
        };
        let [operand, _] = &args[..] else {
            return Type::Error;
        };
        if operand.is_error() {
            return Type::Error;
        }
        let (c, args) = if is_subtype(&rt, operand) {
            (c, args)
        } else if let Some((wide, c, args)) = self.widened_left(known, &lt, &rt) {
            self.typed.coercions.insert(lhs.span(), wide);
            (c, args)
        } else {
            let operand = operand.clone();
            self.arith_error(op, op_span, (lhs, &lt), (rhs, &rt), Some(&operand));
            return Type::Error;
        };
        if rt != args[0] {
            self.typed.coercions.insert(rhs.span(), args[0].clone());
        }
        let result = args[1].clone();
        self.insert_operator(
            op_span,
            OperatorCall {
                contract: c,
                args,
                hook: known.hook(),
            },
            &lt,
        );
        result
    }

    /// The left operand widened to the join of both types, when that type
    /// defines the operator for the right one: `xs + ys` with `list[int]`
    /// and `list[int | None]`.
    fn widened_left(&self, known: Known, lt: &Type, rt: &Type) -> Option<(Type, DefId, Vec<Type>)> {
        let wide = join(lt, rt).filter(|j| j != lt)?;
        let (c, args) = self.known_impl(known, &wide)?;
        is_subtype(rt, args.first()?).then_some((wide, c, args))
    }

    /// Why `op` doesn't work on `lt` and `rt`: `operand` is what `lt`
    /// takes on the right, when it defines `op` at all.
    fn arith_error(
        &mut self,
        op: BinOp,
        op_span: Span,
        (lhs, lt): (v::Expr, &Type),
        (rhs, rt): (v::Expr, &Type),
        operand: Option<&Type>,
    ) {
        let sym = op.as_str();
        let (int, float) = (self.typed.is_int(lt), self.typed.is_float(lt));
        if lt == rt && int && op == BinOp::Div {
            self.err(
                Diagnostic::error(op_span, "`/` is float division and doesn't work on `int`")
                    .with_note("use `//` for integer (floor) division, or convert both sides with `float(...)` first"),
            );
            return;
        }
        if lt == rt && float && op == BinOp::FloorDiv {
            self.err(
                Diagnostic::error(
                    op_span,
                    "`//` is integer division and doesn't work on `float`",
                )
                .with_note("use `/` for float division"),
            );
            return;
        }
        if lt == rt && float && op == BinOp::Mod {
            self.err(Diagnostic::error(
                op_span,
                "`%` works only on `int`, not `float`",
            ));
            return;
        }
        if self.conversion(lt, rt).is_some() {
            self.mixed(op, lhs, lt, rhs);
            return;
        }
        let printable = |t: &Type| !self.typed.is_str(t) && self.typed.is_printable(t);
        if op == BinOp::Add
            && (self.typed.is_str(lt) && printable(rt) || self.typed.is_str(rt) && printable(lt))
        {
            let other = if self.typed.is_str(lt) { rhs } else { lhs };
            let o = self.short(other, "...");
            self.err(
                Diagnostic::error(op_span, format!("can't use `+` on `{lt}` and `{rt}`"))
                    .with_label(lhs.span(), format!("this is `{lt}`"))
                    .with_label(rhs.span(), format!("this is `{rt}`"))
                    .with_note(format!("convert with `str({o})`, or use an f-string")),
            );
            return;
        }
        if lt == rt && operand.is_none() && !(op == BinOp::Mul && self.typed.is_str(lt)) {
            self.err(Diagnostic::error(
                op_span,
                format!("`{sym}` doesn't work on `{lt}`"),
            ));
            return;
        }
        let mut d = Diagnostic::error(op_span, format!("can't use `{sym}` on `{lt}` and `{rt}`"))
            .with_label(lhs.span(), format!("this is `{lt}`"))
            .with_label(rhs.span(), format!("this is `{rt}`"));
        if let Some(o) = operand {
            d = d.with_note(format!("`{sym}` on `{lt}` takes `{o}` on the right"));
        }
        if op == BinOp::Add && matches!((lt, rt), (Type::List(_), Type::List(_))) {
            d = d.with_note("`+` joins two lists whose elements have the same type");
        }
        let str_or_float = |t: &Type| self.typed.is_str(t) || self.typed.is_float(t);
        if op == BinOp::Mul
            && (self.typed.is_str(lt) || self.typed.is_str(rt))
            && str_or_float(lt)
            && str_or_float(rt)
        {
            d = d.with_note(REPEAT_NOTE);
        }
        if op == BinOp::Mul && self.typed.is_int(lt) && self.typed.is_str(rt) {
            let (s, n) = (self.short(rhs, "s"), self.short(lhs, "n"));
            d = d.with_note(format!(
                "to repeat a string, write the string first: `{s} * {n}`"
            ));
        }
        self.err(d);
    }
}
