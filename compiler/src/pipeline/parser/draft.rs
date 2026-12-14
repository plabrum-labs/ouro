use ouro_rt::syntax::view as v;
use ouro_rt::syntax::{Kind, Node};

use crate::driver::span::Span;

/// A declaration while the parser fills it in, part by part.
pub(crate) struct DeclDraft {
    /// `Kind::Hole` for a hole in a quote's declarations.
    pub kind: Kind,
    pub head_span: Span,
    pub name: Node,
    pub doc: Option<Node>,
    pub tparams: Vec<Node>,
    pub params: Option<Vec<Node>>,
    pub ret: Option<Node>,
    pub lends: Option<Span>,
    pub raises: Option<Node>,
    pub relation: Option<Node>,
    pub value: Option<Node>,
    pub init: Option<Node>,
    pub private: Option<Span>,
    pub body: Option<Node>,
    pub members: Vec<Node>,
    pub variants: Vec<Node>,
    pub header_error: bool,
    pub form: Option<Node>,
    pub on: Option<Node>,
    pub derive: Option<Node>,
    pub external: Option<Span>,
    pub stub: Option<Span>,
    pub span: Span,
}

fn flag(kind: Kind, span: Option<Span>) -> Option<Node> {
    span.map(|s| Node::leaf(kind, "", s))
}

impl DeclDraft {
    pub(crate) fn new(kind: Kind, head_span: Span, name: Node) -> DeclDraft {
        DeclDraft {
            kind,
            head_span,
            name,
            doc: None,
            tparams: Vec::new(),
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

    pub(crate) fn finish(self) -> Node {
        let s = self.span;
        if self.kind == Kind::Hole {
            let i = hole_index(&self.name.text).unwrap_or(0);
            return Node::leaf(Kind::Hole, &i.to_string(), s);
        }
        v::new_decl(
            self.kind,
            s,
            Some(Node::leaf(Kind::Keyword, self.kind.name(), self.head_span)),
            self.name,
            self.doc,
            v::Tparams::new(s, self.tparams),
            self.params.map(|ps| v::Params::new(s, ps)),
            self.ret,
            flag(Kind::Lends, self.lends),
            self.raises,
            self.relation,
            self.value,
            self.init,
            flag(Kind::Private, self.private),
            self.body,
            v::Members::new(s, self.members),
            v::Variants::new(s, self.variants),
            self.header_error.then(|| Node::leaf(Kind::Broken, "", s)),
            self.form,
            self.on,
            v::Args::new(s, Vec::new()),
            None,
            self.derive,
            flag(Kind::Extern, self.external),
            flag(Kind::Stub, self.stub),
        )
    }
}

/// `3` of a hole's name `{3}`.
pub(crate) fn hole_index(text: &str) -> Option<usize> {
    text.strip_prefix('{')?.strip_suffix('}')?.parse().ok()
}
