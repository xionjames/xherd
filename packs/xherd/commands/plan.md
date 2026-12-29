---
description: xherd — start a planned change: read the ticket, explore, write one plan with its tasks
argument-hint: [<ticket key or URL>] <what to build>
---
# Plan

Arguments: `{{args}}`: the ticket when there is one (a key such as `PAY-412`
or `#12`, or an issue URL; `.xherd/instructions.md` says which), then a
description of the work.

Read the xherd rules in `{{path:rules}}` first and follow them.

1. Mark the stage: `xherd stage enter plan`.
2. If there is a ticket, read it with the tracker tools you have (MCP server
   or CLI). If there is none, or you have no tools for it, use the
   description given above. When an MCP tool the step needs is missing or
   refused, name it with `xherd ask "The tool mcp__jira__get_issue is missing or refused: how should I continue?"`
   and stop; do not work around it. If `.xherd/spec/ticket.md` already exists (a job
   promoted from the quick flow, or moved here by triage), read it and keep it, adding only what the
   tracker has newer; otherwise write it (create the folder if needed).
3. Explore the code that the change touches. Do not change any code yet.
   Check the job's actions, as the rules say under Work: `xherd action ls`,
   then register what is missing and fix or remove a wrong one.
4. Write `.xherd/spec/plan.md` in the plan format: problem, numbered
   requirements, acceptance, out of scope, the approach, the tasks, open
   questions, assumptions. Size it to the change: a few lines per section, one
   requirement per behaviour, no restating the ticket or the code, "None." for
   a section with nothing to say. Keep every heading. Tasks are small, each
   one commit, with `refs`, the exact `files` it may change, `depends`, and a
   `verify` command when one exists (one runnable shell command, never a
   sentence: xherd runs it as written). A test that fails before the change
   comes first when that is practical. When the job already has commits
   (promoted from the quick flow), plan only what remains. When the work needs
   a design decision, a data model or an API change, say so in
   `## Assumptions`; do not switch flows yourself.
5. Write `.xherd/spec/memory.md`, with the code map of what you explored.
6. Fresh-context check. Only when `.xherd/instructions.md` has a "Fresh-context
   check" section that lists `plan`; otherwise skip this step. Run a sub-agent
   with a fresh context: give it `plan.md`, `ticket.md` and the files `plan.md`
   names, never `memory.md` or this conversation, and ask it to restate in a
   short paragraph what the plan does, then list at most five points where
   it is unclear, contradictory or missing something; no style notes. It writes
   no file. Fix what you agree with in `plan.md`; move what only the user can
   decide to `## Open questions`; add a line to `## Assumptions` saying a
   fresh-context check ran and what it changed. When you have no sub-agent,
   write "Fresh-context check skipped: no sub-agent." there instead. Run the
   check once for each time you open the gate.
7. Check that xherd can read the tasks: `xherd tasks sync`. Fix the file until
   the call is accepted.
8. `xherd gate open plan`. Put every question for the user in the open
   questions section, one list item each: that is where xherd reads them and
   where the user answers them.
9. Stop and wait for the user.
