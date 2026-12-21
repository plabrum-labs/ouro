#![allow(non_camel_case_types)]
//! Rust types that library Ouro names as `rust.Name[T, ...]`.

pub type Vec<T> = std::vec::Vec<T>;
pub type String = std::string::String;
pub type i64 = ::core::primitive::i64;
pub type f64 = ::core::primitive::f64;
pub type bool = ::core::primitive::bool;
pub use crate::dates::{Date, DateTime};
pub use crate::dicts::Dict;
pub use crate::iter::Iter;
pub use crate::lists::List;
pub use crate::scope::AppScope;
pub use crate::Str;

/// A runtime value library Ouro holds without looking inside: `rust.Row`,
/// `rust.Connection` and the like. It has the traits every Ouro type has, from
/// this one impl.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Opaque<T>(pub T);

impl<T> crate::Nullable for Opaque<T> {}

#[cfg(feature = "orm")]
pub type Connection = Opaque<crate::orm_glue::ConnectionId>;
#[cfg(feature = "orm")]
pub type Session = Opaque<crate::orm_glue::SessionId>;
#[cfg(feature = "orm")]
pub type Row = Opaque<crate::orm::Row>;
#[cfg(feature = "orm")]
pub type Value = Opaque<crate::orm::Value>;
