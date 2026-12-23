//! Every kind of syntax node, written once. `syntax!` turns it into `Kind`,
//! a typed view per kind and per category, builders, and the slot table
//! that `validate` and the Ouro `Kind` section are made from.

use super::KindInfo;

macro_rules! syntax {
    (
        kinds { $( $K:ident $wire:literal $text:tt { $($slots:tt)* } )* }
        decls [ $( $D:ident $dwire:literal ),* $(,)? ] $dslots:tt
        categories { $( $C:ident $desc:literal : $([$Sub:ident])* $($CK:ident)* ; )* }
    ) => {
        /// What a node is. The names are the Ouro `Kind` cases.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u16)]
        pub enum Kind { $($K,)* $($D,)* }

        impl Kind {
            pub const ALL: &'static [Kind] = &[$(Kind::$K,)* $(Kind::$D,)*];

            /// The name in JSON and in the Ouro `Kind` section's comments.
            pub fn name(self) -> &'static str {
                match self { $(Kind::$K => $wire,)* $(Kind::$D => $dwire,)* }
            }

            /// The Ouro `Kind` case.
            pub fn case(self) -> &'static str {
                match self { $(Kind::$K => stringify!($K),)* $(Kind::$D => stringify!($D),)* }
            }

            pub fn from_name(name: &str) -> Option<Kind> {
                match name { $($wire => Some(Kind::$K),)* $($dwire => Some(Kind::$D),)* _ => None }
            }

            pub fn info(self) -> &'static KindInfo {
                match self { $(Kind::$K => &view::$K::INFO,)* $(Kind::$D => &view::$D::INFO,)* }
            }

            /// Whether this is a declaration: a `def`, `record`, ... or a use.
            pub fn is_decl(self) -> bool {
                matches!(self, $(Kind::$D)|*)
            }
        }

        /// Typed views of nodes: one per kind, and one enum per category.
        #[allow(clippy::too_many_arguments, clippy::new_ret_no_self, clippy::vec_init_then_push)]
        pub mod view {
            use super::super::{Card, KindInfo, Node, Slot, Span, View};
            use super::Kind;

            $( syntax!(@view $K $wire $text { $($slots)* }); )*
            $( syntax!(@view $D $dwire none $dslots); )*
            $( syntax!(@category $C $desc [$($Sub)*] [$($CK)*]); )*
            syntax!(@decl_parts $dslots);

            /// Any node: a slot that holds whatever the protocol carries.
            #[derive(Clone, Copy, Debug)]
            pub struct Any<'a>(pub &'a Node);

            impl<'a> View<'a> for Any<'a> {
                const DESC: &'static str = "a node";
                fn of(n: &'a Node) -> Self {
                    Any(n)
                }
                fn accepts(_: Kind) -> bool {
                    true
                }
            }

            impl<'a> Any<'a> {
                pub fn node(&self) -> &'a Node {
                    self.0
                }
            }
        }
    };

    (@view $K:ident $wire:literal $text:tt { $($slots:tt)* }) => {
        #[derive(Clone, Copy, Debug)]
        pub struct $K<'a>(pub &'a Node);

        impl<'a> View<'a> for $K<'a> {
            const DESC: &'static str = concat!("a node of kind `", $wire, "`");
            fn of(n: &'a Node) -> Self {
                debug_assert_eq!(n.kind, Kind::$K);
                $K(n)
            }
            fn accepts(k: Kind) -> bool {
                k == Kind::$K
            }
        }

        impl<'a> $K<'a> {
            pub const INFO: KindInfo = KindInfo {
                kind: Kind::$K,
                text: syntax!(@text $text),
                slots: syntax!(@slots [] $($slots)*),
            };

            pub fn node(&self) -> &'a Node {
                self.0
            }

            pub fn span(&self) -> Span {
                self.0.span
            }

            pub fn text(&self) -> &'a str {
                &self.0.text
            }

            syntax!(@acc before (0usize); $($slots)*);
            syntax!(@build $K $text { $($slots)* });
        }
    };

    (@decl_parts { $($slots:tt)* }) => {
        /// The slots every declaration kind shares, whichever kind it is.
        #[derive(Clone, Copy, Debug)]
        pub struct DeclParts<'a>(pub &'a Node);

        impl<'a> DeclParts<'a> {
            pub fn node(&self) -> &'a Node {
                self.0
            }

            pub fn span(&self) -> Span {
                self.0.span
            }

            syntax!(@acc before (0usize); $($slots)*);
        }

        syntax!(@new_decl { $($slots)* });
    };

    (@new_decl { $($s:ident : $card:ident $T:ident),* $(,)? }) => {
        /// A declaration of `kind`, which must be a declaration kind.
        pub fn new_decl(kind: Kind, span: Span, $($s: syntax!(@ptype $card)),*) -> Node {
            debug_assert!(kind.is_decl());
            let mut c: Vec<Node> = Vec::new();
            $( syntax!(@push c span $card $s); )*
            Node::new(kind, "", c, span)
        }
    };

    (@text none) => { None };
    (@text $t:literal) => { Some($t) };

    (@slots [$($done:expr,)*]) => { &[$($done,)*] };
    (@slots [$($done:expr,)*] $s:ident : $card:ident $T:ident $(, $($rest:tt)*)?) => {
        syntax!(@slots [$($done,)* Slot {
            name: stringify!($s),
            card: syntax!(@card $card),
            accepts: <$T<'static> as View<'static>>::accepts,
            desc: <$T<'static> as View<'static>>::DESC,
        },] $($($rest)*)?)
    };

    (@card one) => { Card::One };
    (@card opt) => { Card::Opt };
    (@card many) => { Card::Many };

    (@count) => { 0usize };
    (@count $s:ident : $card:ident $T:ident $(, $($rest:tt)*)?) => {
        1usize + syntax!(@count $($($rest)*)?)
    };

    (@acc $mode:ident ($i:expr);) => {};
    (@acc before ($i:expr); $s:ident : one $T:ident $(, $($rest:tt)*)?) => {
        pub fn $s(&self) -> $T<'a> {
            <$T<'a> as View<'a>>::of(&self.0.children[$i])
        }
        syntax!(@acc before ($i + 1); $($($rest)*)?);
    };
    (@acc before ($i:expr); $s:ident : opt $T:ident $(, $($rest:tt)*)?) => {
        pub fn $s(&self) -> Option<$T<'a>> {
            let c = &self.0.children[$i];
            (c.kind != Kind::Absent).then(|| <$T<'a> as View<'a>>::of(c))
        }
        syntax!(@acc before ($i + 1); $($($rest)*)?);
    };
    (@acc before ($i:expr); $s:ident : many $T:ident $(, $($rest:tt)*)?) => {
        pub fn $s(
            &self,
        ) -> impl ExactSizeIterator<Item = $T<'a>> + DoubleEndedIterator + Clone + 'a {
            let end = self.0.children.len() - syntax!(@count $($($rest)*)?);
            self.0.children[$i..end].iter().map(<$T<'a> as View<'a>>::of)
        }
        syntax!(@acc after (0usize); $($($rest)*)?);
    };
    (@acc after ($i:expr); $s:ident : one $T:ident $(, $($rest:tt)*)?) => {
        pub fn $s(&self) -> $T<'a> {
            let i = self.0.children.len() - 1 - syntax!(@count $($($rest)*)?);
            <$T<'a> as View<'a>>::of(&self.0.children[i])
        }
        syntax!(@acc after ($i); $($($rest)*)?);
    };
    (@acc after ($i:expr); $s:ident : opt $T:ident $(, $($rest:tt)*)?) => {
        pub fn $s(&self) -> Option<$T<'a>> {
            let i = self.0.children.len() - 1 - syntax!(@count $($($rest)*)?);
            let c = &self.0.children[i];
            (c.kind != Kind::Absent).then(|| <$T<'a> as View<'a>>::of(c))
        }
        syntax!(@acc after ($i); $($($rest)*)?);
    };

    (@build $K:ident none { $($s:ident : $card:ident $T:ident),* $(,)? }) => {
        pub fn new(span: Span, $($s: syntax!(@ptype $card)),*) -> Node {
            #[allow(unused_mut)]
            let mut c: Vec<Node> = Vec::new();
            $( syntax!(@push c span $card $s); )*
            Node::new(Kind::$K, "", c, span)
        }
    };
    (@build $K:ident $t:literal { $($s:ident : $card:ident $T:ident),* $(,)? }) => {
        pub fn new(span: Span, text: &str, $($s: syntax!(@ptype $card)),*) -> Node {
            #[allow(unused_mut)]
            let mut c: Vec<Node> = Vec::new();
            $( syntax!(@push c span $card $s); )*
            Node::new(Kind::$K, text, c, span)
        }
    };

    (@ptype one) => { Node };
    (@ptype opt) => { Option<Node> };
    (@ptype many) => { Vec<Node> };

    (@push $c:ident $span:ident one $s:ident) => { $c.push($s) };
    (@push $c:ident $span:ident opt $s:ident) => {
        $c.push($s.unwrap_or_else(|| Node::absent($span)))
    };
    (@push $c:ident $span:ident many $s:ident) => { $c.extend($s) };

    (@category $C:ident $desc:literal [$($Sub:ident)*] [$($CK:ident)*]) => {
        #[derive(Clone, Copy, Debug)]
        pub enum $C<'a> {
            $($Sub($Sub<'a>),)*
            $($CK($CK<'a>),)*
        }

        impl<'a> View<'a> for $C<'a> {
            const DESC: &'static str = $desc;
            fn of(n: &'a Node) -> Self {
                $(
                    if <$Sub<'a> as View<'a>>::accepts(n.kind) {
                        return $C::$Sub(<$Sub<'a> as View<'a>>::of(n));
                    }
                )*
                match n.kind {
                    $(Kind::$CK => $C::$CK($CK(n)),)*
                    k => panic!("a `{}` node where {} goes", k.name(), $desc),
                }
            }
            fn accepts(k: Kind) -> bool {
                $(<$Sub<'static> as View<'static>>::accepts(k) ||)* matches!(k, $(Kind::$CK)|*)
            }
        }

        impl<'a> $C<'a> {
            pub fn node(&self) -> &'a Node {
                match self {
                    $($C::$Sub(x) => x.node(),)*
                    $($C::$CK(x) => x.0,)*
                }
            }

            pub fn span(&self) -> Span {
                self.node().span
            }
        }
    };
}

syntax! {
    kinds {
        // Parts every category uses.
        Absent "absent" none {}
        Error "error" "the message" { target: opt Any }
        Name "name" "the name" {}
        Keyword "keyword" "the word" {}
        Op "op" "the operator" {}
        Doc "doc" "the docstring" {}
        Lends "lends" none {}
        Private "private" none {}
        Extern "extern" none {}
        Stub "stub" none {}
        HasDefault "default" none {}
        Parens "parens" none {}
        Broken "broken" none {}
        Splice "splice" none {}
        Discard "discard" none {}
        PlainStr "$str" "the string" {}

        // Lists.
        Stmts "stmts" none { items: many Stmt }
        Decls "decls" none { items: many Member }
        Block "block" none { stmts: many Stmt }
        Params "params" none { items: many ParamItem }
        Tparams "tparams" none { items: many Tparam }
        Types "types" none { items: many TypeExpr }
        Members "members" none { items: many Member }
        Variants "variants" none { items: many Variant }
        Fields "fields" none { items: many Field }
        Pargs "pargs" none { items: many Parg }
        Patterns "patterns" none { items: many Pattern }
        Args "args" none { items: many Expr }
        Targets "targets" none { items: many Target }

        // Expressions.
        Int "int" "the value" {}
        Float "float" "the value" {}
        Str "str" "the value" {}
        Bool "bool" "True or False" {}
        NoneLit "none" none {}
        Fstr "fstr" none { parts: many FstrPart }
        FstrLit "fstr_lit" "the text" {}
        FstrExpr "fstr_expr" none { expr: one Expr, spec: opt Spec }
        Spec "spec" "align;zero;width;grouping;precision" {}
        Call "call" none { func: one Expr, args: many Arg }
        Arg "arg" none { name: opt Name, value: one Expr }
        Attr "attr" none { base: one Expr, name: one Name }
        Index "index" none { base: one Expr, index: one Expr }
        Slice "slice" none { base: one Expr, lo: opt Expr, hi: opt Expr }
        Paren "paren" none { inner: one Expr }
        Unary "unary" none { op: one Op, operand: one Expr }
        Binary "binary" none { lhs: one Expr, op: one Op, rhs: one Expr }
        List "list" none { items: many Expr }
        Tuple "tuple" none { items: many Expr }
        Spread "spread" none { inner: one Expr }
        Comp "comp" none { elem: one Expr, clauses: many Clause }
        CompFor "comp_for" none { target: one Target, iter: one Expr }
        CompIf "comp_if" none { cond: one Expr }
        Dict "dict" none { items: many Expr }
        DictComp "dict_comp" none { elem: one Expr, clauses: many Clause }
        Cond "cond" none { then: one Expr, cond: one Expr, otherwise: one Expr }
        Lambda "lambda" none {
            kw: opt Keyword, params: one Params, ret: opt TypeExpr, body: one Expr
        }
        Hole "hole" "the hole's number" {}
        Quote "quote" none { kw: opt Keyword, body: one QuoteBody, holes: many QuoteHole }
        QuoteHole "quote_hole" none { splice: opt Splice, expr: one Expr }
        ErrorExpr "error_expr" none {}

        // Types.
        TName "t_name" none { name: one Name, args: many TypeExpr }
        TNone "t_none" none {}
        TUnion "t_union" none { members: many TypeExpr }
        TFn "t_fn" none {
            params: one Types, ret: one TypeExpr, lends: opt Lends, raises: opt Raises
        }
        TParen "t_paren" none { inner: one TypeExpr }
        TParam "t_param" none { name: one Name, ty: one TypeExpr, default: opt HasDefault }
        THole "t_hole" "the hole's number" {}
        TError "t_error" none {}
        Raises "raises" none { types: many TypeExpr }

        // Statements.
        Let "let" none {
            target: one Target, ty: opt TypeExpr, value: one Expr, except: opt Except
        }
        Except "except" none { binding: opt Name, block: one Block }
        Return "return" none { value: opt Expr }
        If "if" none { branches: many Branch, else_body: opt Block }
        Branch "branch" none { cond: one Expr, body: one Block }
        Pass "pass" none {}
        ExprStmt "expr_stmt" none { expr: one Expr }
        Raise "raise" none { value: opt Expr }
        Try "try" none { kw: opt Keyword, body: one Block, arms: many ExceptArm }
        ExceptArm "except_arm" none { pattern: opt Pattern, guard: opt Expr, body: one Block }
        Match "match" none { scrutinee: one Expr, arms: many Arm }
        Case "case" none { pattern: one Pattern, guard: opt Expr, body: one Block }
        Yield "yield" none { kw: opt Keyword, target: opt Target, value: one Expr }
        With "with" none { kw: opt Keyword, call: one Expr, target: one Target, body: one Block }
        StmtError "stmt_error" none {}

        // Patterns.
        PWild "p_wild" none {}
        PBind "p_bind" none { name: one Name }
        PLit "p_lit" none { value: one Literal }
        PNone "p_none" none {}
        PCtor "p_ctor" none { name: one Name, targs: opt Types, args: opt Pargs }
        Parg "parg" none { name: opt Name, pattern: one Pattern }
        POr "p_or" none { alts: many Pattern }
        PAs "p_as" none { pattern: one Pattern, name: one Name }
        PParen "p_paren" none { inner: one Pattern }
        PTuple "p_tuple" none { items: many Pattern }
        PList "p_list" none { items: one Patterns, rest: opt Rest }
        Rest "rest" none { name: opt Name }
        PError "p_error" none {}

        // Parts of declarations.
        Field "field" none {
            private: opt Private, name: one Name, ty: one TypeExpr, default: opt Expr, doc: opt Doc
        }
        Const "const" none { name: one Name, value: one Expr }
        Param "param" none { name: one Name, ty: opt TypeExpr, default: opt Expr }
        Tparam "tparam" none { name: one Name, bound: opt TypeExpr }
        Variant "variant" none {
            name: one Name, fields: one Fields, parens: opt Parens, broken: opt Broken
        }
        Implements "implements" none { kw: opt Keyword, targets: many TypeExpr }
        FormHead "form_head" none { word: one Name, path: many Name }

        // The line protocol between the compiler and a macro library.
        Expand "expand" "the macro's name" { items: many Any }
        Reply "result" none { items: many Any }
        Definition "definition" none { items: many Any }
        Pair "pair" none { items: many Any }
        Blame "blame" "the note" { items: many Any }
        Collected "collected" none { items: many Any }
    }

    decls [
        Def "def", Record "record", Property "property", Type "type", Value "value",
        Enum "enum", Contract "contract", Module "module",
        Use "use", Macro "macro", Impl "impl",
    ] {
        head: opt Keyword,
        name: one Name,
        doc: opt Doc,
        tparams: one Tparams,
        params: opt Params,
        ret: opt TypeExpr,
        lends: opt Lends,
        raises: opt Raises,
        implements: opt Implements,
        value: opt TypeExpr,
        init: opt Expr,
        private: opt Private,
        body: opt Block,
        members: one Members,
        variants: one Variants,
        broken: opt Broken,
        form: opt FormHead,
        on: opt Expr,
        args: one Args,
        rest: opt Block,
        derive: opt Name,
        external: opt Extern,
        stub: opt Stub,
    }

    categories {
        Expr "an expression":
            Int Float Str Bool NoneLit Name Fstr Call Attr Index Slice Paren Unary Binary
            List Tuple Spread Comp Dict DictComp Cond Lambda Quote Hole ErrorExpr;
        Stmt "a statement":
            Let Return If Pass ExprStmt Raise Try Match Yield With StmtError;
        TypeExpr "a type": TName TNone TUnion TFn TParen TParam THole TError;
        Pattern "a pattern":
            PWild PBind PLit PNone PCtor POr PAs PParen PTuple PList PError;
        Decl "a declaration":
            Def Record Property Type Value Enum Contract Module Use Macro Impl;
        Member "a declaration or a field": [Decl] Field Const Hole;
        Target "a name, `_` or names to bind": Name Discard Targets Hole;
        Arm "a `case`": Case Hole;
        ParamItem "a parameter": Param Hole;
        Clause "a `for` or `if` clause": CompFor CompIf;
        FstrPart "an f-string part": FstrLit FstrExpr;
        Literal "a literal": Int Float Str Bool;
        QuoteBody "an expression, statements or declarations":
            [Expr] Arg Case Stmts Decls;
    }
}
