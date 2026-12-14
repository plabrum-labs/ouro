use super::*;

impl Parser<'_> {
    // ----- declarations -------------------------------------------------

    pub(super) fn module(&mut self) -> Module {
        let mut decls = Vec::new();
        let mut imports = Vec::new();
        while self.top_item(&mut decls, &mut imports) {}
        Module {
            imports,
            decls,
            span: self.sp(0, self.src.len()),
        }
    }

    /// One top-level item; `false` at the end of the file.
    pub(crate) fn top_item(&mut self, decls: &mut Vec<Decl>, imports: &mut Vec<Import>) -> bool {
        {
            match self.peek().clone() {
                T::Eof => return false,
                T::Reserved(w) if w == "import" || w == "from" => {
                    if let Some(i) = self.import() {
                        imports.push(i);
                    }
                }
                T::Name(w)
                    if w == "private"
                        && matches!(self.peek_nth(1), T::Def | T::Name(_))
                        && !matches!(self.peek_nth(2), T::Eof) =>
                {
                    let kw = self.bump().span;
                    if let Some(mut d) = self.top_decl() {
                        d.private = Some(kw);
                        d.span = kw.to(d.span);
                        decls.push(d);
                    }
                }
                T::Name(_) if matches!(self.peek_nth(1), T::Assign | T::Colon) => {
                    if let Some(d) = self.value_decl() {
                        decls.push(d);
                    }
                }
                T::Newline | T::Dedent => {
                    self.bump();
                }
                T::Def => {
                    if let Some(d) = self.def(DeclHead::Def, false) {
                        decls.push(d);
                    }
                }
                T::Name(w) if w == "extern" && self.peek_nth(1) == &T::Def => {
                    if let Some(d) = self.extern_def() {
                        decls.push(d);
                    }
                }
                T::Name(w) if w == "record" && self.named_next() => {
                    if let Some(d) = self.record() {
                        decls.push(d);
                    }
                }
                T::Name(w) if w == "enum" && self.named_next() => {
                    if let Some(d) = self.enum_decl() {
                        decls.push(d);
                    }
                }
                T::Name(w) if w == "type" && self.named_next() => {
                    if let Some(d) = self.type_decl() {
                        decls.push(d);
                    }
                }
                T::Name(w) if w == "newtype" && matches!(self.peek_nth(1), T::Name(_)) => {
                    self.old_newtype();
                }
                T::Name(w) if w == "property" && matches!(self.peek_nth(1), T::Name(_)) => {
                    let span = self.span();
                    self.error_at(span, "a `property` belongs inside a `record`");
                    self.skip_to_top_level();
                }
                T::Indent => {
                    self.bump();
                    let _ = self.error_here("unexpected indentation");
                    self.skip_to_top_level();
                }
                T::Reserved(w) => {
                    let span = self.span();
                    self.error_at(span, reserved_message(w));
                    self.skip_to_top_level();
                }
                T::For => {
                    let span = self.span();
                    self.error_at(span, reserved_message("for"));
                    self.skip_to_top_level();
                }
                T::Name(w)
                    if matches!(w.as_str(), "contract" | "module" | "posting")
                        && self.named_next() =>
                {
                    if let Some(d) = self.hook_decl() {
                        decls.push(d);
                    }
                }
                T::Name(_) | T::LBracket if self.at_impl_decl() => {
                    if let Some(d) = self.impl_decl() {
                        decls.push(d);
                    }
                }
                T::Name(w) if w == "macro" && self.at_macro_decl() => {
                    if let Some(d) = self.macro_decl() {
                        decls.push(d);
                    }
                }
                T::Name(_) if self.at_macro_use() => {
                    if let Some(d) = self.form_decl() {
                        decls.push(d);
                    }
                }
                _ => {
                    if !self.line_has_lexer_error() {
                        let span = self.span();
                        self.diags.push(
                            Diagnostic::error(span, "expected a declaration (`def`, `record`, `enum` or `type`) at the top level")
                                .with_note("statements belong inside a function, such as `def main() -> None:`"),
                        );
                    }
                    self.skip_to_top_level();
                }
            }
        }
        true
    }

    /// A declaration after `private`.
    pub(super) fn top_decl(&mut self) -> Option<Decl> {
        match self.peek().clone() {
            T::Def => self.def(DeclHead::Def, false),
            T::Name(w) if w == "extern" && self.peek_nth(1) == &T::Def => self.extern_def(),
            T::Name(w) if w == "record" && self.named_next() => self.record(),
            T::Name(w) if w == "type" && self.named_next() => self.type_decl(),
            T::Name(w) if w == "newtype" && matches!(self.peek_nth(1), T::Name(_)) => {
                self.old_newtype();
                None
            }
            T::Name(_) if matches!(self.peek_nth(1), T::Assign | T::Colon) => self.value_decl(),
            _ => {
                let _ = self.expected("a declaration after `private`");
                self.skip_to_top_level();
                None
            }
        }
    }

    /// `name = expr` or `name: T = expr` at the top level.
    pub(super) fn value_decl(&mut self) -> Option<Decl> {
        let start = self.span().start;
        let kind = self.simple_stmt();
        let span = self.since(start);
        match kind {
            StmtKind::Let {
                target: BindTarget::Name(name),
                ty,
                value,
                ..
            } => {
                let mut d = Self::empty_decl(DeclHead::Value, name.span, name);
                d.ret = ty;
                d.init = Some(value);
                d.span = span;
                Some(d)
            }
            StmtKind::Let { .. } => {
                self.error_at(span, "a top-level binding needs a name, not `_`");
                None
            }
            _ => None,
        }
    }

    /// A name follows the head word: a plain one, or a hole in a quote.
    pub(crate) fn named_next(&self) -> bool {
        match self.peek_nth(1) {
            T::Name(_) => true,
            T::LBrace => !self.quotes.is_empty(),
            _ => false,
        }
    }

    /// The name after a declaration's head word, or report `what` missing.
    pub(crate) fn decl_name(&mut self, what: &str) -> Option<Ident> {
        if self.at(&T::LBrace) && !self.quotes.is_empty() {
            let (i, span) = self.hole().ok()?;
            return Some(Ident {
                name: format!("{{{i}}}"),
                span,
            });
        }
        match self.peek().clone() {
            T::Name(n) => {
                let t = self.bump();
                Some(Ident {
                    name: n,
                    span: t.span,
                })
            }
            _ => {
                let _ = self.expected(what);
                None
            }
        }
    }

    /// `[T, U: Eq]` after a declaration name (the `[` is the next token).
    pub(crate) fn type_params(&mut self, decl: &mut Decl) -> PResult<()> {
        self.bump(); // `[`
        loop {
            let T::Name(n) = self.peek().clone() else {
                return Err(self.expected("a type parameter name, as in `[T]`"));
            };
            let t = self.bump();
            let name = Ident {
                name: n,
                span: t.span,
            };
            let bound = if self.eat(&T::Colon) {
                Some(self.type_expr()?)
            } else {
                None
            };
            let span = match &bound {
                Some(b) => name.span.to(b.span),
                None => name.span,
            };
            decl.type_params.push(TypeParam { name, bound, span });
            if self.eat(&T::Comma) {
                if self.at(&T::RBracket) {
                    break;
                }
                continue;
            }
            break;
        }
        if !self.eat(&T::RBracket) {
            return Err(self.expected("`,` or `]` in the type parameters"));
        }
        Ok(())
    }

    pub(crate) fn empty_decl(head: DeclHead, head_span: Span, name: Ident) -> Decl {
        Decl {
            head,
            head_span,
            name,
            doc: None,
            type_params: Vec::new(),
            params: None,
            ret: None,
            lends: None,
            raises: None,
            relation: None,
            value: None,
            init: None,
            private: None,
            body: None,
            members: Vec::new(),
            variants: Vec::new(),
            header_error: false,
            form: None,
            on: None,
            derive: None,
            external: None,
            stub: None,
            span: head_span,
        }
    }

    /// Expect the `:` that opens a block. If it is missing but the next line
    /// is indented, report it once and carry on as if it were there.
    pub(crate) fn colon_or_missing(&mut self, context: &str) -> PResult<bool> {
        self.colon_was_missing = false;
        if self.eat(&T::Colon) {
            return Ok(true);
        }
        if self.at(&T::Newline) && self.peek_nth(1) == &T::Indent {
            let _ = self.error_here(format!("expected `:` {context}"));
            self.colon_was_missing = true;
            return Ok(true);
        }
        Err(self.expected(&format!("`:` {context}")))
    }
}
