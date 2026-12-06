use crate::driver::diag::Diagnostic;
use crate::pipeline::ast::{Arg, Decl, Expr, Member};
use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::info::{FieldInfo, ParamSig};
use crate::pipeline::sema::typed::CallKind;
use crate::pipeline::sema::types::{DefId, Type};

impl Checker<'_> {
    /// The declaration rules of `implements Json`: every field (and enum
    /// payload field) must be `Json`, and the type can't declare `encode` or
    /// `decode`, which are generated.
    pub(crate) fn check_json(&mut self, id: DefId, decl: &Decl) {
        let name = decl.name.name.clone();
        let mut fields: Vec<FieldInfo> = Vec::new();
        if let Some(info) = self.typed.any_record(id) {
            if info.json.is_none() {
                return;
            }
            if info.base.is_none() {
                fields.extend(info.fields.iter().cloned());
            } else if let Some(base) = info.base.clone() {
                // The wrapped value is the only thing on the wire.
                if !self.typed.is_json(&base) {
                    if let Some(rel) = &decl.relation {
                        self.err(
                            Diagnostic::error(rel.span, format!("`{name}` can't implement `Json`"))
                                .with_primary_label(format!("`{base}` isn't `Json`")),
                        );
                    }
                }
            }
        } else if let Some(info) = self.typed.enum_info(id) {
            if info.json.is_none() {
                return;
            }
            for v in &info.variants {
                fields.extend(v.fields.iter().cloned());
            }
        } else {
            return;
        }
        for f in fields {
            if !self.typed.is_json(&f.ty) {
                self.err(
                    Diagnostic::error(f.span, format!("`{name}` can't implement `Json`"))
                        .with_primary_label(format!(
                            "field `{}` has type `{}`, which isn't `Json`",
                            f.name, f.ty
                        )),
                );
            }
        }
        for m in &decl.members {
            let Member::Decl(d) = m else { continue };
            let method = d.name.name.as_str();
            if method == "encode" || method == "decode" {
                self.err(
                    Diagnostic::error(
                        d.name.span,
                        format!("`{name}` implements `Json`, so `{method}` is generated"),
                    )
                    .with_note(format!("remove `{method}`, or stop implementing `Json`")),
                );
            }
        }
    }
}

impl Checker<'_> {
    /// The `ValidationError` record of the shipped `json` module, which
    /// `decode` raises. Any file that imported `Json` knows it.
    fn validation_error(&self) -> Option<Type> {
        let id = self.typed.res.scopes.iter().find_map(|s| s.json)?;
        Some(Type::Named(id, "ValidationError".into(), Vec::new()))
    }

    /// Whether `t` (a record or enum, with its type arguments) can use the
    /// generated `encode` and `decode`; reports at `span` if not.
    fn json_usable(&mut self, t: &Type, span: crate::driver::span::Span) -> bool {
        let Type::Named(id, name, args) = t else {
            return true;
        };
        if t.has_params() {
            let p = t.to_string();
            self.err(
                Diagnostic::error(span, format!("can't encode or decode `{p}` here"))
                    .with_note("a type parameter isn't known until the program runs"),
            );
            return false;
        }
        if self.typed.is_json(t) {
            return true;
        }
        // The declaration itself is `Json` but an argument isn't, or the
        // declaration isn't `Json`.
        let declared = Type::Named(*id, name.clone(), Vec::new());
        let d = if self.typed.is_json(&declared) {
            let bad = args.iter().find(|a| !self.typed.is_json(a));
            let bad = bad.map_or_else(String::new, ToString::to_string);
            Diagnostic::error(
                span,
                format!("`{t}` isn't `Json`, because `{bad}` isn't `Json`"),
            )
        } else {
            Diagnostic::error(span, format!("`{name}` isn't `Json`"))
                .with_note("declare it as `implements Json` to use `encode` and `decode`")
        };
        self.err(d);
        false
    }

    /// `v.encode()` on a record or enum value of type `t`: no arguments,
    /// returns the JSON text.
    pub(crate) fn json_encode_call(
        &mut self,
        call: &Expr,
        callee: &Expr,
        t: &Type,
        args: &[Arg],
    ) -> Type {
        if !self.json_usable(t, callee.span) {
            self.synth_args(args);
            return Type::Error;
        }
        self.typed
            .calls
            .insert(call.span, CallKind::JsonEncode(t.clone()));
        self.args(call, "encode", None, &[], args, &mut None);
        Type::Str
    }

    /// `X.decode(text)`: an `X`, raising `ValidationError`. A generic `X`
    /// takes its type arguments from the expected type (`p: Page[User] =
    /// Page.decode(text)`).
    pub(crate) fn json_decode_call(
        &mut self,
        call: &Expr,
        callee: &Expr,
        id: DefId,
        args: &[Arg],
        hint: Option<Type>,
    ) -> Type {
        let name = self.typed.types[id.0 as usize].name.clone();
        let generic = !self.typed.types[id.0 as usize].params.is_empty();
        let targs: Vec<Type> = match hint {
            Some(Type::Named(h, _, a)) if h == id => a,
            _ => Vec::new(),
        };
        if generic && targs.is_empty() {
            self.err(
                Diagnostic::error(callee.span, format!("can't tell which `{name}` to decode"))
                    .with_note(format!(
                        "give the result a type, as in `page: {name}[...] = {name}.decode(text)`"
                    )),
            );
            self.synth_args(args);
            return Type::Error;
        }
        let t = Type::Named(id, name.as_str().into(), targs);
        if !self.json_usable(&t, callee.span) {
            self.synth_args(args);
            return Type::Error;
        }
        self.typed
            .calls
            .insert(call.span, CallKind::JsonDecode(t.clone()));
        let text = ParamSig {
            name: "text".into(),
            span: None,
            ty: Type::Str,
        };
        self.args(call, "decode", None, &[text], args, &mut None);
        if let Some(e) = self.validation_error() {
            self.call_raises(call, callee, vec![e], true);
        }
        t
    }
}
