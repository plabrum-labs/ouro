use super::*;

#[test]
fn mangling_is_injective_and_safe() {
    assert_eq!(mangle("f", "type"), "f_type");
    assert_eq!(mangle("v", "self"), "v_self");
    assert_eq!(mangle("f", "main"), "f_main");
    assert_eq!(mangle("v", "é"), "vu__xe9x");
    assert_eq!(mangle("v", "a_é"), "vu_a___xe9x");
    assert_ne!(mangle("v", "é_xe9x"), mangle("v", "éé"));
}
