//! The section of `library/macros.ouro` made from the schema: the `Kind`
//! enum and the position of each part of a node.

use ouro_syntax::{Card, Kind};

const BEGIN: &str =
    "# ----- made from crates/syntax/src/schema.rs by `just syntax`; do not edit -----\n";
const END: &str = "# ----- end of the made section -----\n";

/// Kinds that are messages between the compiler and a macro, not code.
const PROTOCOL: &[Kind] = &[
    Kind::Expand,
    Kind::Reply,
    Kind::Definition,
    Kind::Pair,
    Kind::Blame,
    Kind::Collected,
];

fn upper(name: &str) -> String {
    name.trim_start_matches('$').to_uppercase()
}

/// The section, markers included.
pub fn section() -> String {
    let mut out = String::from(BEGIN);
    out.push_str("\n# What a node is.\nenum Kind implements Eq:\n");
    for k in Kind::ALL {
        out.push_str(&format!("    {}\n", k.case()));
    }
    out.push_str(
        "\n\n# Where each part of a node is. A list part starts at its position and\n\
         # runs to the parts after it. Every declaration has the `DECL_` parts.\n",
    );
    let mut decl_done = false;
    for k in Kind::ALL {
        if PROTOCOL.contains(k) {
            continue;
        }
        let prefix = if k.is_decl() {
            if decl_done {
                continue;
            }
            decl_done = true;
            "DECL".to_string()
        } else {
            upper(k.name())
        };
        for (i, s) in k.info().slots.iter().enumerate() {
            out.push_str(&format!("{prefix}_{} = {i}\n", upper(s.name)));
            if s.card == Card::Many {
                break;
            }
        }
    }
    out.push('\n');
    out.push_str(END);
    out
}

/// `src` with its made section replaced by `section()`, or `None` when it
/// has no such section.
pub fn replace(src: &str) -> Option<String> {
    let start = src.find(BEGIN)?;
    let end = src[start..].find(END)? + start + END.len();
    Some(format!("{}{}{}", &src[..start], section(), &src[end..]))
}
