# todo

A to-do tracker with undo, driven by a script of 34 commands embedded in
`main.ouro` (`add`, `done`, `rename`, `undo`, `list`, `list due-before DATE`,
`list priority LEVEL`), including bad ones: an unknown verb, an impossible
date, a bad priority, a missing id, an unknown task, a bad `list` form, an
empty command, and `undo` with an empty history. Each command is echoed with
its number; `list` prints an aligned table (id, due date, weekday, priority,
title, done mark) ordered by due date, then id; errors are reported as
`command N: ...`. A summary ends the run: open and done counts, how many open
tasks are overdue relative to a fixed "today" (2026-12-04), and how many undo
steps are left.

## Run it

```
ouro run examples/todo/main.ouro
```

The output is `expected.stdout`, which the examples test checks.

## Files

- `stack.ouro`: `Stack[T]` and `Popped[T]` records with generic `push`,
  `pop` and `size`.
- `todo.ouro`: `Task`, `State` (tasks and next id), `App` (state and a
  `Stack[State]` of earlier states), the `Command` enum, `parse`, and the
  `apply_*` functions. A command that changes something pushes the old state;
  `undo` pops it and restores it exactly, including the next id, so after
  undoing everything the next `add` is `#1` again.
- `table.ouro`: filtering, ordering and the table text.
- `main.ouro`: the script, the dispatch on `Command`, the loop and the summary.

## Language parts it uses

Generic records and generic functions across modules; enums with data and
exhaustive `match`; `match` on a list with string-literal and `*rest`
patterns for parsing; `raises CommandError` in the parser and `except e:` in the step
loop; `T | None` with `except:`; `Date` (`Date.of`, comparison, `.weekday`,
printing in an f-string); `replace` on records; list comprehensions;
tail recursion for the command loop; `implements Eq` on `Priority`; f-string
format specs (`>3`, `<6`); top-level constants.

## How the expected output was checked

`expected.stdout` was produced by an independent Python script (kept outside
the repo) that re-implements the same commands, messages and layout with
`datetime`, lists and `sorted(key=...)`. It matches `ouro run` byte for byte.

## What was awkward

Request 043 has the details (and counts). In short:

- No sort by key: `order` is a 19-line insertion sort over three functions
  (JC-016, requests 033).
- Format widths can't be computed, so `pad` is a hand-written helper.
- Indexing a list for a weekday name needs a 4-line helper with a dead
  default (request 042).
- A `match` on `s.split(...)` with literal patterns made the parser short and
  readable; nothing awkward there.
