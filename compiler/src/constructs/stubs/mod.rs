//! Stubs: `def f() -> T: ...` declares a function whose body isn't written
//! yet. Its signature is checked; any call or reference to it is an error,
//! so a stub never runs.

mod check;
#[cfg(test)]
mod tests;
