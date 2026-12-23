use crate::sql::Value;
use ::postgres::types::private::BytesMut;
use ::postgres::types::{FromSql, ToSql, Type};

fn bound(v: &Value, ty: &Type) -> Result<Vec<u8>, String> {
    let mut out = BytesMut::new();
    v.to_sql(ty, &mut out).map_err(|e| e.to_string())?;
    Ok(out.to_vec())
}

#[test]
fn an_int_binds_as_wide_as_the_parameter() {
    assert_eq!(
        bound(&Value::Int(7), &Type::INT4).unwrap(),
        7i32.to_be_bytes()
    );
    assert_eq!(
        bound(&Value::Int(7), &Type::INT8).unwrap(),
        7i64.to_be_bytes()
    );
}

#[test]
fn an_int_too_big_for_the_parameter_is_an_error() {
    let e = bound(&Value::Int(1 << 40), &Type::INT4).unwrap_err();
    assert_eq!(e, "out of range integral type conversion attempted");
}

#[test]
fn a_value_of_the_wrong_kind_names_the_parameter_type() {
    let e = bound(&Value::Text("x".into()), &Type::INT8).unwrap_err();
    assert_eq!(e, "can't bind a string to a parameter of type int8");
}

#[test]
fn a_column_reads_by_its_type() {
    let v = Value::from_sql(&Type::INT4, &9i32.to_be_bytes()).unwrap();
    assert_eq!(v, Value::Int(9));
    let v = Value::from_sql(&Type::BOOL, &[1]).unwrap();
    assert_eq!(v, Value::Bool(true));
    assert_eq!(
        Value::from_sql(&Type::TEXT, b"hi").unwrap(),
        Value::Text("hi".into())
    );
}

#[test]
fn an_unsupported_column_type_is_not_accepted() {
    assert!(!<Value as FromSql>::accepts(&Type::NUMERIC));
}
