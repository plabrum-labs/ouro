#![allow(non_camel_case_types)]
//! Rust types that library Ouro names as `rust.Name[T, ...]`.

pub type Vec<T> = std::vec::Vec<T>;
pub type String = std::string::String;
pub type i64 = core::primitive::i64;
pub type f64 = core::primitive::f64;
pub type bool = core::primitive::bool;
pub use crate::scope::AppScope;

#[cfg(feature = "orm")]
pub use crate::orm::{Row, Value};
#[cfg(feature = "orm")]
pub use crate::orm_glue::{Connection, Session};

pub fn count_from(n: i64) -> i64 {
    n
}

pub fn count_add(a: i64, b: i64) -> i64 {
    a + b
}

pub fn count_value(c: i64) -> i64 {
    c
}

pub fn count_touch(c: i64) {
    println!("touched {c}");
}

pub fn count_nonneg_at(n: i64, loc: &crate::Loc) -> i64 {
    if n < 0 {
        crate::trap("negative count", loc);
    }
    n
}
