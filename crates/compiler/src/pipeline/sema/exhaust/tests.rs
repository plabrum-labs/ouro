use super::*;
use crate::driver::span::{FileId, Span};
use crate::pipeline::sema::info::{EnumInfo, FieldInfo, VariantInfo};

fn sp() -> Span {
    Span::new(FileId(0), 0, 0)
}

/// `enum E: A | B(x: int) | C(l: E | None)`
fn env() -> Vec<TypeInfo> {
    let field = |name: &str, ty: Type| FieldInfo {
        name: name.into(),
        span: sp(),
        ty,
        default: None,
        private: false,
    };
    let v = |name: &str, fields: Vec<FieldInfo>| VariantInfo {
        name: name.into(),
        span: sp(),
        fields,
        broken: false,
    };
    vec![TypeInfo {
        name: "E".into(),
        span: sp(),
        kind: TypeKind::Enum(EnumInfo {
            variants: vec![
                v("A", vec![]),
                v("B", vec![field("x", Type::Rust("Str".into(), Vec::new()))]),
                v(
                    "C",
                    vec![field(
                        "l",
                        Type::Optional(Box::new(Type::Named(DefId(0), "E".into(), Vec::new()))),
                    )],
                ),
            ],
            funcs: Vec::new(),
            eq: false,
            json: None,
        }),
        params: Vec::new(),
    }]
}

fn e() -> Type {
    Type::Named(DefId(0), "E".into(), Vec::new())
}

fn var(i: usize, subs: Vec<P>) -> P {
    P::Ctor(Ctor::Variant(DefId(0), i), subs)
}

#[test]
fn enum_exhaustiveness_and_examples() {
    let types = env();
    let env = Env { types: &types };
    let tys = [e()];
    let rows = vec![vec![var(0, vec![])], vec![var(1, vec![P::Wild])]];
    let w = missing(&env, &rows, &tys).unwrap();
    assert_eq!(show(&env, &w[0], &tys[0]), "C(_)");
    let mut rows = rows;
    rows.push(vec![var(2, vec![P::Wild])]);
    assert!(missing(&env, &rows, &tys).is_none());
}

#[test]
fn nested_optional_examples() {
    let types = env();
    let env = Env { types: &types };
    let tys = [e()];
    // C(None) handled, C(<something>) not.
    let rows = vec![
        vec![var(0, vec![])],
        vec![var(1, vec![P::Wild])],
        vec![var(2, vec![P::Ctor(Ctor::None, vec![])])],
    ];
    let w = missing(&env, &rows, &tys).unwrap();
    assert_eq!(show(&env, &w[0], &tys[0]), "C(_)");
}

#[test]
fn reachability() {
    let types = env();
    let env = Env { types: &types };
    let tys = [e()];
    let rows = vec![vec![var(0, vec![])], vec![P::Wild]];
    // Everything after a wildcard is unreachable.
    assert!(!useful(&env, &rows, &[var(1, vec![P::Wild])], &tys));
    let rows = vec![vec![var(0, vec![])]];
    assert!(useful(&env, &rows, &[var(1, vec![P::Wild])], &tys));
    assert!(!useful(&env, &rows, &[var(0, vec![])], &tys));
    // An or-pattern is useful if any alternative is.
    let q = P::Or(vec![var(0, vec![]), var(1, vec![P::Wild])]);
    assert!(useful(&env, &rows, &[q], &tys));
}

#[test]
fn ints_need_a_wildcard() {
    let types: Vec<TypeInfo> = Vec::new();
    let env = Env { types: &types };
    let tys = [Type::Rust("i64".into(), Vec::new())];
    let rows = vec![
        vec![P::Ctor(Ctor::Int(0), vec![])],
        vec![P::Ctor(Ctor::Int(1), vec![])],
    ];
    let w = missing(&env, &rows, &tys).unwrap();
    assert_eq!(show(&env, &w[0], &tys[0]), "2");
    let rows = vec![vec![P::Ctor(Ctor::Int(0), vec![])], vec![P::Wild]];
    assert!(missing(&env, &rows, &tys).is_none());
}

#[test]
fn bools_and_optionals() {
    let types: Vec<TypeInfo> = Vec::new();
    let env = Env { types: &types };
    let tys = [Type::Optional(Box::new(Type::Rust(
        "bool".into(),
        Vec::new(),
    )))];
    let some = |b| P::Ctor(Ctor::Some, vec![P::Ctor(Ctor::Bool(b), vec![])]);
    let rows = vec![vec![P::Ctor(Ctor::None, vec![])], vec![some(true)]];
    let w = missing(&env, &rows, &tys).unwrap();
    assert_eq!(show(&env, &w[0], &tys[0]), "False");
    let rows = vec![
        vec![P::Ctor(Ctor::None, vec![])],
        vec![some(true)],
        vec![some(false)],
    ];
    assert!(missing(&env, &rows, &tys).is_none());
}
