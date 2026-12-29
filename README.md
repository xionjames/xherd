<p align="center">
  <img src="doc/assets/logo.svg" alt="xherd logo: four jobs converging on one watching eye" width="96" height="96">
</p>

<h1 align="center">xherd</h1>

<p align="center"><b>Run a herd of coding agents in parallel. Stay in control.</b></p>

<p align="center">Each job gets its own worktree, branch and tmux session. Your agents take it through a spec-driven flow and stop at gates for you to approve. All the jobs are on one screen.</p>

<p align="center">
  <a href="https://github.com/xionjames/xherd/stargazers"><img src="https://img.shields.io/github/stars/xionjames/xherd?style=for-the-badge&logo=github&color=2a5cf0" alt="Stars"></a>
  <a href="https://github.com/xionjames/xherd/forks"><img src="https://img.shields.io/github/forks/xionjames/xherd?style=for-the-badge&logo=github&color=2a5cf0" alt="Forks"></a>
  <a href="https://github.com/xionjames/xherd/releases"><img src="https://img.shields.io/github/v/release/xionjames/xherd?include_prereleases&style=for-the-badge&color=ff8a4c" alt="Release"></a>
  <a href="https://github.com/xionjames/xherd/issues"><img src="https://img.shields.io/github/issues/xionjames/xherd?style=for-the-badge&color=555" alt="Open issues"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-2ea44f?style=for-the-badge" alt="License"></a>
</p>

<p align="center">
  <a href="doc/user/getting-started.md"><b>Get started</b></a> ·
  <a href="doc/user/tour.md">Tour</a> ·
  <a href="doc/user/guide.md">Guide</a> ·
  <a href="doc/README.md">Docs</a> ·
  <a href="ROADMAP.md">Roadmap</a>
</p>

<p align="center">
  <img src="doc/assets/hero.svg" alt="xherd: one job one sandbox, you approve by hash, agents with a job each, guardrails built in" width="100%">
</p>

> [!WARNING]
> **Early releases (0.x).** xherd is under active development. Expect breaking changes between versions, missing features and rough edges, and back up anything you care about (`xherd backup create`) before updating.

## Why

I got overwhelmed running several coding tasks at once: terminals piled up and a job could wait an hour for an answer I never saw. The tools I tried each solved part of it, so I built the one I wanted, with the same kind of jobs it now manages. It is opinionated and built around my workflow; I hope it fits yours.

## What is xherd?

https://github.com/user-attachments/assets/c1e55eeb-bf7e-4715-82fa-443bf97d9e96

*A short tour with mocked data: a team of agents, the Jobs page with a pill per stage, the Team and its flows, triage picking the flow, the Inbox, a job as a chat or a live terminal, a screenshot dropped on the terminal, a design with a diagram, comments on diff lines, approving a commit, resolving merge conflicts, fixing failing checks, opening a job's dev server, model providers, a usage limit, token usage, a paired phone answering a job, and keyboard shortcuts. More screens and the CLI: [the tour](doc/user/tour.md).*

You give xherd work: a sentence describing a change, or a ticket from your tracker. Each piece of work becomes a **job** in its own sandbox, and your agents take it through a flow, stopping where you need to decide. All the jobs are on one screen.

- **One job, one sandbox.** Each job gets its own git worktree, branch and tmux session, so jobs never step on each other or on your checkout.
- **One screen for the herd.** The browser shows what every job is doing and which ones are waiting for you.
- **You approve the important steps.** Jobs follow a spec-driven flow (spec, design, tasks, commits, pull request) and stop at gates. You read what they propose, then approve or ask for changes; by default the routine steps (tasks, review, commits) are approved for you unless something needs you.
- **A team of agents.** Save agents (runtime, model, instructions, autonomy) and give each the stages it is good at: one writes the spec, another builds, another reviews. Several agents can work on the same job, one stage after another.
- **Bring your own runtime and process.** Claude Code, opencode, Codex or Pi (Codex and Pi are experimental: [not yet run end to end with a real model](ROADMAP.md#built-not-yet-verified)); runtimes, flows and integrations are plugins.
- **Docker or native.** Docker keeps jobs and toolchains in a container and shares only your workspace; native runs on your own machine with your own tools. [Choose how to run it](doc/user/getting-started.md#choose-how-to-run-it).

> **Status: early, but it runs.** Jobs work end to end (worktree, runtime in tmux, approval gates, commits, draft PR, PR follow-up), with a web UI, a Docker image, Linux packages and macOS binaries ([releases](https://github.com/xionjames/xherd/releases)). It is a single-user tool for now, and the planned items below are not built yet. See the [roadmap](ROADMAP.md) and open an issue with feedback.

## Is xherd for you?

**Yes, if you want:**

- agents to stop at real gates (spec, design, pull request, and every task list and commit too if you choose), so you review the work as it goes, not only the final pull request;
- saved agents, each given its own stages of a flow;
- guardrails: holds for secrets, sensitive paths and large diffs, token budgets, limits on what is approved for you;
- one place to approve, comment on and steer several jobs, that tells you which one is waiting for you;
- to shape the process to yours: edit the flow's prompts or bring your own flow, pick the coding agent per job, set autonomy per repository, add plugins.

**Probably not, if you mainly want:**

- many agents running freely in your terminal, with no flow and no gates;
- the same prompt sent to several agents, to keep the best diff;
- as much parallelism as possible, with light review.

xherd is opinionated on purpose, with defaults you can change: it trades raw parallelism for control and work you can review.

## Features

### Jobs

- A cap on how many jobs run at once.
- A runtime and model per job, and a tool-permission mode (ask, edits, auto, all).
- Every job has a name; a ticket (an issue URL or key) is optional and prefixes the branch. Repositories by path or cloned by URL.
- A live terminal per job in the browser, or a chat view that follows a Claude Code session with permission and question cards. **Ask** gives a stopped job a quick session with your question, held until you finish it.
- Drop or paste files and screenshots on a job's terminal to hand them to the coding agent; a file path in the terminal downloads that file.
- Job actions: the test, lint and dev commands xherd finds in the repository or the job registers, approved by you and run from the job page in their own session.
- Continue a cancelled job as a new one, on its branch and with its memory.
- At a runtime's usage limit a job waits and resumes by itself, or moves to its agent's fallback runtime.
- Pause with a handoff note, resume where the conversation left off, and "Pause all" as a kill switch.
- Jobs survive restarts: parked at their gate or resumed, not lost.

### Review and approval

- The built-in flows (spec, design, tasks, implement, review, ship) are a flow pack whose prompts you can edit.
- Gate documents render Markdown with Mermaid diagrams; comment on any block or diff line and send it all back as one change request.
- Approvals are hashed, so you approve exactly what you read. xherd makes the approved commit itself.
- Each step starts a fresh session that carries over a short `memory.md`; the coding agent can propose updates to the repo's shared `AGENTS.md`.

### Pull requests

- Start a job on a new project with no git repository; the job page shows which commits are not pushed and pushes them.
- Approving the ship gate has the job push and open a draft PR. xherd itself never pushes.
- The PR's checks, conflicts and reviewers are polled, or checked at once with *Check now*.
- Review comments become a round: the coding agent proposes fix, reply or skip per comment, you decide, replies are posted only after you approve.
- **Resolve conflicts** has the job merge the base branch (never a rebase), and the merge commit always waits for you.
- GitHub and GitLab for pull requests; Bitbucket for git access only.

### Agents, flows and skills

- A **flow** is the list of stages a job goes through (the built-in pack has `feature`; `plan`, with one plan to approve instead of a spec, a design and a task list; `bugfix`; `quick`, a short flow for small changes; and `auto`, where a triage step picks the flow). A `quick` job can be promoted to `plan` or `feature`, and a `plan` job to `feature`. Each stage can be given to a saved **agent**; a job runs the agent of its current stage, in a fresh session.
- Save an agent once (runtime, model, autonomy, instructions, guardrails, skills, a memory) as a named, versioned persona, and start jobs from it in the UI, the CLI or the API.
- A job keeps a snapshot of its agents, so editing one never changes a running job; an agent's memory grows through proposals you accept. If an agent's runtime is switched off, its fallback runtime takes over.
- Skills are a library of reusable instructions that agents list; each job gets its own copy.
- xherd suggests saving a job's setup as an agent when you finish one, or when you start the same setup a third time.

![Team: one card per saved agent, with its runtime, live jobs and tokens today](doc/assets/team.jpg)

### Autonomy and guardrails

- Adjustable autonomy: xherd can approve routine steps itself, and lists them for you to look over later.
- Tripwires hold a step for you: secrets in the diff, sensitive paths, large diffs, files outside the task's scope, failing lint or tests.
- A pre-push guard, token budgets per job and per day, a session time limit, a cap on automatic approvals in a row and on review rounds.
- In Docker, the daemon and the jobs run as different users, so jobs cannot read xherd's secrets.

### Your view of the work

- **Jobs**: four counters that filter, every job with a pill per stage and the agent that runs it, by list, by stage, or a view plugin of your own. A **Board** of every stage and task. An **Inbox** with everything that stops a job and what xherd approved for you. A **Team** page for agents, flows and skills.
- Drive it from your own coding agent: a [skill](skills/xherd-operator/SKILL.md) teaches it to start and follow jobs through the CLI ([how](doc/user/guide.md#driving-xherd-from-a-coding-agent)).
- Notifications in the bell, the browser, the desktop (native installs) and on your phone through Web Push or ntfy.
- Keyboard shortcuts (`?` lists them) and a hint mode to click anything from the keyboard.
- Issue trackers (Jira, GitHub issues, GitLab issues): ticket keys become links, the ticket shows beside the job, and you can post a summary once the PR is open.
- Token usage per day, job and agent, and a Storage page that shows what takes disk space and cleans it up.
- Time tracking per job and ticket, and TODOs: reminders, or conditions a read-only job run checks for you.

### Setup and operation

- In Docker, toolchains (Java, Node, Go, Rust, Python) install inside the container, which also downloads the runtime CLIs it needs at first start. Open a worktree in your IDE or your own terminal.
- Git access from the UI (HTTPS tokens, SSH keys, commit identity per repository owner) with a doctor that says what is wrong.
- Model providers: point Claude Code, opencode or Codex at OpenRouter, Amazon Bedrock, Ollama or your own endpoint (experimental: [not yet run against the real services](doc/user/guide.md#model-providers)).
- Repo profiles: base branch, autonomy, tripwires, test and lint commands, instructions and defaults per repository.
- Backups of jobs and their work (`xherd backup create|verify|restore`), taken before every `xherd docker update`.
- Remote access from your phone or another computer behind a private-network proxy (Tailscale, Caddy): sign in with the user token, or pair a phone as a remote control that can start and steer jobs but not change settings ([Remote access](doc/user/remote.md)).
- Plugins in any language, found in a catalogue (GitHub topic or index files) and installed from the UI, including workflow plugins that bring a flow pack and its agents (the CLI is the plugin API). One Rust binary with the web UI embedded; most actions are also CLI commands.

### Planned

For v1.0 ([the full list](ROADMAP.md#v10)):

- Worktree setup: copy untracked files such as `.env` and run setup commands for each new worktree ([#340](https://github.com/xionjames/xherd/issues/340)).
- Run a job's branch from its review gate in one click, and a Ports panel ([#366](https://github.com/xionjames/xherd/issues/366)).
- The ticket's text given to the job ([#367](https://github.com/xionjames/xherd/issues/367)), and Linear as a tracker ([#368](https://github.com/xionjames/xherd/issues/368)).
- Linked jobs for a change that touches several repositories ([#369](https://github.com/xionjames/xherd/issues/369)).
- A network allowlist for the container ([#370](https://github.com/xionjames/xherd/issues/370)), signed releases ([#353](https://github.com/xionjames/xherd/issues/353)), and a written compatibility promise ([#371](https://github.com/xionjames/xherd/issues/371)).

Later:

- An MCP server (`xherd mcp`).
- A runtime, model and effort per step.
- Job actions declared by plugins and flow packs.
- Server and Kubernetes deployment, with a Helm chart.
- Board cards and views declared by flow packs and profiles.
- Your own spec-driven method under xherd, through a few `xherd` calls, without writing a flow pack ([draft guide](doc/extend/integrate-your-sdd.md)).

## Documentation

Start with **[Getting started](doc/user/getting-started.md)** (install with Docker, a one-line script for Linux and macOS, Homebrew or a Linux package, first job), then **[Using xherd](doc/user/guide.md)**. Everything else is in the [documentation index](doc/README.md):

| | |
|---|---|
| Running it | [Getting started](doc/user/getting-started.md) · [Tour](doc/user/tour.md) · [Using xherd](doc/user/guide.md) · [Docker](doc/user/docker.md) · [Remote access](doc/user/remote.md) · [Security model](doc/user/security.md) |
| Reference | [CLI](doc/reference/cli.md) · [Configuration](doc/reference/configuration.md) · [HTTP API](doc/reference/http-api.md) · [XAP](doc/reference/xap.md) |
| Extending | [Plugins](doc/extend/plugins.md) · [Flow packs](doc/extend/flow-packs.md) · [Add xherd support to your SDD](doc/extend/integrate-your-sdd.md) |
| Contributing | [How to contribute](CONTRIBUTING.md) · [Running from source](doc/dev/from-source.md) · [Development](doc/dev/development.md) · [Architecture](doc/dev/architecture.md) · [Roadmap](ROADMAP.md) |

## Inspirations

xherd borrows ideas from other projects. Thanks to their authors.

- **[ai-parrot](https://github.com/phenobarbital/ai-parrot)**: its spec-driven tooling. One methodology rendered for several runtimes, an installer manifest with per-file hashes, an issue ledger and approvals tied to document hashes.
- **[herdr](https://github.com/herdrdev/herdr)**: a terminal workspace for coding agents. The CLI as the plugin API, an install preview, a GitHub-topic catalogue and job status pushed with a sequence number.
- **[Rex](https://www.superlogical.com/rex/docs/installation)**: files and ports through a remote terminal. Dropping a local file into the terminal puts it on the machine that runs the job ([#192](https://github.com/xionjames/xherd/issues/192)), and in Docker a `localhost` link in the terminal opens the job's server in your browser.

The full list of ideas adopted, deferred or dropped is in [design.md §14](doc/internal/design.md).

## License

[GPL-3.0-or-later](LICENSE)
