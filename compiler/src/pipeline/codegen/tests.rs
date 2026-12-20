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

#[test]
fn relayout_moves_each_case_to_its_place() {
    let t = Type::Param(TypeParamId(0), "T".into());
    let failure = Type::Named(DefId(5), "Failure".into(), Vec::new());
    let int = Type::Rust("i64".into(), Vec::new());
    let normal = Type::Optional(Box::new(Type::Union(vec![int.clone(), failure.clone()])));
    let laid = Type::Union(vec![Type::Optional(Box::new(int)), failure]);
    assert_eq!(
        relayout("x".into(), &normal, &laid),
        "match x { ::std::option::Option::None => ::ouro_rt::U2::M0(::std::option::Option::None), ::std::option::Option::Some(__r) => match __r { ::ouro_rt::U2::M0(__r) => ::ouro_rt::U2::M0(::std::option::Option::Some(__r)), ::ouro_rt::U2::M1(__r) => ::ouro_rt::U2::M1(__r) } }"
    );
    assert_eq!(relayout("x".into(), &t, &t), "x");
}
