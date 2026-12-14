use ouro_rt::syntax::{view as v, Kind, Node};

use super::boundary::{Enc, Expansion};
use super::expand::{name_of, Expander, LibMacro};
use crate::driver::diag::Diagnostic;
use crate::driver::source::PRELUDE_FILE;
use crate::driver::span::Span;

/// The contracts a record or enum says it implements.
pub(crate) fn implemented(d: &Node) -> &[Node] {
    let i = d.part("implements");
    if i.is_absent() {
        return &[];
    }
    i.parts("targets")
}

/// The name a type names: `list` of `list[int]`; `None` for other types.
pub(crate) fn type_name(t: &Node) -> Option<&str> {
    (t.kind == Kind::TName).then(|| &*t.part("name").text)
}

/// Add `m` to the members of declaration `d`.
pub(crate) fn push_member(d: &mut Node, m: Node) {
    let members = d.part_mut("members");
    let mut ms = members.parts("items").to_vec();
    ms.push(m);
    members.set_parts("items", ms);
}

/// Whether `d` has a method named `name`.
pub(crate) fn has_method(d: &Node, name: &str) -> bool {
    d.part("members")
        .parts("items")
        .iter()
        .any(|x| x.kind.is_decl() && name_of(x) == name)
}

impl Expander<'_> {
    fn macro_in(&self, m: usize, name: &str) -> Option<LibMacro> {
        self.lib_macro(m, name).or_else(|| {
            let shipped = self.infos[m].file == PRELUDE_FILE || self.infos[m].library;
            (shipped && ouro_builtins::has_macro(name)).then_some(LibMacro {
                module: m,
                file: self.infos[m].file,
                builtin: true,
            })
        })
    }

    fn derive_of(&self, contract: &str) -> Option<(Node, LibMacro)> {
        let m = self.cur;
        [Some(m), self.imported_from(m, contract), self.prelude]
            .into_iter()
            .flatten()
            .find_map(|t| {
                let d = self.originals[t]
                    .iter()
                    .find(|d| d.kind == Kind::Contract && name_of(d) == contract)?;
                let word = d.part("derive");
                if word.is_absent() {
                    return None;
                }
                let lib = self.macro_in(t, &word.text)?;
                Some((word.clone(), lib))
            })
    }

    pub(crate) fn derive(&mut self, decls: &mut [Node]) {
        let own: Vec<(Node, usize)> = decls
            .iter()
            .filter(|d| d.kind == Kind::Contract && !d.part("derive").is_absent())
            .filter_map(|d| {
                let w = d.part("derive");
                let lib = self.macro_in(self.cur, &w.text)?;
                (!lib.builtin).then(|| (w.clone(), lib.module))
            })
            .collect();
        for (w, module) in own {
            self.macro_uses.push((w.span, module, w.text.to_string()));
        }
        for i in 0..decls.len() {
            if !matches!(decls[i].kind, Kind::Record | Kind::Enum) {
                continue;
            }
            for target in implemented(&decls[i]).to_vec() {
                let Some(name) = type_name(&target) else {
                    continue;
                };
                let no_args = target.parts("args").is_empty();
                let Some((word, lib)) = self.derive_of(name).filter(|_| no_args) else {
                    continue;
                };
                let made = self.run_derive(decls, i, &word, &lib, target.span);
                for mut m in made {
                    self_to_type(&mut m, &decls[i]);
                    if !has_method(&decls[i], name_of(&m)) {
                        push_member(&mut decls[i], m);
                    }
                }
            }
        }
    }

    fn run_derive(
        &mut self,
        decls: &[Node],
        i: usize,
        word: &Node,
        lib: &LibMacro,
        at: Span,
    ) -> Vec<Node> {
        let ty = name_of(&decls[i]).to_string();
        let name = |t: &str| Node::leaf(Kind::Name, t, at);
        let u = v::new_decl(
            Kind::Use,
            at,
            Some(Node::leaf(Kind::Keyword, "use", at)),
            name(&ty),
            None,
            v::Tparams::new(at, Vec::new()),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            v::Members::new(at, Vec::new()),
            v::Variants::new(at, Vec::new()),
            None,
            Some(v::FormHead::new(at, name("derive"), vec![word.clone()])),
            Some(name(&ty)),
            v::Args::new(at, Vec::new()),
            None,
            None,
            None,
            None,
        );
        let mut enc = Enc::user();
        let node = enc.wire(&u);
        self.done.push(decls.to_vec());
        let errors = self.diags.len();
        let ran = self.run_lib(lib, &word.text, node, &mut enc, at);
        self.done.pop();
        let Some(ran) = ran else {
            self.derive_failed.insert(ty);
            return Vec::new();
        };
        let x = Expansion {
            macro_name: word.text.to_string(),
            code: None,
            at_use: None,
            op_span: None,
            contract: false,
        };
        let made = self.decode(
            &enc,
            at,
            x,
            (!lib.builtin || lib.file != PRELUDE_FILE).then_some(lib.file),
            ran,
            |dec, n| dec.decls(n),
        );
        if self.diags.len() > errors {
            self.derive_failed.insert(ty);
        }
        let (defs, others): (Vec<Node>, Vec<Node>) =
            made.into_iter().partition(|d| d.kind == Kind::Def);
        for d in others {
            self.diags.push(Diagnostic::error(
                d.span,
                format!("the derive macro `{}` returns `def`s only", word.text),
            ));
        }
        defs
    }
}

/// `Self` in a made method's parameter and return types: the type it is for.
fn self_to_type(def: &mut Node, ty: &Node) {
    let ps = def.part_mut("params");
    if !ps.is_absent() {
        for p in ps.parts_mut("items") {
            if p.kind == Kind::Param && !p.part("ty").is_absent() {
                self_in(p.part_mut("ty"), ty);
            }
        }
    }
    if !def.part("ret").is_absent() {
        self_in(def.part_mut("ret"), ty);
    }
}

fn self_in(t: &mut Node, ty: &Node) {
    if t.children.is_empty() {
        return;
    }
    if type_name(t) == Some("Self") && t.parts("args").is_empty() {
        let at = ty.part("name").span;
        let named = |n: &str| v::TName::new(at, Node::leaf(Kind::Name, n, at), Vec::new());
        let targs = ty
            .part("tparams")
            .parts("items")
            .iter()
            .map(|p| named(&p.part("name").text))
            .collect();
        *t = v::TName::new(at, Node::leaf(Kind::Name, name_of(ty), at), targs);
        return;
    }
    for c in std::sync::Arc::make_mut(&mut t.children) {
        self_in(c, ty);
    }
}
