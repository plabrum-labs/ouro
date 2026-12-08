# Ouro

A statically typed, functional language with Python's syntax. The compiler is
written in Rust and compiles Ouro programs to native binaries. See
`examples/` for what the language looks like.

```sh
just run examples/collatz/main.ouro   # check, compile and run
just check path/to/program.ouro       # report errors only
just ci                               # lint, unit tests, smoke test
```

A program is a `.ouro` file with `def main() -> None:`. Build files go in a
`.ouro/` directory next to it; compiled programs share one Cargo target
directory, `$OURO_TARGET_DIR` (default `~/repos/ouro-target`). A runtime
error prints `runtime error: integer overflow at program.ouro:14:12` and exits
with status 101. `ouro` itself exits 1 when the program has errors, 2 on bad
usage, 3 on an internal compiler error.

Editor support: `editors/tree-sitter-ouro` (grammar) and `editors/nvim`
(Neovim setup, with `ouro lsp`).
