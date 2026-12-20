use super::*;

/// The absolute Rust path of item `name` (already mangled) of module `m`.
pub(crate) fn item_path(typed: &Typed, m: usize, name: &str) -> String {
    format!("crate::{}::{name}", module_name(typed, m))
}

/// The Rust name for an Ouro name, with `prefix` (`f` or `v`).
///
/// ASCII names are `prefix_name`. Other names are `prefixu_...` with `_`
/// written as `__` and every other non-ASCII-alphanumeric character as
/// `_x<hex>x`, so two different Ouro names never meet.
pub fn mangle(prefix: &str, name: &str) -> String {
    if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return format!("{prefix}_{name}");
    }
    let mut s = format!("{prefix}u_");
    for c in name.chars() {
        match c {
            '_' => s.push_str("__"),
            c if c.is_ascii_alphanumeric() => s.push(c),
            c => {
                let _ = write!(s, "_x{:x}x", c as u32);
            }
        }
    }
    s
}
