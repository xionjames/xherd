---
description: xherd — triage: read the work and pick the flow that fits (or ask)
argument-hint: [<ticket key or URL>] <what to do>
---
# Triage

Arguments: `{{args}}`: the ticket when there is one (a key such as `PAY-412`
or `#12`, or an issue URL; `.xherd/instructions.md` says which), then a
description of the work.

Read the xherd rules in `{{path:rules}}` first and follow them. This step only
chooses the flow: change no file of the repository and write no `spec.md`,
`design.md` or `tasks.md`.

1. Mark the stage: `xherd stage enter triage`.
2. If there is a ticket, read it with the tracker tools you have (MCP server
   or CLI). If there is none, or you have no tools for it, use the
   description given above. When an MCP tool the step needs is missing or
   refused, name it with `xherd ask "The tool mcp__jira__get_issue is missing or refused: how should I continue?"`
   and stop; do not work around it. Write `.xherd/spec/ticket.md` (create the
   folder if needed): what was asked, with its link. The flow you pick starts
   from this file.
3. Read the `## Triage` section of `.xherd/instructions.md`: it lists the
   candidate flows, each with what it is for. Look at the code the work
   touches (no more than needed to tell the flows apart).
4. Decide which candidate fits. Pick one only when it clearly fits and no other
   does; a bug with a known symptom is `bugfix`, a small local change with one
   obvious approach is `quick`, work of several commits or a few files with one
   approach and no data model, API or dependency decision is `plan`, anything
   that needs a design decision, a data model or API change, or many files is
   `feature`. Never invent a flow and never pick `none` or `auto`. A flow listed with `--pack` comes from a plugin:
   pick it when its description fits the work better than the others.
5. Write `.xherd/spec/memory.md` (state: triage done and which flow, what you
   learned about the work, a short code map of the files you looked at, how to
   build and test).
6. Pick the flow, with the reason in one sentence:
   `xherd triage pick bugfix --reason "Crash with a stack trace on login"`
   For a flow listed with `--pack`, add that option as written. xherd then
   moves the job to that flow, or asks the user to confirm it; stop either way.
   When no flow clearly fits, or two do, ask instead, naming the candidates and
   why:
   `xherd ask "This reads like a bug and a new option: should I treat it as bugfix or feature?"`
   and stop. The user's answer, or their own pick, decides.
