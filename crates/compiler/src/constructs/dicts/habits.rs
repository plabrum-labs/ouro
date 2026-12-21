//! Python habits on `dict`: the errors and notes that say what to write
//! instead.

use crate::driver::diag::Diagnostic;
use crate::pipeline::sema::checker::*;
use crate::pipeline::sema::types::*;
use crate::pipeline::tree::v;

const DICT_METHODS: &str = "dicts have `get`, `set`, `without`, `keys`, `values` and `items`";

/// The note for a method `dict` doesn't have; `x` names the receiver.
pub(crate) fn member_note(member: &str, x: &str) -> String {
    match member {
        "update" => format!("dicts are immutable; `{x} | other` returns the merged dict"),
        "pop" | "remove" | "clear" | "popitem" => {
            format!("dicts are immutable; `{x}.without(k)` returns a dict without the key")
        }
        "setdefault" | "append" | "add" | "put" | "insert" => {
            format!("dicts are immutable; `{x}.set(k, v)` returns a dict with the key set")
        }
        "has_key" | "contains" | "contains_key" => "to test for a key, write `k in d`".into(),
        "copy" => "dicts are immutable, so there is nothing to copy".into(),
        _ => DICT_METHODS.into(),
    }
}

impl Checker<'_> {
    /// `d.name(...)` where `dict` has no such method.
    pub(crate) fn no_dict_method(&mut self, name: v::Name, args: &[v::Arg], dict: &Type) {
        let n = name.text();
        let note = member_note(n, "d");
        self.err(
            Diagnostic::error(
                name.span(),
                format!("{} has no method `{n}`", article(dict)),
            )
            .with_note(note),
        );
        self.synth_args(args);
    }

    /// `d.get(k, default)`: `get` takes one argument. Returns whether it
    /// reported one.
    pub(crate) fn get_with_default(&mut self, args: &[v::Arg]) -> bool {
        let [_, extra] = args else {
            return false;
        };
        self.err(
            Diagnostic::error(extra.span(), "`get` takes 1 argument, but 2 were given")
                .with_note("`get` returns `V | None`; for a default, check it: `x if x is not None else default`"),
        );
        self.synth_args(args);
        true
    }
}
