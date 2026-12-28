# Roadmap

What is built, what is built but not yet run for real, what v1.0 needs, and what comes after it. The milestone checklist is [`doc/internal/design.md`](doc/internal/design.md#18-milestones) §18; update both together.

## Built

- **Jobs**: worktree, branch and tmux session per job; queue and concurrency cap; pause with handoff, kill switch, resume and recovery after restarts; Ask; continue a cancelled job; worktree removal and storage cleanup.
- **Flows**: `feature`, `bugfix`, `quick` and triage (`auto`); gates approved by hash; fresh sessions fed by `memory.md`; shared memory (`AGENTS.md`); flow packs from plugins.
- **Review and autonomy**: documents and diffs with comments, autonomy `ask` / `important`, tripwires, budgets, session and loop limits, To review.
- **Pull requests**: draft PR, polling, comment rounds, text sync, Resolve conflicts, Fix failing checks, unpushed commits and Push.
- **Runtimes and models**: Claude Code, opencode, Codex, Pi; per-job model; model providers; fallback at a usage limit; chat view (Claude Code, Codex, opencode over ACP).
- **Agents**: saved agents, skills, agent memory, agents on workflow stages.
- **UI**: Jobs, Board, Inbox, Team, TODOs, Time, Usage, keyboard shortcuts, notifications, Herd view plugins.
- **Phone**: remote access behind a proxy, pairing, installable app, Web Push.
- **Docker and native**: two users in the container, toolchains, job port links, file drop, job actions, Open in, backups, git access and doctor.
- **Plugins and releases**: install from git, catalogue; Linux and macOS binaries, image, Homebrew tap.

## Built, not yet verified

Codex and OpenRouter are listed under [v1.0](#v10). Run for real and confirmed: Resolve conflicts, Fix failing checks, Web Push on a phone, saved agents, job actions, the terminal handler on a Mac. Still to run:

- [ ] Pi, end to end with a model
- [ ] Model providers against real Bedrock, Ollama or a gateway; Claude Code with any provider; the container's `localhost` rewrite
- [ ] `mcpTools`: whether a real Claude Code applies them in `acceptEdits` mode
- [ ] GitLab merge requests against a real GitLab and `glab`
- [ ] Posting a ticket summary to a real Jira (`acli`)
- [ ] Agents on workflow stages and workflow plugins with real runtimes
- [ ] Job port links in Safari; the terminal handler on Linux (Chrome, Firefox); Windows through WSL2
- [ ] `claude --resume` after a container recreate; `claude auth status` when logged out
- [ ] The Intel macOS archive on an Intel Mac

## v1.0

The aim is a first job that works for someone new, and formats that stay stable. In this order; feedback from the first outside users may reorder the second group.

**1. A first job that works**

- [ ] Worktree setup: copy untracked files and run setup commands (R-005a, R-654, [#340](https://github.com/xionjames/xherd/issues/340)), teardown commands when the worktree is removed, and a documented recipe for one database per job ([#362](https://github.com/xionjames/xherd/issues/362))
- [ ] Gates that ask only where it helps: new installs default to `important` instead of `ask`, and the design gate waits for you under `important` ([#361](https://github.com/xionjames/xherd/issues/361))
- [ ] Codex end to end with a model ([#356](https://github.com/xionjames/xherd/issues/356)) and OpenRouter as a model provider ([#357](https://github.com/xionjames/xherd/issues/357)); every runtime and provider not yet run for real is labelled experimental in the UI and the docs ([#363](https://github.com/xionjames/xherd/issues/363))
- [ ] A simpler first job: New job starts with the work to do, the job page puts what you review first, and "job" and "agent" each mean one thing ([#374](https://github.com/xionjames/xherd/issues/374))

**2. First users and daily use**

- [ ] Five people other than the author reach a first approved commit, aiming for under 10 minutes from install ([#364](https://github.com/xionjames/xherd/issues/364))
- [ ] Repository front door: topics, homepage, issue and pull request templates ([#40](https://github.com/xionjames/xherd/issues/40)); decide again on an install script ([#354](https://github.com/xionjames/xherd/issues/354))
- [ ] A middle flow between `quick` and `feature`: one plan gate (spec, design and tasks together), then implement, review and ship ([#365](https://github.com/xionjames/xherd/issues/365))
- [ ] Run the job's branch from the review gate in one click, and a Ports panel ([#366](https://github.com/xionjames/xherd/issues/366))
- [ ] Ticket text given to jobs, wrapped as untrusted text ([#367](https://github.com/xionjames/xherd/issues/367)); a Linear tracker plugin ([#368](https://github.com/xionjames/xherd/issues/368))
- [ ] Linked jobs: jobs in several repositories that share a ticket and a spec; settle the data model before the formats are frozen ([#369](https://github.com/xionjames/xherd/issues/369))
- [ ] Fewer places to look: fewer job tabs, a shorter top bar, grouped Settings; what the first users struggle with decides how far ([#375](https://github.com/xionjames/xherd/issues/375))

**3. Before the tag**

- [ ] A network allowlist for the container ([#370](https://github.com/xionjames/xherd/issues/370))
- [ ] Signatures, SBOMs (R-1313, [#353](https://github.com/xionjames/xherd/issues/353))
- [ ] Restore a backup inside the container (R-1403, [#351](https://github.com/xionjames/xherd/issues/351))
- [ ] A written compatibility promise: versioned CLI, XAP, configuration, HTTP API, plugin and flow pack formats ([#371](https://github.com/xionjames/xherd/issues/371))
- [ ] Measure the token savings of fresh sessions ([#372](https://github.com/xionjames/xherd/issues/372))

## After v1.0

### Jobs and flows

- [ ] The Board reopening stages when a job goes back ([#125](https://github.com/xionjames/xherd/issues/125))
- [ ] Stage hooks (R-401…R-404), `pr.merged` included
- [ ] Dynamic flows, so an SDD that makes XAP calls gets gates without a pack; pack schemas, `views`, `extends`, `parse` (R-204)
- [ ] More flow packs (PR review, research and design); one job across several repositories; plain wording for non-code packs ([#294](https://github.com/xionjames/xherd/issues/294))
- [ ] A flow plugin shipping a repo profile ([#293](https://github.com/xionjames/xherd/issues/293))
- [ ] Runtime change between steps (R-025), a model and effort per step (R-522); the background-task guard on user approvals (R-024)
- [ ] Retry a failed start, or a diagnosing session
- [ ] Parallel tasks inside one job

### Review, autonomy and profiles

- [ ] Remaining profile fields: commands, default flow and pack, ticket prefix, tool permissions, spec folder mode, plugin setting overrides, a daily budget and cost estimate
- [ ] `never` autonomy (R-1209)

### Integrations

- [ ] `xherd mcp` (first candidate for 1.1)
- [ ] Trackers: automatic posting, status transitions, GitHub Projects
- [ ] Git providers (D24): the rest of the provider contract; Gitea and Bitbucket pull requests; a token per repository owner
- [ ] Notifier plugins; Windows desktop notifications
- [ ] `xherd plugin new|test|link`, live plugin reload; panel plugins; board cards and views from packs and profiles (R-1101)
- [ ] Job actions declared by plugins and packs
- [ ] Open in: each app only for the file types it handles ([#335](https://github.com/xionjames/xherd/issues/335))

### Chat view

- [ ] Pi; Codex permission and question cards; a "needs the terminal" card for other states
- [ ] ACP: generic runtime and registry, take-over in the terminal, `defaultDrivers` in Settings, container support

### Platforms and operations

- [ ] Welcome toolchain step (R-653)
- [ ] SSH agent forwarding on Colima, openvscode-server (R-705), `xherd login`
- [ ] More tools in the image ([#110](https://github.com/xionjames/xherd/issues/110))
- [ ] Per-job containers
- [ ] Server and Kubernetes deployment, Helm chart, VS Code Remote-SSH entries
- [ ] Native Windows; an Electron desktop app; a signed macOS `.pkg`
- [ ] Scheduled backups (R-1402, [#350](https://github.com/xionjames/xherd/issues/350)), encrypted secrets in backups (R-1401, [#352](https://github.com/xionjames/xherd/issues/352))
- [ ] Repo secrets for actions, and agents asking for a run that needs them ([#345](https://github.com/xionjames/xherd/issues/345), [#346](https://github.com/xionjames/xherd/issues/346))
- [ ] Native installs: guide or automate including the managed gitconfig

### UI polish

- [ ] "Needs you" in tab badges, commit glyphs and `<option>` text without an emoji
- [ ] Empty states with a title and a next step
- [ ] A shorter job header on phones; a fade on scrolling strips; a light-theme visual pass
