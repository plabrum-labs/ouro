//! Python habits on the functions of `core` that Python spells differently:
//! the errors and notes that say what to write instead. They are produced
//! where a generic call to the `core` function fails: on its arguments, or
//! on a bound its type argument doesn't meet.

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::infer::Infer;
use crate::pipeline::sema::known::Known;
use crate::pipeline::sema::resolve::Res;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

const HABIT_FNS: [&str; 7] = ["print", "len", "sum", "max", "min", "range", "parse_int"];

pub(super) fn is_habit_fn(name: &str) -> bool {
    HABIT_FNS.contains(&name)
}

fn is_core(def: Option<Span>, fname: &str) -> bool {
    def.is_some_and(|s| s.file == crate::driver::source::CORE_FILE) && HABIT_FNS.contains(&fname)
}

impl Checker<'_> {
    /// A call of `print`, `max`, `min`, `range`, `len`, `sum` or `parse_int`
    /// with keyword arguments or too many arguments. Returns whether it
    /// reported one; the arguments are then checked.
    pub(crate) fn core_call_habit(
        &mut self,
        fname: &str,
        def: Option<Span>,
        args: &[v::Arg],
        infer: &mut Option<&mut Infer>,
    ) -> bool {
        if !is_core(def, fname) {
            return false;
        }
        let saw_error = |infer: &mut Option<&mut Infer>| {
            if let Some(inf) = infer {
                inf.saw_error = true;
            }
        };
        if let Some(kw) = args.iter().find_map(|a| a.name()) {
            let mut d = Diagnostic::error(
                kw.span(),
                format!("`{fname}(...)` doesn't take keyword arguments"),
            );
            d = match fname {
                "max" | "min" if kw.text() == "key" => d.with_note(format!(
                    "to pick by a field, sort by it with `xs.sorted_by(fn(p) => p.age)`, or compute the field in a comprehension, e.g. `{fname}([p.age for p in people])`"
                )),
                "print" => d.with_note(
                    "`print` takes one value and always ends the line; to print several, build the text: `print(f\"{a} {b}\")`",
                ),
                "range" => d.with_note("write `range(stop)` or `range(start, stop)`"),
                _ => d,
            };
            self.synth_args(args);
            self.err(d);
            saw_error(infer);
            return true;
        }
        let shown: Vec<String> = args.iter().map(|a| self.short(a.value(), "...")).collect();
        let n = args.len();
        let (limit, note) = match fname {
            "print" if n > 1 => {
                let parts: Vec<String> = if shown.iter().any(|s| s.contains('"')) {
                    (0..n).map(|i| format!("{{x{}}}", i + 1)).collect()
                } else {
                    shown.iter().map(|s| format!("{{{s}}}")).collect()
                };
                (
                    1,
                    format!(
                        "`print` takes one value; to print several, build the text: `print(f\"{}\")`",
                        parts.join(" ")
                    ),
                )
            }
            "max" | "min" if n >= 2 => {
                let list = format!("{fname}([{}])", shown.join(", "));
                let note = if n == 2 {
                    format!(
                        "`{fname}` takes one list: write `{list}` (it returns `T | None`, since a list can be empty), or `{} if {} {} {} else {}`",
                        shown[0],
                        shown[0],
                        if fname == "max" { ">=" } else { "<=" },
                        shown[1],
                        shown[1],
                    )
                } else {
                    format!(
                        "`{fname}` takes one list: write `{list}` (it returns `T | None`, since a list can be empty)"
                    )
                };
                (1, note)
            }
            "range" if n == 3 => (
                2,
                "a step isn't supported; build the list with a comprehension, as in `[i * 2 for i in range(n)]`".to_string(),
            ),
            _ => return false,
        };
        let s = if limit == 1 { "" } else { "s" };
        let d = Diagnostic::error(
            args[limit].span(),
            format!(
                "`{fname}` takes {}{limit} argument{s}, but {n} were given",
                if fname == "range" { "1 or " } else { "" }
            ),
        )
        .with_primary_label("unexpected argument")
        .with_note(note);
        self.synth_args(args);
        self.err(d);
        saw_error(infer);
        true
    }

    /// A bound of `print`, `len` or `sum` that the argument's type doesn't
    /// meet. Returns whether it reported the error.
    pub(crate) fn core_bound_habit(&mut self, call: v::Expr, what: &str, t: &Type) -> bool {
        let v::Expr::Call(c) = call else {
            return false;
        };
        let Some(arg) = c.args().next().map(|a| a.value()) else {
            return false;
        };
        let Some(&Res::Func(f)) = self.typed.res.uses.get(&c.func().span()) else {
            return false;
        };
        if !self.typed.res.is_core_fn(self.tree, f, what) {
            return false;
        }
        match what {
            "print" => {
                let d = Diagnostic::error(
                    arg.span(),
                    format!("{} value can't be printed", article(t)),
                )
                .with_note(
                    "`print` takes `int`, `float`, `bool`, `str`, lists, dicts and optionals of those, and a type that implements `Display`",
                );
                let d = self.with_value_note(d, arg, t);
                self.err(d);
            }
            "len" if t.is_optional() => self.might_be_none(arg, t),
            "len" => self.err(
                Diagnostic::error(
                    arg.span(),
                    format!(
                        "`len(...)` takes a `str`, a list, a dict or a type that implements `Sized`, not {}",
                        article(t)
                    ),
                )
                .with_primary_label(format!("this is `{t}`")),
            ),
            "sum" => {
                let mut d = Diagnostic::error(
                    arg.span(),
                    format!("`sum` works on `list[int]` and `list[float]`, not `list[{t}]`"),
                )
                .with_primary_label(format!("this is `list[{t}]`"));
                if t.is_optional() && self.known_impl(Known::Sum, t.without_none()).is_some() {
                    d = d.with_note("leave out the `None`s first: `[x for x in xs if x is not None]`");
                }
                self.err(d);
            }
            _ => return false,
        }
        true
    }
}
