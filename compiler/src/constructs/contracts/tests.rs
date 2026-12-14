use crate::pipeline::parser::tests::{messages, parse_ok};
use crate::pipeline::sema::checker::tests::{errs, errs_ok};
use crate::pipeline::tree::{params, relation, v, Kind};

#[test]
fn contracts_modules_and_postings() {
    let src = "contract C[T]:\n    id: str\n    def req(x: T) -> str\n    def dflt(x: T) -> str:\n        return Self.req(x)\n\nmodule M implements C[int]:\n    id = \"m\"\n\n    def req(x: int) -> str:\n        return \"\"\n\nposting P(int):\n    id = \"p\"\n\n    def req(x):\n        return \"\"\n";
    let m = parse_ok(src);
    assert_eq!(m.len(), 3);
    let c = v::DeclParts(&m[0]);
    assert_eq!(c.kind(), Kind::Contract);
    assert_eq!(c.tparams().items().len(), 1);
    let bodies: Vec<bool> = c
        .members()
        .items()
        .filter_map(|m| match m {
            v::Member::Decl(d) => Some(d.parts().body().is_some()),
            _ => None,
        })
        .collect();
    assert_eq!(bodies, [false, true]);
    let imp = v::DeclParts(&m[1]);
    assert_eq!(imp.kind(), Kind::Module);
    assert!(relation(imp).is_some());
    assert!(matches!(
        imp.members().items().next(),
        Some(v::Member::Const(_))
    ));
    let p = v::DeclParts(&m[2]);
    assert_eq!(p.kind(), Kind::Posting);
    assert!(p.value().is_some());
    let Some(v::Member::Decl(hook)) = p.members().items().nth(1) else {
        panic!("a hook")
    };
    let hook = hook.parts();
    assert!(params(hook).unwrap()[0].ty().is_none());
    assert!(hook.ret().is_none());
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

const DESCRIBE: &str = "contract Describe:\n    def describe(self) -> str\n\n\nrecord Box[T]:\n    item: T\n\n\nrecord Plain:\n    n: int\n\n\nint implements Describe:\n    def describe(self) -> str:\n        return str(self)\n\n\n[T: Describe] Box[T] implements Describe:\n    def describe(self) -> str:\n        return self.item.describe()\n\n\ndef show[T: Describe](x: T) -> str:\n    return x.describe()\n\n\n";

#[test]
fn an_implementation_outside_the_declaration_parses() {
    let m = parse_ok(DESCRIBE);
    let imp = v::DeclParts(&m[3]);
    assert_eq!(imp.kind(), Kind::Impl);
    assert_eq!(imp.tparams().items().len(), 0);
    let generic = v::DeclParts(&m[4]);
    let tparams: Vec<v::Tparam> = generic.tparams().items().collect();
    assert_eq!(tparams.len(), 1);
    assert!(tparams[0].bound().is_some());
    assert_eq!(generic.members().items().len(), 1);
}

#[test]
fn a_type_implements_a_contract_outside_its_declaration() {
    errs_ok(&format!(
        "{DESCRIBE}def f() -> str:\n    return show(Box(item=Box(item=3)))\n"
    ));
}

#[test]
fn an_implementation_applies_only_when_its_bounds_hold() {
    assert_eq!(
        errs(&format!(
            "{DESCRIBE}def f() -> str:\n    return show(Box(item=Plain(n=1)))\n"
        )),
        ["`Box[Plain]` can't be used for `T`, which must implement `Describe`"]
    );
}

#[test]
fn an_implementation_outside_the_declaration_supplies_every_hook() {
    let src = "contract Describe:\n    def describe(self) -> str\n\n    def twice(self) -> str\n\n\nint implements Describe:\n    def describe(self) -> str:\n        return \"\"\n";
    assert_eq!(
        errs(src),
        ["`int implements Describe` is missing the hook `twice`"]
    );
}

#[test]
fn a_type_has_one_implementation_of_a_contract() {
    let src = format!(
        "{DESCRIBE}int implements Describe:\n    def describe(self) -> str:\n        return \"\"\n"
    );
    assert_eq!(errs(&src), ["`int` already implements `Describe`"]);
    let src = format!(
        "{DESCRIBE}Plain implements Describe:\n    def describe(self) -> str:\n        return \"\"\n\n\nPlain implements Describe:\n    def describe(self) -> str:\n        return \"\"\n"
    );
    assert_eq!(errs(&src), ["`Plain` already implements `Describe`"]);
}

#[test]
fn a_record_over_a_type_shares_the_implementation_of_its_base() {
    errs_ok(&format!(
        "{DESCRIBE}record Meters(int) implements Describe\n\n\ndef f() -> str:\n    return show(Meters(2))\n"
    ));
    assert_eq!(
        errs(&format!("{DESCRIBE}record Name(str) implements Describe\n")),
        ["`Name` implements `Describe`, so it needs a method `describe`"]
    );
}

#[test]
fn an_implementation_must_be_in_a_module_of_the_type_the_contract_or_its_arguments() {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    let lib = "contract Describe:\n    def describe(self) -> str\n\n\nrecord Plain:\n    n: int\n";
    let main = "from lib import Describe, Plain\n\n\nPlain implements Describe:\n    def describe(self) -> str:\n        return \"\"\n\n\ndef main() -> None:\n    print(\"\")\n";
    let paths = (
        PathBuf::from("/proj/main.ouro"),
        PathBuf::from("/proj/lib.ouro"),
    );
    let texts = HashMap::from([(paths.0.clone(), main), (paths.1.clone(), lib)]);
    let spec = crate::ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![paths.0.clone(), paths.1.clone()],
        entry: Some(paths.0.clone()),
    };
    let read = |p: &Path| {
        texts
            .get(p)
            .map(|s| s.to_string())
            .ok_or_else(|| "missing".to_string())
    };
    let mut map = crate::SourceMap::new();
    let a = crate::analyze_project(&mut map, &spec, &read);
    let errors: Vec<String> = a
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d| d.message.clone())
        .collect();
    assert_eq!(
        errors,
        ["this module can't implement `Describe` for `Plain`"]
    );
}

#[test]
fn a_hook_of_an_outside_implementation_is_a_method_of_the_type() {
    errs_ok(&format!(
        "{DESCRIBE}def f(b: Box[int]) -> str:\n    return b.describe() + 4.describe()\n"
    ));
    assert_eq!(
        errs(&format!(
            "{DESCRIBE}def f(p: Plain) -> str:\n    return p.describe()\n"
        )),
        ["`Plain` has no method `describe`"]
    );
}
