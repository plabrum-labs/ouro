use crate::pipeline::ast::*;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::typed::StrMethod;
use crate::pipeline::sema::types::*;
use std::fmt::Write as _;

/// A Rust string literal for `s`. `{:?}` on a `str` escapes exactly what a
/// Rust literal needs.
pub(crate) fn str_lit(s: &str) -> String {
    format!("{s:?}")
}

impl Gen<'_> {
    /// An f-string: each piece appended to one `String`.
    pub(crate) fn fstring(&mut self, parts: &[FStrPart]) -> String {
        let mut s = String::from("{ let mut __s = ::std::string::String::new(); ");
        for p in parts {
            match p {
                FStrPart::Lit { value, .. } => {
                    let _ = write!(s, "__s.push_str({}); ", str_lit(value));
                }
                FStrPart::Expr(x, None) => {
                    let v = self.expr(x);
                    let _ = write!(s, "::ouro_rt::Show::show(&{v}, &mut __s); ");
                }
                FStrPart::Expr(x, Some(spec)) => {
                    // Numbers right-align by default, text left-aligns.
                    let left = match spec.align {
                        Some(a) => a == Align::Left,
                        None => *self.ty(x) == Type::Str,
                    };
                    let v = self.expr(x);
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

impl Gen<'_> {
    /// `s.contains(x)` and the other `str` methods; the receiver is
    /// evaluated before the argument.
    pub(crate) fn str_method(&mut self, m: StrMethod, func: &Expr, args: &[Arg]) -> String {
        let ExprKind::Field { base, .. } = &func.kind else {
            unreachable!("a str method call's callee is a field access")
        };
        let recv = self.expr(base);
        let name = match m {
            StrMethod::Contains => "str_contains",
            StrMethod::StartsWith => "str_startswith",
            StrMethod::EndsWith => "str_endswith",
            StrMethod::Lower => return format!("::ouro_rt::str_lower(&{recv})"),
        };
        let arg = self.expr(&args[0].value);
        format!("::ouro_rt::{name}(&{recv}, &{arg})")
    }
}
