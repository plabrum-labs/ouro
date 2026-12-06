# OURO-14: library modules shipped with the compiler

**Goal.** Let `from <name> import ...` and `import <name>` find modules written in Ouro and embedded in the compiler; a project file with the same name wins. In the language server, go-to-definition and hover work on names from these modules.

## Decisions

- Sources live in `compiler/src/driver/source/library/*.ouro`, embedded with `include_str!` like `prelude.ouro`. `library.rs` holds the `(name, source)` table and `source(name)`, `path(name)` (source-map path `<ouro>/name.ouro`), `name_of(path)`.
- `analyze_project` falls back to the library only when the project file for an import can't be read, adds the text to the `SourceMap` and parses it as an ordinary `ParsedFile`. Link, resolve, check and codegen are unchanged; shadowing falls out.
- First module is test-only: `ouro_testlib` (one record, one public function, one private helper), included when `cfg!(test)` or `OURO_TEST_LIBRARY` is set. Real modules (`checks`, `json`) belong to OURO-16 and OURO-19.
- Library modules import nothing for now (unit test enforces it).
- LSP: each library file is extracted to `temp_dir()/ouro-lib-<CARGO_PKG_VERSION>/<name>.ouro` (written only when missing or different) and reported as a `file://` URI. No diagnostics are published for them.

## Steps

1. **Library table.** `driver/source/library.rs`, `driver/source/library/ouro_testlib.ouro`, `mod library;` in `driver/source/mod.rs`; unit tests in `driver/source/tests.rs`. Check: `just compile`, `just test-unit library`.
2. **Load library modules in `analyze_project`** (`compiler/src/lib.rs` import loop). Tests in `constructs/imports/tests.rs`: from-import resolves; project file shadows; every library module checks clean. Check: `just test-construct imports`.
3. **Fixtures.** `OURO_TEST_LIBRARY` in `ouro()` in `compiler/tests/fixtures.rs`; `tests/fixtures/imports/pass/library_module.ouro` (+`.stdout`), `pass/library_shadowed/` (+`.stdout`), `fail/library_unknown_name.ouro` (+`.stderr`). Check: `just test-construct imports`.
4. **LSP URIs.** `compiler/src/lsp/project.rs`: map library `FileId`s to the extracted file URI; skip them in `diagnostics()`. Check: `just compile`.
5. **LSP tests.** `compiler/src/lsp/project/tests.rs`: definition, extracted contents, hover. `OURO_TEST_LIBRARY` in `Client::start` in `compiler/tests/lsp.rs` plus `library_module_definition`. Check: `just test-construct imports`, `just test-lsp`.
6. **Docs.** `docs/decisions.md` (built-in modules bullet to Decided, plus Ouro-written library modules line), `docs/architecture.md`, `docs/judgment-calls.md`, `CLAUDE.md` layout line. Check: `just test`.
7. **Full run.** `just ci`; fix lint/clippy findings.

## Out of scope

- Any real library module (`checks`: OURO-16, `json`: OURO-19).
- Rewriting the Rust-built `math` in Ouro, or mixing Ouro and Rust names in one module.
- Library modules importing other modules.
- The single-file path (`Program::single`, `check_file`).
- Packages or dotted library names; a configurable search path.
- A virtual URI scheme or read-only editor buffer.
