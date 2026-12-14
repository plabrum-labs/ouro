//! Sending syntax to a macro: each node of the tree as it is, with its span
//! replaced by an `at` the macro hands back.

use ouro_rt::macros::Node;
use ouro_rt::syntax::{self, view as v, Kind};

use crate::driver::span::Span;
use crate::pipeline::ast::{lower, Arg, Block, Decl, Expr};

/// Where each node came from, as the `at` the macro sees.
pub(crate) enum Origin {
    /// User code: `at` numbers the spans.
    User { spans: Vec<Span> },
    /// A quote's template, compiled into the macro: `at` is `-offset - 1`.
    Template,
}

pub(crate) struct Enc {
    pub origin: Origin,
}

impl Enc {
    pub(crate) fn user() -> Enc {
        Enc {
            origin: Origin::User { spans: Vec::new() },
        }
    }

    pub(crate) fn template() -> Enc {
        Enc {
            origin: Origin::Template,
        }
    }

    fn at(&mut self, span: Span) -> i64 {
        match &mut self.origin {
            Origin::User { spans } => {
                spans.push(span);
                spans.len() as i64 - 1
            }
            Origin::Template => -(span.start as i64) - 1,
        }
    }

    /// The node as the macro sees it.
    pub(crate) fn wire(&mut self, n: &syntax::Node) -> Node {
        if n.kind == Kind::Absent {
            return Node::leaf(Kind::Absent, "", -1);
        }
        let at = self.at(n.span);
        let children = n.children.iter().map(|c| self.wire(c)).collect();
        Node::new(n.kind, &n.text, children, at)
    }

    pub(crate) fn decl(&mut self, d: &Decl) -> Node {
        self.wire(&lower::decl(d))
    }

    fn use_node(&mut self, name: &str, span: Span, u: UseParts) -> Node {
        let UseParts {
            params,
            args,
            on,
            body,
            rest,
        } = u;
        let n = v::new_decl(
            Kind::Use,
            span,
            None,
            syntax::Node::leaf(Kind::Name, name, span),
            None,
            v::Tparams::new(span, Vec::new()),
            Some(v::Params::new(span, params)),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            body,
            v::Members::new(span, Vec::new()),
            v::Variants::new(span, Vec::new()),
            None,
            None,
            on,
            v::Args::new(span, args),
            rest,
            None,
            None,
            None,
        );
        self.wire(&n)
    }

    /// The use of an operator or clause macro: `a and b`, `elif c: body`.
    pub(crate) fn clause_use(
        &mut self,
        name: &str,
        span: Span,
        args: &[&Expr],
        body: Option<&Block>,
        rest: Option<&Block>,
    ) -> Node {
        let args = args.iter().map(|e| lower::expr(e)).collect();
        let body = body.map(lower::block);
        let rest = rest.map(lower::block);
        let u = UseParts {
            args,
            body,
            rest,
            ..UseParts::default()
        };
        self.use_node(name, span, u)
    }

    /// The use of an expression macro: `name(args)` or `recv.name(args)`;
    /// keyword arguments are its settings.
    pub(crate) fn expr_use(
        &mut self,
        name: &str,
        call: &Expr,
        recv: Option<&Expr>,
        args: &[Arg],
    ) -> Node {
        let mut settings = Vec::new();
        let mut positional = Vec::new();
        for a in args {
            let value = lower::expr(&a.value);
            match &a.name {
                Some(n) => settings.push(v::Param::new(
                    a.value.span,
                    lower::name(n),
                    None,
                    Some(value),
                )),
                None => positional.push(value),
            }
        }
        let on = recv.map(lower::expr);
        let u = UseParts {
            params: settings,
            args: positional,
            on,
            ..UseParts::default()
        };
        self.use_node(name, call.span, u)
    }
}

#[derive(Default)]
struct UseParts {
    params: Vec<syntax::Node>,
    args: Vec<syntax::Node>,
    on: Option<syntax::Node>,
    body: Option<syntax::Node>,
    rest: Option<syntax::Node>,
}
