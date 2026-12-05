# Ouro in Neovim

This sets up `.ouro` files in Neovim 0.12+ with:

- highlighting, indentation, and folding from the tree-sitter grammar in
  `editors/tree-sitter-ouro`;
- the `ouro lsp` language server: live diagnostics and warnings (the same
  messages as `ouro check`), hover (`K` shows a name's type),
  go-to-definition (`CTRL-]` jumps to where a name is bound), highlighting
  of calls that can raise (the `@lsp.mod.raises.ouro` group, linked to
  `Special`; hover on one says `can raise A | B`), and
  formatting, with format on save (the same output as `ouro fmt`). It
  needs an `ouro` binary on your `PATH` (step 3).

You don't need nvim-treesitter or any other plugin.

## Setup from a fresh checkout

The steps assume the checkout is at `~/repos/ouro`. Use your own path.

1. **Build the parser.** You need a C compiler. The generated parser
   (`src/parser.c`) is committed, so you don't need the tree-sitter CLI:

   ```sh
   make -C ~/repos/ouro/editors/tree-sitter-ouro
   ```

   That runs this command, which you can also run by hand:

   ```sh
   cd ~/repos/ouro/editors/tree-sitter-ouro
   mkdir -p build
   cc -O2 -std=c11 -shared -fPIC -I src src/parser.c src/scanner.c -o build/ouro.so
   ```

   On macOS, `-shared` works with Apple's clang as well. Neovim loads the
   file from the path you give it, so the `.so` name is fine there too.

2. **Load the Ouro module** from your `init.lua`:

   ```lua
   vim.opt.runtimepath:append(vim.fn.expand('~/repos/ouro/editors/nvim'))
   require('ouro').setup()
   ```

   `setup()` does the following:

   - maps the `.ouro` extension to the `ouro` filetype;
   - registers the parser with
     `vim.treesitter.language.add('ouro', { path = '.../build/ouro.so' })`;
   - installs the queries from `editors/tree-sitter-ouro/queries/`
     (`highlights.scm`, `indents.scm`, `folds.scm`) with
     `vim.treesitter.query.set`;
   - on each Ouro buffer, starts tree-sitter highlighting, sets
     `indentexpr` to `require'ouro'.indentexpr()`, and sets folding to
     `foldmethod=expr` with `foldexpr=v:lua.vim.treesitter.foldexpr()`
     (`foldlevel=99`, so files open unfolded). It also sets 4-space
     indentation and `commentstring` to `# %s`;
   - configures and enables the language server (`vim.lsp.config` +
     `vim.lsp.enable`) when `ouro` is on your `PATH`;
   - formats on save: when `ouro lsp` attaches to a buffer, a buffer-local
     `BufWritePre` autocommand runs
     `vim.lsp.buf.format({ async = false, name = 'ouro' })`. Only Ouro
     buffers get it. A file with syntax errors is saved unchanged.

3. **Install `ouro` on your `PATH`** for the language server:

   ```sh
   cargo install --path ~/repos/ouro/compiler
   ```

4. **Check it.** Open any fixture, for example
   `nvim ~/repos/ouro/tests/fixtures/control/pass/control_flow.ouro`, then:

   - `:Inspect` on `def` should show `@keyword.function`;
   - `o` after a line ending in `:` should indent one level;
   - `zc` inside a function body should fold it;
   - `:checkhealth vim.lsp` should list an active `ouro` client;
   - changing `return "zero"` to `return 0` should show
     `expected \`str\`, found \`int\`` on that line;
   - `K` on the `n` in `if n < 0:` should show `n: int`, and `CTRL-]` on
     it should jump to the parameter;
   - `:write` after messing up the spacing should tidy it.

## Options

```lua
require('ouro').setup({
  grammar_dir = nil,          -- default: editors/tree-sitter-ouro next to this module
  parser_path = nil,          -- default: <grammar_dir>/build/ouro.so
  queries = true,             -- false if you copied the queries yourself (below)
  lsp = true,                 -- configure and enable `ouro lsp`
  lsp_cmd = { 'ouro', 'lsp' },
  format_on_save = true,      -- format Ouro buffers with `ouro lsp` before each write
})
```

## Doing it by hand instead

If you'd rather not use the module, this is everything it does:

```lua
vim.filetype.add({ extension = { ouro = 'ouro' } })
vim.treesitter.language.add('ouro', {
  path = vim.fn.expand('~/repos/ouro/editors/tree-sitter-ouro/build/ouro.so'),
})
```

Then copy or symlink the queries to a `queries/ouro/` directory on your
runtimepath:

```sh
mkdir -p ~/.config/nvim/queries
ln -s ~/repos/ouro/editors/tree-sitter-ouro/queries ~/.config/nvim/queries/ouro
```

Finally, add this:

```lua
vim.api.nvim_create_autocmd('FileType', {
  pattern = 'ouro',
  callback = function(args)
    vim.treesitter.start(args.buf, 'ouro')
    vim.bo[args.buf].indentexpr = "v:lua.require'ouro'.indentexpr()"  -- needs editors/nvim on runtimepath
    vim.wo.foldmethod = 'expr'
    vim.wo.foldexpr = 'v:lua.vim.treesitter.foldexpr()'
  end,
})

vim.lsp.config('ouro', {
  cmd = { 'ouro', 'lsp' },
  filetypes = { 'ouro' },
  root_markers = { '.git' },
})
vim.lsp.enable('ouro')

-- Format on save, in Ouro buffers only.
vim.api.nvim_create_autocmd('LspAttach', {
  callback = function(args)
    local client = vim.lsp.get_client_by_id(args.data.client_id)
    if client and client.name == 'ouro' then
      vim.api.nvim_create_autocmd('BufWritePre', {
        buffer = args.buf,
        callback = function()
          vim.lsp.buf.format({ async = false, bufnr = args.buf, name = 'ouro' })
        end,
      })
    end
  end,
})
```

Neovim has no built-in tree-sitter indentation, so `indentexpr` comes from
`lua/ouro/init.lua`. It reads the captures in `indents.scm`:

- `@indent.begin`: blocks and brackets;
- `@indent.branch`: `elif`, `else`, and closing brackets;
- `@indent.dedent`: after `return` or `pass`.

## Updating

After pulling changes to `editors/tree-sitter-ouro`, rebuild the parser
(step 1) and restart Neovim.

## Tests

`cargo test` (from the repo root) runs the headless checks in `test/`:
`check.lua` (highlights, indentation, folding) and `lsp.lua` (the language
server: attach, diagnostics matching `ouro check`, half-typed code, hover,
go-to-definition, a warning, and format on save matching `ouro fmt`). `cargo test` puts the freshly built
`ouro` first on `PATH` for the second. To run them directly:

```sh
make -C editors/tree-sitter-ouro
nvim --headless --clean -u editors/nvim/test/minimal_init.lua -l editors/nvim/test/check.lua
cargo build
PATH="$PWD/target/debug:$PATH" OURO_LSP=1 \
  nvim --headless --clean -u editors/nvim/test/minimal_init.lua -l editors/nvim/test/lsp.lua
```
