use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::pipeline::sema::checker::tests::diags;
use crate::{check_project, ProjectSpec, SourceMap};

/// The error messages of a one-file project (`from json import Json` needs
/// the module graph, which `diags` doesn't build).
fn project(src: &str) -> Vec<String> {
    let main = PathBuf::from("/proj/main.ouro");
    let texts: HashMap<PathBuf, String> = HashMap::from([(main.clone(), src.to_string())]);
    let spec = ProjectSpec {
        root: PathBuf::from("/proj"),
        files: vec![main.clone()],
        entry: Some(main),
    };
    let read = |p: &Path| -> Result<String, String> {
        texts.get(p).cloned().ok_or_else(|| "missing".to_string())
    };
    let mut map = SourceMap::new();
    check_project(&mut map, &spec, &read)
        .into_iter()
        .filter(|d| d.is_error())
        .map(|d| d.message)
        .collect()
}

fn pass(src: &str) {
    let d = project(src);
    assert!(d.is_empty(), "{d:?}\n{src}");
}

const HEAD: &str = "from json import Json\n\n";

fn json(body: &str) -> Vec<String> {
    project(&format!("{HEAD}{body}\n\ndef main() -> None:\n    pass\n"))
}

#[test]
fn json_types_pass() {
    pass(&format!(
        "{HEAD}record Tag(str)\n\nenum Kind implements Json:\n    A\n    B\n\nrecord Page[T] implements Json:\n    items: list[T]\n    first: T | None = None\n\nrecord User implements Json:\n    name: str\n    age: int\n    score: float\n    ok: bool\n    born: Date\n    seen: DateTime | None = None\n    tags: list[Tag]\n    kind: Kind\n    pages: list[Page[int]]\n\nenum Event implements Json:\n    Joined(user: User)\n    Left(reason: str | None)\n\ndef main() -> None:\n    pass\n"
    ));
}

#[test]
fn not_available_without_import() {
    assert_eq!(
        diags("record R implements Json:\n    a: int\n"),
        ["`Json` isn't available in this file"]
    );
}

#[test]
fn field_must_be_json() {
    let src = "record User:\n    name: str\n\nrecord NewUser implements Json:\n    name: str\n    author: User\n";
    assert_eq!(json(src), ["`NewUser` can't implement `Json`"]);
    assert_eq!(
        json("record R implements Json:\n    a: int\n    b: list[str | None]\n    c: tuple[int, int]\n"),
        ["`R` can't implement `Json`"]
    );
    assert_eq!(
        json("record R implements Json:\n    f: fn(int) -> int\n"),
        ["`R` can't implement `Json`"]
    );
}

#[test]
fn nested_json_types_pass() {
    let src = "record A implements Json:\n    n: int\n\nrecord B implements Json:\n    items: list[A | None]\n\nrecord C(A)\n\nrecord D implements Json:\n    c: C\n";
    pass(&format!("{HEAD}{src}\n\ndef main() -> None:\n    pass\n"));
}

#[test]
fn wrapped_value_must_be_json() {
    assert_eq!(
        json("record Pair(tuple[int, int]) implements Json"),
        ["`Pair` can't implement `Json`"]
    );
    pass(&format!(
        "{HEAD}record Name(str)\n\nrecord R implements Json:\n    n: Name\n\ndef main() -> None:\n    pass\n"
    ));
    assert_eq!(
        json("record Bag(tuple[int, int])\n\nrecord R implements Json:\n    b: Bag"),
        ["`R` can't implement `Json`"]
    );
}

#[test]
fn enum_payload_must_be_json() {
    assert_eq!(
        json("record User:\n    n: str\n\nenum E implements Json:\n    A(u: User)\n    B(n: int)"),
        ["`E` can't implement `Json`"]
    );
}

#[test]
fn own_encode_or_decode_is_rejected() {
    assert_eq!(
        json("record R implements Json:\n    a: int\n\n    def encode(self) -> str:\n        return \"\""),
        ["`R` implements `Json`, so `encode` is generated"]
    );
    assert_eq!(
        json("record R implements Json:\n    a: int\n\n    def decode(self) -> str:\n        return \"\""),
        ["`R` implements `Json`, so `decode` is generated"]
    );
    // Without `Json` the names are free.
    pass("record R:\n    a: int\n\n    def encode(self) -> str:\n        return \"\"\n\ndef main() -> None:\n    pass\n");
}

#[test]
fn json_is_the_records_only_contract() {
    assert!(!json("record R implements Json, Eq:\n    a: int").is_empty());
}

const USER: &str = "record User implements Json:\n    name: str\n\nrecord Plain:\n    n: int\n\nenum Kind implements Json:\n    A\n    B\n\nrecord Page[T] implements Json:\n    items: list[T]\n\n";

#[test]
fn encode_returns_str() {
    let src = format!("from json import Json, ValidationError\n\n{USER}def f(u: User, k: Kind) -> None:\n    s: str = u.encode()\n    t: str = k.encode()\n");
    pass(&format!("{src}\ndef main() -> None:\n    pass\n"));
    assert_eq!(
        project(&format!("from json import Json\n\n{USER}def f(u: User) -> None:\n    n: int = u.encode()\n\ndef main() -> None:\n    pass\n")).len(),
        1
    );
}

#[test]
fn decode_returns_the_type_and_raises() {
    let head = format!("from json import Json, ValidationError\n\n{USER}");
    pass(&format!("{head}def f(t: str) -> User raises ValidationError:\n    return User.decode(t)\n\ndef main() -> None:\n    pass\n"));
    pass(&format!("{head}def f(t: str) -> Kind raises ValidationError:\n    return Kind.decode(t)\n\ndef main() -> None:\n    pass\n"));
    pass(&format!("{head}def f(t: str) -> Page[User] raises ValidationError:\n    p: Page[User] = Page.decode(t)\n    return p\n\ndef main() -> None:\n    pass\n"));
    // Handled in `try`.
    pass(&format!("{head}def f(t: str) -> int:\n    try:\n        u = User.decode(t)\n        return 1\n    except ValidationError as e:\n        return e.status\n\ndef main() -> None:\n    pass\n"));
    // The decoded value has the type.
    assert_eq!(
        project(&format!("{head}def f(t: str) -> int raises ValidationError:\n    return User.decode(t)\n\ndef main() -> None:\n    pass\n")).len(),
        1
    );
}

#[test]
fn unhandled_validation_error_is_an_error() {
    let head = format!("from json import Json, ValidationError\n\n{USER}");
    let d = project(&format!("{head}def f(t: str) -> User:\n    return User.decode(t)\n\ndef main() -> None:\n    pass\n"));
    assert_eq!(d.len(), 1, "{d:?}");
}

#[test]
fn non_json_receiver_is_an_error() {
    let head = format!("from json import Json\n\n{USER}");
    assert_eq!(
        project(&format!("{head}def f(p: Plain) -> str:\n    return p.encode()\n\ndef main() -> None:\n    pass\n")),
        ["`Plain` isn't `Json`"]
    );
    assert_eq!(
        project(&format!("{head}def f(t: str) -> None:\n    p = Plain.decode(t)\n\ndef main() -> None:\n    pass\n")),
        ["`Plain` isn't `Json`"]
    );
}

#[test]
fn generic_argument_must_be_json() {
    let head = format!("from json import Json, ValidationError\n\n{USER}");
    let d = project(&format!("{head}def f(p: Page[Plain]) -> str:\n    return p.encode()\n\ndef main() -> None:\n    pass\n"));
    assert_eq!(
        d,
        ["`Page[Plain]` isn't `Json`, because `Plain` isn't `Json`"]
    );
    let d = project(&format!("{head}def f(t: str) -> None raises ValidationError:\n    p: Page[Plain] = Page.decode(t)\n\ndef main() -> None:\n    pass\n"));
    assert_eq!(
        d,
        ["`Page[Plain]` isn't `Json`, because `Plain` isn't `Json`"]
    );
    let d = project(&format!("{head}def f(t: str) -> None raises ValidationError:\n    p = Page.decode(t)\n\ndef main() -> None:\n    pass\n"));
    assert_eq!(d, ["can't tell which `Page` to decode"]);
}

#[test]
fn wrong_arguments_are_errors() {
    let head = format!("from json import Json, ValidationError\n\n{USER}");
    for body in [
        "u.encode(1)",
        "User.decode()",
        "User.decode(1)",
        "User.decode(\"a\", \"b\")",
    ] {
        let d = project(&format!("{head}def f(u: User) -> None raises ValidationError:\n    x = {body}\n\ndef main() -> None:\n    pass\n"));
        assert_eq!(d.len(), 1, "{body}: {d:?}");
    }
}

#[test]
fn type_parameter_is_an_error_at_the_call() {
    let head = format!("from json import Json, ValidationError\n\n{USER}");
    let d = project(&format!(
        "{head}def f[T](p: Page[T]) -> str:\n    return p.encode()\n\ndef main() -> None:\n    pass\n"
    ));
    assert_eq!(d, ["can't encode or decode `Page[T]` here"]);
}

#[test]
fn decode_takes_its_type_from_an_except_annotation() {
    let head = format!("from json import Json, ValidationError\n\n{USER}");
    pass(&format!(
        "{head}def f(t: str) -> int:\n    p: Page[User] = Page.decode(t) except e:\n        return e.status\n    return 1\n\ndef main() -> None:\n    pass\n"
    ));
}
