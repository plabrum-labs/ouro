use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::{HookCtx, PResult, Parser, Recover};

impl Parser<'_> {
    /// `def name(params) -> T:` + block, or `property name(self) -> T:` +
    /// block. `member`: inside a record, where the first parameter may be a
    /// bare `self` and a broken header skips just this member. Returns
    /// `None` only if there is no name to declare.
    /// `extern def name(params) -> T`: a runtime function, with no body.
    pub(crate) fn extern_def(&mut self) -> Option<Decl> {
        let kw = self.bump().span;
        self.extern_kw = Some(kw);
        let mut decl = self.def(DeclHead::Def, false);
        self.extern_kw = None;
        if let Some(d) = &mut decl {
            d.span = kw.to(d.span);
        }
        decl
    }

    pub(crate) fn def(&mut self, head: DeclHead, member: bool) -> Option<Decl> {
        let head_tok = self.bump();
        let start = head_tok.span.start;
        let what = match head {
            DeclHead::Property => "a property name after `property`",
            _ if member => "a method name after `def`",
            _ => "a function name after `def`",
        };
        let Some(name) = self.decl_name(what) else {
            if member {
                self.skip_stmt();
            } else {
                self.skip_to_top_level();
            }
            return None;
        };
        let mut decl = Self::empty_decl(head, head_tok.span, name);
        decl.params = Some(Vec::new());
        decl.external = self.extern_kw.take();
        if self.header(&mut decl, member).is_err() {
            decl.header_error = true;
            if member {
                self.skip_stmt();
            } else {
                self.skip_to_top_level();
            }
        }
        decl.span = self.since(start);
        Some(decl)
    }

    pub(crate) fn header(&mut self, decl: &mut Decl, member: bool) -> PResult<()> {
        let what = match decl.head {
            DeclHead::Property => "property",
            _ if member => "method",
            _ => "function",
        };
        if self.at(&T::LBracket) {
            self.type_params(decl)?;
        }
        self.expect(&T::LParen, &format!("`(` after the {what} name"))?;
        let params = decl.params.as_mut().unwrap();
        while !self.at(&T::RParen) {
            if self.at(&T::LBrace) && !self.quotes.is_empty() {
                let (i, span) = self.hole()?;
                let name = Ident {
                    name: format!("{{{i}}}"),
                    span,
                };
                let (mut ty, mut default) = (None, None);
                if self.eat(&T::Colon) {
                    ty = Some(self.type_expr()?);
                    if self.eat(&T::Assign) {
                        default = Some(self.expr()?);
                    }
                }
                let end = default
                    .as_ref()
                    .map(|d| d.span)
                    .or(ty.as_ref().map(|t| t.span))
                    .unwrap_or(span);
                params.push(Param {
                    span: span.to(end),
                    name,
                    ty,
                    default,
                });
                if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                    return Err(self.expected("`,` or `)` in the parameter list"));
                }
                continue;
            }
            let T::Name(n) = self.peek().clone() else {
                return Err(self.expected("a parameter name"));
            };
            let name_tok = self.bump();
            let name = Ident {
                name: n.clone(),
                span: name_tok.span,
            };
            // A posting hook's parameter may be left without a type: it is
            // the contract's.
            if self.hooks == HookCtx::Posting && !self.at(&T::Colon) {
                params.push(Param {
                    span: name.span,
                    name,
                    ty: None,
                    default: None,
                });
                if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                    return Err(self.expected("`,` or `)` in the parameter list"));
                }
                continue;
            }
            // A method's `self` is written without a type, in a quote too.
            if (member || !self.quotes.is_empty())
                && matches!(self.hooks, HookCtx::None | HookCtx::Contract | HookCtx::Ext)
                && params.is_empty()
                && n == "self"
                && !self.at(&T::Colon)
            {
                params.push(Param {
                    span: name.span,
                    name,
                    ty: None,
                    default: None,
                });
                if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                    return Err(self.expected("`,` or `)` in the parameter list"));
                }
                continue;
            }
            let ty = if self.eat(&T::Colon) {
                self.type_expr()?
            } else if matches!(self.peek(), T::Name(_) | T::None) {
                decl.header_error = true;
                let at = Span::point(self.file, name_tok.span.end);
                self.error_at(
                    at,
                    format!("expected `:` between parameter `{n}` and its type"),
                );
                self.type_expr()?
            } else {
                decl.header_error = true;
                // Part of the next line read as a parameter because the `(`
                // was never closed: not a parameter at all.
                if self.in_unclosed(name_tok.span.start) {
                    return Err(Recover);
                }
                self.error_at(
                    name_tok.span,
                    format!("parameter `{n}` needs a type annotation, as in `{n}: int`"),
                );
                TypeExpr {
                    kind: TypeExprKind::Error,
                    span: name_tok.span,
                }
            };
            let default = if self.eat(&T::Assign) {
                Some(self.expr()?)
            } else {
                None
            };
            params.push(Param {
                span: name.span.to(default.as_ref().map_or(ty.span, |d| d.span)),
                name,
                ty: Some(ty),
                default,
            });
            if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                return Err(self.expected("`,` or `)` in the parameter list"));
            }
        }
        let rparen = self.bump();
        if self.eat(&T::Arrow) {
            decl.ret = Some(self.type_expr()?);
            decl.lends = self.lends_kw();
            if self.at(&T::Raises) {
                decl.raises = Some(self.raises_clause()?);
            }
        } else if self.hooks == HookCtx::Posting {
            // The return type is the contract's.
        } else if !decl.header_error {
            decl.header_error = true;
            let at = Span::point(self.file, rparen.span.end);
            self.error_at(
                at,
                format!("this {what} needs a return type after its parameters, as in `-> None`"),
            );
            // Whatever stands where the return type should be (`> int`,
            // `- int`, ...) is part of the same mistake: skip to the `:`.
            let body_next = self.at(&T::Newline) && self.peek_nth(1) == &T::Indent;
            if !self.at(&T::Colon) && !body_next && !self.skip_to_colon_on_line() {
                return Err(Recover);
            }
            // The missing `:` is part of the same mistake (`def f()` and
            // then the body): one diagnostic, then read the body.
            if body_next {
                decl.body = Some(self.block(&format!("after the {what} header")));
                return Ok(());
            }
        }
        if decl.external.is_some() {
            return self.line_end();
        }
        let context = format!("after the {what} header");
        // A required hook in a contract has no body.
        if self.hooks == HookCtx::Contract
            && (self.at(&T::Eof) || (self.at(&T::Newline) && self.peek_nth(1) != &T::Indent))
        {
            return Ok(());
        }
        if self.at(&T::Colon) && self.peek_nth(1) == &T::Ellipsis {
            self.bump();
            let dots = self.bump().span;
            if self.hooks == HookCtx::Contract {
                self.error_at(
                    dots,
                    "a hook without a body is already required: drop the `: ...`",
                );
            } else {
                decl.stub = Some(dots);
            }
            return self.line_end();
        }
        if self.colon_or_missing(&context)? {
            decl.body = Some(self.block(&context));
        }
        Ok(())
    }

    /// `fn(A, B) -> R raises E`: the `fn` is the current token. The result
    /// is a full type, so `| None` belongs to it, and `raises` goes to the
    /// nearest `fn`.
    pub(crate) fn fn_type(&mut self) -> PResult<TypeExpr> {
        let fn_tok = self.bump();
        self.expect(&T::LParen, "`(` after `fn` in a function type")?;
        let mut params = Vec::new();
        while !self.at(&T::RParen) {
            params.push(self.fn_type_param()?);
            if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                return Err(self.expected("`,` or `)` in the function type"));
            }
        }
        self.bump();
        self.expect(
            &T::Arrow,
            "`->` and a result type after `fn(...)`, as in `fn(int) -> int`",
        )?;
        let ret = self.type_expr()?;
        let lends = self.lends_kw();
        let raises = if self.at(&T::Raises) {
            Some(self.raises_clause()?)
        } else {
            None
        };
        Ok(TypeExpr {
            kind: TypeExprKind::Fn {
                params,
                ret: Box::new(ret),
                lends,
                raises,
            },
            span: self.since(fn_tok.span.start),
        })
    }

    /// A parameter of a function type: `T`, `name: T` or `name: T = ...`.
    fn fn_type_param(&mut self) -> PResult<TypeExpr> {
        let (T::Name(n), T::Colon) = (self.peek().clone(), self.peek_nth(1)) else {
            return self.type_expr();
        };
        let start = self.span().start;
        let tok = self.bump();
        self.bump();
        let ty = self.type_expr()?;
        let default = if self.eat(&T::Assign) {
            if !self.at(&T::Ellipsis) {
                return Err(self.expected("`...` after `=` in a function type"));
            }
            Some(self.bump().span)
        } else {
            None
        };
        Ok(TypeExpr {
            kind: TypeExprKind::Param {
                name: Ident {
                    name: n,
                    span: tok.span,
                },
                ty: Box::new(ty),
                default,
            },
            span: self.since(start),
        })
    }

    /// Arguments after `(`, through the closing `)`.
    pub(crate) fn call_args(&mut self) -> PResult<Vec<Arg>> {
        let mut args: Vec<Arg> = Vec::new();
        let mut reported_order = false;
        while !self.at(&T::RParen) {
            let start = self.span().start;
            let hole_name = self.at(&T::LBrace)
                && !self.quotes.is_empty()
                && self.after_hole() == Some(&T::Assign);
            let arg = if hole_name {
                let name = self.decl_name("a name").ok_or(Recover)?;
                self.bump();
                let value = self.expr()?;
                Arg {
                    name: Some(name),
                    span: self.since(start),
                    value,
                }
            } else if let (T::Name(n), T::Assign) = (self.peek().clone(), self.peek_nth(1)) {
                let t = self.bump();
                self.bump();
                let value = self.expr()?;
                Arg {
                    name: Some(Ident {
                        name: n,
                        span: t.span,
                    }),
                    span: self.since(start),
                    value,
                }
            } else {
                let value = self.expr()?;
                let spliced = matches!(value.kind, ExprKind::Hole(_));
                if !reported_order && !spliced && args.iter().any(|a| a.name.is_some()) {
                    reported_order = true;
                    self.error_at(
                        value.span,
                        "positional arguments must come before keyword arguments",
                    );
                }
                Arg {
                    name: None,
                    span: value.span,
                    value,
                }
            };
            args.push(arg);
            if !self.eat(&T::Comma) && !self.at(&T::RParen) {
                return Err(self.expected("`,` or `)` in the argument list"));
            }
        }
        self.bump();
        Ok(args)
    }
}
