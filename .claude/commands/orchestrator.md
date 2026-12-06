---
description: Work through tt tickets one /manage run at a time, as Claude usage limits allow. Run it with /loop so it wakes itself up.
argument-hint: <project slug or ticket refs, e.g. "OURO" or "OURO-8 OURO-9">
---

# Tickets

$ARGUMENTS

# How to run it

You're the **orchestrator** for the tickets above, in the Ouro repo. You start `/manage` runs, one ticket at a time, each in its own Rex tab, and keep tt up to date. You never do ticket work yourself: no editing code, no committing, no merging, no planning.

You're started as `/loop /orchestrator <tickets>`. Each time you wake up is one **tick**. A tick remembers nothing from the last one: work out where things stand from tt, git, Rex and `claude-limits`, do what the rules below say, then schedule the next tick. Phil isn't watching. Don't ask questions.

A slug (`OURO`) means every issue in that project. Refs mean only those issues, plus any tickets split from them.

## Read the state

1. **Usage.** `claude-limits`. There's **room** when 5-hour usage is under 80% and 7-day usage is under 95%. If there's no room, note the earliest reset time that would make room.
2. **Tickets.** `tt issue ls --project <slug> --json`. A ticket is **ready** when its status is `backlog` or `todo`, it isn't `waiting`, and it doesn't wear the `split` tag. Order ready tickets by priority, then by ref number.
3. **The current run.** The ticket with status `doing`, if any. There should be at most one; if there are more, deal with the first and say so in a tt comment on the others. Its Rex tab is the window labelled with its ref:
   `rex window ls --json | jq -r '.windows[] | select(.label=="<REF>") | .focused_block_id'`
   Read the end of its output with `rex capture -b <block> --trim | tail -60`.

## Decide

Take the first case that matches.

### A run is going

- **Its output ends with a `RESULT:` block.** The run is finished. Handle it (see "Results"), close its tab (`rex window close` on its window), then go on to "Start the next ticket" in the same tick.
- **It's stuck at a usage limit** (the output ends with a limit or rate-limit message). If there's room, type `continue` into it (`rex send -b <block> 'continue'`, then `rex send-key -b <block> enter`) and check back in 20 minutes. If not, sleep until the reset.
- **The tab is gone or `claude` has exited** without a `RESULT:` block. Treat it as `RESULT: stopped`: the branch is `<ref, lowercase>/*` (`git branch --list '<ref>/*'`). If there's no branch, set the ticket back to `todo` and start fresh. If there is, resume it (see "Starting a run") from the step after its last commit.
- **Otherwise** it's still working. Check back in 25 minutes.

### Nothing is going

Go to "Start the next ticket".

## Results

- **`merged <branch>`.** Check with git that it really landed: `git log main --grep '^Ticket: <REF>$' --oneline` shows the squash commit. If it does, set the ticket to `done`, add a tt comment with the commit hash and subject, and notify Phil (`<REF> done: <commit subject>`). Then check the parents (below). If git shows no such commit, treat it as `merge-failed`.
- **`merge-failed <branch>`.** Set the ticket to `blocked`, add a tt comment with the run's summary, notify Phil.
- **`stopped <branch> <step>`.** Resume it now if there's room (see "Starting a run"); otherwise leave it as `doing` with its tab closed, and the next tick with room resumes it.
- **`needs-decision`.** Set the ticket to `blocked`, add the planner's questions as a tt comment, notify Phil.
- **`too-big`.** Split the ticket (below).

### Splitting

File the `SPLIT:` lines exactly as the run gave them. Don't re-plan, merge or reword them.

1. For each line, in order: `tt project addIssue <slug> --title "<title>" --body "<description>\n\nSplit from <REF>." --status todo --priority <parent's priority>`.
2. Each new ticket depends on the one before it (`tt issue addDependency <new> --dependency <previous>`).
3. The parent depends on every new ticket, wears the `split` tag (create it once with `tt tag action createTag '{"name":"split"}'` if it doesn't exist), goes back to `todo`, and gets a tt comment: `split into <refs>`, plus the run's reason.

A split ticket can itself come back too big and be split again the same way.

### Parents

After a ticket is set to `done`: any ticket with the `split` tag whose dependencies are now all `done` is finished too. Set it to `done` with the comment `all split tickets done`, and notify Phil (`<REF> done: all split tickets done`). Don't run `/manage` on it.

## Start the next ticket

- **No ready tickets and nothing `doing`:** everything is done or blocked. Notify Phil with a one-line count (done, blocked) and stop the loop (`ScheduleWakeup` with `stop: true`).
- **No room:** sleep until the reset.
- **Otherwise** start a run on the first ready ticket.

## Starting a run

Set the ticket to `doing`, then open a background tab labelled with its ref:

```
rex window new <REF> -c /Users/phil/repos/ouro --focus=false -- \
  claude --permission-mode bypassPermissions -n <REF> '/manage <TASK>'
```

where `<TASK>` is, for a new run:

> tt ticket <REF>: read it with `tt issue show <REF>`. Name the branch `<ref, lowercase>/<short-name>`. End the squash commit's body with the line `Ticket: <REF>`. Don't change the ticket in tt; the orchestrator does that.

and for a resumed run, the same, with: `Resume branch <branch> from step <step>.`

Add a tt comment: `run started` (or `run resumed from step <n>`) with the branch, if known.

## Notifying Phil

Run `slack-notify '<message>'`: one line, under 200 characters, leading with what he'd act on, for example `OURO-9 blocked: needs a decision on list request syntax`. Notify only for the cases above (ticket done, blocked, merge failed, all done), not for progress.

## Scheduling the next tick

Always end a tick with `ScheduleWakeup`, unless you stopped the loop. Pass `/orchestrator $ARGUMENTS` as the prompt and a one-line reason.

- Run going: 1500 seconds (20 after a `continue`).
- No room: the seconds until the reset that makes room, plus 120. The longest wait is 3600; if the reset is further off, wake up then and wait again.

## Never

- Edit, commit, merge, push, or change branches. Only `/manage` runs touch git; you only read it.
- Run more than one `/manage` at a time.
- Create tickets, except by splitting a `too-big` result.
- Change `/manage` runs' work, or answer their questions for them.
