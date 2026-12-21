use crate::driver::diag::Diagnostic;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::info::TypeKind;
use crate::pipeline::sema::known::Known;
use crate::pipeline::sema::typed::{CallKind, OperatorCall};
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

impl Checker<'_> {
    /// Whether the record `id` has a static function `of`.
    fn has_static_of(&self, id: DefId) -> bool {
        let TypeKind::Record(r) = &self.typed.types[id.0 as usize].kind else {
            return false;
        };
        r.funcs.iter().any(|(n, f)| {
            n == "of"
                && self.typed.sigs[f.0 as usize]
                    .as_ref()
                    .is_some_and(|s| s.params.first().is_none_or(|p| p.name != "self"))
        })
    }

    /// `int(x)`, `float(x)`, `bool(x)` and `str(x)` (`target` is that value
    /// type). `int(x)` is `x.to_int()` through its conversion contract;
    /// `str(x)` takes what f-strings and `print` take.
    pub(crate) fn convert_call(
        &mut self,
        call: v::Expr,
        name: &str,
        target: DefId,
        args: &[v::Arg],
    ) -> Type {
        let result = Type::Named(target, name.into(), Vec::new());
        let known = [Known::Int, Known::Float, Known::Bool, Known::Str]
            .into_iter()
            .find(|k| self.typed.is_known(&result, *k));
        let contract = known.and_then(Known::conversion);
        if contract.is_none() && known != Some(Known::Str) {
            self.synth_args(args);
            let mut d =
                Diagnostic::error(call.span(), format!("`{name}(...)` doesn't exist in Ouro"));
            if known == Some(Known::Bool) {
                d = d.with_note(
                    "Ouro has no truthiness; compare explicitly, as in `n != 0` or `s != \"\"`",
                );
            } else if self.has_static_of(target) {
                d = d.with_note(format!("make one with `{name}.of(...)`"));
            }
            self.err(d);
            return result;
        }
        let [arg] = args else {
            self.synth_args(args);
            self.err(Diagnostic::error(
                call.span(),
                format!("`{name}(...)` takes exactly one argument"),
            ));
            return result;
        };
        if let Some(kw) = arg.name() {
            self.synth(arg.value());
            self.err(Diagnostic::error(
                kw.span(),
                format!("`{name}(...)` doesn't take keyword arguments"),
            ));
            return result;
        }
        let t = self.synth(arg.value());
        if t.is_error() {
            return result;
        }
        let accepted = match contract {
            Some(k) => match self.known_impl(k, &t) {
                Some((c, cargs)) if !t.is_optional() => {
                    let convert = OperatorCall {
                        contract: c,
                        args: cargs,
                        hook: k.hook(),
                    };
                    self.typed
                        .calls
                        .insert(call.span(), CallKind::Convert(convert));
                    true
                }
                _ => false,
            },
            // Exactly what f-strings and `print` accept.
            None => {
                let ok = self.typed.is_printable(&t);
                if ok {
                    self.typed.calls.insert(call.span(), CallKind::ToStr);
                }
                ok
            }
        };
        if !accepted {
            let d = self.conversion_error(call, name, (&result, contract), arg.value(), &t);
            self.err(d);
        }
        result
    }

    fn conversion_error(
        &self,
        call: v::Expr,
        name: &str,
        (result, contract): (&Type, Option<Known>),
        x: v::Expr,
        t: &Type,
    ) -> Diagnostic {
        let what = self.describe(x);
        if t.is_optional() {
            return Diagnostic::error(x.span(), format!("{what} might be `None`"))
                .with_primary_label(format!("this is `{t}`"))
                .with_note(self.maybe_none_note(x));
        }
        if t == result {
            return Diagnostic::error(x.span(), format!("{what} is already {}", article(t)))
                .with_note(format!(
                    "`{name}(...)` is only needed to convert another type"
                ));
        }
        if self.typed.is_int(result) && self.typed.is_str(t) {
            return Diagnostic::error(
                call.span(),
                "parsing a `str` with `int(...)` isn't supported yet",
            );
        }
        let takes = match contract {
            Some(k) => self.implementers(k),
            None => "`int`, `float`, `bool`, `str`, and optionals of those, like f-strings".into(),
        };
        let mut d = Diagnostic::error(
            x.span(),
            format!("`{name}(...)` can't convert {}", article(t)),
        )
        .with_primary_label(format!("this is `{t}`"))
        .with_note(format!("`{name}(...)` takes {takes}"));
        if self.typed.is_bool(t) && self.typed.is_int(result) {
            d = d.with_note(format!("write `1 if {} else 0`", self.short(x, "b")));
        }
        self.with_value_note(d, x, t)
    }

    /// The types that implement the `core` contract `k`, as in "`float`".
    fn implementers(&self, k: Known) -> String {
        let Some(c) = self.typed.res.known(k) else {
            return String::new();
        };
        let mut ids: Vec<DefId> = self
            .typed
            .type_impls
            .iter()
            .filter(|(_, cs)| cs.iter().any(|(x, _)| *x == c))
            .map(|(id, _)| *id)
            .collect();
        ids.sort();
        let names: Vec<String> = ids
            .iter()
            .map(|id| format!("`{}`", self.typed.types[id.0 as usize].name))
            .collect();
        names.join(", ")
    }
}
