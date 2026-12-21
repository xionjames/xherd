# Roadmap

What is built, what is built but not yet run for real, and what is left. The milestone checklist is [`doc/internal/design.md`](doc/internal/design.md#18-milestones) §18; update both together.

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

Run for real and confirmed: Resolve conflicts, Fix failing checks, Web Push on a phone, saved agents, job actions, the terminal handler on a Mac. Still to run:

- [ ] Codex and Pi, end to end with a model
- [ ] Model providers against real OpenRouter, Bedrock, Ollama or a gateway; Claude Code with any provider; the container's `localhost` rewrite
- [ ] `mcpTools`: whether a real Claude Code applies them in `acceptEdits` mode
- [ ] GitLab merge requests against a real GitLab and `glab`
- [ ] Posting a ticket summary to a real Jira (`acli`)
- [ ] Agents on workflow stages and workflow plugins with real runtimes
- [ ] Job port links in Safari; the terminal handler on Linux (Chrome, Firefox); Windows through WSL2
- [ ] `claude --resume` after a container recreate; `claude auth status` when logged out
- [ ] The Intel macOS archive on an Intel Mac

## Not built

### Jobs and flows

- [ ] Worktree setup: copy untracked files and run setup commands (R-005a, R-654, [#340](https://github.com/xionjames/xherd/issues/340))
- [ ] The Board reopening stages when a job goes back ([#125](https://github.com/xionjames/xherd/issues/125))
- [ ] Stage hooks (R-401…R-404), `pr.merged` included
- [ ] Dynamic flows, so an SDD that makes XAP calls gets gates without a pack; pack schemas, `views`, `extends`, `parse` (R-204)
- [ ] More flow packs (PR review, research and design); multi-repo tickets; plain wording for non-code packs ([#294](https://github.com/xionjames/xherd/issues/294))
- [ ] A flow plugin shipping a repo profile ([#293](https://github.com/xionjames/xherd/issues/293))
- [ ] Runtime change between steps (R-025), a model and effort per step (R-522); the background-task guard on user approvals (R-024)
- [ ] Retry a failed start, or a diagnosing session
- [ ] Measure the token savings of fresh sessions
- [ ] Parallel tasks inside one job

### Review, autonomy and profiles

- [ ] Remaining profile fields: commands, default flow and pack, ticket prefix, tool permissions, spec folder mode, plugin setting overrides, a daily budget and cost estimate
- [ ] `never` autonomy (R-1209)

### Integrations

- [ ] `xherd mcp`
- [ ] Trackers: automatic posting, status transitions, GitHub Projects, ticket text given to jobs
- [ ] Git providers (D24): the rest of the provider contract; Gitea and Bitbucket pull requests; a token per repository owner
- [ ] Notifier plugins; Windows desktop notifications
- [ ] `xherd plugin new|test|link`, live plugin reload; panel plugins; board cards and views from packs and profiles (R-1101)
- [ ] Job actions declared by plugins and packs, and a Ports panel
- [ ] Open in: each app only for the file types it handles ([#335](https://github.com/xionjames/xherd/issues/335))

### Chat view

- [ ] Pi; Codex permission and question cards; a "needs the terminal" card for other states
- [ ] ACP: generic runtime and registry, take-over in the terminal, `defaultDrivers` in Settings, container support

### Platforms and operations

- [ ] Welcome toolchain step (R-653)
- [ ] SSH agent forwarding on Colima, openvscode-server (R-705), `xherd login`
- [ ] More tools in the image ([#110](https://github.com/xionjames/xherd/issues/110))
- [ ] A network allowlist and per-job containers
- [ ] Server and Kubernetes deployment, Helm chart, VS Code Remote-SSH entries
- [ ] Native Windows; an Electron desktop app; a signed macOS `.pkg`
- [ ] Scheduled backups (R-1402), restore inside the container, encrypted secrets
- [ ] Signatures, SBOMs, an install script, Docker smoke and migration tests in CI (R-1313)
- [ ] Native installs: guide or automate including the managed gitconfig
- [ ] Issue and pull request templates ([#40](https://github.com/xionjames/xherd/issues/40))

### UI polish

- [ ] "Needs you" in tab badges, commit glyphs and `<option>` text without an emoji
- [ ] Empty states with a title and a next step
- [ ] A shorter job header on phones; a fade on scrolling strips; a light-theme visual pass
