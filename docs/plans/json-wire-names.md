# Plan: wire names for Json (OURO-20)

**Goal:** `x.encode(names=Names.Camel)` and `X.decode(text, names=Names.Camel)` put fields on the wire in camelCase. ValidationError paths use the wire names. Two fields that would get the same wire name are a compile error.

## Decisions (recorded in docs/judgment-calls.md in step 6)

- [design] `Names` is a plain enum in the shipped `json.ouro`, `enum Names: AsWritten, Camel`, imported with `from json import Names`. Leaving `names=` out means `Names.AsWritten`.
- [design] `names=` takes any `Names` value at runtime, not only a constant, so a later `Router(names=...)` can store it and pass it on.
- [design] So a wire-name clash is checked at the declaration of every type that implements `Json`, for every naming option. `user_id` and `userId` in one record is an error even if nothing encodes it with `Names.Camel`. Message: "fields `user_id` and `userId` both go on the wire as `userId` with `Names.Camel`". It points at the second field, with a label on the first.
- [design] Camel rule: drop each `_` that comes after a letter or digit and is followed by one, and uppercase the next character (`like_count` → `likeCount`, `line_2` → `line2`). Leading and trailing underscores stay. Nothing else changes case.
- [design] `Names` renames only record and payload-variant field names. Plain enum case names and the `"type"` key stay as written.
- [design] `names` is keyword-only (`names=`). Passing it by position is the usual "takes N arguments" error.
- [design] Both wire names are worked out at compile time. Generated functions take a `camel: bool` and pick between two string literals, so the runtime does no renaming.

## Steps

1. **Library enum.** Add `enum Names: AsWritten, Camel` (with a docstring) to `compiler/src/driver/source/library/json.ouro`. Add an import test for `from json import Names` in `compiler/src/constructs/imports/tests.rs`. Check: `just test-construct imports`.
2. **Typing `names=`.** In `json_encode_call` and `json_decode_call` (`compiler/src/constructs/json/check.rs`), take a `names` keyword argument out of `args` before `self.args` (`ParamSig` has no defaults). Check it against the `Names` type, found the way `validation_error()` finds `ValidationError`. Store it in `CallKind::JsonEncode` / `JsonDecode` (`compiler/src/pipeline/sema/typed.rs`). Fix the matches in `compiler/src/constructs/json/lsp.rs` and `compiler/src/pipeline/codegen/exprs.rs`. Check: `just test-construct json`.
3. **Duplicate wire names.** `camel(name) -> String` helper in new `compiler/src/constructs/json/names.rs`, unit tests in `compiler/src/constructs/json/tests.rs`. In `check_json`, compare camel names of a record's fields and of each payload variant's fields; report the error above. Check: `just test-construct json`.
4. **Codegen.** Every `__json_enc_N`, `__json_dec_N` and `__json_decode_N` gets a `__camel: bool` parameter, passed down when recursing. In `enc_fields`, `dec_fields` (`j::field`, `push_field`, `missing`) and the `known` lists for `reject_unknown`, use `if __camel { "likeCount" } else { "like_count" }`, or one literal when the names are equal. Problem paths follow since `push_field` gets the wire key. At the call site, the `names` expression becomes `matches!(e, <Names path>::Camel)`, or `false` when absent. Files: `compiler/src/constructs/json/{codegen.rs,encode.rs,decode.rs}`, `compiler/src/pipeline/codegen/exprs.rs`. Check: `just test-construct json`.
5. **Language server.** Hover signatures in `compiler/src/constructs/json/lsp.rs` become `def encode(self, names: Names = Names.AsWritten) -> str` and the matching `decode`. Hover on `Names.Camel` resolves as a library enum. Test in `compiler/src/lsp/project/tests.rs`. Parser, formatter and tree-sitter need no change (keyword args and enum access exist). Check: `just test-lsp`.
6. **Fixtures and docs.** `tests/fixtures/json/` pass: `camel_encode`, `camel_decode_roundtrip`, `camel_problem_paths` (missing, unknown, nested `items[0].unitPrice`), `camel_enum_payload`, `names_runtime_value`; fail: `duplicate_wire_name`, `names_wrong_type`, `names_not_imported`. Docs: `docs/guide.md` "Wire names" in the JSON section; `docs/json.md` status line; `docs/judgment-calls.md` new entry in the existing format with the decisions above; `docs/architecture.md` one line on `__camel`. Check: `just test-construct json`, then `just ci`.

## Out of scope

- `Router(names=...)` and the test client (`serve.md`).
- Renaming one field (an `alias`).
- Naming options other than `Camel`.
- Renaming enum case names or the `"type"` key.
- A different naming per nested type.
