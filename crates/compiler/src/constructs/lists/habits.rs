//! Python habits on `list`: the errors and notes that say what to write
//! instead.

use crate::driver::diag::Diagnostic;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

const LIST_METHODS: &str =
    "lists have `map`, `filter`, `fold`, `sorted`, `sorted_by`, `any`, `all` and `find`";

/// The note for a method `list` doesn't have.
pub(crate) fn member_note(member: &str) -> &'static str {
    match member {
        "append" | "extend" | "insert" | "pop" | "remove" => {
            "lists are immutable; build a new list with `xs + [x]`"
        }
        "sort" => "lists are immutable; `xs.sorted()` returns a sorted copy",
        "reduce" => "did you mean `fold`? `xs.fold(init, fn(acc, x) => ...)`",
        "reverse" | "reversed" => {
            "there is no `reversed`; sort with a negated key, as in `xs.sorted_by(fn(x) => -x)`"
        }
        _ => LIST_METHODS,
    }
}

/// The note for `sorted(xs)`, `map(f, xs)`, ... called as a function.
pub(crate) fn free_function_note(name: &str) -> Option<String> {
    Some(match name {
        "sorted" => {
            "`sorted` is a list method in Ouro: `xs.sorted()`, or `xs.sorted_by(fn(x) => ...)` to order by a key"
                .to_string()
        }
        "map" | "filter" | "any" | "all" => {
            format!("`{name}` is a list method in Ouro: `xs.{name}(...)`")
        }
        "reduce" => "use the list method `fold`: `xs.fold(init, fn(acc, x) => ...)`".to_string(),
        _ => return None,
    })
}

impl Checker<'_> {
    /// `xs.name(...)` where `list` has no such method, or `sorted()` where
    /// the elements can't be ordered.
    pub(crate) fn no_list_method(
        &mut self,
        call: v::Expr,
        name: v::Name,
        args: &[v::Arg],
        list: &Type,
    ) {
        let n = name.text();
        let d = match list {
            Type::List(elem) if n == "sorted" => Diagnostic::error(
                call.span(),
                format!("`sorted()` can't order `{elem}` values"),
            )
            .with_note(self.ord_note(elem)),
            _ => Diagnostic::error(
                name.span(),
                format!("{} has no method `{n}`", article(list)),
            )
            .with_note(member_note(n)),
        };
        self.err(d);
        self.synth_args(args);
    }

    /// `xs.sorted(key=f)`: `sorted` takes no arguments. Returns whether it
    /// reported one.
    pub(crate) fn sorted_with_arguments(&mut self, args: &[v::Arg]) -> bool {
        let Some(first) = args.first() else {
            return false;
        };
        let reverse = args
            .iter()
            .filter_map(|a| a.name())
            .find(|k| k.text() == "reverse");
        let note = if reverse.is_some() {
            "there is no `reverse=`; to sort from largest to smallest, negate a number key: `xs.sorted_by(fn(x) => -x.n)`"
        } else {
            "to order by a key, write `xs.sorted_by(fn(x) => ...)`"
        };
        self.err(Diagnostic::error(first.span(), "`sorted` takes no arguments").with_note(note));
        self.synth_args(args);
        true
    }

    /// What an element type that can't be ordered can do instead.
    pub(crate) fn ord_note(&self, t: &Type) -> String {
        match t {
            Type::Named(id, name, ..)
                if self.typed.record(*id).is_some() || self.typed.enum_info(*id).is_some() =>
            {
                format!("declare `{name} implements Ord, Display` and write its `compare` and `display`, or order by a tuple of its fields: `xs.sorted_by(fn(x) => (x.a, x.b))`")
            }
            Type::Param(..) => "a type parameter is ordered when it is declared `T: Ord`".into(),
            Type::Optional(_) => "an optional isn't ordered; handle `None` in the key, as in `xs.sorted_by(fn(x) => x.n if x.n is not None else 0)`".into(),
            _ => "elements can be `int`, `float`, `str`, `Date`, `DateTime`, or tuples of those (compared item by item); to order by something else, use `xs.sorted_by(fn(x) => ...)`".into(),
        }
    }
}
