//! `implements Json`: the `Json` contract, its derive and the implementations
//! for built-in types live in `json.ouro`; this folder checks wire-name
//! clashes, writes `parse`/`render`, and the calls in `calls.rs`.

mod calls;
mod check;
pub(crate) mod names;
#[cfg(test)]
mod tests;
pub(crate) mod value;
