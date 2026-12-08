use crate::pipeline::ast::*;
use crate::pipeline::parser::tests::{messages, parse_ok};
use crate::pipeline::sema::checker::tests::{errs, errs_ok};

#[test]
fn contracts_modules_and_postings() {
    let src = "contract C[T]:\n    id: str\n    def req(x: T) -> str\n    def dflt(x: T) -> str:\n        return Self.req(x)\n\nmodule M implements C[int]:\n    id = \"m\"\n\n    def req(x: int) -> str:\n        return \"\"\n\nposting P(int):\n    id = \"p\"\n\n    def req(x):\n        return \"\"\n";
    let m = parse_ok(src);
    assert_eq!(m.decls.len(), 3);
    let c = &m.decls[0];
    assert_eq!(c.head, DeclHead::Contract);
    assert_eq!(c.type_params.len(), 1);
    let bodies: Vec<bool> = c
        .members
        .iter()
        .filter_map(|m| match m {
            Member::Decl(d) => Some(d.body.is_some()),
            _ => None,
        })
        .collect();
    assert_eq!(bodies, [false, true]);
    let imp = &m.decls[1];
    assert_eq!(imp.head, DeclHead::Module);
    assert!(imp.relation.is_some());
    assert!(matches!(imp.members[0], Member::Const(_)));
    let p = &m.decls[2];
    assert_eq!(p.head, DeclHead::Posting);
    assert!(p.value.is_some());
    let Member::Decl(hook) = &p.members[1] else {
        panic!("a hook")
    };
    assert!(hook.params.as_ref().unwrap()[0].ty.is_none());
    assert!(hook.ret.is_none());
}

#[test]
fn hook_errors() {
    // Annotations are required outside a posting.
    assert!(!messages("module M implements C[int]:\n    def f(x):\n        return 1\n").is_empty());
    // A hook without a body is only for contracts.
    assert!(!messages("module M implements C[int]:\n    def f(x: int) -> int\n").is_empty());
    assert!(!messages("module M:\n    id = \"x\"\n").is_empty());
}

#[test]
fn contract_raises() {
    let c = "contract Source:\n    def read(n: int) -> int raises Oops\n\nmodule Raiser implements Source:\n    def read(n: int) -> int raises Oops:\n        raise Oops(message=\"x\")\n\nmodule Plain implements Source:\n    def read(n: int) -> int:\n        return n\n\n";
    errs_ok(&format!(
        "{c}def f(s: Source) -> int raises Oops:\n    return s.read(1)\n"
    ));
    assert_eq!(
        errs(&format!(
            "{c}def f(s: Source) -> int:\n    return s.read(1)\n"
        )),
        ["`s.read` can raise `Oops`, which `f` doesn't declare"]
    );
    // a direct call uses the implementation's own set
    errs_ok(&format!("{c}def f() -> int:\n    return Plain.read(1)\n"));
    assert_eq!(
            errs("contract Source:\n    def read(n: int) -> int\n\nmodule Raiser implements Source:\n    def read(n: int) -> int raises Oops:\n        raise Oops(message=\"x\")\n"),
            ["`Raiser.read` can raise `Oops`, which `Source.read` doesn't declare"]
        );
}

const MODEL: &str = "contract Model[K]:\n    def key(self) -> K\n\n    def has(self, k: K) -> bool\n\n\nrecord UserId(int)\n\n\nrecord OrderId(int)\n\n\nrecord User implements Model[UserId]:\n    id: UserId\n\n    def key(self) -> UserId:\n        return self.id\n\n    def has(self, k: UserId) -> bool:\n        return self.id == k\n\n\ndef key_of[K, T: Model[K]](x: T) -> K:\n    return x.key()\n\n\n";

#[test]
fn a_bound_with_type_arguments_infers_the_arguments_from_the_implementation() {
    errs_ok(&format!(
        "{MODEL}def f(u: User) -> UserId:\n    return key_of(u)\n"
    ));
    assert_eq!(
        errs(&format!(
            "{MODEL}def f(u: User) -> int:\n    return key_of(u)\n"
        )),
        ["expected `int`, found `UserId`"]
    );
}

#[test]
fn a_type_must_implement_the_bound_with_the_same_type_arguments() {
    let src = "def g[K, T: Model[K]](x: T, k: K) -> K:\n    return k\n\n\ndef f(u: User) -> OrderId:\n    return g(u, OrderId(1))\n";
    assert_eq!(
        errs(&format!("{MODEL}{src}")),
        ["`User` can't be used for `T`, which must implement `Model[OrderId]`"]
    );
}

#[test]
fn a_hook_must_have_the_signature_the_type_arguments_give() {
    let src = "contract Model[K]:\n    def key(self) -> K\n\n\nrecord User implements Model[str]:\n    id: int\n\n    def key(self) -> int:\n        return self.id\n";
    assert_eq!(
        errs(src),
        ["`key` must have the signature of the hook in `Model`"]
    );
}

#[test]
fn a_contract_takes_as_many_type_arguments_as_it_declares() {
    let src = "contract Model[K]:\n    def key(self) -> K\n\n\nrecord User implements Model:\n    id: int\n\n    def key(self) -> int:\n        return self.id\n";
    assert_eq!(
        errs(src),
        ["`Model` takes 1 type argument, as in `Model[K]`"]
    );
}

#[test]
fn a_type_implements_a_contract_once() {
    let src = "contract Model[K]:\n    def key(self) -> K\n\n\nrecord User implements Model[int], Model[str]:\n    id: int\n\n    def key(self) -> int:\n        return self.id\n";
    assert_eq!(errs(src), ["`User` implements `Model` twice"]);
}

#[test]
fn a_contract_with_type_parameters_has_no_default_hooks() {
    let src = "contract Model[K]:\n    def key(self) -> K\n\n    def twice(self) -> int:\n        return 2\n";
    assert_eq!(
        errs(src),
        ["a contract with type parameters can't have default hooks yet"]
    );
}
