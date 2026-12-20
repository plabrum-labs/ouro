use super::*;

impl Parser<'_> {
    // ----- recovery -----------------------------------------------------

    /// Skip to just past the end of the current line.
    pub(crate) fn skip_line(&mut self) {
        while !matches!(self.peek(), T::Newline | T::Eof) {
            self.bump();
        }
        self.eat(&T::Newline);
    }

    /// Skip the rest of this statement: the rest of its line and any block
    /// indented under it.
    pub(crate) fn skip_stmt(&mut self) {
        self.skip_line();
        if self.at(&T::Indent) {
            let mut depth = 0usize;
            loop {
                match self.peek() {
                    T::Indent => depth += 1,
                    T::Dedent => {
                        depth -= 1;
                        if depth == 0 {
                            self.bump();
                            break;
                        }
                    }
                    T::Eof => break,
                    _ => {}
                }
                self.bump();
            }
        }
    }

    /// If a `:` appears later on this line, skip to it and return true.
    pub(crate) fn skip_to_colon_on_line(&mut self) -> bool {
        let mut i = self.pos;
        while i < self.tokens.len() {
            match self.tokens[i].kind {
                T::Colon => {
                    while self.pos < i {
                        self.bump();
                    }
                    return true;
                }
                T::Newline | T::Eof => return false,
                _ => i += 1,
            }
        }
        false
    }

    /// Whether the current token starts a top-level type declaration
    /// (`record`, `type`, ...: its head word followed by a name).
    pub(super) fn at_type_head(&self) -> bool {
        // `newtype` is no longer a head, but recovery stops there so that
        // each use of it gets its own error.
        matches!(self.peek(), T::Name(w) if TYPE_HEADS.contains(&w.as_str()) || w == "newtype")
            && matches!(self.peek_nth(1), T::Name(_))
    }

    /// `newtype Name = Base` from before distinct types were records:
    /// report it with the record spelling and skip it.
    pub(super) fn old_newtype(&mut self) {
        let span = self.span();
        let name = match self.peek_nth(1) {
            T::Name(n) => n.clone(),
            _ => "Name".into(),
        };
        let base = match (self.peek_nth(2), self.peek_nth(3)) {
            (T::Assign, T::Name(b)) => b.clone(),
            _ => "Base".into(),
        };
        self.diags.push(
            Diagnostic::error(span, "`newtype` isn't a declaration in Ouro").with_note(format!(
                "a distinct type is a record that wraps one value: `record {name}({base})`"
            )),
        );
        self.bump();
        self.skip_to_top_level();
    }

    /// Skip to the next declaration at the start of a top-level line, or the
    /// end of the file.
    pub(crate) fn skip_to_top_level(&mut self) {
        let mut depth = 0usize;
        let mut line_start = false;
        loop {
            match self.peek() {
                T::Eof => return,
                T::Def if depth == 0 && line_start => return,
                T::Reserved(w) if depth == 0 && line_start && (*w == "import" || *w == "from") => {
                    return
                }
                T::Name(w)
                    if depth == 0
                        && line_start
                        && (w == "private" || matches!(self.peek_nth(1), T::Assign | T::Colon)) =>
                {
                    return
                }
                _ if depth == 0 && line_start && self.at_type_head() => return,
                T::Indent => depth += 1,
                T::Dedent => depth = depth.saturating_sub(1),
                _ => {}
            }
            line_start = matches!(self.peek(), T::Newline | T::Dedent)
                || (line_start && self.at(&T::Indent));
            self.bump();
        }
    }
}
