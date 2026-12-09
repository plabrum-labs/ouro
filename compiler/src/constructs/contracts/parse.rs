use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::lexer::TokenKind as T;
use crate::pipeline::parser::{reserved_message, HookCtx, PResult, Parser, Recover};

impl Parser<'_> {
    /// `contract C[T]:`, `module X implements C[A]:` or `posting X(Source):`,
    /// then an indented body of constants and hooks.
    pub(crate) fn hook_decl(&mut self) -> Option<Decl> {
        let head = self.bump();
        let start = head.span.start;
        let T::Name(word) = &head.kind else {
            unreachable!("hook_decl is called at a head word")
        };
        let (kind, ctx, what) = match word.as_str() {
            "contract" => (
                DeclHead::Contract,
                HookCtx::Contract,
                "a contract name after `contract`",
            ),
            "module" => (
                DeclHead::Module,
                HookCtx::Impl,
                "a module name after `module`",
            ),
            _ => (
                DeclHead::Posting,
                HookCtx::Posting,
                "a rule name after `posting`",
            ),
        };
        let name = self.decl_name(what)?;
        let mut decl = Self::empty_decl(kind, head.span, name);
        let saved = std::mem::replace(&mut self.hooks, ctx);
        if self.hook_header(&mut decl).is_err() {
            decl.header_error = true;
            self.skip_to_top_level();
        }
        self.hooks = saved;
        decl.span = self.since(start);
        Some(decl)
    }

    /// Whether a top-level line is `[T] Type implements Contract:`.
    pub(crate) fn at_impl_decl(&self) -> bool {
        if !matches!(self.peek(), T::Name(_) | T::LBracket) {
            return false;
        }
        let mut depth = 0i32;
        for i in 0.. {
            match self.peek_nth(i) {
                T::LBracket | T::LParen => depth += 1,
                T::RBracket | T::RParen => depth -= 1,
                T::Name(w) if depth == 0 && w == "implements" => return true,
                T::Colon | T::Assign if depth == 0 => return false,
                T::Newline | T::Eof => return false,
                _ => {}
            }
        }
        false
    }

    /// `[T: C] Type implements Contract[A]:` and the hooks.
    pub(crate) fn impl_decl(&mut self) -> Option<Decl> {
        let start = self.span().start;
        let head = self.span();
        let mut decl = Self::empty_decl(
            DeclHead::Impl,
            head,
            Ident {
                name: "implements".into(),
                span: head,
            },
        );
        let saved = std::mem::replace(&mut self.hooks, HookCtx::Ext);
        let header = (|| -> PResult<()> {
            if self.at(&T::LBracket) {
                self.type_params(&mut decl)?;
            }
            let target = self.type_expr()?;
            decl.head_span = target.span;
            decl.name.span = target.span;
            decl.value = Some(target);
            self.hook_header(&mut decl)
        })();
        if header.is_err() {
            decl.header_error = true;
            self.skip_to_top_level();
        }
        self.hooks = saved;
        decl.span = self.since(start);
        Some(decl)
    }

    pub(crate) fn hook_header(&mut self, decl: &mut Decl) -> PResult<()> {
        let noun = decl.head.as_str();
        match decl.head {
            DeclHead::Contract => {
                if self.at(&T::LBracket) {
                    self.type_params(decl)?;
                }
                if self.at(&T::LParen) {
                    self.bump();
                    if !matches!(self.peek(), T::Name(w) if w == "derive") {
                        return Err(self.expected("`derive=` in the contract's parentheses"));
                    }
                    self.bump();
                    self.expect(&T::Assign, "`=` after `derive`")?;
                    let T::Name(n) = self.peek().clone() else {
                        return Err(self.expected("a macro name after `derive=`"));
                    };
                    let t = self.bump();
                    decl.derive = Some(Ident {
                        name: n,
                        span: t.span,
                    });
                    self.expect(&T::RParen, "`)` after the derive macro")?;
                }
            }
            DeclHead::Module => {
                if matches!(self.peek(), T::Name(w) if w == "implements") {
                    let word = self.bump();
                    let target = self.type_expr()?;
                    decl.relation = Some(Relation {
                        span: word.span.to(target.span),
                        word: Ident {
                            name: "implements".into(),
                            span: word.span,
                        },
                        target,
                        more: Vec::new(),
                    });
                } else {
                    return Err(self.expected(
                        "`implements` and a contract after the module name, as in `module X implements C[T]:`",
                    ));
                }
            }
            DeclHead::Impl => {
                if matches!(self.peek(), T::Name(w) if w == "implements") {
                    let word = self.bump();
                    let target = self.type_expr()?;
                    decl.relation = Some(Relation {
                        span: word.span.to(target.span),
                        word: Ident {
                            name: "implements".into(),
                            span: word.span,
                        },
                        target,
                        more: Vec::new(),
                    });
                } else {
                    return Err(self.expected("`implements` and a contract after the type"));
                }
            }
            _ => {
                self.expect(&T::LParen, "`(` and the source type after the rule name")?;
                decl.value = Some(self.type_expr()?);
                if !self.eat(&T::RParen) {
                    return Err(self.expected("`)` after the source type"));
                }
            }
        }
        self.colon_or_missing(&format!("after the {noun} header"))?;
        if !self.at(&T::Newline) {
            return Err(self.error_here(format!(
                "the body of a {noun} must start on a new, indented line"
            )));
        }
        self.bump();
        if !self.at(&T::Indent) {
            let span = match self.peek() {
                T::Eof | T::Dedent => Span::point(self.file, self.prev_end),
                _ => self.span(),
            };
            self.error_at(span, format!("expected an indented {noun} body"));
            decl.header_error = true;
            return Ok(());
        }
        self.bump();
        let mut members = Vec::new();
        let nested = self.nested(|p| {
            p.hook_members_until_dedent(&mut members);
            Ok(())
        });
        if nested.is_err() {
            self.skip_rest_of_block();
        }
        if let Some(base) = decl
            .value
            .as_ref()
            .filter(|_| decl.head == DeclHead::Posting)
        {
            let base = &self.src[base.span.start..base.span.end];
            for m in &members {
                if let Member::Field(f) = m {
                    self.diags.push(
                        Diagnostic::error(
                            f.span,
                            format!("`{}` wraps one `{base}`, so it can't declare fields", decl.name.name),
                        )
                        .with_note("the wrapped value is `.value`; for more fields, declare a record with its fields in the body"),
                    );
                }
            }
            members.retain(|m| !matches!(m, Member::Field(_)));
        }
        decl.members = members;
        Ok(())
    }

    /// Constants and hooks until the `Dedent` closing the body, which is
    /// consumed.
    pub(crate) fn hook_members_until_dedent(&mut self, members: &mut Vec<Member>) {
        let in_contract = self.hooks == HookCtx::Contract;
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
                    self.hook_members_until_dedent(members);
                }
                T::Def => {
                    if let Some(d) = self.def(DeclHead::Def, true) {
                        members.push(Member::Decl(d));
                    }
                }
                T::Name(_) if in_contract && self.peek_nth(1) == &T::Colon => {
                    if let Some(f) = self.field() {
                        members.push(Member::Field(f));
                    }
                }
                T::Name(_) if !in_contract && self.peek_nth(1) == &T::Assign => {
                    if let Some(c) = self.constant() {
                        members.push(Member::Const(c));
                    }
                }
                T::Reserved(w) => {
                    let span = self.span();
                    self.error_at(span, reserved_message(w));
                    self.skip_stmt();
                }
                _ => {
                    let _ = self.error_here(if in_contract {
                        "expected a required constant (`id: str`) or a hook (`def`) in the contract body"
                    } else {
                        "expected a constant (`id = \"...\"`) or a hook (`def`) in the body"
                    });
                    self.skip_stmt();
                }
            }
        }
    }

    /// `name = expr`, through the end of the line.
    pub(crate) fn constant(&mut self) -> Option<Const> {
        let T::Name(n) = self.peek().clone() else {
            unreachable!("constant() is called at a name");
        };
        let t = self.bump();
        let name = Ident {
            name: n,
            span: t.span,
        };
        self.bump(); // `=`
        let at = self.span().start;
        let value = match self.expr() {
            Ok(e) => e,
            Err(Recover) => {
                self.skip_stmt();
                let value = self.error_expr(at);
                let span = self.since(name.span.start);
                return Some(Const { name, value, span });
            }
        };
        let span = self.since(name.span.start);
        if self.line_end().is_err() {
            self.skip_stmt();
        }
        Some(Const { name, value, span })
    }
}
