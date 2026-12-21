use crate::constructs::strings::Align;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;
use std::fmt::Write as _;

/// A Rust string literal for `s`. `{:?}` on a `str` escapes exactly what a
/// Rust literal needs.
pub(crate) fn str_lit(s: &str) -> String {
    format!("{s:?}")
}

impl Gen<'_> {
    /// `x` as a value the runtime can show: an erased record that declares
    /// `display` is shown by calling it, anything else as the Rust value.
    pub(crate) fn shown(&mut self, x: v::Expr) -> String {
        let v = self.expr(x);
        let t = self.ty(x).clone();
        self.displayed(&t, v)
    }

    fn displayed(&mut self, t: &Type, v: String) -> String {
        match t {
            Type::Optional(inner) => {
                let x = self.fresh();
                let d = self.displayed(inner, x.clone());
                if d == x {
                    v
                } else {
                    format!("{v}.map(|{x}| {d})")
                }
            }
            Type::Named(id, ..) => match self.typed.erased_display(*id) {
                Some(f) => format!("{}({v})", self.method_path(f)),
                None => v,
            },
            _ => v,
        }
    }

    /// An f-string: each piece appended to one `String`.
    pub(crate) fn fstring(&mut self, parts: &[v::FstrPart]) -> String {
        let mut s = String::from("{ let mut __s = ::std::string::String::new(); ");
        for p in parts {
            let (x, spec) = match *p {
                v::FstrPart::FstrLit(l) => {
                    let _ = write!(s, "__s.push_str({}); ", str_lit(l.text()));
                    continue;
                }
                v::FstrPart::FstrExpr(e) => (e.expr(), spec(e.spec())),
            };
            match spec {
                None => {
                    let v = self.shown(x);
                    let _ = write!(s, "::ouro_rt::Show::show(&{v}, &mut __s); ");
                }
                Some(spec) => {
                    // Numbers right-align by default, text left-aligns.
                    let left = match spec.align {
                        Some(a) => a == Align::Left,
                        None => self.typed.is_str(self.ty(x)),
                    };
                    let v = self.shown(x);
                    let func = if spec.precision.is_some() {
                        "show_spec_fixed"
                    } else {
                        "show_spec"
                    };
                    let _ = write!(
                    s,
                    "::ouro_rt::{func}(&{v}, &::ouro_rt::Spec {{ left: {left}, zero: {}, width: {}u64, grouping: {}, precision: {}u32 }}, &mut __s); ",
                    spec.zero,
                    spec.width.unwrap_or(0),
                    spec.grouping,
                    spec.precision.unwrap_or(0),
                );
                }
            }
        }
        s.push_str("::ouro_rt::Str::from(__s) }");
        s
    }
}
