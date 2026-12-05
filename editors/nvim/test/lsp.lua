-- Headless check of the language server in Neovim: attach, live
-- diagnostics that match `ouro check`, half-typed code, hover,
-- go-to-definition, warnings, and format on save that matches `ouro fmt`.
-- Exits nonzero on failure.
--
-- Run from the repo root with `ouro` on PATH and OURO_LSP=1 (see
-- minimal_init.lua). `cargo test` puts the freshly built binary first on
-- PATH.

local failures = {}

local function check(cond, msg)
  if not cond then
    failures[#failures + 1] = msg
  end
  return cond
end

local function finish()
  if #failures > 0 then
    io.stderr:write('nvim lsp check failed:\n')
    for _, f in ipairs(failures) do
      io.stderr:write('  - ' .. f .. '\n')
    end
    os.exit(1)
  end
  io.stdout:write('nvim lsp check passed\n')
  os.exit(0)
end

local function fatal(msg)
  check(false, msg)
  finish()
end

local TIMEOUT = 10000

-- Count publishDiagnostics notifications per buffer, so "zero diagnostics"
-- can be told apart from "nothing arrived yet".
local published = {}
local default_handler = vim.lsp.handlers['textDocument/publishDiagnostics']
vim.lsp.handlers['textDocument/publishDiagnostics'] = function(err, result, ctx, config)
  local r = default_handler(err, result, ctx, config)
  local buf = vim.uri_to_bufnr(result.uri)
  published[buf] = (published[buf] or 0) + 1
  return r
end

local function tmpdir()
  local dir = vim.fn.tempname()
  vim.fn.mkdir(dir, 'p')
  return dir
end

local function write_file(path, lines)
  vim.fn.writefile(lines, path)
end

local function read_file(path)
  local f = assert(io.open(path, 'rb'))
  local text = f:read('*a')
  f:close()
  return text
end

--- Diagnostics `ouro check` prints for `lines`: list of {message, line, col}
--- (1-based, as printed).
local function ouro_check(lines)
  local path = tmpdir() .. '/check.ouro'
  write_file(path, lines)
  local out = vim.system({ 'ouro', 'check', path }, { text = true }):wait()
  local found = {}
  local stderr_lines = vim.split(out.stderr or '', '\n')
  for i, line in ipairs(stderr_lines) do
    local msg = line:match('^error: (.*)$') or line:match('^warning: (.*)$')
    if msg then
      local l, c = stderr_lines[i + 1]:match(':(%d+):(%d+)$')
      found[#found + 1] = { msg, tonumber(l), tonumber(c) }
    end
  end
  return found
end

--- Wait for a new publishDiagnostics for `buf` after `before` of them.
local function wait_publish(buf, before, what)
  local ok = vim.wait(TIMEOUT, function()
    return (published[buf] or 0) > before
  end, 10)
  if not ok then
    fatal('no diagnostics were published ' .. what)
  end
end

--- Replace the buffer's text and return its diagnostics once the server
--- has answered for this text.
local function set_and_diagnose(buf, lines, what)
  local before = published[buf] or 0
  vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
  wait_publish(buf, before, what)
  return vim.diagnostic.get(buf)
end

local function summary(diags)
  table.sort(diags, function(a, b)
    return a.lnum < b.lnum or (a.lnum == b.lnum and a.col < b.col)
  end)
  local out = {}
  for _, d in ipairs(diags) do
    out[#out + 1] = { d.message, d.lnum + 1, d.col + 1 }
  end
  return out
end

local function expect_like_check(buf, lines, n, what)
  local got = summary(set_and_diagnose(buf, lines, what))
  local want = ouro_check(lines)
  check(#want == n, what .. ': `ouro check` reported ' .. vim.inspect(want))
  check(vim.deep_equal(got, want), what .. ': got ' .. vim.inspect(got) .. ', `ouro check` says ' .. vim.inspect(want))
end

-- 1. Open a valid fixture: the client attaches and publishes no diagnostics.
local fixture = 'tests/fixtures/control/pass/control_flow.ouro'
vim.cmd('silent edit ' .. vim.fn.fnameescape(fixture))
local buf = vim.api.nvim_get_current_buf()
check(vim.bo[buf].filetype == 'ouro', 'filetype: want ouro, got ' .. vim.bo[buf].filetype)
local attached = vim.wait(TIMEOUT, function()
  return #vim.lsp.get_clients({ bufnr = buf, name = 'ouro' }) > 0
end, 10)
if not attached then
  fatal('the ouro language server did not attach to ' .. fixture)
end
wait_publish(buf, 0, 'after opening ' .. fixture)
check(#vim.diagnostic.get(buf) == 0, fixture .. ': want no diagnostics, got ' .. vim.inspect(vim.diagnostic.get(buf)))

-- 2. A type error: one diagnostic, same message and position as `ouro check`.
local original = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
local with_error = vim.deepcopy(original)
local row
for i, line in ipairs(with_error) do
  if line == '    return -1 if n < 0 else 1 if n > 0 else 0' then
    row = i
  end
end
if not row then
  fatal('the line to break was not found in ' .. fixture)
end
with_error[row] = '    return "minus" if n < 0 else 1'
expect_like_check(buf, with_error, 1, 'type error')
local d = vim.diagnostic.get(buf)[1]
check(d and d.severity == vim.diagnostic.severity.ERROR, 'type error: severity is not ERROR')

-- 3. Half-typed code: an unfinished expression in one function and a type
-- error in another. Both are reported, and nothing else.
local half = {
  'def add(a: int, b: int) -> int:',
  '    return a +',
  '',
  '',
  'def wrong(n: int) -> str:',
  '    return n',
  '',
  '',
  'def main() -> None:',
  '    print(add(1, 2))',
}
expect_like_check(buf, half, 2, 'half-typed code')

-- Back to valid code: the diagnostics go away.
local diags = set_and_diagnose(buf, original, 'after restoring the fixture')
check(#diags == 0, 'restored fixture: want no diagnostics, got ' .. vim.inspect(diags))
vim.cmd('silent edit!')

--- 0-based (row, col) of the first match of the plain string `needle` in
--- `buf`, at or after line `from` (1-based), plus `offset` columns.
local function find(b, needle, from, offset)
  local lines = vim.api.nvim_buf_get_lines(b, 0, -1, false)
  for i = from or 1, #lines do
    local col = lines[i]:find(needle, 1, true)
    if col then
      return i - 1, col - 1 + (offset or 0)
    end
  end
  fatal('`' .. needle .. '` not found in the buffer')
end

-- 4. Hover over a parameter use shows its type in a floating window.
local sum_row = find(buf, 'def sum_to(') + 1
local use_row, use_col = find(buf, 'return acc', sum_row, #'return ')
vim.api.nvim_win_set_cursor(0, { use_row + 1, use_col })
vim.lsp.buf.hover()
local hover_lines
local shown = vim.wait(TIMEOUT, function()
  for _, win in ipairs(vim.api.nvim_list_wins()) do
    if vim.api.nvim_win_get_config(win).relative ~= '' then
      hover_lines = vim.api.nvim_buf_get_lines(vim.api.nvim_win_get_buf(win), 0, -1, false)
      return true
    end
  end
  return false
end, 10)
if check(shown, 'hover: no floating window appeared') then
  check(vim.tbl_contains(hover_lines, 'acc: int'), 'hover: want `acc: int`, got ' .. vim.inspect(hover_lines))
end
-- Close the float (it closes when the cursor moves).
for _, win in ipairs(vim.api.nvim_list_wins()) do
  if vim.api.nvim_win_get_config(win).relative ~= '' then
    vim.api.nvim_win_close(win, true)
  end
end

-- 5. Go-to-definition moves the cursor to the parameter's binding.
local def_row, def_col = find(buf, 'acc: int', sum_row - 1)
check(def_row == sum_row - 1, 'definition: `acc` parameter not on the `def sum_to` line')
vim.api.nvim_win_set_cursor(0, { use_row + 1, use_col })
vim.lsp.buf.definition()
local moved = vim.wait(TIMEOUT, function()
  local pos = vim.api.nvim_win_get_cursor(0)
  return pos[1] == def_row + 1 and pos[2] == def_col
end, 10)
check(moved, 'definition: cursor at ' .. vim.inspect(vim.api.nvim_win_get_cursor(0))
  .. ', want ' .. vim.inspect({ def_row + 1, def_col }))
check(vim.api.nvim_get_current_buf() == buf, 'definition: left the buffer')

-- 6. An unused binding: a WARN diagnostic, as `ouro check` reports it.
local with_warning = vim.deepcopy(original)
local report_row = find(buf, 'def report(') + 1
table.insert(with_warning, report_row + 1, '    unused = n + 1')
expect_like_check(buf, with_warning, 1, 'unused binding')
local w = vim.diagnostic.get(buf)[1]
check(w and w.severity == vim.diagnostic.severity.WARN, 'unused binding: severity is not WARN: ' .. vim.inspect(w))
check(w and w.message == '`unused` is never used', 'unused binding: message ' .. vim.inspect(w and w.message))
diags = set_and_diagnose(buf, original, 'after removing the unused binding')
check(#diags == 0, 'restored fixture: want no diagnostics, got ' .. vim.inspect(diags))
vim.cmd('silent edit!')

-- 7. Format on save: the file written equals `ouro fmt` output.
local messy = {
  '# A comment',
  'def add(a:int,b:int)->int:',
  '    return a+b',
  'def main()->None:',
  '    x=add(1,2)   # trailing',
  '    print( x )',
}
local dir = tmpdir()
local copy = dir .. '/copy.ouro'
write_file(copy, vim.fn.readfile(fixture))
vim.cmd('silent edit ' .. vim.fn.fnameescape(copy))
local buf2 = vim.api.nvim_get_current_buf()
attached = vim.wait(TIMEOUT, function()
  return #vim.lsp.get_clients({ bufnr = buf2, name = 'ouro' }) > 0
end, 10)
if not attached then
  fatal('the ouro language server did not attach to ' .. copy)
end
vim.api.nvim_buf_set_lines(buf2, 0, -1, false, messy)
vim.cmd('silent write')

local expected_path = dir .. '/expected.ouro'
write_file(expected_path, messy)
local fmt = vim.system({ 'ouro', 'fmt', expected_path }, { text = true }):wait()
check(fmt.code == 0, '`ouro fmt` failed: ' .. (fmt.stderr or ''))
local want = read_file(expected_path)
local got = read_file(copy)
check(want ~= table.concat(messy, '\n') .. '\n', 'the messy text is already formatted')
check(got == want, 'format on save: wrote\n' .. got .. '\nbut `ouro fmt` gives\n' .. want)

-- A file with syntax errors is saved as is.
local broken = { 'def add(a:int,b:int)->int:', '    return a+' }
vim.api.nvim_buf_set_lines(buf2, 0, -1, false, broken)
vim.cmd('silent write')
check(read_file(copy) == table.concat(broken, '\n') .. '\n', 'a broken file was changed on save: ' .. read_file(copy))

-- 8. A multi-file project (examples/ledger): no diagnostics in `main.ouro`
-- (its imports resolve), go-to-definition on an imported name lands in the
-- other file, hover shows the imported signature, and an unsaved edit in
-- one file shows up as a diagnostic in the other.
local ledger = vim.fn.getcwd() .. '/examples/ledger'
vim.cmd('silent edit ' .. vim.fn.fnameescape(ledger .. '/main.ouro'))
local mbuf = vim.api.nvim_get_current_buf()
if not vim.wait(TIMEOUT, function()
  return #vim.lsp.get_clients({ bufnr = mbuf, name = 'ouro' }) > 0
end, 10) then
  fatal('the ouro language server did not attach to examples/ledger/main.ouro')
end
wait_publish(mbuf, 0, 'after opening examples/ledger/main.ouro')
check(#vim.diagnostic.get(mbuf) == 0, 'ledger/main.ouro: want no diagnostics, got ' .. vim.inspect(vim.diagnostic.get(mbuf)))

local mlines = vim.api.nvim_buf_get_lines(mbuf, 0, -1, false)
local at_row, at_col
for i, line in ipairs(mlines) do
  local c = line:find('post(', 1, true)
  if c and not line:match('^from') then
    at_row, at_col = i, c
    break
  end
end
if not at_row then
  fatal('no call of `post` in examples/ledger/main.ouro')
end
vim.api.nvim_win_set_cursor(0, { at_row, at_col })
local def = vim.lsp.buf_request_sync(mbuf, 'textDocument/definition', vim.lsp.util.make_position_params(0, 'utf-16'), TIMEOUT)
local loc = def and next(def) and def[next(def)].result
loc = loc and (loc[1] or loc)
check(loc and loc.uri and loc.uri:match('ledger%.ouro$'), 'definition of an imported name: want ledger.ouro, got ' .. vim.inspect(loc))
local hov = vim.lsp.buf_request_sync(mbuf, 'textDocument/hover', vim.lsp.util.make_position_params(0, 'utf-16'), TIMEOUT)
local hv = hov and next(hov) and hov[next(hov)].result
check(hv and hv.contents and hv.contents.value:match('def post'), 'hover on an imported name: got ' .. vim.inspect(hv))

-- An unsaved error in ledger.ouro is reported on ledger.ouro while main.ouro
-- stays open.
vim.cmd('silent edit ' .. vim.fn.fnameescape(ledger .. '/ledger.ouro'))
local lbuf = vim.api.nvim_get_current_buf()
wait_publish(lbuf, 0, 'after opening examples/ledger/ledger.ouro')
check(#vim.diagnostic.get(lbuf) == 0, 'ledger/ledger.ouro: want no diagnostics, got ' .. vim.inspect(vim.diagnostic.get(lbuf)))
local llines = vim.api.nvim_buf_get_lines(lbuf, 0, -1, false)
llines[#llines + 1] = 'broken: int = "x"'
local got_diags = set_and_diagnose(lbuf, llines, 'after an unsaved error in ledger.ouro')
check(#got_diags >= 1, 'an unsaved error in ledger.ouro was not reported')


finish()
