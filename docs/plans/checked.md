# OURO-17: the built-in Checked contract at runtime

**Goal:** a record that says `implements Checked` must have `def check(self) -> None raises Invalid`. Every constructor call, positional wrap and `replace` of that record runs `check`, and the call counts as raising `Invalid`.
Compile-time checking of constant arguments (OURO-18) and decoding (OURO-8) stay out.

## Decisions (each goes into JC-027 in `judgment-calls.md`)

- **Where `Checked` lives:** imported with `from checks import Checked`, as `json.md` shows. It isn't in the prelude, because `decisions.md` says the prelude stays empty.
- **How the import works:** the resolver intercepts it, the same way `from ledger import posting` is handled. A contract hook can't take an untyped `self` today, so `Checked` can't be written as an Ouro `contract` in `checks.ouro`. That file gets a `#` comment describing it instead.
- **Which `checks` counts:** only the shipped module. A project's own `checks.ouro` still wins, and then `implements Checked` reports "isn't available".
- **One contract per record:** `implements Checked` or `implements Eq`, not both. A record wrapping a value already gets `Eq` from its base.
- **`check` signature:** a `def` (not a property), only `self`, returns `None`, raises exactly `Invalid` from `checks`. Anything else is reported at `check`. A missing `check` is reported at `implements Checked`.
- **Enums and generic records:** an enum can't implement `Checked`. A generic record already can't have methods.
- **Raise checking:** constructor, wrap and `replace` calls go through the existing `call_raises`. `h = Handle("phil")` at top level is an error until OURO-18.
- **Recursion:** writing `Handle(...)` or `replace(...)` of the same type directly inside its own `check` is a compile error. Other methods may construct the type.
- **Generated Rust:** a checked build becomes `{ let t = <build>; <check call>(t.clone()).map(move |_| t) }`, passed through `Gen::failing`. Fields filled from defaults are checked too.
- **LSP:** hovering `Checked` shows that it's a contract, its hook and what runs it. Constructor calls are marked as raising.
- **Formatter and tree-sitter:** no change. `implements <type>` already parses.

## Steps

1. **Resolver.** In `pipeline/sema/resolve/imports.rs`, `from checks import Checked` (only from the library `checks`) sets `scopes[m].checked` and counts the import as used. Add the comment to `driver/source/library/checks.ouro`. Check: `just compile`, `just test-construct imports`.
2. **Record relation.** `relation_eq` in `pipeline/sema/checker/decls.rs` accepts `Eq` or `Checked`. A `Checked` that wasn't imported reports "`Checked` isn't available in this file", with a note pointing to `from checks import Checked`. Update the "can only implement `Eq`" messages. Add `checked: Option<FuncId>` to `RecordInfo` in `pipeline/sema/info.rs`. Check: `just compile`.
3. **`check` signature.** New `constructs/records/checked.rs`, called from `record_info`: find `check` and validate its signature. Check: `just test-construct records`.
4. **Raise effect.** At `CallKind::Construct` and `Wrap` (`pipeline/sema/checker/calls.rs`) and at `Replace` (`records/check.rs`), a checked record calls `call_raises` with `Invalid`. Add the self-construction error. Check: `just test-construct errors`.
5. **Codegen.** In `pipeline/codegen/exprs.rs` `special_call`, wrap checked `Construct`, `Wrap` and `Replace` results using a helper in `records/checked.rs`, plus `failing`. Check: `just fixtures contracts`.
6. **Fixtures** in `tests/fixtures/contracts/`:
   - pass: `checked_wrap`, `checked_record_replace`, `checked_in_method`.
   - fail: `checked_missing_check`, `checked_wrong_signature`, `checked_raises_other`, `checked_unhandled`, `checked_not_imported`, `checked_self_construct`, `checked_enum`, `checked_top_level`.

   Check: `just test-construct contracts`.
7. **Language server.** Hover for `Checked` (`lsp/nav/describe.rs` or `lsp/builtins.rs`), with tests for the hover and for the constructor marked as raising. Check: `just test-lsp`, `just test-fmt`, `just test-editors`.
8. **Docs.**
   - `decisions.md`: `Checked` under Contracts, Records and Modules.
   - `json.md`: a status note.
   - `guide.md`: a tested `Handle` example.
   - `architecture.md`: the lowering.
   - `judgment-calls.md`: JC-027.
   - `records/mod.rs`: the doc comment.

   Check: `just test-unit guide`, `just ci`.

## Out of scope

- Checking constant arguments and field defaults at compile time (OURO-18).
- Running `check` on JSON decoding, and `implements Json` (OURO-8).
- Several contracts on one record (`implements Eq, Checked`).
- User-defined contracts with `self` hooks.
