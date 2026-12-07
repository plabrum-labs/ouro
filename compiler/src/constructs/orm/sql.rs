//! The classifying walk over the expressions of a query method's arguments.
//!
//! [`classify`] reads an expression the checker has already typed and sorts
//! every part of it into one of two kinds. A part that uses no column is
//! ordinary Ouro: it is evaluated by the program and sent to SQLite as a
//! placeholder value ([`Sql::Value`]). A part that does use a column must have
//! a SQL form, and becomes the matching [`Sql`] node. Anything else is an
//! error ("can't run `f(...)` in the database"), and so is a column of a model
//! the query can't reach.
//!
//! The checker runs the walk for its errors. Code generation runs the same
//! function again (the walk only reads `Typed`, so it is pure) and turns the
//! tree into SQL text and placeholder values. Nothing is stored.

use crate::constructs::orm::columns::ColumnRef;
use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::resolve::{Builtin, Res};
use crate::pipeline::sema::typed::Typed;
use crate::pipeline::sema::types::{DefId, Type};

/// A string test with a column on the left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextTest {
    Contains,
    StartsWith,
    EndsWith,
}

/// An expression of a query, classified.
#[derive(Debug)]
pub enum Sql<'a> {
    /// Uses no column: evaluated in Ouro, sent as a placeholder value.
    Value(&'a Expr),
    /// A column of the query's model or one reached through relationships.
    Column(ColumnRef),
    Not(Box<Sql<'a>>),
    /// `and` (`and: true`) or `or`.
    Logic {
        and: bool,
        lhs: Box<Sql<'a>>,
        rhs: Box<Sql<'a>>,
    },
    /// `==`, `!=`, `<`, `<=`, `>` or `>=`.
    Cmp {
        op: BinOp,
        lhs: Box<Sql<'a>>,
        rhs: Box<Sql<'a>>,
    },
    /// `x is None` / `x is not None`.
    IsNone {
        operand: Box<Sql<'a>>,
        negated: bool,
    },
    /// `+`, `-` or `*` on numbers.
    Arith {
        op: BinOp,
        lhs: Box<Sql<'a>>,
        rhs: Box<Sql<'a>>,
    },
    /// `+` on strings (`||`).
    Concat(Box<Sql<'a>>, Box<Sql<'a>>),
    Text {
        test: TextTest,
        subject: Box<Sql<'a>>,
        arg: Box<Sql<'a>>,
    },
    Lower(Box<Sql<'a>>),
    Len(Box<Sql<'a>>),
    /// `x in xs` / `x not in xs` where `xs` is an Ouro list (a `Value`).
    InList {
        operand: Box<Sql<'a>>,
        list: &'a Expr,
        negated: bool,
    },
    /// `x in q` / `x not in q` where `q` is a selected query: a subquery.
    InQuery {
        operand: Box<Sql<'a>>,
        query: &'a Expr,
        negated: bool,
    },
}

/// What the walk needs to know.
pub struct SqlCx<'a> {
    pub typed: &'a Typed,
    /// The model of the query whose method this is.
    pub model: DefId,
    /// The models of the queries this one is a subquery of.
    pub enclosing: &'a [DefId],
    /// The source text of a span, for messages.
    pub snippet: &'a dyn Fn(Span) -> String,
}

impl SqlCx<'_> {
    fn model_name(&self, id: DefId) -> &str {
        &self.typed.types[id.0 as usize].name
    }

    /// Whether `e` contains a column reference.
    pub fn uses_column(&self, e: &Expr) -> bool {
        self.typed
            .columns
            .keys()
            .any(|c| c.file == e.span.file && c.start >= e.span.start && c.end <= e.span.end)
    }

    fn type_of(&self, e: &Expr) -> Option<&Type> {
        self.typed.expr_types.get(&e.span)
    }

    fn no_form<'e>(&self, e: &'e Expr, errs: &mut Vec<Diagnostic>) -> Sql<'e> {
        let text = (self.snippet)(e.span);
        errs.push(
            Diagnostic::error(e.span, format!("can't run `{text}` in the database"))
                .with_note("a condition on columns can use comparisons, `and`, `or`, `not`, `is None`, `in`, `+ - *`, `len`, `.lower()`, `.contains`, `.startswith` and `.endswith`"),
        );
        Sql::Value(e)
    }

    /// Classify `e`, pushing every error found into `errs`.
    pub fn classify<'e>(&self, e: &'e Expr, errs: &mut Vec<Diagnostic>) -> Sql<'e> {
        // A subquery after `in` is checked on its own, as a query.
        if let ExprKind::Binary {
            op: op @ (BinOp::In | BinOp::NotIn),
            lhs,
            rhs,
            ..
        } = &e.kind
        {
            let operand = Box::new(self.classify(lhs, errs));
            let negated = *op == BinOp::NotIn;
            if self.is_query(rhs) {
                return Sql::InQuery {
                    operand,
                    query: rhs,
                    negated,
                };
            }
            if self.uses_column(rhs) {
                return self.no_form(e, errs);
            }
            return Sql::InList {
                operand,
                list: rhs,
                negated,
            };
        }
        if !self.uses_column(e) {
            return Sql::Value(e);
        }
        match &e.kind {
            ExprKind::Paren(inner) => self.classify(inner, errs),
            ExprKind::Field { .. } => match self.typed.columns.get(&e.span) {
                Some(col) => self.column(e, col, errs),
                None => self.no_form(e, errs),
            },
            ExprKind::Unary {
                op: UnaryOp::Not,
                operand,
                ..
            } => Sql::Not(Box::new(self.classify(operand, errs))),
            ExprKind::Binary { op, lhs, rhs, .. } => self.binary(e, *op, lhs, rhs, errs),
            ExprKind::Call { func, args } => self.call(e, func, args, errs),
            ExprKind::Cond { .. } => {
                match crate::constructs::macros::check::logic_of(e, &self.typed.res.expansions) {
                    Some((op, _, lhs, rhs)) => self.binary(e, op, lhs, rhs, errs),
                    None => self.no_form(e, errs),
                }
            }
            _ => self.no_form(e, errs),
        }
    }

    fn is_query(&self, e: &Expr) -> bool {
        matches!(self.type_of(e), Some(Type::Named(id, ..)) if {
            let module = &self.typed.res.modules[self.typed.res.type_module(*id)];
            module.library && module.name == "legacy_orm" && self.typed.types[id.0 as usize].name == "Query"
        })
    }

    fn column<'e>(&self, e: &Expr, col: &ColumnRef, errs: &mut Vec<Diagnostic>) -> Sql<'e> {
        if col.model != self.model {
            let text = (self.snippet)(e.span);
            let d = if self.enclosing.contains(&col.model) {
                Diagnostic::error(
                    e.span,
                    format!("`{text}` belongs to the query this one is inside"),
                )
                .with_note("a subquery can't use the columns of the query around it")
            } else {
                Diagnostic::error(
                    e.span,
                    format!(
                        "`{text}` is a column of `{}`, but this query is on `{}`",
                        self.model_name(col.model),
                        self.model_name(self.model)
                    ),
                )
                .with_note(format!(
                    "a query can use its own columns and those reached through relationships, as in `{}.author.name`",
                    self.model_name(self.model)
                ))
            };
            errs.push(d);
        }
        Sql::Column(col.clone())
    }

    fn binary<'e>(
        &self,
        e: &'e Expr,
        op: BinOp,
        lhs: &'e Expr,
        rhs: &'e Expr,
        errs: &mut Vec<Diagnostic>,
    ) -> Sql<'e> {
        let side =
            |s: &Self, x: &'e Expr, errs: &mut Vec<Diagnostic>| Box::new(s.classify(x, errs));
        match op {
            BinOp::And | BinOp::Or => Sql::Logic {
                and: op == BinOp::And,
                lhs: side(self, lhs, errs),
                rhs: side(self, rhs, errs),
            },
            BinOp::Eq | BinOp::NotEq | BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq => {
                Sql::Cmp {
                    op,
                    lhs: side(self, lhs, errs),
                    rhs: side(self, rhs, errs),
                }
            }
            BinOp::Is | BinOp::IsNot => Sql::IsNone {
                operand: side(self, lhs, errs),
                negated: op == BinOp::IsNot,
            },
            BinOp::Add if matches!(self.type_of(e), Some(Type::Str)) => {
                Sql::Concat(side(self, lhs, errs), side(self, rhs, errs))
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul => Sql::Arith {
                op,
                lhs: side(self, lhs, errs),
                rhs: side(self, rhs, errs),
            },
            _ => self.no_form(e, errs),
        }
    }

    fn call<'e>(
        &self,
        e: &'e Expr,
        func: &'e Expr,
        args: &'e [Arg],
        errs: &mut Vec<Diagnostic>,
    ) -> Sql<'e> {
        let plain = args.iter().all(|a| a.name.is_none());
        if let ExprKind::Field { base, name } = &func.kind {
            let on_str = matches!(self.type_of(base), Some(Type::Str));
            if on_str && plain {
                let subject = Box::new(self.classify(base, errs));
                match (name.name.as_str(), args) {
                    ("lower", []) => return Sql::Lower(subject),
                    ("contains" | "startswith" | "endswith", [arg]) => {
                        let test = match name.name.as_str() {
                            "contains" => TextTest::Contains,
                            "startswith" => TextTest::StartsWith,
                            _ => TextTest::EndsWith,
                        };
                        return Sql::Text {
                            test,
                            subject,
                            arg: Box::new(self.classify(&arg.value, errs)),
                        };
                    }
                    _ => {}
                }
            }
        }
        if let (ExprKind::Name(_), [arg], true) = (&func.kind, args, plain) {
            if let Some(Res::Builtin(Builtin::Len)) = self.typed.res.uses.get(&func.span) {
                if matches!(self.type_of(&arg.value), Some(Type::Str)) {
                    return Sql::Len(Box::new(self.classify(&arg.value, errs)));
                }
            }
        }
        self.no_form(e, errs)
    }
}
