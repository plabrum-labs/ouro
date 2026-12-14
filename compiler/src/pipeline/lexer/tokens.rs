use super::*;

#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    Name(String),
    Int(i64),
    /// The decimal literal `9223372036854775808` (one more than the largest
    /// `int`). It is only valid directly after a unary `-`, where it spells
    /// the smallest `int`; the parser reports it anywhere else.
    IntMinMagnitude,
    Float(f64),
    Str(String),
    /// A `"""..."""` docstring body.
    DocStr(String),
    FStr(Vec<FStrPiece>),

    // Ouro keywords.
    Def,
    Return,
    If,
    Elif,
    Else,
    Pass,
    And,
    Or,
    Not,
    Is,
    True,
    False,
    None,
    /// `for` and `in` are legal inside comprehensions (v1).
    For,
    In,
    /// `try`, `except`, `raise` and `raises`: typed errors.
    Try,
    Except,
    Raise,
    Raises,
    /// `with` and `yield`: lending and its cleanup.
    With,
    Yield,
    /// `fn`: lambdas and function types.
    Fn,
    /// A Python keyword that Ouro reserves (`while`, `class`, ...). The
    /// parser turns it into a guiding error.
    Reserved(&'static str),

    // Punctuation and operators.
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Colon,
    Dot,
    /// `...`, the body of a function that is declared but not written yet.
    Ellipsis,
    Arrow,
    /// `=>`, between a lambda's parameters and its body.
    FatArrow,
    Assign,
    Plus,
    Minus,
    Star,
    StarStar,
    Slash,
    SlashSlash,
    Percent,
    EqEq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Pipe,
    Amp,
    Tilde,
    /// `+=`, `-=`, ...: lexed specially so the parser can explain that
    /// bindings are immutable. Holds the operator text.
    AugAssign(&'static str),

    Newline,
    Indent,
    Dedent,
    Eof,
    /// A malformed token. Its diagnostic has already been reported.
    Error,
}

/// One piece of an f-string.
#[derive(Clone, Debug, PartialEq)]
pub enum FStrPiece {
    /// Literal text (escapes and `{{`/`}}` already processed) and the span of
    /// its source.
    Lit(String, Span),
    /// An embedded expression: the byte range of its source inside the
    /// braces, and its format spec, if it has a valid one.
    Expr(Span, Option<FormatSpec>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    /// The comment text including the leading `#`.
    pub text: String,
    pub span: Span,
}

#[derive(Debug, Default)]
pub struct LexOutput {
    pub tokens: Vec<Token>,
    pub comments: Vec<Comment>,
    pub diagnostics: Vec<Diagnostic>,
    /// Source ranges that hold the fallout of an unclosed bracket: from the
    /// bracket to where the lexer gave up on it. Parse errors inside one are
    /// consequences of the missing closer.
    pub unclosed: Vec<(usize, usize)>,
}

/// Python keywords that Ouro reserves, plus a few that are Ouro keywords in
/// later milestones.
const RESERVED: &[&str] = &[
    "while", "class", "lambda", "global", "nonlocal", "finally", "del", "assert", "break",
    "continue", "async", "await", "import", "from", "as",
];

pub(super) fn keyword(word: &str) -> Option<TokenKind> {
    Some(match word {
        "def" => TokenKind::Def,
        "return" => TokenKind::Return,
        "if" => TokenKind::If,
        "elif" => TokenKind::Elif,
        "else" => TokenKind::Else,
        "pass" => TokenKind::Pass,
        "and" => TokenKind::And,
        "or" => TokenKind::Or,
        "not" => TokenKind::Not,
        "is" => TokenKind::Is,
        "True" => TokenKind::True,
        "False" => TokenKind::False,
        "None" => TokenKind::None,
        "for" => TokenKind::For,
        "in" => TokenKind::In,
        "try" => TokenKind::Try,
        "except" => TokenKind::Except,
        "raise" => TokenKind::Raise,
        "raises" => TokenKind::Raises,
        "with" => TokenKind::With,
        "yield" => TokenKind::Yield,
        "fn" => TokenKind::Fn,
        _ => {
            return RESERVED
                .iter()
                .find(|&&r| r == word)
                .map(|&r| TokenKind::Reserved(r))
        }
    })
}

/// Keywords that can only start a statement or declaration. Seeing one at the
/// start of a line inside brackets means the bracket was never closed.
pub(super) fn starts_statement_only(word: &str) -> bool {
    matches!(
        word,
        "def" | "return" | "pass" | "elif" | "try" | "except" | "raise" | "with" | "yield"
    ) || RESERVED.contains(&word) && !matches!(word, "await" | "as")
}
