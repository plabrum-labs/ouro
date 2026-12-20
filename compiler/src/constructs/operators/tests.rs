use crate::pipeline::parser::tests::expr_of;
use crate::pipeline::sema::checker::tests::*;

#[test]
fn precedence() {
    assert_eq!(expr_of("1 + 2 * 3 - 4"), "(- (+ 1 (* 2 3)) 4)");
    assert_eq!(expr_of("-2 ** 2"), "(- (** 2 2))");
    assert_eq!(expr_of("2 ** 3 ** 2"), "(** 2 (** 3 2))");
    assert_eq!(expr_of("2 ** -1"), "(** 2 (- 1))");
    assert_eq!(expr_of("a // b % c / d"), "(/ (% (// a b) c) d)");
    assert_eq!(
        expr_of("not a == b and c or d"),
        "(or (and (not (== a b)) c) d)"
    );
    assert_eq!(
        expr_of("a if b or c else d if e else f"),
        "(if (or b c) a (if e d f))"
    );
    assert_eq!(
        expr_of("x is not None and y is None"),
        "(and (is not x None) (is y None))"
    );
    assert_eq!(expr_of("a + b <= c * d"), "(<= (+ a b) (* c d))");
    assert_eq!(expr_of("(a + b) * c"), "(* (paren (+ a b)) c)");
}

#[test]
fn narrowing_after_early_return() {
    ok("def f(x: int | None) -> int:\n    if x is None:\n        return 0\n    return x + 1\n");
    // Without the return, `x` is still optional after the `if`.
    let d =
        diags("def f(x: int | None) -> int:\n    if x is None:\n        pass\n    return x + 1\n");
    assert_eq!(d, ["`x` might be `None`"]);
}

#[test]
fn narrowing_inside_branches() {
    ok("def f(x: int | None) -> int:\n    if x is not None:\n        return x\n    return 0\n");
    ok("def f(x: int | None) -> int:\n    if x is None:\n        return 0\n    else:\n        return x\n");
    // The narrowing doesn't leak out of the branch.
    let d =
        diags("def f(x: int | None) -> int:\n    if x is not None:\n        y = x\n    return x\n");
    assert_eq!(d, ["expected `int`, found `int | None`"]);
    // The `else` of `is not None` sees no narrowing.
    let d = diags("def f(x: int | None) -> int:\n    if x is not None:\n        return 1\n    else:\n        return x\n");
    assert_eq!(d, ["expected `int`, found `int | None`"]);
}

#[test]
fn narrowing_through_and_or_not() {
    ok("def f(x: int | None) -> bool:\n    return x is not None and x > 3\n");
    ok("def f(x: int | None) -> bool:\n    return x is None or x > 3\n");
    ok("def f(x: int | None) -> int:\n    if not x is None:\n        return x\n    return 0\n");
    ok("def f(a: int | None, b: int | None) -> int:\n    if a is not None and b is not None:\n        return a + b\n    return 0\n");
    // `or` gives nothing in its true branch.
    let d = diags("def f(a: int | None, b: int | None) -> int:\n    if a is not None or b is not None:\n        return a\n    return 0\n");
    assert_eq!(d, ["expected `int`, found `int | None`"]);
    // The left side of `and` isn't narrowed by the right.
    let d = diags("def f(x: int | None) -> bool:\n    return x > 3 and x is not None\n");
    assert_eq!(d, ["`x` might be `None`"]);
}

#[test]
fn narrowing_through_elif_and_conditional_expressions() {
    ok("def f(a: int | None, b: int | None) -> int:\n    if a is None:\n        return 0\n    elif b is None:\n        return a\n    return a + b\n");
    ok("def f(x: int | None) -> int:\n    return x if x is not None else 0\n");
    ok("def f(x: int | None) -> int:\n    return 0 if x is None else x\n");
}

#[test]
fn narrowed_uses_are_recorded_as_unwraps() {
    let src = "def f(x: int | None) -> int:\n    if x is None:\n        return 0\n    return x\n";
    let t = typed(src);
    let use_span = span_in(src, "return x", "x");
    assert!(t.unwraps.contains(&use_span));
    assert_eq!(t.expr_types[&use_span], t.int());
    // The `x` in `x is None` is not narrowed.
    assert!(!t.unwraps.contains(&span_in(src, "if x", "x")));
}

#[test]
fn arithmetic_rules() {
    ok("def f(a: int, b: int, x: float, y: float, s: str) -> None:\n    _ = a + b - a * b // a % b ** 2\n    _ = x + y - x * y / x ** y\n    _ = s + s\n    _ = -a\n    _ = -x\n");
    assert_eq!(
        diags("def f(a: int) -> int:\n    return a / 2\n"),
        ["`/` is float division and doesn't work on `int`"]
    );
    assert_eq!(
        diags("def f(a: float) -> float:\n    return a // 2.0\n"),
        ["`//` is integer division and doesn't work on `float`"]
    );
    assert_eq!(
        diags("def f(a: float) -> float:\n    return a + 1\n"),
        ["can't mix `int` and `float` in `+`"]
    );
    assert_eq!(
        diags("def f(a: int) -> float:\n    return a\n"),
        ["expected `float`, found `int`"]
    );
    ok("def f(a: int, x: float) -> float:\n    return float(a) + x + float(int(x))\n");
}

#[test]
fn comparison_and_equality_rules() {
    ok("def f(a: int, s: str, b: bool, x: float, o: int | None) -> bool:\n    return a < 1 and s >= \"a\" and x < 1.0 and a == 1 and s != \"\" and b == True and o == 3 and o != None\n");
    assert_eq!(
        diags("def f(x: float) -> bool:\n    return x == 1.0\n"),
        ["`==` doesn't work on `float`"]
    );
    assert_eq!(
        diags("def f(x: float | None) -> bool:\n    return x != None\n"),
        ["`!=` doesn't work on `float`"]
    );
    assert_eq!(
        diags("def f(a: int) -> bool:\n    return a == \"1\"\n"),
        ["can't compare `int` with `str` using `==`"]
    );
    assert_eq!(
        diags("def f(a: bool) -> bool:\n    return a < True\n"),
        ["`<` doesn't work on `bool`"]
    );
}

#[test]
fn no_truthiness() {
    assert_eq!(
        diags("def f(a: int) -> bool:\n    return a and True\n"),
        ["`and` needs `bool` operands, found `int`"]
    );
    assert_eq!(
        diags("def f(a: str) -> bool:\n    return not a\n"),
        ["`not` needs a `bool`, found `str`"]
    );
    assert_eq!(
        diags("def f(a: int | None) -> int:\n    return 1 if a else 2\n"),
        ["a condition must be `bool`, found `int | None`"]
    );
}

#[test]
fn is_none_rules() {
    assert_eq!(
        diags("def f(x: int) -> bool:\n    return x is None\n"),
        ["`x` is `int`, so it can never be None"]
    );
    assert_eq!(
        diags("def f(x: int | None) -> bool:\n    return x is 3\n"),
        ["`is` can only test for `None`"]
    );
    // A misspelled `None` is one diagnostic, and still narrows.
    assert_eq!(
        diags("def f(x: int | None) -> int:\n    if x is Noen:\n        return 0\n    return x\n"),
        ["unknown name `Noen`"]
    );
}

const COND: &str = "record Cond implements BitAnd[Cond, Cond], BitOr[Cond, Cond], Invert[Cond]:\n    sql: str\n\n    def bit_and(self, other: Cond) -> Cond:\n        return self\n\n    def bit_or(self, other: Cond) -> Cond:\n        return self\n\n    def invert(self) -> Cond:\n        return self\n\n\nrecord Col implements Gt[int, Cond], Equals[str, Cond]:\n    name: str\n\n    def gt(self, other: int) -> Cond:\n        return Cond(sql=self.name)\n\n    def equals(self, other: str) -> Cond:\n        return Cond(sql=self.name)\n\n\n";

#[test]
fn bitwise_operators_bind_between_comparison_and_addition() {
    assert_eq!(expr_of("a | b & c"), "(| a (& b c))");
    assert_eq!(expr_of("a < b | c + d"), "(< a (| b (+ c d)))");
    assert_eq!(expr_of("~a & b"), "(& (~ a) b)");
}

#[test]
fn an_operator_contract_gives_the_operator_its_result_type() {
    ok(&format!(
        "{COND}def f(c: Col) -> Cond:\n    return ~((c > 1) & (c == \"x\")) | (c > 2)\n"
    ));
    assert_eq!(
        diags(&format!("{COND}def f(c: Col) -> int:\n    return c > 1\n")),
        ["expected `int`, found `Cond`"]
    );
}

#[test]
fn an_operator_contract_checks_the_right_operand() {
    assert_eq!(
        diags(&format!(
            "{COND}def f(c: Col) -> Cond:\n    return c > \"a\"\n"
        )),
        ["can't use `>` on `Col` and `str`"]
    );
}

#[test]
fn bitwise_operators_need_a_contract() {
    assert_eq!(
        diags("def f(a: int, b: int) -> int:\n    return a & b\n"),
        ["`&` doesn't work on an `int`"]
    );
    assert_eq!(
        diags("def f(a: bool) -> bool:\n    return ~a\n"),
        ["`~` doesn't work on a `bool`"]
    );
}

#[test]
fn arithmetic_goes_through_the_core_contracts() {
    let money = "record Money implements Add[Money, Money], Neg[Money]:\n    cents: int\n\n    def add(self, other: Money) -> Money:\n        return Money(cents=self.cents + other.cents)\n\n    def neg(self) -> Money:\n        return Money(cents=-self.cents)\n\n\n";
    ok(&format!(
        "{money}def f(a: Money, b: Money) -> Money:\n    return -(a + b)\n"
    ));
    assert_eq!(
        diags(&format!(
            "{money}def f(a: Money) -> Money:\n    return a + 1\n"
        )),
        ["can't use `+` on `Money` and `int`"]
    );
    assert_eq!(
        diags(&format!(
            "{money}def f(a: Money) -> Money:\n    return a - a\n"
        )),
        ["`-` doesn't work on `Money`"]
    );
}

#[test]
fn int_methods_come_from_core() {
    let src = "def f(a: int) -> None:\n    x = a.checked_add(1)\n";
    let t = typed(src);
    assert_eq!(
        t.expr_types[&span_in(src, "x = a.checked_add(1)", "a.checked_add(1)")],
        crate::pipeline::sema::types::optional(t.int())
    );
    assert_eq!(
        diags("def f(a: int) -> None:\n    _ = a.checked_plus(1)\n"),
        ["an `int` has no method `checked_plus`"]
    );
}
