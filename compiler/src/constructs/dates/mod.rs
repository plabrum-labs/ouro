//! Dates: the built-in `Date` type, `Date.of(year, month, day)`, date parts
//! (`year`, `month`, `day`, `weekday`) and date comparison, and the built-in
//! `DateTime` type (`DateTime.of(year, month, day, hour, minute, second,
//! offset_minutes)`, a moment with a UTC offset; it compares and sorts by the
//! moment).
//!
//! Currently this folder holds no code of its own: the `Date.of` and `DateTime.of`
//! checks are branches inside the checker's shared `method_call`, and date parts and
//! emission are arms in shared dispatch in `pipeline/`. `DatePart` stays in
//! `pipeline/sema/typed.rs`.
//!
//! Decisions: "Dates" in `docs/decisions.md`.
//! Fixtures: `tests/fixtures/dates/`.
