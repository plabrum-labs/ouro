use crate::driver::span::FileId;
use crate::pipeline::parser::parse;

fn warnings(src: &str) -> Vec<String> {
    let out = parse(FileId(0), src);
    let errors: Vec<_> = out.diagnostics.iter().map(|d| d.span).collect();
    let (_, diags) = crate::pipeline::sema::analyze(&out.module, src, &errors);
    diags
        .into_iter()
        .filter(|d| !d.is_error())
        .map(|d| d.message)
        .collect()
}

#[test]
fn unused_locals_including_in_branches() {
    let src = "\
def main() -> None:
    a = 1
    b = 2
    if b > 0:
        c = 3
    else:
        d = 4
        print(d)
";
    assert_eq!(warnings(src), ["`a` is never used", "`c` is never used"]);
}

#[test]
fn unused_comprehension_names() {
    let src = "\
def main() -> None:
    xs = [0 for i in range(3)]
    ys = [0 for _ in xs]
    zs = [0 for _i in ys]
    print(len([x for x in zs]))
";
    assert_eq!(warnings(src), ["`i` is never used"]);
}

#[test]
fn parameters_and_underscore_names_are_exempt() {
    let src = "\
def f(unused_param: int) -> None:
    _x = 1
    _ = f(2)

def main() -> None:
    f(1)
";
    assert!(warnings(src).is_empty(), "{:?}", warnings(src));
}

#[test]
fn unused_functions() {
    let src = "\
def helper() -> int:
    return 1

def countdown(n: int) -> None:
    if n > 0:
        countdown(n - 1)

def _private() -> None:
    pass

def used() -> None:
    pass

def main() -> None:
    used()
";
    assert_eq!(
        warnings(src),
        [
            "function `helper` is never called",
            "function `countdown` is never called"
        ]
    );
}

#[test]
fn quiet_where_a_syntax_error_may_have_dropped_a_use() {
    let src = "\
def helper() -> int:
    return 1

def broken() -> None:
    x = 1
    print(x +

def main() -> None:
    y = 2
";
    // `y` is in an undamaged function; `x` and `helper` might have been
    // used by the code that failed to parse.
    assert_eq!(warnings(src), ["`y` is never used"]);
}

#[test]
fn quiet_about_a_local_whose_use_may_be_misspelled() {
    let src = "\
def f() -> int:
    subtotal = 1
    return subtotl

def main() -> None:
    print(f())
";
    assert!(warnings(src).is_empty(), "{:?}", warnings(src));
}

#[test]
fn a_library_module_has_no_function_warnings() {
    let src = "\
def helper() -> int:
    return 1
";
    assert!(warnings(src).is_empty(), "{:?}", warnings(src));
}

#[test]
fn methods_are_checked_but_never_reported_unused() {
    let src = "\
record R:
    a: int

    def m(self) -> int:
        spare = 1
        return helper(self.a)

    property p(self) -> int:
        return self.a

def helper(n: int) -> int:
    return n

def main() -> None:
    print(R(a=1).a)
";
    // `helper` is only called from a method: that counts as a use.
    assert_eq!(warnings(src), ["`spare` is never used"]);
}
