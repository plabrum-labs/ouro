use super::*;

fn opt(t: Type) -> Type {
    optional(t)
}

fn int() -> Type {
    Type::Named(DefId(100), "int".into(), Vec::new())
}

fn float() -> Type {
    Type::Named(DefId(101), "float".into(), Vec::new())
}

fn string() -> Type {
    Type::Named(DefId(102), "str".into(), Vec::new())
}

fn rust(name: &str) -> Type {
    Type::Rust(name.into(), Vec::new())
}

#[test]
fn same_named_types_display_with_their_module() {
    let a = Type::Named(DefId(1), "Point".into(), Vec::new());
    let b = Type::Named(DefId(2), "Point".into(), Vec::new());
    set_qualified_names(HashMap::from([
        (DefId(1), "geometry.Point".into()),
        (DefId(2), "shapes.Point".into()),
    ]));
    assert_eq!(a.to_string(), "geometry.Point");
    assert_eq!(opt(b.clone()).to_string(), "shapes.Point | None");
    assert_eq!(b.message_name().as_deref(), Some("shapes.Point"));
    set_qualified_names(HashMap::new());
    assert_eq!(a.to_string(), "Point");
}

#[test]
fn optional_flattens() {
    let int_opt = opt(int());
    assert_eq!(int_opt, Type::Optional(Box::new(int())));
    assert_eq!(opt(int_opt.clone()), int_opt);
    assert_eq!(opt(opt(opt(string()))), opt(string()));
    assert_eq!(opt(Type::None), Type::None);
    assert_eq!(opt(Type::Error), Type::Error);
    // A list of optionals is not itself optional.
    let l = Type::List(Box::new(int_opt.clone()));
    assert_eq!(opt(l.clone()), Type::Optional(Box::new(l)));
}

#[test]
fn optional_subtyping() {
    let int_opt = opt(int());
    assert!(is_subtype(&int(), &int()));
    assert!(is_subtype(&int(), &int_opt));
    assert!(is_subtype(&Type::None, &int_opt));
    assert!(is_subtype(&int_opt, &int_opt));
    assert!(!is_subtype(&int_opt, &int()));
    assert!(!is_subtype(&Type::None, &int()));
    assert!(!is_subtype(&float(), &int_opt));
    assert!(!is_subtype(&int(), &float()));
    // Covariance.
    assert!(is_subtype(
        &Type::List(Box::new(int())),
        &Type::List(Box::new(int_opt.clone()))
    ));
    assert!(is_subtype(
        &Type::Tuple(vec![int(), Type::None]),
        &Type::Tuple(vec![int_opt.clone(), int_opt.clone()])
    ));
    // Error is compatible both ways.
    assert!(is_subtype(&Type::Error, &int()));
    assert!(is_subtype(&string(), &Type::Error));
}

#[test]
fn join_widens_with_none() {
    let int_opt = opt(int());
    assert_eq!(join(&int(), &Type::None), Some(int_opt.clone()));
    assert_eq!(join(&Type::None, &int()), Some(int_opt.clone()));
    assert_eq!(join(&int(), &int_opt), Some(int_opt.clone()));
    assert_eq!(join(&int_opt, &Type::None), Some(int_opt.clone()));
    assert_eq!(join(&Type::None, &Type::None), Some(Type::None));
    assert_eq!(join(&int(), &float()), None);
    assert_eq!(join(&int(), &opt(string())), None);
    let list = |t: Type| Type::List(Box::new(t));
    assert_eq!(
        join(&list(int()), &list(Type::None)),
        Some(list(int_opt.clone()))
    );
    assert_eq!(
        join(&opt(list(int())), &list(Type::None)),
        Some(opt(list(int_opt.clone())))
    );
    assert_eq!(join(&list(int()), &list(string())), None);
    assert_eq!(
        join(
            &Type::Tuple(vec![int(), Type::None]),
            &Type::Tuple(vec![Type::None, string()])
        ),
        Some(Type::Tuple(vec![int_opt.clone(), opt(string())]))
    );
}

#[test]
fn eq_and_printable() {
    let no = |_: DefId| false;
    let np = |_: TypeParamId| false;
    assert!(
        rust("i64").is_eq(&no, &np) && rust("Str").is_eq(&no, &np) && rust("bool").is_eq(&no, &np)
    );
    assert!(Type::None.is_eq(&no, &np) && opt(rust("i64")).is_eq(&no, &np));
    assert!(!rust("f64").is_eq(&no, &np) && !opt(rust("f64")).is_eq(&no, &np));
    let rec = Type::Named(DefId(0), "R".into(), Vec::new());
    assert!(!rec.is_eq(&no, &np) && opt(rec.clone()).is_eq(&|_| true, &np));
    assert!(!rec.is_printable_with(&no, &np));
    assert!(opt(rust("f64")).is_printable_with(&no, &np));
    assert!(!Type::None.is_printable_with(&no, &np));
    assert!(Type::List(Box::new(rust("i64"))).is_eq(&|_| false, &np));
    assert!(!Type::List(Box::new(rust("f64"))).is_eq(&|_| false, &np));
    assert!(!Type::Tuple(vec![rust("i64"), rust("f64")]).is_eq(&|_| false, &np));
    let list = |t| Type::List(Box::new(t));
    assert!(list(list(rust("i64"))).is_printable_with(&no, &np));
    assert!(!list(rec.clone()).is_printable_with(&no, &np));
    assert!(
        Type::Dict(Box::new(rust("Str")), Box::new(opt(rust("i64")))).is_printable_with(&no, &np)
    );
    assert!(!Type::Dict(Box::new(rust("Str")), Box::new(rec.clone())).is_printable_with(&no, &np));
    assert!(!Type::Dict(Box::new(rec), Box::new(rust("Str"))).is_printable_with(&no, &np));
}

#[test]
fn function_types() {
    let e1 = Type::Named(DefId(1), "E1".into(), Vec::new());
    let e2 = Type::Named(DefId(2), "E2".into(), Vec::new());
    let f = |raises: Vec<Type>| Type::func(vec![int()], string(), raises);
    // Raising less is fine; parameters and results are invariant.
    assert!(is_subtype(&f(vec![]), &f(vec![e1.clone()])));
    assert!(is_subtype(
        &f(vec![e1.clone()]),
        &f(vec![e2.clone(), e1.clone()])
    ));
    assert!(!is_subtype(&f(vec![e1.clone()]), &f(vec![])));
    assert!(!is_subtype(&f(vec![e1.clone()]), &f(vec![e2.clone()])));
    assert!(is_subtype(&f(vec![e1.clone()]), &f(vec![Type::Error])));
    let g = Type::func(vec![int()], opt(string()), vec![]);
    assert!(!is_subtype(&f(vec![]), &g));
    assert!(!is_subtype(&g, &f(vec![])));
    // `None` drops out and order doesn't matter.
    assert_eq!(f(vec![Type::None]), f(vec![]));
    assert_eq!(
        f(vec![e2.clone(), e1.clone()]),
        f(vec![e1.clone(), e2.clone()])
    );
    // Display.
    assert_eq!(f(vec![]).to_string(), "fn(int) -> str");
    assert_eq!(
        f(vec![e2.clone(), e1.clone()]).to_string(),
        "fn(int) -> str raises E1 | E2"
    );
    assert_eq!(opt(f(vec![])).to_string(), "(fn(int) -> str) | None");
    let outer = Type::func(vec![], f(vec![]), vec![e1.clone()]);
    assert_eq!(outer.to_string(), "fn() -> (fn(int) -> str) raises E1");
    assert!(!f(vec![]).is_eq(&|_| true, &|_| true));
    // A function that returns `T | None` collapses at `T = int | None`.
    let tp = Type::Param(TypeParamId(0), "T".into());
    let h = Type::func(vec![tp.clone()], opt(tp.clone()), vec![]);
    assert!(h.collapses(&[(TypeParamId(0), opt(int()))]));
    assert!(!h.collapses(&[(TypeParamId(0), int())]));
}

#[test]
fn display() {
    assert_eq!(opt(int()).to_string(), "int | None");
    assert_eq!(Type::None.to_string(), "None");
    assert_eq!(
        opt(Type::Named(DefId(3), "InvoiceId".into(), Vec::new())).to_string(),
        "InvoiceId | None"
    );
}

#[test]
fn a_union_never_holds_none_after_substitution() {
    let t = Type::Param(TypeParamId(0), "T".into());
    let failure = Type::Named(DefId(5), "Failure".into(), Vec::new());
    let u = union_of(vec![t, failure.clone()]);
    assert_eq!(u.to_string(), "T | Failure");
    assert_eq!(
        u.subst(&[(TypeParamId(0), opt(int()))]),
        opt(Type::Union(vec![int(), failure.clone()]))
    );
    assert_eq!(u.subst(&[(TypeParamId(0), Type::None)]), opt(failure));
}

#[test]
fn a_union_collapses_when_an_argument_is_already_a_member() {
    let t = Type::Param(TypeParamId(0), "T".into());
    let failure = Type::Named(DefId(5), "Failure".into(), Vec::new());
    let u = union_of(vec![t, failure.clone()]);
    assert!(u.collapses(&[(TypeParamId(0), failure)]));
    assert!(!u.collapses(&[(TypeParamId(0), opt(int()))]));
    assert!(opt(u).collapses(&[(TypeParamId(0), opt(int()))]));
}

#[test]
fn a_union_in_a_type_argument_collapses_when_its_members_would_move() {
    let t = Type::Param(TypeParamId(0), "T".into());
    let failure = Type::Named(DefId(5), "Failure".into(), Vec::new());
    let boxed = Type::Named(DefId(9), "Box".into(), vec![union_of(vec![t, failure])]);
    let late = Type::Named(DefId(7), "Late".into(), Vec::new());
    assert!(boxed.collapses(&[(TypeParamId(0), late)]));
    assert!(!boxed.collapses(&[(TypeParamId(0), int())]));
}
