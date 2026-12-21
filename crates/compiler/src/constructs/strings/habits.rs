//! Python habits on `str`: the errors and notes that say what to write
//! instead, keyed by the known type and the member name.

use crate::driver::diag::Diagnostic;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::known::Known;
use crate::pipeline::sema::typed::CallKind;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

const STR_METHODS: &str = "`str` has the methods `contains`, `startswith`, `endswith`, `find`, `lower`, `upper`, `strip`, `chars`, `split`, `join`, `replace`, `removeprefix` and `removesuffix`";

/// The note for a member `on` doesn't have: the methods of `str`, or the
/// `str` method a Python habit reaches for on another type.
pub(crate) fn member_note(on: Option<Known>, member: &str) -> Option<String> {
    if on == Some(Known::Str) {
        return Some(STR_METHODS.into());
    }
    match member {
        "join" => Some(join_note()),
        "split" | "strip" | "chars" => Some(format!(
            "`{member}` is a method of `str`: `s.{member}(...)`"
        )),
        _ => None,
    }
}

fn join_note() -> String {
    "`join` is a method of the separator: `\", \".join(parts)`".into()
}

/// The note for `split(s, sep)`, `join(xs, sep)`, `strip(s)` or `chars(s)`
/// called as a function.
pub(crate) fn free_function_note(name: &str) -> Option<String> {
    Some(match name {
        "join" => join_note(),
        "split" => "`split` is a `str` method: `s.split(sep)`".into(),
        "strip" => "`strip` is a `str` method: `s.strip()`".into(),
        "chars" => "`chars` is a `str` method: `s.chars()`".into(),
        _ => return None,
    })
}

impl Checker<'_> {
    /// The mistakes Python allows in a call of a `str` method. Returns the
    /// call's type when it reported one, so the arguments are not checked
    /// again.
    pub(crate) fn str_call_habit(
        &mut self,
        call: v::Expr,
        method: &str,
        want: usize,
        args: &[v::Arg],
    ) -> Option<Type> {
        let text = self.typed.str();
        let bad = if let Some(kw) = args.iter().find_map(|a| a.name()) {
            Some((
                kw.span(),
                format!("`{method}` doesn't take keyword arguments"),
            ))
        } else if args.len() != want {
            let at = args.get(want).map_or(call.span(), |a| a.span());
            let were = if args.len() == 1 { "was" } else { "were" };
            let what = match want {
                0 => "no arguments".to_string(),
                1 => "1 argument".to_string(),
                n => format!("{n} arguments"),
            };
            let msg = format!("`{method}` takes {what}, but {} {were} given", args.len());
            Some((at, msg))
        } else {
            None
        };
        if let Some((at, msg)) = bad {
            self.err(Diagnostic::error(at, msg));
            self.synth_args(args);
            return Some(Type::Error);
        }
        let first = args.first()?;
        match method {
            "split" if matches!(first.value(), v::Expr::Str(t) if t.text().is_empty()) => {
                self.err(
                    Diagnostic::error(first.value().span(), "`split` needs a non-empty separator")
                        .with_primary_label("this is the empty string")
                        .with_note("to get one string per character, use `s.chars()`"),
                );
                self.synth_args(args);
                Some(Type::List(Box::new(text)))
            }
            "join" if !is_empty_list(first.value()) => {
                let t = self.synth(first.value());
                match &t {
                    Type::List(e) if !self.typed.is_str(e) && !e.is_error() => {
                        self.err(
                            Diagnostic::error(
                                first.value().span(),
                                format!("`join` needs a `list[str]`, found `{t}`"),
                            )
                            .with_primary_label(format!("this is `{t}`"))
                            .with_note("`join` doesn't convert its items; turn them into strings first, as in `\", \".join([str(x) for x in xs])`"),
                        );
                        Some(text)
                    }
                    Type::Error => Some(text),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Whether `e` is a call of the `str` method `find`.
    pub(crate) fn is_find(&self, e: v::Expr) -> bool {
        let Some(CallKind::Method { func, .. }) = self.typed.calls.get(&strip_parens(e).span())
        else {
            return false;
        };
        let Some(id) = self.typed.res.known(Known::Str) else {
            return false;
        };
        self.typed.member_func(id, "find") == Some(*func)
    }
}
