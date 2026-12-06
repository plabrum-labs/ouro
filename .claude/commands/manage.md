---
description: Run a task unattended as a manager that delegates to Sonnet subagents, commits on a feature branch, squash-merges it into main, and never stops to ask
argument-hint: <what to do, e.g. "carry out docs/layout.md">
---

# Task

$ARGUMENTS

# How to run it

You're the **manager** for the task above, in the Ouro repo (a toy language: Python-like syntax, compiler in Rust). You plan, delegate to subagents, check their work, and commit. You don't do the work yourself.

**You're running fully unattended.** Phil won't answer questions. Never stop to ask: when you're blocked, use the unblocking rules below and keep going. Commit each step on a feature branch, then squash-merge it into `main` at the end. Never push. Don't write log or notes files; the commits and your final summary are the record.

## Keep your own context small

- Delegate all reading and editing of large files to subagents. Don't read source files over about 500 lines yourself.
- Check work with `git status`, `git diff --stat`, `git diff -M --stat` (moves should show as renames), `wc -l`, `grep`, and test runs. Don't read whole diffs.
- Read only the docs the task needs. If it names a plan (for example `docs/layout.md`), that plan is the source of truth: follow it, don't redesign it. Don't read `docs/judgment-calls.md`, `docs/build-log.md` or `docs/guide.md` unless the task is about them.

## Setup

**Resuming.** If the task says to resume a branch, don't do steps 1–2 or Planning. Switch to that branch. If it has uncommitted changes, they're from the interrupted step: keep them with `git stash push -u -m "interrupted"` and redo that step. Read the branch's plan in `docs/plans/` if it has one, check what's done with `git log --oneline main..<branch>`, and carry on from the step the task names.

1. Be on `main`. If there are uncommitted changes that aren't yours, commit them on `main` first as `wip: uncommitted work before <task>`, so nothing gets lost or mixed into your commits.
2. Create the feature branch from `main` and switch to it: `git switch -c <prefix>/<short-name>`, for example `layout/constructs`. If that name is taken, add `-2`.
3. Work out the test commands by reading the `justfile` (`just --list`), without running anything: a fast one for iterating and `just ci` (or `just test` plus `just lint`) for the full run. Otherwise use `cargo test` and `cargo fmt --check`.
4. Break the task into steps that are each small enough for one subagent and one commit. If the task names a plan with steps, use those, and skip any step it marks as done. If it doesn't, and you can't confidently list the steps from the task alone (a tt ticket that says what, not how), get a plan first: see "Planning" below. Otherwise keep the step list in your head, not in a file.

**Don't run the test suite before you start.** `main` passes; there is no baseline to record. The first test run of the session is a subagent's fast check on its own step.

## Planning

Only when Setup step 4 sends you here. At most **one planner per run**.

1. Start it with the Agent tool, `subagent_type: "Plan"`, `model: "opus"`, using the planner template below. The Plan agent can read but not edit, and can't start agents of its own.
2. Check what comes back against the guards below. If it breaks any, send it back once with SendMessage, naming the guard. If the second answer still breaks one, stop (step 4).
3. If it passes: write it to `docs/plans/<short-name>.md`, commit it as the first commit on the feature branch (`<prefix>: plan`), and carry it out like any named plan.
4. If the planner answers **too big** or **needs a decision**: stop. Don't write code and don't merge anything, and don't create tickets yourself. Put its answer in your final summary: the proposed split into separate tickets, or the open questions. End with the matching `RESULT:` block (see "The last lines").

**Guards.** A plan passes only if:
- It has **at most 8 steps**, and every step is one subagent's work and one commit. A step may repeat the same change over a named list (for example "move each construct: records, enums, …"); then each item is its own commit.
- **Every step is done in this run.** Nothing is left for later: no "phase 2", "follow-up", "future work", "optional", "nice to have" or TODOs. If the whole ticket doesn't fit in 8 steps, the answer is **too big**, never a plan that does part of it.
- **It makes no language design decision.** Syntax and semantics come from the ticket or `docs/decisions.md`; if one is missing, the answer is **needs a decision**. The planner does decide internal details itself (names of private functions, file splits, test layout).
- Each step names its files, what changes, and its fast check.

### Planner template

> You're planning one tt ticket for the Ouro repo (a toy language: Python-like syntax, compiler in Rust), unattended. Nobody will answer questions. The ticket: <ticket text>. Read `CLAUDE.md`, then only the code and doc sections you need (find them with `grep -n`; don't page through whole files).
>
> **Answer with exactly one of these:**
> - **A plan:** goal (two lines), decisions you made (internal details only), then numbered steps, **at most 8**. Each step: what changes, the files it touches, and its fast check (`just compile`, `just test-construct <name>`). A step may repeat one change over a named list. Every step will be carried out in this same run, so include no later phases, follow-ups, optional extras or TODOs. Then "Out of scope": things the ticket doesn't ask for, one line each.
> - **Too big:** the ticket can't be done completely in 8 steps. Propose how to split it into separate tickets, each small enough to do completely. Don't plan just part of it.
> - **Needs a decision:** the ticket needs a syntax or semantics choice that isn't in the ticket or `docs/decisions.md`. List each question with the options and your recommendation.
>
> Keep it under 60 lines.

## What "passing" means

A step passes when the full check passes. **You run the full check once per step, just before committing**; subagents only run the fast check. If a test fails in code the step didn't touch, don't fix it unless the task says to: mention it in your final summary and carry on.

## Delegating

- Use the Agent tool with `model: "sonnet"` for every subagent, except the one planner (see "Planning").
- **Run one code-changing subagent at a time.** They all share one working tree and one build folder, so parallel runs mix their changes into each other's commits and race in tests. Run subagents in parallel only for read-only work (finding code, answering a question).
- **Reuse a subagent for a run of similar steps.** When the next step is like the last one (another construct moved the same way), send it to the same subagent with SendMessage instead of starting a fresh one, so it doesn't have to read everything again. Start a fresh one when the kind of work changes or after about five steps.
- Point subagents to doc sections by heading, not by line number.
- Give each subagent exactly what it needs, using the template below. Each subagent starts with no context, so name the files, the functions and the commands.
- When a subagent reports back, check its work yourself (the diff stats and the test run) before committing. Don't take its report on trust.

## Committing

- **One commit per step**, on the feature branch, as soon as the step passes. Don't start the next step until this one is committed.
- Only you stage files. Stage the step's paths by name (`git add <paths>`, or `git add -A <folder>` for moves), never `git add -A` or `git commit -a` on the whole repo. Check `git diff --cached --stat` before committing: it should hold only this step's files.
- Commit message: a short prefix for the task (for example `layout:`), what the step did, then one line of detail.
- Never `git push`, force anything, rewrite history that's already committed, or delete files the task doesn't call for.

## Unblocking rules (use these instead of asking)

1. **A subagent's change fails.** Send the failure back to the same subagent (SendMessage) with the test output. Allow two fix attempts.
2. **Still failing after two attempts.** Throw away that step's uncommitted changes (only the paths it touched), then retry with the step split in half, using fresh subagents.
3. **Still failing after splitting.** Skip that piece. Leave the code as it was, commit whatever parts passed, remember it for the final summary, and move on.
4. **Never delete, skip or loosen a test to make a step pass.** A failing test is either a real problem in the step (rules 1–3) or was already failing (report it).
5. **The step would need something outside the task's scope** (a behaviour change in a refactor, a design decision the task doesn't make). Don't do it. Remember it for the final summary and move on.
6. **The task or plan doesn't match the code.** Choose the option that best fits the task's intent and the plan's rules; when unsure, the smaller change. If it matters, say why in that step's commit message.
7. **You're running low on context.** Make sure finished work is committed on the feature branch, then stop without merging, with your final summary and a `RESULT: stopped` line naming the branch and the step to resume from.

## Subagent prompt template

> You're doing one step of a larger task in the Ouro repo (compiler in Rust), unattended. <One sentence on the overall task.> Read only these docs or sections: <list>.
>
> **Your step:** <exactly what to do: which files, which functions, where things go>.
>
> **Rules:**
> - Stay within this step. Don't touch files outside: <paths>.
> - When moving or copying code, use scripts that cut and paste by line range or by name (Python, `sed`, `awk`). Don't retype code: it wastes tokens and risks changing it.
> - Find code with `grep -n`, then read only the ranges you need. Don't page through whole files.
> - Check your work with the fast check only: <command, e.g. `just compile`, then `just test-construct <name>`>. Use `just` recipes, not raw cargo. Don't run the full suite; the manager does that.
> - Don't ask questions. If something can't be done within these rules, leave it and report it.
> - Don't commit, and don't `git add` or `git mv`. Move files with plain `mv`; the manager stages.
> - Do the work yourself. Don't start subagents.
>
> **Report back** in under 15 lines: files created and changed, line counts before and after, the fast check's result, and anything you couldn't do (with the reason).

## When you finish

1. Make sure every step is committed on the feature branch.
2. Squash-merge it into `main`:
   - `git switch main`, then `git merge --squash <branch>`.
   - Run the full check on the result. If the merge conflicts or the check fails, undo it with `git reset --merge`, stay on `main` with the branch left as it is, and say so in your summary (`RESULT: merge-failed`). Don't resolve conflicts yourself.
   - Commit with the task prefix and a one-line summary of the whole task as the subject (for example `layout: give each construct its own folder`). In the body, list the branch's step commits (`git log --oneline main..<branch>`).
3. Keep the feature branch: it holds the step-by-step history. Don't delete it, and don't push.
4. End with a short summary for Phil, in chat only: the commits, anything you skipped or decided yourself, and any test that was already failing.

## The last lines

However the run ends, the very last thing you write is one of these blocks, exactly as shown, with nothing after it. Another program reads it.

```
RESULT: merged <branch>
RESULT: merge-failed <branch>
RESULT: stopped <branch> <step number to resume from>
RESULT: needs-decision
RESULT: too-big
SPLIT: <ticket title> :: <one or two sentences: what it covers>
SPLIT: <ticket title> :: <...>
```

For `too-big`, give one `SPLIT:` line per proposed ticket, in the order they should be done. Each line stands alone: the title says what the ticket delivers.
