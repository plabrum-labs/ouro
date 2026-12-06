use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::info::ParamSig;
use crate::pipeline::sema::typed::{CallKind, StrMethod};
use crate::pipeline::sema::types::*;

impl Checker<'_> {
    /// JC-002: which parts of a format spec apply to the value's type.
    pub(crate) fn format_spec(&mut self, x: &Expr, t: &Type, spec: &FormatSpec) {
        let text = self.snippet(spec.span).to_string();
        let shown = self.short(x, "x");
        if let Some(n) = spec.precision {
            if matches!(t, Type::Int | Type::Str) {
                let at = text.find('.').map_or(spec.span, |i| {
                    Span::new(spec.span.file, spec.span.start + i, spec.span.end)
                });
                let mut d = Diagnostic::error(
                    at,
                    format!("format spec `.{n}f` needs a `float`, but this is `{t}`"),
                );
                if *t == Type::Int {
                    d = d.with_note(format!("convert first, as in `{{float({shown}):.{n}f}}`"));
                }
                self.err(d);
                return;
            }
        }
        match t {
            Type::Int | Type::Error => {}
            Type::Float | Type::Str => {
                let part = if spec.zero {
                    "0"
                } else if spec.grouping {
                    ","
                } else {
                    return;
                };
                // Point at the offending character, not the whole spec.
                let at = if part == "," {
                    text.rfind(',')
                } else {
                    text.find('0')
                }
                .map_or(spec.span, |i| {
                    Span::new(spec.span.file, spec.span.start + i, spec.span.start + i + 1)
                });
                let note = if part == "0" {
                    "zero-padding only works on an `int`; to pad other values, use a width like `{x:>8}`"
                } else {
                    "thousands separators only work on an `int`"
                };
                self.err(
                    Diagnostic::error(
                        at,
                        format!("format spec `{part}` needs an `int`, but this is `{t}`"),
                    )
                    .with_note(note),
                );
            }
            _ => {
                let note = match t {
                    Type::Bool => format!("use `str({shown})` to format `True`/`False`"),
                    Type::Optional(_) | Type::None => format!(
                        "check for `None` first, or format the text: `{{str({shown}):{text}}}`"
                    ),
                    _ => String::new(),
                };
                let mut d =
                    Diagnostic::error(spec.span, format!("format specs don't apply to `{t}`"));
                if !note.is_empty() {
                    d = d.with_note(note);
                }
                self.err(d);
            }
        }
    }
}

impl Checker<'_> {
    /// `s.contains(x)`, `s.startswith(x)`, `s.endswith(x)` and `s.lower()`.
    pub(crate) fn str_method(
        &mut self,
        call: &Expr,
        base: &Expr,
        name: &Ident,
        args: &[Arg],
    ) -> Type {
        let n = name.name.as_str();
        let (method, ret) = match n {
            "contains" => (StrMethod::Contains, Type::Bool),
            "startswith" => (StrMethod::StartsWith, Type::Bool),
            "endswith" => (StrMethod::EndsWith, Type::Bool),
            "lower" => (StrMethod::Lower, Type::Str),
            _ => {
                let mut d = Diagnostic::error(
                    name.span,
                    format!("{} has no method `{n}`", article(&Type::Str)),
                );
                d = d.with_note(builtin_method_note(&Type::Str, n));
                self.err(d);
                self.synth_args(args);
                return Type::Error;
            }
        };
        let want: usize = usize::from(method != StrMethod::Lower);
        let what = if want == 1 {
            "1 argument (a `str`)"
        } else {
            "no arguments"
        };
        let bad = if let Some(a) = args.iter().find(|a| a.name.is_some()) {
            Some((
                a.name.as_ref().unwrap().span,
                format!("`{n}` doesn't take keyword arguments"),
            ))
        } else if args.len() != want {
            let at = args.get(want).map_or(call.span, |a| a.span);
            let were = if args.len() == 1 { "was" } else { "were" };
            Some((
                at,
                format!("`{n}` takes {what}, but {} {were} given", args.len()),
            ))
        } else {
            None
        };
        if let Some((at, msg)) = bad {
            self.err(Diagnostic::error(at, msg));
            self.synth_args(args);
            return Type::Error;
        }
        let _ = base;
        if let Some(a) = args.first() {
            let param = ParamSig {
                name: "x".into(),
                span: None,
                ty: Type::Str,
            };
            self.check(
                &a.value,
                &Type::Str,
                &Ctx::Arg {
                    func: n,
                    param: &param,
                },
            );
        }
        self.typed
            .calls
            .insert(call.span, CallKind::StrMethod(method));
        ret
    }
}
