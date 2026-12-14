use crate::driver::span::Span;

/// A name on an import line.
#[derive(Clone, Debug, PartialEq)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

/// A dotted module path: `ledger.rules`.
#[derive(Clone, Debug, PartialEq)]
pub struct ModPath {
    pub parts: Vec<Ident>,
    pub span: Span,
}

impl ModPath {
    /// `ledger.rules`
    pub fn dotted(&self) -> String {
        self.parts
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join(".")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ImportKind {
    /// `import ledger.rules`
    Module(ModPath),
    /// `from ledger.rules import a, b`
    From { path: ModPath, names: Vec<Ident> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Import {
    pub kind: ImportKind,
    pub span: Span,
}
