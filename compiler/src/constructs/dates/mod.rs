//! Dates: the built-in `Date` type, `Date.of(year, month, day)`, date parts
//! (`year`, `month`, `day`, `weekday`) and date comparison.
//!
//! Currently this folder holds no code of its own: the `Date.of` check is a
//! branch inside the checker's shared `method_call`, and date parts and
//! emission are arms in shared dispatch in `pipeline/`. `DatePart` stays in
//! `pipeline/sema/typed.rs`.
//!
//! Decisions: "Dates" in `docs/decisions.md`.
//! Fixtures: `tests/fixtures/dates/`.
