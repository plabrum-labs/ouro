use crate::constructs::strings::FormatSpec;
use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::info::ParamSig;
use crate::pipeline::sema::typed::{CallKind, StrMethod};
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

impl Checker<'_> {
    /// which parts of a format spec apply to the value's type.
    pub(crate) fn format_spec(&mut self, x: v::Expr, t: &Type, spec: &FormatSpec) {
        let text = self.snippet(spec.span).to_string();
        let shown = self.short(x, "x");
        let (int, float) = (self.typed.is_int(t), self.typed.is_float(t));
        if let Some(n) = spec.precision {
            if int || *t == Type::Str {
                let at = text.find('.').map_or(spec.span, |i| {
                    Span::new(spec.span.file, spec.span.start + i, spec.span.end)
                });
                let mut d = Diagnostic::error(
                    at,
                    format!("format spec `.{n}f` needs a `float`, but this is `{t}`"),
                );
                if int {
                    d = d.with_note(format!("convert first, as in `{{float({shown}):.{n}f}}`"));
                }
                self.err(d);
                return;
            }
        }
        match t {
            _ if int => {}
            Type::Error => {}
            _ if float || *t == Type::Str => {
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
                    t if self.typed.is_bool(t) => {
                        format!("use `str({shown})` to format `True`/`False`")
                    }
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
    /// A method of `str`: `contains`, `split`, `join`, `find` and the rest
    /// (see [`StrMethod`]).
    pub(crate) fn str_method(
        &mut self,
        call: v::Expr,
        base: v::Expr,
        name: v::Name,
        args: &[v::Arg],
    ) -> Type {
        let n = name.text();
        let Some(method) = StrMethod::from_name(n) else {
            let mut d = Diagnostic::error(
                name.span(),
                format!("{} has no method `{n}`", article(&Type::Str)),
            );
            d = d.with_note(builtin_method_note(&Type::Str, n));
            self.err(d);
            self.synth_args(args);
            return Type::Error;
        };
        let (names, ret) = method.signature(&self.typed);
        let want = names.len();
        let what = match want {
            0 => "no arguments".to_string(),
            1 => "1 argument".to_string(),
            n => format!("{n} arguments"),
        };
        let bad = if let Some(a) = args.iter().find(|a| a.name().is_some()) {
            Some((
                a.name().unwrap().span(),
                format!("`{n}` doesn't take keyword arguments"),
            ))
        } else if args.len() != want {
            let at = args.get(want).map_or(call.span(), |a| a.span());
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
        if let (StrMethod::Split, Some(sep)) = (method, args.first()) {
            if matches!(sep.value(), v::Expr::Str(t) if t.text().is_empty()) {
                self.err(
                    Diagnostic::error(sep.value().span(), "`split` needs a non-empty separator")
                        .with_primary_label("this is the empty string")
                        .with_note("to get one string per character, use `s.chars()`"),
                );
            }
        }
        if let (StrMethod::Join, Some(parts)) = (method, args.first()) {
            if !is_empty_list(parts.value()) {
                let t = self.synth(parts.value());
                match &t {
                    Type::List(e) if **e != Type::Str && !e.is_error() => {
                        self.err(
                            Diagnostic::error(
                                parts.value().span(),
                                format!("`join` needs a `list[str]`, found `{t}`"),
                            )
                            .with_primary_label(format!("this is `{t}`"))
                            .with_note("`join` doesn't convert its items; turn them into strings first, as in `\", \".join([str(x) for x in xs])`"),
                        );
                        return Type::Str;
                    }
                    Type::Error => return Type::Str,
                    _ => {}
                }
            }
        }
        for (a, pname) in args.iter().zip(names) {
            let ty = if method == StrMethod::Join {
                Type::List(Box::new(Type::Str))
            } else {
                Type::Str
            };
            let param = ParamSig {
                name: (*pname).into(),
                span: None,
                ty: ty.clone(),
            };
            self.check(
                a.value(),
                &ty,
                &Ctx::Arg {
                    func: n,
                    param: &param,
                },
            );
        }
        self.typed
            .calls
            .insert(call.span(), CallKind::StrMethod(method));
        ret
    }
}
