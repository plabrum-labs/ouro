# OURO-13: Docstrings on records and fields

**Goal:** Lex `"""..."""` as a docstring token and attach it to records (first line of the body) and to fields (an indented line under the field). The formatter, tree-sitter and hover handle it, and the checker and codegen ignore it.
A `"""` string anywhere else is a compile error, so no string literal form is added (JC-015 still holds).

## Decisions

- Placement comes from `docs/json.md` (also matched by `web-forms.md` and `serve.md`). The record docstring goes on the first line of the body. A field docstring goes on the next line, indented one level deeper than the field.
- Lexing follows JC-015's revisit-trigger rules. The body is kept as written, `\r\n` becomes `\n`, escapes are the same as in `"..."`, and an unterminated literal is an error at the opening quotes. There is no `f"""`.
- Add `TokenKind::DocStr(String)`. Add `DocString { text, span }` to the AST, as `doc: Option<DocString>` on `Decl` and on `Field`.
- The checker and codegen don't change. Hover reads the docstring from the AST through `res.type_decl`.
- A wrapped record may have a body that holds only a docstring. A plain record still needs at least one field.
- Hover trims the text `cleandoc`-style. The formatter prints the docstring's bytes unchanged.

## Steps

1. **Lexer.** Change `pipeline/lexer/{mod,strings,tokens,tests}.rs`: check for `"""` before `"`, add `docstring()` and `DocStr`, and add unit tests. Check: `just compile` and `just test-unit lexer`.
2. **Parser.** Add `DocString` and the `doc` fields in `pipeline/ast/mod.rs`. Fill them in `empty_decl` and at the `Field` constructors in records and enums. Parse the record doc in `record_header` and the field doc in `field()`. Report errors for a misplaced docstring and for a docstring used as an expression. Add tests in `constructs/records/tests.rs`. Check: `just test-construct records`.
3. **Fixtures.** Add `tests/fixtures/records/pass/docstrings` and `fail/docstring_{misplaced,expression,unterminated}`. Check: `just test-construct records`.
4. **Formatter.** Add `Doc::Verbatim` in `pipeline/fmt/doc.rs` and change `constructs/records/fmt.rs`. Add cases to `tests/fmt/records.*`. Check: `just test-construct records`.
5. **Tree-sitter.**
   - `scanner.c`: add an external `docstring` token.
   - `grammar.js`: add the record body doc and the field doc.
   - `highlights.scm`: add a highlight for docstrings.
   - Add corpus tests.
   Check: `just grammar` and `just test-editors`.
6. **Hover.** In `lsp/nav/describe.rs`, add the record and field docs to `type_decl` and `member`. Add tests in `lsp/nav/tests.rs`. Check: `just test-lsp`.
7. **Docs.**
   - `guide.md`: update the `"""` row and add an example.
   - `decisions.md`: add a Records bullet.
   - `judgment-calls.md`: add a line to JC-015.
   - Update the `records/mod.rs` doc comment.
   Check: `just test`.
8. **Full check.** Run `just ci` and fix what lint reports.

## Out of scope

- `"""` and `f"""` as expressions.
- Docstrings on functions, methods, enums, contracts or modules.
- Rust `///` output.
- JSON Schema generation.
- The rest of OURO-8.
