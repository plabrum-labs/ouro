//! The untyped syntax tree. Every node carries a [`Span`].
//!
//! Comments are not stored here; they live in the lexer's side table
//! ([`crate::pipeline::lexer::Comment`]).

use crate::driver::span::Span;

pub mod lift;
pub mod lower;
#[cfg(test)]
pub(crate) mod tests;

#[derive(Clone, Debug, PartialEq)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

/// One parsed file.
#[derive(Clone, Debug, PartialEq)]
pub struct Module {
    /// `import` and `from ... import` lines, in source order.
    pub imports: Vec<Import>,
    pub decls: Vec<Decl>,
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

/// The head word of a declaration. The generic [`Decl`] shape lets every
/// head reuse the same node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeclHead {
    /// `def f(params) -> T:` + block (a function, or a method in a record).
    Def,
    /// `record R:` / `record R implements Eq:` + members, or a record
    /// that wraps one value: `record R(Base)`, with an optional body of
    /// methods and properties (the base is in `value`).
    Record,
    /// `property p(self) -> T:` + block, inside a record.
    Property,
    /// `type A = T`
    Type,
    /// An immutable top-level binding `name = expr` / `name: T = expr`
    /// (annotation in `ret`, initializer in `init`).
    Value,
    /// `enum E:` / `enum E implements Eq:` + variants.
    Enum,
    /// `contract C[T]:` + required constants (`Field`s), required hooks
    /// (`def` without a body) and default hooks (`def` with a body).
    Contract,
    /// `module X implements C[Arg]:` + constants (`Const`s) and hooks.
    Module,
    /// `posting X(Source):` + constants and hooks. The source type is in
    /// `value`; hook signatures may be left out.
    Posting,
    /// `<word> a.b(params) -> T raises E:` + optional block: a form from a
    /// library (`group`, `detail`, `listing`, `action`). Whether the word is
    /// a real form is decided later; the word and path are in `form`.
    /// A use of a macro has this head too (`shout hello on x: ...`); the
    /// expand stage replaces it with what the macro returns.
    Form,
    /// `macro name(use: Use) -> Syntax:` + block: a macro, run at compile
    /// time by the modules that import it.
    Macro,
    /// `[T, V: C] Field[T, V] implements Gt[V, R]:` + hooks: an
    /// implementation of a contract for a type declared elsewhere. The type
    /// is in `value`, the contract in `relation`, the parameters in
    /// `type_params`; the name is the header's text.
    Impl,
    /// `{x}` or `{..xs}` on a line of its own in a quote's declarations or
    /// in a record's members: the declarations it stands for. The name is
    /// `{i}`.
    Hole,
}

impl DeclHead {
    pub fn as_str(self) -> &'static str {
        match self {
            DeclHead::Def => "def",
            DeclHead::Record => "record",
            DeclHead::Property => "property",
            DeclHead::Type => "type",
            DeclHead::Value => "value",
            DeclHead::Enum => "enum",
            DeclHead::Contract => "contract",
            DeclHead::Module => "module",
            DeclHead::Posting => "posting",
            DeclHead::Form => "form",
            DeclHead::Macro => "macro",
            DeclHead::Impl => "implements",
            DeclHead::Hole => "hole",
        }
    }
}

/// Every declaration shares one header shape:
///
/// ```text
/// <head> Name[TypeParams](params) -> Type:
/// <head> Name[TypeParams] <relation> Target:
/// <head> Name[TypeParams]:
/// <head> Name(Type) <relation> Target:          # record wrapping a value
/// <head> Name = Type                            # type
/// ```
/// A `"""..."""` docstring on a record or a field.
#[derive(Clone, Debug, PartialEq)]
pub struct DocString {
    pub text: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Decl {
    pub head: DeclHead,
    pub head_span: Span,
    pub name: Ident,
    /// The docstring on the first line of a record body.
    pub doc: Option<DocString>,
    /// Always empty in v0.
    pub type_params: Vec<TypeParam>,
    /// `None` for heads that take no parameter list.
    pub params: Option<Vec<Param>>,
    pub ret: Option<TypeExpr>,
    /// `lends` after the return type: the function yields once and then cleans up.
    pub lends: Option<Span>,
    /// `raises E1 | E2` after the return type.
    pub raises: Option<Raises>,
    /// `implements Eq` on a record.
    pub relation: Option<Relation>,
    /// The `Type` of `record R(Type)` and `type A = Type`.
    pub value: Option<TypeExpr>,
    /// The initializer of a top-level value.
    pub init: Option<Expr>,
    /// The `private` keyword, if the declaration has it.
    pub private: Option<Span>,
    /// The statements of a `def` or `property`. `None` when the header was
    /// too broken to find the body (a syntax error has been reported; later
    /// stages should treat the declaration as existing with an unknown
    /// signature and report nothing more about it), and for heads without a
    /// statement body (`record`, `type`).
    pub body: Option<Block>,
    /// The fields, methods and properties of a `record`, in source order.
    pub members: Vec<Member>,
    /// The variants of an `enum`, in source order.
    pub variants: Vec<Variant>,
    /// Whether a syntax error was reported in the header. Signature parts
    /// that could not be parsed are `TypeExprKind::Error` or missing.
    pub header_error: bool,
    /// The head word and dotted name of a [`DeclHead::Form`]. `name` is
    /// the whole path joined with dots, spanning all of it.
    pub form: Option<FormHead>,
    /// The `x` of a macro use `word name on x`.
    pub on: Option<Expr>,
    /// The macro of `contract C(derive=m):`.
    pub derive: Option<Ident>,
    /// The `extern` of `extern def f(...) -> T`: a runtime function with this
    /// signature, and no body.
    pub external: Option<Span>,
    /// The `...` of `def f() -> T: ...`: declared, not written yet. Nothing
    /// may call it.
    pub stub: Option<Span>,
    pub span: Span,
}

impl Decl {
    pub fn empty(head: DeclHead, head_span: Span, name: Ident) -> Decl {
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
}

/// The head of a form: `action posts.delete(...)`.
#[derive(Clone, Debug, PartialEq)]
pub struct FormHead {
    /// `action`
    pub word: Ident,
    /// `posts.delete`
    pub path: ModPath,
}

/// `raises E1 | E2`: the error types a function can raise.
#[derive(Clone, Debug, PartialEq)]
pub struct Raises {
    pub types: Vec<TypeExpr>,
    /// From the `raises` keyword to the last type.
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeParam {
    pub name: Ident,
    pub bound: Option<TypeExpr>,
    pub span: Span,
}

/// `implements Eq`, `implements PostingRule[Invoice]`, `implements Eq, Show`
#[derive(Clone, Debug, PartialEq)]
pub struct Relation {
    pub word: Ident,
    pub target: TypeExpr,
    /// The contracts after the first, in `implements Eq, Show` (only
    /// contracts for types may be combined).
    pub more: Vec<TypeExpr>,
    pub span: Span,
}

impl Relation {
    pub fn targets(&self) -> impl Iterator<Item = &TypeExpr> {
        std::iter::once(&self.target).chain(&self.more)
    }
}

/// A member of a record body. (Records have few members, so the size
/// difference between the variants doesn't matter.)
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum Member {
    Field(Field),
    /// A method (`def`) or a property (`property`); in a contract, module or
    /// posting, a hook.
    Decl(Decl),
    /// `name = value` in a `module` or `posting`: a contract constant.
    Const(Const),
}

/// `id = "invoice_recognition"` in a `module` or `posting` body.
#[derive(Clone, Debug, PartialEq)]
pub struct Const {
    pub name: Ident,
    pub value: Expr,
    pub span: Span,
}

impl Member {
    pub fn span(&self) -> Span {
        match self {
            Member::Field(f) => f.span,
            Member::Decl(d) => d.span,
            Member::Const(c) => c.span,
        }
    }
}

/// A case of an enum: `Empty` or `Circle(radius: float)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    pub name: Ident,
    /// The payload fields (names and types; never defaults). Empty for a
    /// unit case.
    pub fields: Vec<Field>,
    /// Whether the payload was written with parentheses.
    pub parens: bool,
    /// The payload failed to parse (already reported), so what the case
    /// carries is unknown and its uses are not checked against it.
    pub broken: bool,
    pub span: Span,
}

/// `name: Type` or `name: Type = default` in a record.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// The `private` keyword, if the field has it.
    pub private: Option<Span>,
    pub name: Ident,
    pub ty: TypeExpr,
    pub default: Option<Expr>,
    /// The docstring indented under the field.
    pub doc: Option<DocString>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: Ident,
    /// `TypeExprKind::Error` if the annotation was missing or malformed.
    /// `None` only for a method's or property's `self`, which is written
    /// without a type.
    pub ty: Option<TypeExpr>,
    /// `x: T = expr` on a `def`; a form's setting is `x=expr` with no type.
    pub default: Option<Expr>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeExpr {
    pub kind: TypeExprKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeExprKind {
    /// `int`, `str`, `Name[T, ...]` (args empty for a plain name).
    Name {
        name: Ident,
        args: Vec<TypeExpr>,
    },
    /// The `None` type.
    None,
    /// `A | B | ...`, flattened left to right.
    Union(Vec<TypeExpr>),
    /// `fn(A, B) -> R raises E`
    Fn {
        params: Vec<TypeExpr>,
        ret: Box<TypeExpr>,
        /// `lends` after the result type.
        lends: Option<Span>,
        raises: Option<Raises>,
    },
    /// `( T )`, kept so the formatter can preserve parentheses.
    Paren(Box<TypeExpr>),
    /// `name: T` or `name: T = ...`: a parameter of a function type, found
    /// only in `Fn`'s `params`.
    Param {
        name: Ident,
        ty: Box<TypeExpr>,
        default: Option<Span>,
    },
    /// `{t}` or `{..ts}` inside a `quote:`: hole `.0` of the innermost quote.
    Hole(usize),
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

impl Stmt {
    /// Whether the statement ends with a lone name: when more indented
    /// lines follow, most likely a half-typed one.
    pub fn ends_with_name(&self) -> bool {
        let e = match &self.kind {
            StmtKind::Let { value, .. } => value,
            StmtKind::Return(Some(e)) | StmtKind::Expr(e) | StmtKind::Raise(Some(e)) => e,
            _ => return false,
        };
        matches!(e.kind, ExprKind::Name(_))
    }

    /// Make the expression this statement ends with an error node, keeping
    /// any name it binds. Used when the code after it shows the line was
    /// cut off, so what it says is not to be believed.
    pub fn forget_expression(&mut self) {
        let e = match &mut self.kind {
            StmtKind::Let { value, .. } => value,
            StmtKind::Return(Some(e)) | StmtKind::Expr(e) | StmtKind::Raise(Some(e)) => e,
            StmtKind::Return(none) => {
                *none = Some(Expr {
                    kind: ExprKind::Error,
                    span: self.span,
                });
                return;
            }
            _ => return,
        };
        e.kind = ExprKind::Error;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BindTarget {
    Name(Ident),
    /// `_ = e`
    Discard(Span),
    /// `a, b = e`: names and `_` only, so taking the tuple apart can't fail.
    Tuple(Vec<BindTarget>, Span),
}

impl BindTarget {
    pub fn span(&self) -> Span {
        match self {
            BindTarget::Name(n) => n.span,
            BindTarget::Discard(s) | BindTarget::Tuple(_, s) => *s,
        }
    }

    /// The names this target binds, left to right.
    pub fn idents(&self) -> Vec<&Ident> {
        match self {
            BindTarget::Name(n) => vec![n],
            BindTarget::Discard(_) => Vec::new(),
            BindTarget::Tuple(items, _) => items.iter().flat_map(BindTarget::idents).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CondBlock {
    pub cond: Expr,
    pub body: Block,
    /// From the `if`/`elif` keyword to the end of the body.
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StmtKind {
    /// `x = e`, `x: T = e`, `_ = e`
    Let {
        target: BindTarget,
        ty: Option<TypeExpr>,
        value: Expr,
        /// `x = e except err: block` / `x = e except: block`
        except: Option<Box<Except>>,
    },
    Return(Option<Expr>),
    /// `if`, then each `elif`, in order.
    If {
        branches: Vec<CondBlock>,
        else_body: Option<Block>,
    },
    Pass,
    Expr(Expr),
    /// `raise error`; a bare `raise` re-raises the error being handled.
    Raise(Option<Expr>),
    /// `try:` block with its `except` arms.
    Try {
        body: Block,
        arms: Vec<ExceptArm>,
        try_span: Span,
    },
    /// `match subject:` with its `case` arms.
    Match {
        scrutinee: Expr,
        arms: Vec<MatchArm>,
    },
    /// `yield e`, `name = yield e` or `_ = yield e`: in a lending function.
    Yield {
        target: Option<BindTarget>,
        value: Expr,
        yield_span: Span,
    },
    /// `with f(x) as name:` block: calls a lending function.
    With {
        call: Expr,
        name: BindTarget,
        body: Block,
        with_span: Span,
    },
    /// A statement that failed to parse. Its diagnostic has been reported;
    /// later stages should assume nothing about it (it may or may not
    /// return) and report nothing more.
    Error,
}

/// The `except [name]: block` tail of a binding.
#[derive(Clone, Debug, PartialEq)]
pub struct Except {
    /// The `err` of `except err:`; absent for `except:` (on `T | None`).
    pub binding: Option<Ident>,
    pub block: Block,
    /// From the `except` keyword to the end of the block.
    pub span: Span,
}

/// `except [pattern [if guard]]:` + block, in a `try` statement.
#[derive(Clone, Debug, PartialEq)]
pub struct ExceptArm {
    /// `None` for a bare `except:`, which means `except _:`.
    pub pattern: Option<Pattern>,
    pub guard: Option<Expr>,
    pub body: Block,
    /// From the `except` keyword to the end of the body.
    pub span: Span,
}

/// `case pattern [if guard]:` + block.
#[derive(Clone, Debug, PartialEq)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Block,
    /// From the `case` keyword to the end of the body.
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

/// A literal in a pattern. A negative number is one literal.
#[derive(Clone, Debug, PartialEq)]
pub enum Literal {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
}

/// The `*rest` or `*_` that ends a list pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct ListRest {
    /// `None` for `*_`.
    pub name: Option<Ident>,
    pub span: Span,
}

/// `name` or `name=pattern` inside a constructor pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct PatArg {
    pub name: Option<Ident>,
    pub pat: Pattern,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PatternKind {
    /// `_`
    Wildcard,
    /// A lowercase name: binds the matched value.
    Binding(Ident),
    Literal(Literal),
    /// `None`
    None,
    /// A capitalized name: an enum case or a record, with its sub-patterns.
    /// `args` is `None` when written without parentheses.
    Ctor {
        name: Ident,
        /// `Problem[int]`: type arguments, written only in `except`.
        targs: Option<Vec<TypeExpr>>,
        args: Option<Vec<PatArg>>,
    },
    /// `A | B | ...`, flattened.
    Or(Vec<Pattern>),
    /// `pattern as name`
    As {
        pat: Box<Pattern>,
        name: Ident,
    },
    /// `( pattern )`, kept so the formatter can preserve parentheses.
    Paren(Box<Pattern>),
    /// `(a, b)` or `(a,)`
    Tuple(Vec<Pattern>),
    /// `[]`, `[a, b]`, `[first, *rest]`: `items` are the leading elements
    /// and `rest` the `*rest` that matches whatever is left.
    List {
        items: Vec<Pattern>,
        rest: Option<ListRest>,
    },
    /// A pattern that failed to parse (already reported).
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
    Invert,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    FloorDiv,
    Mod,
    Pow,
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Is,
    IsNot,
    In,
    NotIn,
    And,
    Or,
    BitAnd,
    BitOr,
}

impl BinOp {
    pub fn as_str(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::FloorDiv => "//",
            BinOp::Mod => "%",
            BinOp::Pow => "**",
            BinOp::Eq => "==",
            BinOp::NotEq => "!=",
            BinOp::Lt => "<",
            BinOp::LtEq => "<=",
            BinOp::Gt => ">",
            BinOp::GtEq => ">=",
            BinOp::Is => "is",
            BinOp::IsNot => "is not",
            BinOp::In => "in",
            BinOp::NotIn => "not in",
            BinOp::And => "and",
            BinOp::Or => "or",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
        }
    }

    pub fn is_comparison(self) -> bool {
        matches!(
            self,
            BinOp::Eq
                | BinOp::NotEq
                | BinOp::Lt
                | BinOp::LtEq
                | BinOp::Gt
                | BinOp::GtEq
                | BinOp::Is
                | BinOp::IsNot
                | BinOp::In
                | BinOp::NotIn
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    /// `Some` for a keyword argument `name=value`.
    pub name: Option<Ident>,
    pub value: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FStrPart {
    Lit {
        value: String,
        span: Span,
    },
    /// `{expr}` or `{expr:spec}`.
    Expr(Expr, Option<FormatSpec>),
}

/// The alignment part of a format spec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
}

/// A format spec `[<|>][0][width][,][.Nf]` after the `:` of an f-string
/// placeholder, already checked against that grammar by the lexer.
#[derive(Clone, Debug, PartialEq)]
pub struct FormatSpec {
    pub align: Option<Align>,
    /// `0`: pad with zeros after the sign. Only with a width, and never with
    /// an alignment or `,`.
    pub zero: bool,
    pub width: Option<i64>,
    /// `,`: a comma every three digits.
    pub grouping: bool,
    /// `.Nf`: digits after the decimal point (`float` only, `0..=100`).
    pub precision: Option<u32>,
    /// The spec text, from after the `:` to before the `}`.
    pub span: Span,
}

/// What a comprehension's `for` binds: a name, `_` for nothing, or a tuple
/// of those.
pub type CompTarget = BindTarget;

#[derive(Clone, Debug, PartialEq)]
pub enum CompClause {
    /// `for target in iter`; the span runs from `for` to the end of `iter`.
    For {
        target: CompTarget,
        iter: Expr,
        span: Span,
    },
    /// `if cond`; the span runs from `if` to the end of `cond`.
    If { cond: Expr, span: Span },
}

impl CompClause {
    pub fn span(&self) -> Span {
        match self {
            CompClause::For { span, .. } | CompClause::If { span, .. } => *span,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lambda {
    /// `ty: None` means "inferred". A `_` parameter binds nothing.
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub body: Expr,
    /// The `fn` keyword.
    pub fn_span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Str(String),
    FStr(Vec<FStrPart>),
    Bool(bool),
    None,
    Name(String),
    Call {
        func: Box<Expr>,
        args: Vec<Arg>,
    },
    Field {
        base: Box<Expr>,
        name: Ident,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    /// `xs[lo:hi]`, `xs[lo:]`, `xs[:hi]` on a list or a `str`.
    Slice {
        base: Box<Expr>,
        lo: Option<Box<Expr>>,
        hi: Option<Box<Expr>>,
    },
    /// `( e )`, kept so the formatter can preserve parentheses.
    Paren(Box<Expr>),
    Unary {
        op: UnaryOp,
        op_span: Span,
        operand: Box<Expr>,
    },
    Binary {
        op: BinOp,
        op_span: Span,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// `[a, b, c]`; empty for `[]`.
    List(Vec<Expr>),
    /// `*xs` among a list literal's elements.
    Spread(Box<Expr>),
    /// `(a, b)`: at least two elements.
    Tuple(Vec<Expr>),
    /// `[elem for x in xs if p for y in ys]`. The first clause is always a
    /// `for`. One node, so codegen can emit one iterator chain.
    Comprehension {
        elem: Box<Expr>,
        clauses: Vec<CompClause>,
    },
    /// `{k: v, ...}`; each item is a `Tuple` of the key and the value.
    Dict(Vec<Expr>),
    /// `{k: v for x in xs if p}`; `elem` is a `Tuple` of the key and the value.
    DictComp {
        elem: Box<Expr>,
        clauses: Vec<CompClause>,
    },
    /// `then if cond else otherwise`
    Cond {
        then: Box<Expr>,
        cond: Box<Expr>,
        otherwise: Box<Expr>,
    },
    /// `fn(x, y: T) -> R => body`
    Lambda(Box<Lambda>),
    /// `quote:` + code: the code as a `Syntax` value, in a macro.
    Quote(Box<Quote>),
    /// `{x}` or `{..xs}` inside a `quote:`: hole `.0` of the innermost quote.
    Hole(usize),
    /// An expression that failed to parse (already reported). Later stages
    /// give it an unknown type and report nothing more about it.
    Error,
}

/// `quote:` and the code after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Quote {
    pub body: QuoteBody,
    /// The holes, in source order. An expression hole is
    /// [`ExprKind::Hole`]; a hole in a name (`def {name}():`) is an
    /// [`Ident`] whose name is `{i}`.
    pub holes: Vec<Hole>,
    pub kw_span: Span,
}

/// What a quote holds: one expression on the `quote:` line, or an indented
/// block of statements or of declarations.
#[derive(Clone, Debug, PartialEq)]
pub enum QuoteBody {
    Expr(Expr),
    Arg(Arg),
    Arm(Box<MatchArm>),
    Stmts(Vec<Stmt>),
    /// Declarations, or the fields and holes of a record's body.
    Decls(Vec<Member>),
}

/// `{x}` (one node) or `{..xs}` (a list of nodes spliced in).
#[derive(Clone, Debug, PartialEq)]
pub struct Hole {
    pub expr: Expr,
    pub splice: bool,
    pub span: Span,
}

impl MatchArm {
    /// `{..arms}` in a quote's `match`: the hole it stands for.
    pub fn hole(&self) -> Option<usize> {
        match &self.pattern.kind {
            PatternKind::Ctor {
                name,
                targs: None,
                args: None,
            } if self.body.stmts.is_empty() => ident_hole(&name.name),
            _ => None,
        }
    }
}

/// The hole a name in a quote stands for: `{2}` is hole 2.
pub fn ident_hole(name: &str) -> Option<usize> {
    name.strip_prefix('{')?.strip_suffix('}')?.parse().ok()
}
