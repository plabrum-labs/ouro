use crate::constructs::strings::Align;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::typed::StrMethod;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;
use std::fmt::Write as _;

/// A Rust string literal for `s`. `{:?}` on a `str` escapes exactly what a
/// Rust literal needs.
pub(crate) fn str_lit(s: &str) -> String {
    format!("{s:?}")
}

impl Gen<'_> {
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
                    let v = self.expr(x);
                    let _ = write!(s, "::ouro_rt::Show::show(&{v}, &mut __s); ");
                }
                Some(spec) => {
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
    /// evaluated before the arguments.
    pub(crate) fn str_method(&mut self, m: StrMethod, func: v::Expr, args: &[v::Arg]) -> String {
        let v::Expr::Attr(attr) = func else {
            unreachable!("a str method call's callee is a field access")
        };
        let base = attr.base();
        let recv = self.expr(base);
        let vals: Vec<String> = args.iter().map(|a| self.expr(a.value())).collect();
        match m {
            StrMethod::Strip => format!("::ouro_rt::strip({recv})"),
            StrMethod::Chars => format!("::ouro_rt::chars({recv})"),
            StrMethod::Split => format!("::ouro_rt::split({recv}, {})", vals[0]),
            StrMethod::Join => {
                let t = self.fresh();
                format!("{{ let {t} = {recv}; ::ouro_rt::join({}, {t}) }}", vals[0])
            }
            StrMethod::Lower => format!("::ouro_rt::str_lower(&{recv})"),
            StrMethod::Upper => format!("::ouro_rt::str_upper(&{recv})"),
            StrMethod::Contains => format!("::ouro_rt::str_contains(&{recv}, &{})", vals[0]),
            StrMethod::StartsWith => format!("::ouro_rt::str_startswith(&{recv}, &{})", vals[0]),
            StrMethod::EndsWith => format!("::ouro_rt::str_endswith(&{recv}, &{})", vals[0]),
            StrMethod::RemovePrefix => {
                format!("::ouro_rt::str_removeprefix(&{recv}, &{})", vals[0])
            }
            StrMethod::RemoveSuffix => {
                format!("::ouro_rt::str_removesuffix(&{recv}, &{})", vals[0])
            }
            StrMethod::Replace => {
                format!(
                    "::ouro_rt::str_replace(&{recv}, &{}, &{})",
                    vals[0], vals[1]
                )
            }
            StrMethod::Find => format!("::ouro_rt::str_find(&{recv}, &{})", vals[0]),
        }
    }
}
