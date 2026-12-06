-- Neovim support for Ouro: filetype, tree-sitter parser and queries,
-- tree-sitter indentation and folding, and the `ouro lsp` language server.
--
-- Usage (see editors/nvim/README.md):
--
--   vim.opt.runtimepath:append('/path/to/ouro/editors/nvim')
--   require('ouro').setup()
--
-- Requires Neovim 0.12 and the compiled parser
-- (`make -C editors/tree-sitter-ouro`).

local M = {}

local uv = vim.uv or vim.loop

--- The `editors/` directory of the checkout this file lives in.
local function editors_dir()
  local source = debug.getinfo(1, 'S').source:sub(2)
  -- editors/nvim/lua/ouro/init.lua -> editors
  return vim.fs.dirname(vim.fs.dirname(vim.fs.dirname(vim.fs.dirname(vim.fs.normalize(source)))))
end

local function read_file(path)
  local f = io.open(path, 'r')
  if not f then
    return nil
  end
  local text = f:read('*a')
  f:close()
  return text
end

M.config = {
  -- Directory holding grammar.js and queries/.
  grammar_dir = nil,
  -- The compiled parser. Defaults to <grammar_dir>/build/ouro.so.
  parser_path = nil,
  -- Load queries from grammar_dir/queries. Set to false if you copied them
  -- to a `queries/ouro/` directory on your runtimepath instead.
  queries = true,
  -- Configure and enable the `ouro lsp` language server.
  lsp = true,
  lsp_cmd = { 'ouro', 'lsp' },
  -- Format Ouro buffers through the language server before each write.
  format_on_save = true,
}

-- ----- indentation -----------------------------------------------------

--- The nodes captured by each indents.scm capture, keyed by node id, for
--- rows up to `last_row` (0-based).
local function indent_captures(root, bufnr, last_row)
  local sets = { ['indent.begin'] = {}, ['indent.branch'] = {}, ['indent.dedent'] = {} }
  local query = vim.treesitter.query.get('ouro', 'indents')
  if not query then
    return sets
  end
  for id, node in query:iter_captures(root, bufnr, 0, last_row + 1) do
    local set = sets[query.captures[id]]
    if set then
      set[node:id()] = true
    end
  end
  return sets
end

local function line_indent(row0)
  return vim.fn.indent(row0 + 1)
end

--- The innermost strict ancestor of `node` (or `node` itself when
--- `inclusive`) whose type is in `set` and that satisfies `pred`.
local function ancestor_in(node, set, pred, inclusive)
  local n = inclusive and node or node:parent()
  while n do
    if set[n:id()] and (not pred or pred(n)) then
      return n
    end
    n = n:parent()
  end
  return nil
end

--- The last token on 0-based row `row` that is not a comment, or nil.
local function last_code_node(root, row)
  local text = vim.fn.getline(row + 1)
  local col = #text - 1
  while col >= 0 do
    while col >= 0 and text:sub(col + 1, col + 1):match('%s') do
      col = col - 1
    end
    if col < 0 then
      return nil
    end
    local node = root:descendant_for_range(row, col, row, col)
    if not node then
      return nil
    end
    if node:type() ~= 'comment' then
      return node
    end
    local _, start_col = node:start()
    col = start_col - 1
  end
  return nil
end

--- Indent for line `lnum` (1-based; default `v:lnum`), in columns. Used as
--- `indentexpr`. Returns -1 (keep the current indent) without a parser.
function M.indentexpr(lnum)
  lnum = lnum or vim.v.lnum
  local bufnr = vim.api.nvim_get_current_buf()
  local ok, parser = pcall(vim.treesitter.get_parser, bufnr, 'ouro')
  if not ok or not parser then
    return -1
  end
  parser:parse()
  local tree = parser:trees()[1]
  if not tree then
    return -1
  end
  local root = tree:root()
  local sets = indent_captures(root, bufnr, lnum)
  local sw = vim.fn.shiftwidth()
  local row = lnum - 1
  local text = vim.fn.getline(lnum)
  local first = text:find('%S')

  if first then
    -- A line with code: indent it by the node that encloses it.
    local col = first - 1
    local node = root:descendant_for_range(row, col, row, col)
    -- Docstrings: later lines keep their text as written; a field's
    -- docstring sits one level deeper than the field.
    if node and node:type() == 'docstring' then
      local srow = node:start()
      if srow < row then
        return -1
      end
      local prev = node:prev_named_sibling()
      if prev and prev:type() == 'field_declaration' then
        return line_indent((prev:start())) + sw
      end
    end
    -- `elif`, `else`, and closing brackets line up with their opener.
    local n = node
    while n do
      local srow, scol = n:start()
      if srow ~= row or scol ~= col then
        break
      end
      if sets['indent.branch'][n:id()] then
        local begin = ancestor_in(n, sets['indent.begin'])
        if begin then
          return line_indent((begin:start()))
        end
      end
      n = n:parent()
    end
    local begin = ancestor_in(node, sets['indent.begin'], function(a)
      return (a:start()) < row
    end, true)
    if begin then
      return line_indent((begin:start())) + sw
    end
    return 0
  end

  -- An empty line (typically one just opened): indent from the line above.
  local prev = vim.fn.prevnonblank(lnum - 1)
  if prev == 0 then
    return 0
  end
  local prow = prev - 1
  local last = last_code_node(root, prow)
  if not last then
    -- The line above is only a comment.
    return line_indent(prow)
  end
  local kind = last:type()
  if kind == ':' then
    -- A block opener, possibly with a header spread over several lines.
    local begin = ancestor_in(last, sets['indent.begin'])
    local base = begin and (begin:start()) or prow
    return line_indent(base) + sw
  end
  if kind == '(' or kind == '[' then
    return line_indent(prow) + sw
  end
  local dedent = ancestor_in(last, sets['indent.dedent'], function(a)
    -- `x = f() except: return None` leaves the block open after it.
    local parent = a:parent()
    return (a:end_()) == prow and not (parent and parent:type() == 'except_clause')
  end, true)
  if dedent then
    return math.max(line_indent(prow) - sw, 0)
  end
  -- Inside a node that continues past the line above (an open bracket, or
  -- a block with more statements after this line).
  local begin = ancestor_in(last, sets['indent.begin'], function(a)
    local srow = a:start()
    local erow = a:end_()
    return srow <= prow and erow > prow
  end, true)
  if begin then
    return line_indent((begin:start())) + sw
  end
  return line_indent(prow)
end

-- ----- setup -------------------------------------------------------------

local function load_queries(grammar_dir)
  for _, name in ipairs({ 'highlights', 'indents', 'folds' }) do
    local path = grammar_dir .. '/queries/' .. name .. '.scm'
    local text = read_file(path)
    if not text then
      vim.notify('ouro: missing query file ' .. path, vim.log.levels.WARN)
    else
      vim.treesitter.query.set('ouro', name, text)
    end
  end
end

--- Buffer-local settings for an Ouro buffer.
function M.attach(bufnr)
  bufnr = bufnr or vim.api.nvim_get_current_buf()
  local bo = vim.bo[bufnr]
  bo.expandtab = true
  bo.shiftwidth = 4
  bo.softtabstop = 4
  bo.commentstring = '# %s'
  if M._parser_loaded then
    vim.treesitter.start(bufnr, 'ouro')
    bo.indentexpr = "v:lua.require'ouro'.indentexpr()"
    bo.indentkeys = '0),0],!^F,o,O,<:>,=elif,=else'
    for _, win in ipairs(vim.fn.win_findbuf(bufnr)) do
      vim.wo[win][0].foldmethod = 'expr'
      vim.wo[win][0].foldexpr = 'v:lua.vim.treesitter.foldexpr()'
      vim.wo[win][0].foldlevel = 99
    end
  end
end

function M.setup(opts)
  local config = vim.tbl_deep_extend('force', M.config, opts or {})
  M.config = config
  local grammar_dir = config.grammar_dir or (editors_dir() .. '/tree-sitter-ouro')
  local parser_path = config.parser_path or (grammar_dir .. '/build/ouro.so')

  vim.filetype.add({ extension = { ouro = 'ouro' } })

  if uv.fs_stat(parser_path) then
    local ok, err = pcall(vim.treesitter.language.add, 'ouro', { path = parser_path })
    if ok and err ~= false then
      M._parser_loaded = true
    else
      vim.notify('ouro: could not load parser ' .. parser_path .. ': ' .. tostring(err), vim.log.levels.WARN)
    end
  else
    vim.notify(
      'ouro: parser not built (' .. parser_path .. '); run `make -C ' .. grammar_dir .. '`',
      vim.log.levels.WARN
    )
  end
  if M._parser_loaded and config.queries then
    load_queries(grammar_dir)
  end

  local group = vim.api.nvim_create_augroup('ouro', { clear = true })
  vim.api.nvim_create_autocmd('FileType', {
    group = group,
    pattern = 'ouro',
    callback = function(args)
      M.attach(args.buf)
    end,
  })

  if config.lsp then
    -- Calls that can raise come from the server as semantic tokens with the
    -- `raises` modifier. Link the group elsewhere to restyle them, e.g.
    -- `vim.api.nvim_set_hl(0, '@lsp.mod.raises.ouro', { underdashed = true })`.
    vim.api.nvim_set_hl(0, '@lsp.mod.raises.ouro', { default = true, link = 'Special' })
    vim.lsp.config('ouro', {
      cmd = config.lsp_cmd,
      filetypes = { 'ouro' },
      root_markers = { '.git' },
    })
    if vim.fn.executable(config.lsp_cmd[1]) == 1 then
      vim.lsp.enable('ouro')
    end
    if config.format_on_save then
      vim.api.nvim_create_autocmd('LspAttach', {
        group = group,
        callback = function(args)
          local client = vim.lsp.get_client_by_id(args.data.client_id)
          if not client or client.name ~= 'ouro' then
            return
          end
          local buf = args.buf
          vim.api.nvim_create_autocmd('BufWritePre', {
            group = vim.api.nvim_create_augroup('ouro_format_' .. buf, { clear = true }),
            buffer = buf,
            callback = function()
              vim.lsp.buf.format({ async = false, bufnr = buf, name = 'ouro' })
            end,
          })
        end,
      })
    end
  end
end

return M
