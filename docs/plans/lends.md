# OURO-23: lending functions and `with`

**Goal:** Build `-> T lends` (on `def`s and `fn` types), the yield-once rule, a built-in `Outcome`, and `with f(x) as name:` in every stage: parser, checker, codegen, formatter, tree-sitter grammar and language server. A lending function compiles to a function that takes a type-erased borrower closure. The `with` block becomes that closure, so its returns and errors go through the cleanup.

## Decisions (internal; recorded as one judgment-calls entry)

1. `Outcome` is `enum Outcome: Ok / Failed` in `sema/prelude.ouro`. A user's own `Outcome` hides it, as any prelude name does.
2. `yield` is only a statement: `yield e`, `name = yield e` or `_ = yield e`, with no annotation. It's `StmtKind::Yield { target: Option<BindTarget>, value }`.
3. `yield` may be at the top of the body or inside `if`/`elif`/`else` and `match` arms. It may not be inside a `try` body, an `except` arm, or a `with` block.
4. Only top-level `def`s and `fn(...) -> T lends` types can lend. Methods, hooks, properties, `main`, forms and generic `def`s can't.
5. `return g(...)` counts as that path's yield. It's allowed only before the yield, and `g` must lend exactly `T`. Any other `return` is an error.
6. The `with` callee must be a call to a lending top-level `def`, or to a local or parameter whose type is a lending `fn`. `as name` is required, and `as _` is allowed. The name and the block's bindings stay inside the block. An unused name gets the usual warning.
7. A lending function always lowers to `Result<(), __Raised>`, even without `raises`. It's never made into a tail-call loop.
8. "Cleanup can't raise" uses `raise_out`/`frames`. An error that reaches the function's edge after the yield is reported as "cleanup can't raise".

## Lowering

### A lending def

```rust
fn f(params, __with: &mut dyn FnMut(T) -> Result<(), crate::__Raised>) -> Result<(), crate::__Raised> {
    let mut __lent = Ok(());
    <body>;
    __lent
}
```

- **Errors in setup** go through `propagate()`, which emits `return Err(e)`. Nothing was lent, so no cleanup runs.
- **`name = yield v`** becomes `__lent = __with(v); let v_name = if __lent.is_ok() { Outcome::Ok } else { Outcome::Failed };`. The code after it is the cleanup, in the same Rust scope.
- **`return g(a)`** becomes `return g(a, __with);`. When `g` is a value, it becomes `return (g.0)(a, __with);`.

### A `with` statement

`with f(a) as s: B` lowers to these parts, in order:

1. `let mut __retN: Option<R> = None;`. `R` is the current function's return type, or `()` inside a lending function.
2. The arguments go into temporaries in source order, in the outer context.
3. `let __rN = f(__a.., &mut |v_s: T| -> Result<(), crate::__Raised> { B; Ok(()) });`
4. `if let Err(__e) = __rN { <propagate("__e")> }`
5. `if let Some(__v) = __retN { <return __v in the outer context> }`
6. `unreachable!()` if `flow` says the `with` always exits.

Inside the closure:

- `Gen` saves `targets`, `caught` and `tail`, and sets `targets` to `[None]`.
- A new stack, `Gen.lend_rets`, turns `return v` into `{ __retN = Some(v); return Ok(()); }`.
- Tail calls are off while `lend_rets` isn't empty.

## Steps

1. **Syntax and name resolution.**
   - `with` and `yield` become real tokens: drop them from `RESERVED` and from the "doesn't exist" hints. The `finally` hint now points to lending. `lends` is contextual.
   - New AST: `Decl.lends`, `lends` on `TypeExprKind::Fn`, `StmtKind::Yield` and `StmtKind::With`.
   - Parsing goes in `constructs/lending/parse.rs`. Scoping goes in `resolve/walk.rs`, and `flow.rs` handles both new statements. Exhaustive matches elsewhere get placeholder arms.
   - Add the `mod.rs` doc comment and parse tests.
   - Check: `just compile`, `just test-construct lending`.
2. **Formatter.**
   - Format `-> T lends raises E`, `fn(A) -> T lends`, `yield` and `with ... as ...:`.
   - Files: `constructs/lending/fmt.rs`, `pipeline/fmt/mod.rs`, `constructs/functions/fmt.rs`, `tests/fmt/lending.{in,out}.ouro`.
   - Check: `just test-construct lending`.
3. **Signatures and types.**
   - Add `FuncSig.lends` and `Type::Fn { lends }`. `Display` and unification take `lends` into account.
   - Add `Outcome` to the prelude.
   - Add the placement errors from decision 4, and skip the missing-return check for lending functions.
   - Fail fixtures.
   - Check: `just compile`, `just test-construct lending`.
4. **Checker body rules.**
   - Path analysis in `lending/check.rs`: yield twice, a path with no yield, a yield in a non-lending function, a yield in `try` or `with`, a yield after `return g()`.
   - The yield's value has type `T`, and a bound name has type `Outcome`.
   - The `return` rule from decision 5.
   - The cleanup-can't-raise flag.
   - A plain call to a lending function is an error, with the decision's wording.
   - `with` checking: the name has type `T`, a frame wraps the block, and its errors go through `raise_out`.
   - Fail and warn fixtures.
   - Check: `just test-construct lending`.
5. **Codegen for lending defs.**
   - Lending `def`s, `yield`, `return g()`, and `fn_dyn`/`func_value` for lending types.
   - Files: `constructs/lending/codegen.rs`, `constructs/functions/codegen.rs`, `pipeline/codegen/types.rs`.
   - Check: `just compile`.
6. **Codegen for `with`.**
   - `lend_rets`, and saving and restoring the codegen targets around the closure.
   - Pass fixtures:
     - a normal end, `return` from the block, an error caught by an outer `try`
     - setup raises, nested `with`s, `with` in an `except` arm with a bare `raise`
     - a recursive call in the block, `return g()` delegation, lending through a `fn` parameter
   - Check: `just test-construct lending`.
7. **Grammar and language server.**
   - Tree-sitter: `lends` in signatures and `fn` types, `yield_statement`, `with_statement`, highlights, indents and folds, and `test/corpus/lending.txt`.
   - LSP: hover on a lending def shows `-> T lends`, and hover on a `with` name shows `T`.
   - Check: `just grammar`, `just test-editors`, `just test-lsp`.
8. **Docs.**
   - `decisions.md`: the lending section is now built.
   - `guide.md`: a new "Lending and `with`" section with an output block.
   - `architecture.md`: lending lowering.
   - `judgment-calls.md`: the entry for the decisions above.
   - Check: `just ci`.

## Out of scope

- `dependency` and the rest of serve.md
- generators
- `lends` on methods, hooks, properties, forms or generics
- the borrower's error in `Outcome`
- several resources in one `with`
- lambdas that lend
