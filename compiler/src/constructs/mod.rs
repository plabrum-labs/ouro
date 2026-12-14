//! One folder per language construct: its syntax, rules, code generation,
//! formatting and tests, kept together.

/// Type aliases (`type X = ...`).
pub mod aliases;
/// Contracts, `module ... implements`, hooks and catalogs.
pub mod contracts;
/// Control flow: `if`/`elif`/`else`, `return` and bindings.
pub mod control;
/// Dates: the built-in `Date` and `DateTime` types, `Date.of`, `DateTime.of` and date parts.
pub mod dates;
/// The `deps` library: `Scope` and the `dependency` macro.
pub mod dependencies;
/// Legacy dependencies: the compiler-known `dependency` form from `legacy_deps`.
pub mod deps;
/// Dicts: `dict[K, V]`, `{k: v}` literals, comprehensions and methods.
pub mod dicts;
/// Enums: declarations with payload cases, and constructing a case.
pub mod enums;
/// Errors: `raises`, `raise`, `try`/`except` and one-line `except`.
pub mod errors;
/// Functions: `def`, parameters, generics, calls and function values.
pub mod functions;
/// Guards: functions listed in `guards=` on a Router, group or member.
pub mod guards;
/// Imports: `import` and `from ... import` statements.
pub mod imports;
/// `Json`: the generated `encode` and strict `decode` of a record or enum.
pub mod json;
/// Lambdas and closures (`fn(x) => ...`).
pub mod lambdas;
/// Lending functions (`-> T lends`), `yield` and `with`.
pub mod lending;
/// Lists, tuples, comprehensions and list methods.
pub mod lists;
/// Macros, `quote:`, the expand stage, and contracts for types.
pub mod macros;
/// `match` statements and patterns.
pub mod matching;
/// The `orm` library: `model`, sessions and transactions.
pub mod models;
/// Operators: arithmetic, comparison, `and`/`or`/`not` and `None` tests.
pub mod operators;
/// ORM models: `model` declarations from the `orm` library.
pub mod orm;
/// Records and single-value records (`record X(base)`).
pub mod records;
/// `rust.T` types from the runtime crate, for shipped library modules.
pub mod rust;
/// Strings: `str`, literals and quoting, f-strings and format specs.
pub mod strings;
/// Stubs: functions declared with `...` in place of a body.
pub mod stubs;
/// Web forms: `group`, `detail`, `listing` and `action` declarations.
pub mod web;
