//! Wire names: how a field name is written on the wire under `Names.Camel`.

/// `like_count` becomes `likeCount`. A single `_` between two letters or
/// digits is dropped and the character after it is uppercased. Leading,
/// trailing and doubled underscores stay, and nothing else changes case.
pub(crate) fn camel(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::with_capacity(name.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let joins = c == '_'
            && i > 0
            && chars[i - 1].is_alphanumeric()
            && chars.get(i + 1).is_some_and(|n| n.is_alphanumeric());
        if joins {
            out.extend(chars[i + 1].to_uppercase());
            i += 2;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}
