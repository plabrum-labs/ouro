-- Headless check of the Neovim setup: parser, highlights, indentation, and
-- folding. Exits nonzero on failure. See minimal_init.lua for how to run it.
-- The working directory must be the repo root.

local failures = {}

local function check(cond, msg)
  if not cond then
    failures[#failures + 1] = msg
  end
end

local function finish()
  if #failures > 0 then
    io.stderr:write('nvim check failed:\n')
    for _, f in ipairs(failures) do
      io.stderr:write('  - ' .. f .. '\n')
    end
    os.exit(1)
  end
  io.stdout:write('nvim check passed\n')
  os.exit(0)
end

local function open(path)
  vim.cmd('silent edit! ' .. vim.fn.fnameescape(path))
  local buf = vim.api.nvim_get_current_buf()
  local parser = vim.treesitter.get_parser(buf, 'ouro', { error = false })
  if not parser then
    check(false, 'the ouro parser did not load for ' .. path)
    finish()
  end
  parser:parse()
  return buf
end

--- Position (0-based row, col) of the first occurrence of `needle` on the
--- first line containing it (plain match), plus `offset` columns.
local function find(buf, needle, offset)
  for i, line in ipairs(vim.api.nvim_buf_get_lines(buf, 0, -1, false)) do
    local col = line:find(needle, 1, true)
    if col then
      return i - 1, col - 1 + (offset or 0)
    end
  end
  error('not found: ' .. needle)
end

local function captures_at(buf, row, col)
  local names = {}
  for _, c in ipairs(vim.treesitter.get_captures_at_pos(buf, row, col)) do
    names[#names + 1] = c.capture
  end
  return names
end

local function expect_capture(buf, needle, offset, want)
  local row, col = find(buf, needle, offset)
  local names = captures_at(buf, row, col)
  check(
    vim.tbl_contains(names, want),
    string.format('%q at %d:%d: want @%s, got {%s}', needle, row + 1, col + 1, want, table.concat(names, ', '))
  )
end

-- 1. Parser loads and the filetype is detected.
local fixture = 'tests/fixtures/strings/pass/strings_and_comments.ouro'
local buf = open(fixture)
check(vim.bo[buf].filetype == 'ouro', 'filetype: want ouro, got ' .. vim.bo[buf].filetype)
local ok, parser = pcall(vim.treesitter.get_parser, buf, 'ouro')
check(ok and parser ~= nil, 'parser did not load: ' .. tostring(parser))
if not ok then
  finish()
end
check(not parser:parse()[1]:root():has_error(), fixture .. ': tree has errors')
check(vim.treesitter.highlighter.active[buf] ~= nil, 'tree-sitter highlighting is not active')

-- 2. Highlights.
expect_capture(buf, 'def greet', 0, 'keyword.function')
expect_capture(buf, 'def greet', 4, 'function')
expect_capture(buf, 'name: str', 0, 'variable.parameter')
expect_capture(buf, 'name: str', 6, 'type.builtin')
expect_capture(buf, '"!"', 0, 'string')
expect_capture(buf, '# A comment before', 2, 'comment')
expect_capture(buf, '\\t', 0, 'string.escape')
expect_capture(buf, 'return f"Hello', 0, 'keyword.return')
expect_capture(buf, '{name}', 1, 'variable')
expect_capture(buf, 'print(message)', 0, 'function.builtin')
expect_capture(buf, 'if times > 1', 0, 'keyword.conditional.ternary')

local buf2 = open('tests/fixtures/operators/pass/arithmetic.ouro')
expect_capture(buf2, '0x1F', 0, 'number')
expect_capture(buf2, '1.5e3', 0, 'number.float')
expect_capture(buf2, 'a ** 2', 2, 'operator')
expect_capture(buf2, 'and not', 0, 'keyword.operator')

local buf3 = open('tests/fixtures/operators/pass/optionals.ouro')
expect_capture(buf3, 'int | None:', 6, 'type.builtin')
expect_capture(buf3, 'return None', 7, 'constant.builtin')
expect_capture(buf3, 'label: str', 7, 'type.builtin')
local buf4 = open('tests/fixtures/operators/pass/optional_widening.ouro')
expect_capture(buf4, 'pick(True)', 5, 'boolean')

local buf5 = open('tests/fixtures/records/pass/records_basic.ouro')
check(not vim.treesitter.get_parser(buf5, 'ouro'):parse()[1]:root():has_error(), 'records_basic: tree has errors')
expect_capture(buf5, 'record Line', 0, 'keyword.type')
expect_capture(buf5, 'record Line', 7, 'type.definition')
expect_capture(buf5, 'implements Eq', 0, 'keyword')
expect_capture(buf5, 'description: str', 0, 'variable.member')
expect_capture(buf5, 'property total', 0, 'keyword.function')
expect_capture(buf5, 'property total', 9, 'function.method')
expect_capture(buf5, 'def scaled', 4, 'function.method')
expect_capture(buf5, 'self.cents', 0, 'variable.builtin')
expect_capture(buf5, 'self.cents', 5, 'variable.member')
expect_capture(buf5, 'Line(description=', 0, 'constructor')
expect_capture(buf5, 'replace(self', 0, 'function.builtin')
local buf6 = open('tests/fixtures/aliases/pass/distinct_types.ouro')
expect_capture(buf6, 'record InvoiceId', 0, 'keyword.type')
expect_capture(buf6, 'record InvoiceId', 7, 'type.definition')
local buf7 = open('tests/fixtures/aliases/pass/aliases.ouro')
expect_capture(buf7, 'type Cents', 0, 'keyword.type')
expect_capture(buf7, 'type MaybeName = str | None', 23, 'type.builtin')

local buf8 = open('tests/fixtures/matching/pass/match_patterns.ouro')
expect_capture(buf8, 'enum Light', 0, 'keyword.type')
expect_capture(buf8, 'enum Light', 5, 'type.definition')
expect_capture(buf8, '    Red', 4, 'constructor')
expect_capture(buf8, 'match n:', 0, 'keyword.conditional')
expect_capture(buf8, 'case 0:', 0, 'keyword.conditional')
expect_capture(buf8, 'case big if big > 100', 5, 'variable')
expect_capture(buf8, 'if big > 100', 0, 'keyword.conditional')
expect_capture(buf8, 'case Move(0, 0)', 5, 'constructor')
expect_capture(buf8, 'as _move', 0, 'keyword')
expect_capture(buf8, 'light=Red | Yellow', 6, 'constructor')
expect_capture(buf8, 'run(Command.Move(0, 0))', 12, 'constructor')
expect_capture(buf8, 'case Stop:', 5, 'constructor')
local buf9 = open('tests/fixtures/errors/pass/except_propagate.ouro')
expect_capture(buf9, 'divide(a, b) except err', 13, 'keyword.exception')
expect_capture(buf9, 'raise DivError.DivideByZero', 0, 'keyword.exception')
expect_capture(buf9, 'int raises DivError', 4, 'keyword.exception')
expect_capture(buf9, '    try:', 4, 'keyword.exception')
expect_capture(buf9, 'except QuotientError as e', 4, 'keyword.exception')
expect_capture(buf9, 'except QuotientError as e', 7, 'constructor')
expect_capture(buf9, 'except QuotientError as e', 24, 'variable')
local buf10 = open('tests/fixtures/functions/pass/generics_basic.ouro')
expect_capture(buf10, 'def contains[T: Eq]', 13, 'type.definition')
expect_capture(buf10, 'case [head, *rest]', 6, 'variable')
expect_capture(buf10, 'case [head, *rest]', 12, 'operator')

-- 3. Indentation.
buf = open('tests/fixtures/control/pass/control_flow.ouro')
local indentexpr = vim.api.nvim_get_option_value('indentexpr', { buf = buf })
check(indentexpr:find("require'ouro'.indentexpr", 1, true) ~= nil, 'indentexpr: got ' .. indentexpr)

local function indent_of_new_line_after(b, needle)
  local row = find(b, needle)
  vim.api.nvim_win_set_cursor(0, { row + 1, 0 })
  -- Open a line below and type a marker, as a user would.
  vim.api.nvim_feedkeys('ox\27', 'xt', false)
  local line = vim.api.nvim_buf_get_lines(b, row + 1, row + 2, false)[1]
  vim.cmd('silent undo')
  return #line:match('^ *'), line
end

local function expect_new_line_indent(b, needle, want)
  local got, line = indent_of_new_line_after(b, needle)
  check(got == want, string.format('new line after %q: want indent %d, got %d (%q)', needle, want, got, line))
end

expect_new_line_indent(buf, 'def classify(n: int) -> str:', 4)
expect_new_line_indent(buf, '    if n < 0:', 8)
expect_new_line_indent(buf, '    elif n == 0:', 8)
expect_new_line_indent(buf, '    else:', 8)
expect_new_line_indent(buf, '        return "large"', 4)
expect_new_line_indent(buf, '    print(sum_to(n=100000', 4)

local mbuf = open('tests/fixtures/matching/pass/match_patterns.ouro')
expect_new_line_indent(mbuf, 'enum Light:', 4)
expect_new_line_indent(mbuf, 'def classify(n: int) -> str:', 4)
expect_new_line_indent(mbuf, '    match n:', 8)
expect_new_line_indent(mbuf, '        case 0:', 12)
expect_new_line_indent(mbuf, '            return "zero"', 8)
local ebuf = open('tests/fixtures/errors/pass/optional_except.ouro')
expect_new_line_indent(ebuf, '    y = checked_add(x, c) except: return None', 4)
local rbuf = open('tests/fixtures/errors/pass/except_propagate.ouro')
expect_new_line_indent(rbuf, '    first = divide(a, b) except err:', 8)
expect_new_line_indent(rbuf, '    try:', 8)
expect_new_line_indent(rbuf, '    except QuotientError as e:', 8)

buf = open('tests/fixtures/records/pass/records_basic.ouro')
expect_new_line_indent(buf, 'record Line implements Eq:', 4)
expect_new_line_indent(buf, '    quantity: int = 1', 4)
expect_new_line_indent(buf, '    property total(self) -> int:', 8)
expect_new_line_indent(buf, '        return self.cents * self.quantity', 4)

-- A half-typed function: the header has no body yet.
vim.cmd('enew')
vim.bo.filetype = 'ouro'
vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'def main() -> None:' })
expect_new_line_indent(0, 'def main() -> None:', 4)
vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'def main() -> None:', '    x = f(' })
expect_new_line_indent(0, '    x = f(', 8)

-- Reindenting every pass fixture (gg=G) leaves it unchanged, except the
-- deliberately over-indented comment, which moves to its block's level.
for _, path in ipairs(vim.fn.glob('tests/fixtures/*/pass/**/*.ouro', false, true)) do
  do
    local b = open(path)
    local before = vim.api.nvim_buf_get_lines(b, 0, -1, false)
    vim.cmd('silent normal! gg=G')
    local after = vim.api.nvim_buf_get_lines(b, 0, -1, false)
    for i, line in ipairs(before) do
      local want = line
      if line:find('An over-indented comment', 1, true) then
        want = line:gsub('^ +', '    ')
      end
      if after[i] ~= want then
        check(false, string.format('%s:%d: gg=G changed %q to %q', path, i, line, after[i]))
        break
      end
    end
    vim.cmd('silent edit!')
  end
end

-- 4. Folding.
buf = open('tests/fixtures/control/pass/control_flow.ouro')
local foldexpr = vim.api.nvim_get_option_value('foldexpr', { win = 0 })
check(foldexpr:find('vim.treesitter.foldexpr', 1, true) ~= nil, 'foldexpr: got ' .. foldexpr)
check(vim.wo.foldmethod == 'expr', 'foldmethod: got ' .. vim.wo.foldmethod)
local function foldlevel_at(needle)
  local row = find(buf, needle)
  return vim.fn.foldlevel(row + 1)
end
check(foldlevel_at('def classify') > 0, 'no fold starts at a function header')
check(foldlevel_at('        return "negative"') > 0, 'function body line is not folded')
check(foldlevel_at('    return sum_to(n - 1') > 0, 'function body line is not folded')
check(
  foldlevel_at('        return "negative"') > foldlevel_at('    return sum_to(n - 1'),
  'if body should be folded deeper than the function body'
)
check(foldlevel_at('def classify') == 1 and vim.fn.foldclosed(find(buf, 'def main') + 1) == -1, 'unexpected fold state')

buf = open('tests/fixtures/records/pass/records_basic.ouro')
check(foldlevel_at('record Line') == 1, 'no fold starts at a record header')
check(foldlevel_at('        return self.cents') == 2, 'a property body should fold inside its record')

finish()
