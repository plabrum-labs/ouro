use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::*;

impl Parser<'_> {
    /// Whether the current `match` name starts a `match` statement rather
    /// than being an ordinary name: something expression-like follows it
    /// and the line ends with `:`.
    pub(crate) fn at_match_stmt(&self) -> bool {
        if matches!(
            self.peek_nth(1),
            T::Assign
                | T::Colon
                | T::Dot
                | T::AugAssign(_)
                | T::Newline
                | T::Eof
                | T::Dedent
                | T::Comma
                | T::RParen
        ) {
            return false;
        }
        let mut i = self.pos;
        let mut last = &T::Eof;
        while i < self.tokens.len() {
            let k = &self.tokens[i].kind;
            if matches!(k, T::Newline | T::Eof) {
                break;
            }
            last = k;
            i += 1;
        }
        if *last == T::Colon {
            return true;
        }
        // `match x` with the `:` forgotten, but `case` arms underneath.
        matches!(
            (
                self.tokens.get(i),
                self.tokens.get(i + 1),
                self.tokens.get(i + 2)
            ),
            (Some(a), Some(b), Some(c))
                if a.kind == T::Newline
                    && b.kind == T::Indent
                    && matches!(&c.kind, T::Name(w) if w == "case")
        )
    }

    pub(crate) fn match_stmt(&mut self) -> StmtKind {
        let start = self.bump().span.start;
        let at = self.span().start;
        let scrutinee = match self.header_expr() {
            Ok(e) => e,
            Err(Recover) => {
                if self.skip_to_colon_on_line() {
                    self.error_expr(at)
                } else {
                    self.skip_stmt();
                    return StmtKind::Error;
                }
            }
        };
        if self.colon_or_missing("after the `match` subject").is_err() {
            self.skip_stmt();
            return StmtKind::Error;
        }
        let scrutinee = if self.colon_was_missing {
            Expr {
                kind: ExprKind::Error,
                span: scrutinee.span,
            }
        } else {
            scrutinee
        };
        if !self.at(&T::Newline) {
            let _ = self.error_here("the `case` arms must start on a new, indented line");
            self.skip_line();
        } else {
            self.bump();
        }
        if !self.at(&T::Indent) {
            let span = match self.peek() {
                T::Eof | T::Dedent => Span::point(self.file, self.prev_end),
                _ => self.span(),
            };
            self.error_at(span, "expected indented `case` arms after `match`");
            return StmtKind::Error;
        }
        self.bump();
        let mut arms = Vec::new();
        let nested = self.nested(|p| {
            p.arms_until_dedent(&mut arms);
            Ok(())
        });
        if nested.is_err() {
            self.skip_rest_of_block();
        }
        let _ = start;
        StmtKind::Match { scrutinee, arms }
    }

    pub(crate) fn arms_until_dedent(&mut self, arms: &mut Vec<MatchArm>) {
        loop {
            match self.peek().clone() {
                T::Dedent => {
                    self.bump();
                    return;
                }
                T::Eof => return,
                T::Newline => {
                    self.bump();
                }
                T::Indent => {
                    self.bump();
                    let _ = self.error_here("unexpected indentation");
                    self.arms_until_dedent(arms);
                }
                T::Name(w) if w == "case" => arms.push(self.arm()),
                T::LBrace if !self.quotes.is_empty() => match self.hole() {
                    Ok((i, span)) => arms.push(MatchArm {
                        pattern: Pattern {
                            kind: PatternKind::Ctor {
                                name: Ident {
                                    name: format!("{{{i}}}"),
                                    span,
                                },
                                targs: None,
                                args: None,
                            },
                            span,
                        },
                        guard: None,
                        body: Block {
                            stmts: Vec::new(),
                            span,
                        },
                        span,
                    }),
                    Err(Recover) => self.skip_stmt(),
                },
                _ => {
                    let _ = self
                        .error_here("expected `case` here: a `match` contains only `case` arms");
                    self.skip_stmt();
                }
            }
        }
    }

    pub(crate) fn arm(&mut self) -> MatchArm {
        let start = self.bump().span.start;
        let pattern = match self.nested(|p| p.pattern()) {
            Ok(p) => p,
            Err(Recover) => {
                let at = self.prev_end;
                let span = self.sp(at, at);
                if !self.skip_to_colon_on_line() {
                    self.skip_stmt();
                    return MatchArm {
                        pattern: Pattern {
                            kind: PatternKind::Error,
                            span,
                        },
                        guard: None,
                        body: Block {
                            stmts: vec![Stmt {
                                kind: StmtKind::Error,
                                span,
                            }],
                            span,
                        },
                        span: self.since(start),
                    };
                }
                Pattern {
                    kind: PatternKind::Error,
                    span: self.sp(at, self.span().start),
                }
            }
        };
        let mut guard = None;
        if self.at(&T::If) {
            self.bump();
            let at = self.span().start;
            guard = Some(match self.header_expr() {
                Ok(e) => e,
                Err(Recover) => {
                    if self.skip_to_colon_on_line() {
                        self.error_expr(at)
                    } else {
                        self.skip_stmt();
                        return MatchArm {
                            pattern,
                            guard: None,
                            body: Block {
                                stmts: vec![Stmt {
                                    kind: StmtKind::Error,
                                    span: self.sp(at, at),
                                }],
                                span: self.sp(at, at),
                            },
                            span: self.since(start),
                        };
                    }
                }
            });
        }
        let colon = self.colon_or_missing("after the `case` pattern");
        // A lone capitalized name may be a half-typed case; anything else
        // keeps the names it binds.
        let lone_ctor = matches!(
            &pattern.kind,
            PatternKind::Ctor {
                args: None,
                targs: None,
                ..
            }
        );
        // A lone lowercase name may be the start of a longer one, which the
        // lines below it use: they are dropped, not checked against `f`.
        let half_typed_binding = self.colon_was_missing
            && matches!(&pattern.kind, PatternKind::Binding(_))
            && guard.is_none();
        let pattern = if self.colon_was_missing && lone_ctor {
            Pattern {
                kind: PatternKind::Error,
                span: pattern.span,
            }
        } else {
            pattern
        };
        let body = match colon {
            Ok(_) if half_typed_binding => {
                let before = self.diags.len();
                let at = self.span().start;
                let _ = self.block("after the `case` pattern");
                self.diags.truncate(before);
                let span = self.sp(at, at);
                Block {
                    stmts: vec![Stmt {
                        kind: StmtKind::Error,
                        span,
                    }],
                    span,
                }
            }
            Ok(_) => self.block("after the `case` pattern"),
            Err(Recover) => {
                let at = self.prev_end;
                self.skip_stmt();
                let span = self.sp(at, at);
                Block {
                    stmts: vec![Stmt {
                        kind: StmtKind::Error,
                        span,
                    }],
                    span,
                }
            }
        };
        MatchArm {
            pattern,
            guard,
            body,
            span: self.since(start),
        }
    }

    /// `closed_pattern ('|' closed_pattern)* ['as' name]`
    pub(crate) fn pattern(&mut self) -> PResult<Pattern> {
        let first = self.closed_pattern()?;
        let start = first.span.start;
        let mut pat = first;
        if self.at(&T::Pipe) {
            let mut alts = vec![pat];
            while self.eat(&T::Pipe) {
                alts.push(self.closed_pattern()?);
            }
            pat = Pattern {
                kind: PatternKind::Or(alts),
                span: self.since(start),
            };
        }
        if matches!(self.peek(), T::Reserved("as")) {
            self.bump();
            let T::Name(n) = self.peek().clone() else {
                return Err(self.expected("a name after `as`"));
            };
            let t = self.bump();
            pat = Pattern {
                kind: PatternKind::As {
                    pat: Box::new(pat),
                    name: Ident {
                        name: n,
                        span: t.span,
                    },
                },
                span: self.since(start),
            };
        }
        Ok(pat)
    }

    pub(crate) fn closed_pattern(&mut self) -> PResult<Pattern> {
        let span = self.span();
        let kind = match self.peek().clone() {
            T::Int(v) => PatternKind::Literal(Literal::Int(v)),
            T::Float(v) => PatternKind::Literal(Literal::Float(v)),
            T::Str(s) => PatternKind::Literal(Literal::Str(s)),
            T::True => PatternKind::Literal(Literal::Bool(true)),
            T::False => PatternKind::Literal(Literal::Bool(false)),
            T::None => PatternKind::None,
            T::Minus => {
                self.bump();
                let kind = match self.peek().clone() {
                    T::Int(v) => PatternKind::Literal(Literal::Int(-v)),
                    T::IntMinMagnitude => PatternKind::Literal(Literal::Int(i64::MIN)),
                    T::Float(v) => PatternKind::Literal(Literal::Float(-v)),
                    _ => return Err(self.expected("a number after `-` in a pattern")),
                };
                self.bump();
                return Ok(Pattern {
                    kind,
                    span: self.since(span.start),
                });
            }
            T::LBrace if !self.quotes.is_empty() => {
                let (i, hspan) = self.hole()?;
                let name = Ident {
                    name: format!("{{{i}}}"),
                    span: hspan,
                };
                let args = if self.at(&T::LParen) {
                    self.bump();
                    Some(self.nested(|p| p.pattern_args())?)
                } else {
                    None
                };
                return Ok(Pattern {
                    kind: PatternKind::Ctor {
                        name,
                        targs: None,
                        args,
                    },
                    span: self.since(span.start),
                });
            }
            T::Name(n) if n == "_" => PatternKind::Wildcard,
            T::Name(n) if self.peek_nth(1) == &T::Dot => {
                // `Shape.Circle(...)`: constructors are unqualified in
                // patterns.
                let _ = n;
                self.bump();
                self.bump();
                let T::Name(last) = self.peek().clone() else {
                    return Err(self.expected("a case name after `.`"));
                };
                let span_all = self.sp(span.start, self.span().end);
                self.error_at(
                    span_all,
                    format!("patterns name cases without the enum: write `{last}`"),
                );
                let t = self.bump();
                let name = Ident {
                    name: last,
                    span: t.span,
                };
                let args = if self.at(&T::LParen) {
                    self.bump();
                    Some(self.nested(|p| p.pattern_args())?)
                } else {
                    None
                };
                return Ok(Pattern {
                    kind: PatternKind::Ctor {
                        name,
                        targs: None,
                        args,
                    },
                    span: self.since(span.start),
                });
            }
            T::Name(n) if n.starts_with(|c: char| c.is_uppercase()) => {
                self.bump();
                let name = Ident { name: n, span };
                let targs = if self.eat(&T::LBracket) {
                    Some(self.type_arg_list()?)
                } else {
                    None
                };
                let args = if self.at(&T::LParen) {
                    self.bump();
                    Some(self.nested(|p| p.pattern_args())?)
                } else {
                    None
                };
                return Ok(Pattern {
                    kind: PatternKind::Ctor { name, targs, args },
                    span: self.since(span.start),
                });
            }
            T::Name(n) => PatternKind::Binding(Ident { name: n, span }),
            T::LParen => {
                self.bump();
                if self.at(&T::RParen) {
                    return Err(self.error_here("tuple patterns need at least one element"));
                }
                let first = self.nested(|p| p.pattern())?;
                if self.at(&T::Comma) {
                    let mut items = vec![first];
                    while self.eat(&T::Comma) {
                        if self.at(&T::RParen) {
                            break;
                        }
                        items.push(self.nested(|p| p.pattern())?);
                    }
                    self.expect(&T::RParen, "`,` or `)` in the tuple pattern")?;
                    return Ok(Pattern {
                        kind: PatternKind::Tuple(items),
                        span: self.since(span.start),
                    });
                }
                self.expect(&T::RParen, "`)`")?;
                return Ok(Pattern {
                    kind: PatternKind::Paren(Box::new(first)),
                    span: self.since(span.start),
                });
            }
            T::LBracket => {
                self.bump();
                let mut items: Vec<Pattern> = Vec::new();
                let mut rest: Option<ListRest> = None;
                while !self.at(&T::RBracket) {
                    if self.at(&T::Star) {
                        let star = self.bump();
                        let name = match self.peek().clone() {
                            T::Name(n) if n == "_" => {
                                self.bump();
                                None
                            }
                            T::Name(n) => {
                                let t = self.bump();
                                Some(Ident {
                                    name: n,
                                    span: t.span,
                                })
                            }
                            _ => return Err(self.expected("a name or `_` after `*`")),
                        };
                        let r = ListRest {
                            name,
                            span: self.since(star.span.start),
                        };
                        if rest.is_some() {
                            self.error_at(r.span, "a list pattern can have only one `*` item");
                        } else {
                            rest = Some(r);
                        }
                        if !self.at(&T::RBracket) {
                            if self.at(&T::Comma) {
                                self.bump();
                                if !self.at(&T::RBracket) {
                                    return Err(self.error_here(
                                        "the `*` item must come last in a list pattern",
                                    ));
                                }
                            } else {
                                return Err(self.expected("`]` after the `*` item"));
                            }
                        }
                        break;
                    }
                    items.push(self.nested(|p| p.pattern())?);
                    if !self.eat(&T::Comma) && !self.at(&T::RBracket) {
                        return Err(self.expected("`,` or `]` in the list pattern"));
                    }
                }
                self.expect(&T::RBracket, "`]`")?;
                return Ok(Pattern {
                    kind: PatternKind::List { items, rest },
                    span: self.since(span.start),
                });
            }
            T::Reserved(w) => {
                self.error_at(span, reserved_message(w));
                return Err(Recover);
            }
            _ => return Err(self.expected("a pattern")),
        };
        self.bump();
        Ok(Pattern { kind, span })
    }

    /// Sub-patterns after `(`, through the closing `)`.
    pub(crate) fn pattern_args(&mut self) -> PResult<Vec<PatArg>> {
        let mut args: Vec<PatArg> = Vec::new();
        let mut reported_order = false;
        while !self.at(&T::RParen) {
            let start = self.span().start;
            let arg = if let (T::Name(n), T::Assign) = (self.peek().clone(), self.peek_nth(1)) {
                let t = self.bump();
                self.bump();
                let pat = self.pattern()?;
                PatArg {
                    name: Some(Ident {
                        name: n,
                        span: t.span,
                    }),
                    span: self.since(start),
                    pat,
                }
            } else {
                let pat = self.pattern()?;
                if !reported_order && args.iter().any(|a| a.name.is_some()) {
                    reported_order = true;
                    self.error_at(pat.span, "positional patterns must come before named ones");
                }
                PatArg {
                    name: None,
                    span: pat.span,
                    pat,
                }
            };
            args.push(arg);
            if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                return Err(self.expected("`,` or `)` in the pattern"));
            }
        }
        self.bump();
        Ok(args)
    }
}
