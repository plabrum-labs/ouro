use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::typed::OperatorCall;
use crate::pipeline::sema::types::*;

const NO_BITWISE: &str = "Ouro has no bitwise operators: `&`, `|` and `~` are for types that define them with the contracts `BitAnd`, `BitOr` and `Invert`; for `bool`, write `and`, `or` and `not`";

/// What checking the operands of an operator found.
enum Operands {
    Defined(Type),
    Builtin(Type, Type),
}

/// The prelude contract and hook through which a type defines `op`.
pub(crate) fn operator_names(op: BinOp) -> Option<(&'static str, &'static str)> {
    Some(match op {
        BinOp::Eq => ("Equals", "equals"),
        BinOp::NotEq => ("NotEquals", "not_equals"),
        BinOp::Lt => ("Lt", "lt"),
        BinOp::LtEq => ("Le", "le"),
        BinOp::Gt => ("Gt", "gt"),
        BinOp::GtEq => ("Ge", "ge"),
        BinOp::BitAnd => ("BitAnd", "bit_and"),
        BinOp::BitOr => ("BitOr", "bit_or"),
        _ => return None,
    })
}

impl Checker<'_> {
    /// The facts that hold when `cond` is true, and when it is false.
    pub(crate) fn facts(&self, cond: &Expr) -> (Facts, Facts) {
        if let Some((op, _, lhs, rhs)) =
            crate::constructs::macros::check::logic_of(cond, &self.typed.res.expansions)
        {
            return self.logic_facts(op, lhs, rhs);
        }
        match &cond.kind {
            ExprKind::Paren(inner) => self.facts(inner),
            ExprKind::Unary {
                op: UnaryOp::Not,
                operand,
                ..
            } => {
                let (t, f) = self.facts(operand);
                (f, t)
            }
            ExprKind::Binary { op, lhs, rhs, .. } => match op {
                BinOp::And | BinOp::Or => self.logic_facts(*op, lhs, rhs),
                BinOp::Is | BinOp::IsNot => {
                    let Some(fact) = self.none_test(lhs, rhs) else {
                        return (Vec::new(), Vec::new());
                    };
                    if *op == BinOp::IsNot {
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

    fn logic_facts(&self, op: BinOp, lhs: &Expr, rhs: &Expr) -> (Facts, Facts) {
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

    pub(crate) fn logic_pending(&self, e: &Expr) -> bool {
        crate::constructs::macros::check::logic_of(e, &self.typed.res.expansions).is_some()
    }

    /// For `x is None` where `x` is a path (a local, or stored fields from
    /// one) of type `T | None` here: `(x, T)`.
    ///
    /// A right side of unknown type (`x is Noen`) counts as `None`, so the
    /// mistake doesn't also cost the narrowing.
    pub(crate) fn none_test(&self, lhs: &Expr, rhs: &Expr) -> Option<(Path, Type)> {
        if !self.is_none_literal(rhs) {
            return None;
        }
        let lhs = strip_parens(lhs);
        let path = self.path_of(lhs)?;
        match self.typed.expr_types.get(&lhs.span)? {
            Type::Optional(t) => Some((path, (**t).clone())),
            _ => None,
        }
    }

    /// The narrowed type of the path `e` reads, recording the unwrap.
    pub(crate) fn narrowed(&mut self, e: &Expr) -> Option<Type> {
        let path = self.path_of(e)?;
        let t = self
            .narrow
            .iter()
            .rev()
            .find(|(p, _)| *p == path)
            .map(|(_, t)| t.clone())?;
        self.typed.unwraps.insert(e.span);
        Some(t)
    }

    pub(crate) fn unary(&mut self, op: UnaryOp, op_span: Span, operand: &Expr) -> Type {
        let t = self.synth(operand);
        match (op, &t) {
            (_, Type::Error) => Type::Error,
            (UnaryOp::Neg, Type::Int | Type::Float) => t,
            (UnaryOp::Not, Type::Bool) => Type::Bool,
            (UnaryOp::Invert, _) => {
                if let Some((c, args)) = self.operator_impl(("Invert", "invert"), &t) {
                    self.typed.operators.insert(
                        op_span,
                        OperatorCall {
                            contract: c,
                            args: args.clone(),
                            hook: "invert",
                        },
                    );
                    return args.into_iter().next().unwrap_or(Type::Error);
                }
                self.err(
                    Diagnostic::error(op_span, format!("`~` doesn't work on {}", article(&t)))
                        .with_note(NO_BITWISE),
                );
                Type::Error
            }
            (UnaryOp::Neg, Type::Optional(_)) => {
                self.might_be_none(operand, &t);
                Type::Error
            }
            (UnaryOp::Neg, _) => {
                self.err(
                    Diagnostic::error(op_span, format!("can't negate {}", article(&t)))
                        .with_label(operand.span, format!("this is `{t}`")),
                );
                Type::Error
            }
            (UnaryOp::Not, _) => {
                self.err(
                    Diagnostic::error(operand.span, format!("`not` needs a `bool`, found `{t}`"))
                        .with_note(NO_TRUTHINESS),
                );
                Type::Bool
            }
        }
    }

    pub(crate) fn binary(&mut self, op: BinOp, op_span: Span, lhs: &Expr, rhs: &Expr) -> Type {
        match op {
            BinOp::And | BinOp::Or => {
                self.bool_operand(op, lhs);
                let (t, f) = self.facts(lhs);
                let mark = self.narrow.len();
                // `x is not None and x > 3`: the right side sees the left's facts.
                self.narrow.extend(if op == BinOp::And { t } else { f });
                self.bool_operand(op, rhs);
                self.narrow.truncate(mark);
                Type::Bool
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
                    return Type::Bool;
                }
                if !lt.is_error() && !rt.is_error() && !lt.is_optional() {
                    let what = self.describe(lhs);
                    let msg = if lt == Type::None {
                        format!("{what} is always `None`")
                    } else {
                        format!("{what} is `{lt}`, so it can never be None")
                    };
                    let mut d = Diagnostic::error(lhs.span, msg);
                    let narrowed = self.typed.unwraps.contains(&strip_parens(lhs).span);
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
                Type::Bool
            }
            BinOp::In | BinOp::NotIn => {
                let lt = self.synth(lhs);
                let rt = self.synth(rhs);
                let elem = match &rt {
                    Type::Error => return Type::Bool,
                    Type::List(elem) => (**elem).clone(),
                    Type::Dict(k, _) => (**k).clone(),
                    Type::Named(id, _, targs) if self.is_orm_type(*id, "Query") => {
                        if self.in_query == 0 {
                            self.err(Diagnostic::error(
                                rhs.span,
                                "a query can only follow `in` inside a query method",
                            ));
                            return Type::Bool;
                        }
                        match &targs[0] {
                            Type::Named(m, ..) if self.is_model_type(*m) => {
                                self.err(
                                    Diagnostic::error(
                                        rhs.span,
                                        "`in` needs a query that selects one column",
                                    )
                                    .with_note("end it with `.select(Model.column)`"),
                                );
                                return Type::Bool;
                            }
                            t => t.clone(),
                        }
                    }
                    Type::Optional(inner) if matches!(**inner, Type::List(_) | Type::Dict(..)) => {
                        self.might_be_none(rhs, &rt);
                        return Type::Bool;
                    }
                    _ => {
                        let mut d = Diagnostic::error(
                            rhs.span,
                            format!(
                                "`{}` needs a list or a dict on the right, found `{rt}`",
                                op.as_str()
                            ),
                        )
                        .with_primary_label(format!("this is `{rt}`"));
                        if rt == Type::Str {
                            d = d.with_note("for a substring test, use `s.contains(x)`");
                        }
                        self.err(d);
                        return Type::Bool;
                    }
                };
                if lt.is_error() || elem.is_error() {
                    return Type::Bool;
                }
                if join(&lt, &elem).as_ref() != Some(&elem) {
                    self.err(
                        Diagnostic::error(
                            op_span,
                            format!("can't test `{lt}` against `{rt}` using `{}`", op.as_str()),
                        )
                        .with_label(lhs.span, format!("this is `{lt}`"))
                        .with_label(rhs.span, format!("this is `{rt}`"))
                        .with_note(format!("the list holds `{elem}` values")),
                    );
                    return Type::Bool;
                }
                if elem.without_none() == &Type::Float || !self.typed.is_eq(&elem) {
                    let mut d = Diagnostic::error(
                        op_span,
                        format!(
                            "`{}` needs an `Eq` element type, but `{rt}` isn't `Eq`",
                            op.as_str()
                        ),
                    );
                    if elem.without_none() == &Type::Float {
                        d = d.with_note("`float` values can't be compared for equality, because `nan == nan` is false");
                    } else if contains_float(&elem) {
                        d = d.with_note("`float` values can't be compared for equality, because `nan == nan` is false, so lists and tuples holding them can't be either");
                    } else if contains_fn(&elem) {
                        d = d.with_note(FN_EQ_NOTE);
                    } else if matches!(elem.without_none(), Type::Named(id, ..) if self.typed.contract(*id).is_some())
                    {
                        d = d.with_note(
                            "contract values are never `Eq`; compare their `id`s instead",
                        );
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
                    return Type::Bool;
                }
                if lt != elem {
                    self.typed.coercions.insert(lhs.span, elem);
                }
                Type::Bool
            }
            BinOp::Eq | BinOp::NotEq => {
                let (lt, rt) = match self.operator_operands(op, op_span, lhs, rhs) {
                    Operands::Defined(t) => return t,
                    Operands::Builtin(lt, rt) => (lt, rt),
                };
                for (call, other) in [(lhs, rhs), (rhs, lhs)] {
                    let minus_one = matches!(
                        &strip_parens(other).kind,
                        ExprKind::Unary { op: UnaryOp::Neg, operand, .. }
                            if matches!(strip_parens(operand).kind, ExprKind::Int(1))
                    );
                    if minus_one && self.is_find(call) {
                        self.err(
                            Diagnostic::error(other.span, "`find` never returns -1")
                                .with_note("`find` returns `None` when the text is absent; check it with `is None` or `is not None`"),
                        );
                        return Type::Bool;
                    }
                }
                let Some(j) = join(&lt, &rt) else {
                    self.err(
                        Diagnostic::error(
                            op_span,
                            format!("can't compare `{lt}` with `{rt}` using `{}`", op.as_str()),
                        )
                        .with_label(lhs.span, format!("this is `{lt}`"))
                        .with_label(rhs.span, format!("this is `{rt}`")),
                    );
                    return Type::Bool;
                };
                if j.without_none() == &Type::Float {
                    self.err(
                        Diagnostic::error(op_span, format!("`{}` doesn't work on `float`", op.as_str()))
                            .with_note("`float` values can't be compared for equality, because `nan == nan` is false")
                            .with_note("compare with `<` or `>`, or check that the difference is within a tolerance, as in `a - b < 0.001 and b - a < 0.001`"),
                    );
                    return Type::Bool;
                }
                if !self.typed.is_eq(&j) {
                    let mut d = Diagnostic::error(
                        op_span,
                        format!("`{}` doesn't work on `{j}`", op.as_str()),
                    );
                    if contains_float(&j) {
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
                    return Type::Bool;
                }
                for (side, t) in [(lhs, &lt), (rhs, &rt)] {
                    if *t != j && !j.is_error() {
                        self.typed.coercions.insert(side.span, j.clone());
                    }
                }
                Type::Bool
            }
            BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq => {
                let (lt, rt) = match self.operator_operands(op, op_span, lhs, rhs) {
                    Operands::Defined(t) => return t,
                    Operands::Builtin(lt, rt) => (lt, rt),
                };
                // A record wrapping an unknown type is unknown too.
                if self.typed.erase(&lt).is_error() || self.typed.erase(&rt).is_error() {
                    return Type::Bool;
                }
                for (side, t) in [(lhs, &lt), (rhs, &rt)] {
                    if t.is_optional() {
                        self.might_be_none(side, t);
                        return Type::Bool;
                    }
                }
                match (&lt, &rt) {
                    (Type::Int, Type::Int)
                    | (Type::Float, Type::Float)
                    | (Type::Str, Type::Str)
                    | (Type::Date, Type::Date)
                    | (Type::DateTime, Type::DateTime) => {}
                    // A record that wraps a value orders like the value.
                    (Type::Named(a, ..), Type::Named(b, ..))
                        if a == b
                            && matches!(
                                self.typed.erase(&lt),
                                Type::Int | Type::Float | Type::Str
                            ) => {}
                    // Two values of the same `T: Ord` parameter.
                    (Type::Param(a, _), Type::Param(b, _))
                        if a == b && self.typed.param_ord.contains(a) => {}
                    (Type::Int, Type::Float) | (Type::Float, Type::Int) => {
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
                        .with_label(lhs.span, format!("this is `{lt}`"))
                        .with_label(rhs.span, format!("this is `{rt}`")),
                    ),
                }
                Type::Bool
            }
            BinOp::BitAnd | BinOp::BitOr => match self.operator_operands(op, op_span, lhs, rhs) {
                Operands::Defined(t) => t,
                Operands::Builtin(lt @ Type::Dict(..), rt) if op == BinOp::BitOr && lt == rt => lt,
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

    /// The contract and its type arguments through which `t` defines an
    /// operator, given the contract's and hook's names.
    fn operator_impl(&self, (contract, _): (&str, &str), t: &Type) -> Option<(DefId, Vec<Type>)> {
        let c = self.typed.res.prelude_item(contract)?;
        Some((c, self.impl_args(t, c)?))
    }

    /// Both operands of a comparison or `&`/`|`: their types when `lhs`'s
    /// type doesn't define the operator (the built-in rules apply), or the
    /// result type of the contract's hook.
    fn operator_operands(&mut self, op: BinOp, op_span: Span, lhs: &Expr, rhs: &Expr) -> Operands {
        let (contract, hook) = operator_names(op).expect("an operator with a contract");
        if is_empty_list(lhs) {
            let (lt, rt) = self.synth_pair(lhs, rhs);
            return Operands::Builtin(lt, rt);
        }
        let lt = self.synth(lhs);
        let Some((c, args)) = self.operator_impl((contract, hook), &lt) else {
            let rt = if matches!(op, BinOp::Eq | BinOp::NotEq) {
                self.synth_hinted(rhs, &lt)
            } else {
                self.synth(rhs)
            };
            return Operands::Builtin(lt, rt);
        };
        if let Some(m) = self.typed.ext_matches(&lt, c).into_iter().next() {
            if let Err(failed) = self.ext_bounds(&m) {
                let (t, param, bound, want) = *failed;
                self.contract_bound_error(op_span, &t, &param, &lt.to_string(), bound, &want);
            }
        }
        let [operand, result] = &args[..] else {
            self.synth(rhs);
            return Operands::Defined(Type::Error);
        };
        let rt = self.synth_hinted(rhs, operand);
        if !rt.is_error() && !operand.is_error() {
            if is_subtype(&rt, operand) {
                if rt != *operand {
                    self.typed.coercions.insert(rhs.span, operand.clone());
                }
            } else {
                self.err(
                    Diagnostic::error(
                        op_span,
                        format!("can't use `{}` on `{lt}` and `{rt}`", op.as_str()),
                    )
                    .with_label(lhs.span, format!("this is `{lt}`"))
                    .with_label(rhs.span, format!("this is `{rt}`"))
                    .with_note(format!(
                        "`{}` on `{lt}` takes `{operand}` on the right",
                        op.as_str()
                    )),
                );
            }
        }
        self.typed.operators.insert(
            op_span,
            OperatorCall {
                contract: c,
                args: args.clone(),
                hook,
            },
        );
        Operands::Defined(result.clone())
    }

    /// `None`, or an expression of unknown type (already reported) standing
    /// where `None` probably was. Call after `rhs` has been synthesized.
    pub(crate) fn is_none_literal(&self, rhs: &Expr) -> bool {
        let r = strip_parens(rhs);
        matches!(r.kind, ExprKind::None)
            || self
                .typed
                .expr_types
                .get(&rhs.span)
                .is_some_and(Type::is_error)
    }

    pub(crate) fn bool_operand(&mut self, op: BinOp, e: &Expr) {
        let t = self.synth(e);
        if !t.is_error() && t != Type::Bool {
            self.err(
                Diagnostic::error(
                    e.span,
                    format!("`{}` needs `bool` operands, found `{t}`", op.as_str()),
                )
                .with_note(NO_TRUTHINESS),
            );
        }
    }

    /// "can't mix `int` and `float`", pointing at the `int` side.
    pub(crate) fn mixed(&mut self, op: BinOp, lhs: &Expr, lt: &Type, rhs: &Expr) {
        let (int_side, float_side) = if *lt == Type::Int {
            (lhs, rhs)
        } else {
            (rhs, lhs)
        };
        let i = self.short(int_side, "...");
        let f = self.short(float_side, "...");
        self.err(
            Diagnostic::error(int_side.span, format!("can't mix `int` and `float` in `{}`", op.as_str()))
                .with_primary_label("this is `int`")
                .with_label(float_side.span, "this is `float`")
                .with_note(format!(
                    "Ouro doesn't convert between them automatically; write `float({i})`, or `int({f})` to truncate"
                )),
        );
    }

    pub(crate) fn arith(&mut self, op: BinOp, op_span: Span, lhs: &Expr, rhs: &Expr) -> Type {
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
        let sym = op.as_str();
        match (&lt, &rt) {
            (Type::Int, Type::Int) => {
                if op == BinOp::Div {
                    self.err(
                        Diagnostic::error(op_span, "`/` is float division and doesn't work on `int`")
                            .with_note("use `//` for integer (floor) division, or convert both sides with `float(...)` first"),
                    );
                    return Type::Error;
                }
                Type::Int
            }
            (Type::Float, Type::Float) => match op {
                BinOp::FloorDiv => {
                    self.err(
                        Diagnostic::error(
                            op_span,
                            "`//` is integer division and doesn't work on `float`",
                        )
                        .with_note("use `/` for float division"),
                    );
                    Type::Error
                }
                BinOp::Mod => {
                    self.err(Diagnostic::error(
                        op_span,
                        "`%` works only on `int`, not `float`",
                    ));
                    Type::Error
                }
                _ => Type::Float,
            },
            (Type::Str, Type::Str) if op == BinOp::Add => Type::Str,
            // repetition.
            (Type::Str, Type::Int) | (Type::Int, Type::Str) if op == BinOp::Mul => Type::Str,
            (Type::List(_), Type::List(_)) if op == BinOp::Add => match join(&lt, &rt) {
                Some(j) => {
                    for (side, t) in [(lhs, &lt), (rhs, &rt)] {
                        if *t != j {
                            self.typed.coercions.insert(side.span, j.clone());
                        }
                    }
                    j
                }
                None => {
                    self.err(
                        Diagnostic::error(op_span, format!("can't use `+` on `{lt}` and `{rt}`"))
                            .with_label(lhs.span, format!("this is `{lt}`"))
                            .with_label(rhs.span, format!("this is `{rt}`"))
                            .with_note("`+` joins two lists whose elements have the same type"),
                    );
                    Type::Error
                }
            },
            (Type::Int, Type::Float) | (Type::Float, Type::Int) => {
                self.mixed(op, lhs, &lt, rhs);
                Type::Error
            }
            (Type::Str, Type::Int | Type::Float | Type::Bool)
            | (Type::Int | Type::Float | Type::Bool, Type::Str)
                if op == BinOp::Add =>
            {
                let other = if lt == Type::Str { rhs } else { lhs };
                let o = self.short(other, "...");
                self.err(
                    Diagnostic::error(op_span, format!("can't use `+` on `{lt}` and `{rt}`"))
                        .with_label(lhs.span, format!("this is `{lt}`"))
                        .with_label(rhs.span, format!("this is `{rt}`"))
                        .with_note(format!("convert with `str({o})`, or use an f-string")),
                );
                Type::Error
            }
            _ if lt == rt && !(op == BinOp::Mul && lt == Type::Str) => {
                self.err(Diagnostic::error(
                    op_span,
                    format!("`{sym}` doesn't work on `{lt}`"),
                ));
                Type::Error
            }
            _ => {
                let mut d =
                    Diagnostic::error(op_span, format!("can't use `{sym}` on `{lt}` and `{rt}`"))
                        .with_label(lhs.span, format!("this is `{lt}`"))
                        .with_label(rhs.span, format!("this is `{rt}`"));
                if op == BinOp::Mul
                    && matches!(
                        (&lt, &rt),
                        (Type::Str, Type::Float | Type::Str) | (Type::Float, Type::Str)
                    )
                {
                    d = d.with_note(REPEAT_NOTE);
                }
                self.err(d);
                Type::Error
            }
        }
    }
}
