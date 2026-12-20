/// A (non-f) string literal with normalized quotes: `"` unless the
/// content has more double quotes than single ones. Escapes other than
/// those of quote characters are kept as written.
pub(crate) fn string(lit: &str) -> String {
    enum Unit<'s> {
        Quote(char),
        Raw(&'s str),
    }
    let body = &lit[1..lit.len() - 1];
    let mut units = Vec::new();
    let mut chars = body.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some((_, q @ ('\'' | '"'))) => units.push(Unit::Quote(q)),
                Some((j, n)) => units.push(Unit::Raw(&body[i..j + n.len_utf8()])),
                None => units.push(Unit::Raw(&body[i..])),
            },
            '\'' | '"' => units.push(Unit::Quote(c)),
            _ => units.push(Unit::Raw(&body[i..i + c.len_utf8()])),
        }
    }
    let count = |q: char| {
        units
            .iter()
            .filter(|u| matches!(u, Unit::Quote(c) if *c == q))
            .count()
    };
    let quote = if count('"') > count('\'') { '\'' } else { '"' };
    let mut out = String::with_capacity(lit.len());
    out.push(quote);
    for u in &units {
        match u {
            Unit::Quote(c) if *c == quote => {
                out.push('\\');
                out.push(*c);
            }
            Unit::Quote(c) => out.push(*c),
            Unit::Raw(s) => out.push_str(s),
        }
    }
    out.push(quote);
    out
}
