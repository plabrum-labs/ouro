use crate::constructs::strings::FormatSpec;
use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

impl Checker<'_> {
    /// which parts of a format spec apply to the value's type.
    pub(crate) fn format_spec(&mut self, x: v::Expr, t: &Type, spec: &FormatSpec) {
        let text = self.snippet(spec.span).to_string();
        let shown = self.short(x, "x");
        let (int, float) = (self.typed.is_int(t), self.typed.is_float(t));
        if let Some(n) = spec.precision {
            if int || self.typed.is_str(t) {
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
            _ if float || self.typed.is_str(t) => {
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
