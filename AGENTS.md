# AGENTS.md

Guidance for coding agents (Claude Code, Codex, opencode…) working in this repository. This file is shared memory: it changes only through `xherd memory propose` at review (the user accepts it and xherd commits it), never inside a task commit. Note in your `memory.md` what should change here.

## What this is

xherd: a Rust daemon that runs, watches and steers many coding agents, each in its own git worktree and tmux session, with approval gates. Read before changing behaviour:

- `doc/internal/spec.md` — what (requirements `R-xxx`)
- `doc/internal/design.md` — how (crates, architecture, milestones §18, decisions §19; the decisions are settled, do not re-open them in code)
- `doc/reference/xap.md` — the agent protocol (`xherd hook|report|gate|task|commit …`)
- Final docs by reader (index `doc/README.md`; layout and rules in `doc/dev/development.md` → Writing docs): `doc/user/` (getting-started, guide, docker, security), `doc/reference/` (cli, configuration, http-api, xap), `doc/extend/` (plugins, flow-packs, integrate-your-sdd), `doc/dev/` (from-source, development, architecture). Update them in the same change as the behaviour they describe: a CLI flag → `cli.md`, a config key → `configuration.md`, a route → `http-api.md`, a user-visible feature → `guide.md`. `README.md` is the presentation page.
- `ROADMAP.md` — what is left, by theme (the milestone checklist in `design.md` §18 is the source of truth; update both).

Cite requirement ids (`R-009`) in doc comments where code implements one.

## Vocabulary

- **Job**: one unit of work (worktree + tmux session + branch). Code: `Job`, table `jobs`, `/api/v1/jobs/…`, `XHERD_JOB_ID`, `.xherd/job.json`.
- **Agent**: a saved persona (`AgentDef`: runtime, model, mode, autonomy, instructions, skills, memory). A flow stage can be assigned an agent; `Job.agents` holds snapshots, `Job.current_agent` the one running. In text the user reads (UI, daemon messages shown there), a unit of work is always a "job"; "agent" is a saved setup or the AI at work inside a job.
- **Flow / pack / stage**: a flow pack (`packs/xherd`) defines flows (`feature`, `plan`, `bugfix`, `quick`), each a list of stages with gates. `plan` has one plan gate and keeps requirements and tasks in `plan.md`: get the task file from `Flow::tasks_file`, never hard-code `tasks.md`. The user (`Daemon::promote`, `xherd promote --flow`, never an agent) can promote `quick` (implement, ship, pr-review, pr: one commit gate, no spec/review) to `plan` or `feature`, and `plan` to `feature` (`xherd_core::new::promote_targets`, `promoteTargets` in the UI). A new built-in flow or stage also needs its built-in agent (`label_of` in the daemon's `builtin_agents.rs`, a test checks it), and a new flow updates `skills/xherd-operator/SKILL.md` and the flow counts in the daemon's `agents.rs` and the API's `api.rs` tests. `auto` (one triage stage) is the one flow an agent may leave: `xherd triage pick` (`Daemon::triage_plan`, actor `on_pick`) or the user's `xherd pick-flow` (`Daemon::pick_flow`) switches to a flow that has a `description`; autonomy `ask` opens a `flow-pick` gate, otherwise the switch happens at the agent's stop (`Job.triage`, events `triage-picked`, `flow-switched`).
- **Action**: a named command a job registers (`xherd action add`) and the user runs in its own tmux session `xherd-<job>-act-<id>`; `service` or `task`. Code: `xherd_core::action` (`ActionDef`, `JobAction`), `Job.actions`/`port_base`, `Profile.actions`, daemon `actions.rs`, `/api/v1/jobs/…/actions`. Not a flow command or a saved agent.
- **Runtime**: a plugin that provides the coding CLI (`claude-code`, `opencode`, `codex`, `pi`). The OS user that runs sessions is the "agents' user" (`as_agent`, `XHERD_AGENT_*` are about that user, not saved agents).

## Layout

| Path | Contents |
|---|---|
| `crates/xherd-core` | Pure domain, heavily tested (proptest): `Status` and lifecycle, `Job` (`fire(Trigger)`), reports, flow types, `xap` wire types and `Refusal`, `hash::content_sha256`, `new` (creation request and checks), `Paths`, `Config`/`Secrets` (schema migrations, unknown keys kept), `queue` (`hook-queue.jsonl`), `untrusted::wrap` (untrusted text for jobs, per-message token), `exec::run` (the only way to run external commands), `agent_def`, `resolve`, `autonomy`, `profile`, `pr`, `tripwire`, `guard`, `todo`. |
| `crates/xherd-store` | SQLite (WAL, one writer thread, read-only pool), forward-only migrations in `schema.rs` (append only), `VACUUM INTO` copy before migrating. |
| `crates/xherd-daemon` | `Daemon::start`, `create` (new job: worktree, `.xherd/`, hook file, launch argv), `actor` (one per job), `supervisor` (slots, start queue), `driver` (tmux or fake), `scheduler`, `checks`, `git_access`, `open_in`, `repos`, `settings`, `agents`, `builtin_agents`, `skills`, `profiles`, `backup`, `worklog`, `notifier`, `todos`, `tickets`, `plugin_dirs`, `setup`. |
| `crates/xherd-api` | axum router: the UI (`ui/dist` through rust-embed), `/api/v1/ws`, terminal websockets, REST routes, `/xap`. `User` and `AgentAuth` extractors. |
| `crates/xherd-plugin` | `xherd-plugin.json` manifests, `Registry`, command protocol, `host` (PR/ticket operations), `toolchain`, `runtime` (launch, permission modes, hook files, resume, usage, models), `view` (Herd view plugins), `tracker`, `git`, `gitlab`. Built-ins are embedded from `plugins/`. |
| `crates/xherd-flow` | Flow packs: manifest, `template::render`, `frontmatter`, `tasks::parse`, `questions`, `review`, `pr_review`, `approve` (next command, `infer_gate`, `doc_sha256`), `xap::apply` (pure XAP validation), `install`, `memory`, `progress`. |
| `crates/xherd-term` | `Tmux`, `ScreenRules`, `pty::PtyBridge` (browser terminals). |
| `crates/xherd-git` | `Git`: worktrees (`--no-track`), diffs, commits, bundles, `info/exclude`, untracked-file copy (`copy.rs`). |
| `crates/xherd-cli` | Binary `xherd`: `daemon`, `init`, `new`, `ls`, `install`, job actions, `hook`/`report`, XAP calls, `docker`, `open`/`attach`/`shell`, `inbox`/`show`/`wait`/`allow`/`deny` (`review.rs`), `credential`, `git doctor`, `toolchain exec`, `backup`, `agent`, `flow`, `terminal-handler`. |
| `packs/xherd` | Built-in flow pack: `xherd-flow.yaml`, `FORMAT.md` (document formats), `commands/*.md` (the prompts). |
| `plugins/*` | Built-in plugins: runtimes (`claude-code`, `opencode`, `codex`, `pi`), model providers (`openrouter`, `bedrock`, `ollama`, `custom-provider`), toolchains (`sdkman`, `nvm`, `uv`, `go`, `rustup`), hosts (`github`, `gitlab`, `bitbucket`), trackers (`jira`, `github-issues`, `gitlab-issues`), view (`herd-tiles`). |
| `ui` | Svelte 5 + Vite + TypeScript, pnpm. `src/app.css` has tokens and component classes; `lib/` (state, router, api, pure helpers), `components/`, `pages/`, `panels/`. |
| `deploy/docker`, `deploy/compose`, `deploy/nfpm` | Image, compose files, packages. |
| `deploy/install` | `install.sh`, the one-line installer (POSIX `sh`; tests in `crates/xherd-daemon/tests/install_script.rs`). `release.yml` stamps the tag's version into its `version='@VERSION@'` line. |
| `.github/workflows` | `ci.yml` (fmt, clippy, tests with tmux, UI checks, image build with the Docker tests), `release.yml` (tag → binaries, packages, image; runs `ci.yml` first). |
| `scripts/docker-test` | Smoke and upgrade tests of the Docker image (Python stdlib, `dockertest.py` shared); the fake runtime is an external plugin named `claude-code`. |
| `scripts/demo` | `node scripts/demo/server.mjs [port]` serves `ui/dist` with mock data, no daemon needed (build the UI first); used for screenshots in `doc/assets`. The mock starts with a required setup check failing, so the UI is locked until `POST /api/v1/install/resolve`. Its `/jobs/<id>/changes` has no `files`, so the job page throws after a job update, and the `mode`/`autonomy` POSTs are not mocked: patch `window.fetch` to check those. |

## Running it

```sh
XHERD_HOME=/tmp/xh cargo run -p xherd-cli -- daemon     # JSON logs on stderr; XHERD_LOG=debug for more
XHERD_HOME=/tmp/xh cargo run -p xherd-cli -- status
XHERD_HOME=/tmp/xh cargo run -p xherd-cli -- install    # pack commands into the runtime's folder
```

Claude Code must be logged in once (`claude`, then `/login`); xherd marks each worktree trusted itself. A daemon run from source needs `target/debug` on its `PATH`, or the prompts' plain `xherd …` calls fail (tmux takes a session's `PATH` from the client that creates it).

Docker (everything inside the container, only the workspace shared):

```sh
cd deploy/compose
printf 'XHERD_WORKSPACE=%s/xherd\nXHERD_UID=%s\nXHERD_GID=%s\n' "$HOME" "$(id -u)" "$(id -g)" > .env
mkdir -p ~/xherd && docker compose up -d --build     # http://127.0.0.1:4740/
```

UI (needs Node and pnpm; cargo does not run it): `cd ui && pnpm install && pnpm build` (served from `ui/dist`), `pnpm dev` (proxies `/api` to `XHERD_URL`), `pnpm check` (types), `pnpm test` (vitest). Debug builds read `ui/dist` from disk; release builds embed it, so build the UI before `cargo build --release`.

Data root: `XHERD_HOME`, else `$XDG_DATA_HOME/xherd`, else `~/.local/share/xherd`; `config.json` there holds the port (4740), `tmuxSocket` and the user token. Worktrees live at `<workspace>/worktrees/<repo>/<job>`; workspace = `config.workspace`, else `$XHERD_WORKSPACE`, else `~/xherd`.

## Build and test

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

Docker tests (rebuild the image first, a local `xherd:dev` may be stale): `docker build -f deploy/docker/Dockerfile -t xherd:dev .`, then `python3 scripts/docker-test/smoke.py --image xherd:dev` and `python3 scripts/docker-test/upgrade.py --image xherd:dev` (from the previous minor's published image; `--from IMAGE` overrides).

If `cargo` is missing, add rustup's bin directory to `PATH` (Homebrew's is keg-only: `/opt/homebrew/opt/rustup/bin`). Integration tests need `git` and `tmux` ≥ 3.3; tmux tests use a private socket (`-L xherd-test-…`). `[profile.dev] debug = "line-tables-only"` and `incremental = false` keep `target/` small; `cargo clean` is always safe. `cargo test --workspace` needs a built UI (`pnpm build` in `ui`), or `root_file_serves_the_app_files_without_credentials` fails with 404.

Test rules: set `workspace` in `config.json` or tests write to the real `~/xherd`; never resolve the real `HOME` (pass your own `env`); never call the real `gh` (set `pluginSettings.github.gh` to a fake script, see `fake_gh` in `crates/xherd-daemon/tests/xap.rs`); point `trust.file` of the built-in `claude-code` manifest at a fixture, never the real `~/.claude.json`; never set `Options::sandbox`; clear `builtin_plugins` to test a missing runtime. `cargo test --workspace` still writes the pack into the real `HOME` (`crates/xherd-cli/tests/cli.rs`): run it with `env HOME=<scratch dir>`, keeping `CARGO_HOME` and `RUSTUP_HOME` on the real ones; if `terminal_websocket_attaches_to_the_session` then fails, rerun it alone with the normal `HOME`. Inside a job, `XHERD_ENV` and `XHERD_JOB_TOKEN` are set: CLI tests must clear them.

## Conventions

- Edition 2024; `unsafe_code = "forbid"`; clippy warnings are errors in CI.
- External commands only through `xherd_core::exec::run` (argv, no shell, timeout and process-group kill, env allowlist, redaction). Exceptions: the browser terminal's tmux client, processes that replace the CLI (`toolchain exec`, `attach`, `shell`, `init`), long-lived helpers.
- A job's state changes only inside its actor, through pure functions in `xherd-core`; slow work returns as `WorkDone` tagged with the job's `generation`, and `run` drops a result whose generation is stale. The stop that spawns work often bumps the generation itself (move to watching, auto-approve, auto-hold, end of a pause), so work started at a stop must be idempotent and exempted there (as `WorkResult::BranchCommits` is). A few deliberate inline exceptions exist (commit on approval, `verify:`, XAP observation): keep them to small local work.
- JSON on the wire and in files is camelCase; enum values are kebab-case. `Change` hub messages are tagged `type` (kebab-case).
- Files the daemon writes go through `paths::write_atomic`; secrets are mode 0600.
- Minimal code: no abstraction for a single use; flag unrelated problems instead of fixing them silently.
- UI standards (tokens, the "needs a human" mark, page shell, visual check): `doc/dev/development.md` → UI standards.
- Clean room: never copy or name proprietary tools, prompts, texts or design tokens from other products.
- Docs and AGENTS.md: keep them current with behaviour; AGENTS.md only through shared memory.
- Commits: one per working piece; tests and clippy pass at each.
- CLI commands that answer for the user (`allow`, `deny`, `approve`, `changes`) refuse inside a job (`review::in_job`); guard a new one the same way. It is not a boundary on a native install, where loopback needs no token.
- What "needs you" is defined twice, `needs_user` (CLI, `review.rs`) and `needsYou` (UI): change them together.

## How a job works

- A job is created with a worktree, `.xherd/` (job.json, instructions.md, spec/, ledger/, hooks/), the runtime's hook file and a pre-push guard. The runtime starts in tmux; the first command (the flow's `start`) is stored in `job.next_prompt` and typed when the `session-start` hook arrives. It stays until the runtime accepts a prompt (`user-prompt-submit`), because Claude Code fires `SessionStart` twice and drops text typed after the first.
- Worktree setup (R-654): a profile's `copy` (untracked files) and `setup` (commands) run one step at a time before the agent starts (`Job.setup`; failure → `error`, `resume` retries). Copied files are hidden by a per-worktree `core.excludesFile` (`.xherd/excludes`), set before the first file is written; `commit propose` refuses them (`copied_file`) and backups leave them out. Notices name a failed step by number: a command may hold a token.
- Start-up refresh: `Daemon::start` installs the pack for switched-on runtimes (when `Options::install_env` is set; tests leave it `None`) and rewrites existing jobs' hook files and push guard (`refresh_job_files`) before the actors start. Files are classified by content hash (`install::classify`); edited files get a `.xherd-new`, obsolete ones are deleted only on user choice (`pack-files` check, `/install/review`, `/install/resolve`, `--remove-obsolete`).
- Base freshness: `locate_repo` fetches `origin` for a repository given as a path (a failure is a warn log and the resolve `warning`, never a refusal); `new_job` then fast-forwards a plain local base branch to `origin/<branch>` (`Git::fast_forward_branch`), and leaves it as it is when git refuses (ahead, diverged, dirty, checked out in another worktree). Tests for this use local repos as remotes.
- Steps are new sessions with no history (`freshSessions`, default on): `memory.md` (State / Decisions / Code map / Watch out) carries over, so each command reads it first and rewrites it before its gate. Keep that wording when editing the commands. Approval respawns only the `agent` tmux window; the session environment (`XHERD_*`, token) stays.
- Gates: the job writes documents under `.xherd/spec/`, calls `xherd gate open`, stops; the user approves by content (hash). Approval hashes what is on disk at approval time (UI approvals send `expect` and refuse `changed_since_read`). Always hash gate documents with `xherd_flow::approve::doc_sha256`, never `content_sha256` directly (progress lines and review/PR tasks are dropped from the tasks document so they do not re-open its gate).
- Commits made outside xherd: at each stop the actor lists the branch's first-parent commits since the base and records the unknown ones as held `Xnn` rows; xherd's shared-memory commit is recorded as `Mnn`. An Ask is typed as the pack's `ask` command, not the bare text.
- Commit gates: the actor runs `Git::commit_paths` itself on approval (`git add --all -- files`, `git commit --only -m … -- files`, hooks run). Failure leaves git's output in `.xherd/commit-error.txt` and `/xherd:commit` fixes it. During a merge `commit_paths` stages the proposed files and commits without `--only`. `commit propose` is refused while a document gate is open (`docs_gate_open`), except at a review gate and at the ship gate of a flow with no review stage, which the commit gate replaces.
- Shared memory: `AGENTS.md` and `CLAUDE.md` at the root are refused in `commit propose` (`memory_file`, except during a merge). The review proposes the whole `AGENTS.md` (`xherd memory propose`, ≤ 64 KiB); the Shared memory tab diffs it against `HEAD`; accepting commits `AGENTS.md` and a `CLAUDE.md` importing it (`@AGENTS.md`). Refused while the job runs or after a PR exists.
- Autonomy (levels and table in `xherd_core::autonomy`): `Actor::try_auto_approve` runs after a stop at a Docs or Commit gate whose class allows it, with no `needs_human`, no open questions and under the run limit. Tripwires (secrets, sensitive paths, diff size, scope fence, test/lint commands, merges) set `needs_human`. The `pr-review` gate and any role `pr` gate are always human-only: do not relax that.
- New projects and no remote: `NewJob.new_project` makes `<workspace>/projects/<project>` (`create_project`: `git init -b main` plus an empty initial commit, since an empty repo has no HEAD; removed again if the job fails to start). A job whose repo has no `origin` stops at ship with `Job.no_origin` (set at ship approval); `Daemon::set_origin` (add remote, push base, `Trigger::ShipAgain`) and `finish_local` (merge into the checked-out base) do their git work in the daemon, outside the actor, then send the user action; only the job page asks for the remote URL, never the agent. `find_pr` is skipped while `no_origin`.
- Pause with handoff, kill switch, budgets, session limit, PR polling and PR comments, Ask/Finish, worktree removal, backups, TODOs, work log, notifications: see `doc/user/guide.md` and `doc/reference/` for behaviour; the code is in `actor.rs` and the daemon modules above.

## Gotchas

- `xherd hook` is handled in `main` before clap, inside `catch_unwind` with a silent panic hook: it must never print or exit non-zero, and must not start tokio. `xherd report` likewise.
- `exec::run`'s timeout covers the output too: a command that exits while a background process still holds its pipes times out and the group is killed, unless it asks to leave them running (only the file manager opener does).
- Sequence numbers from the CLI are `max(last + 1, now in µs)` so counter- and time-based reports stay ordered.
- Hooks without a token, or with the daemon unreachable / 5xx, go to `hook-queue.jsonl` (replayed at start and every minute); 4xx are not queued.
- XAP calls are de-duplicated by call id through the events table.
- Pack manifests use `deny_unknown_fields`; a new file in `packs/xherd/` must be added to `xherd_flow::install::BUILTIN_FILES`. Prompts teach XAP as plain `xherd <call>` in backticks with concrete values (never a variable); `prompt_calls_parse` parses every such call and `every_template_has_a_prompt` checks each command has a prompt. New XAP subcommands go in `XAP_ALLOW` (`create.rs`).
- YAML is parsed with `yaml_serde`, which expects `!Tag` for enums; one-key-map enums go through a raw struct with `try_from`.
- `rusqlite` is pinned to the version `rusqlite_migration` uses; bump them together. `ureq` 3 needs `http_status_as_error(false)`.
- In axum handlers read the peer through the `ConnectInfo` extractor so `MockConnectInfo` works in tests.
- `verify:` must be one runnable shell command (`sh -n` checked); `task done` runs it in the daemon (`ActorSettings::verify_timeout`).
- Commands that must be valid in the job: `gate open` and `commit propose` need a valid `.xherd/spec/memory.md` (four `##` sections, ≤ 80 lines).
- `.xherd/` is excluded through the repo's shared `.git/info/exclude`. The daemon writes only progress lines (`status`, `evidence`, `sha`) of job documents, plus `pr.md`'s `title:` and body while a job watches (`xherd_flow::pr_doc`, PR text sync R-309: a host edit is pulled, an un-posted local edit wins; the text never goes in events or notifications).
- `Git::diff_proposed` uses a temporary index (`--force`, literal pathspecs) and never touches the worktree's; a file over 8 MiB is not read (`TOO_LARGE`) and turns into a tripwire hold.
- A runtime `Notification` at a stop is an idle reminder and changes nothing; a blocked job cannot be approved. A question gate (`xherd ask`) is answered with `xherd send`, not approved.
- Job actions: the actor handles `action.*` XAP before the flow checks; they run only for the user (never agent, never autonomy), after approval of the exact `run`+`cwd` hash, with the job's env minus `XHERD_JOB_TOKEN`. `remain-on-exit` must be set before the command starts (`start_held`: placeholder, then respawn-pane). A running action keeps the job's port block in the supervisor. Static `/jobs/{id}/actions…` routes go before the `/jobs/{id}/{action}` catch-all.
- `Tmux::send_text` pauses 300 ms before each Enter, or Claude Code takes text and Enter as one paste. tmux runs with `-u` and the image sets `LANG=C.UTF-8`.
- Paired devices (R-672): token kind `device`, scope `steer`, cookie `xherd_device` (Max-Age ten years on purpose: only the daemon's 90-day idle rule ends a device). Default deny: the `User` extractor refuses a device (403 `steer_only`); only handlers that take `Steer` (and the `DEVICE_ACTIONS` list in `agent_action`) are open to it, so a new route stays closed to devices unless you choose `Steer`. Any revoke or rotation must go through `Daemon::revoked()` (bumps `Daemon.revocations`) or open websockets stay open; `POST /pair` must not use `User`. A device is a remote control (it may create jobs): `DEVICE_ACTIONS` (Rust) and `DEVICE_JOB_ACTIONS` (`ui/src/lib/device.ts`) change together; `Daemon::new_job` refuses `device_limit` (403) when the resolved mode or any baked stage agent's mode is `all`, before any worktree or branch (a URL may already be cloned); `NewJob.by_device` is `#[serde(skip)]`, set only by the API. `/file` serves a device Markdown (given and resolved name) or open docs-gate files only, refused before reading so a phone cannot probe what exists. A profile's mode is a ceiling (R-002): it never makes a job `all`.
- Local rights are given by address (loopback peer, local Host, no proxy headers) and a local or absent `Origin`; in the container only `local_peers` (the gateway) counts and the CLI needs its token.
- Job port proxy (R-614, sandbox only, `xherd-api/src/proxy.rs`): a `Host` of `<port>-<job>.localhost` is forwarded to the job's own port block before any route. It uses `proxy_local` (address only, not `User`, no `Host`/`Origin` check) and never forwards `Cookie`/`Authorization`; keep it that way, the proxied page must have no rights on `/api`. Do not probe the backend before connecting (it eats a one-shot test server's accept). WebSocket tests need a real listener (`xherd_api::serve`), `oneshot` cannot upgrade. The UI side is `lib/portLinks.ts` (`proxyUrl`), used by `TermView` and `ChatView`.
- Two users in the container: `xherd-daemon` and the agents' user; the daemon sends `as_agent` commands and file operations to `xherd runner`. Worktree files the daemon reads must be group/world-readable; use `runner::agent_env` for the jobs' `HOME`/`PATH`. External plugins are copied to `$XHERD_SHARED/plugins` at start.
- `config.json` is saved under `Daemon.config_write`, `secrets.json` under `secrets_write`: hold the lock from load to save. The plugin names `git` and `push` (the VAPID key) are reserved in `secrets.json`.
- Web Push (R-672): `xherd-daemon/src/push.rs` encrypts (RFC 8291, `ring`) and POSTs with `ureq`, never curl; subscriptions (`push_subscriptions`) belong to the token that made them and die with it (liveness sweep in `revoked()` and before each send); the endpoint must be a known push host (`Options::push_allow_local` lets tests use `http://127.0.0.1`, never set it elsewhere); the routes take `Steer`. The service worker `ui/public/sw.js` has no `fetch` handler and is served with the other root files (`ui.rs` `ROOT_FILES`) without credentials; web-push daemon tests are in `tests/webpush.rs`. Notices carry no PR comment text or document contents, but the `waiting` kind carries a ≤ 120-character permission/question summary to every notifier.
- Live settings: `Env.settings` is a `SettingsHandle` (take one snapshot per use); a setting that must stay live needs its field in `ActorSettings::from_config` and `Config::apply_live_from`. Only `port`, `bind`, `maxConcurrentJobs`, `workspace`, `tmuxSocket`, `pluginSettings` need a restart.
- Toolchains install only with `XHERD_SANDBOX=1`; the install command waits for Enter on failure so the terminal shows the error.
- The image has no agent CLIs and no Node: with `Options::runtime_install` (the CLI sets it from `XHERD_SANDBOX`) the daemon installs each enabled runtime at start and on switch-on (`runtime_install.rs`), from the manifest's `requires[]` (`version` pin = minimum, `sha256` per arch, `install` argv gets `XHERD_INSTALL_VERSION/ARCH/SHA256`; no literal version in the script). `new_job` refuses `runtime_missing` meanwhile. Tests must not set `Options::sandbox`; use `runtime_install` with a fake requirement (`crates/xherd-daemon/tests/runtime_install.rs`).
- The image has no C compiler on purpose. `plugins/rustup`'s optional `cc` requirement installs a pinned Zig as a `cc` shim that drops `--target=<triple>` and rustc's aarch64-only linker flag (zig rejects the Rust triple). Checked on aarch64 only.
- Version display rules are in `crates/xherd-core/version.rs` (plain std, `include!`d by `build.rs`: no inner `//!` doc comments); `xherd_core::VERSION` is the Cargo version (compat checks), `BUILD_VERSION` what people see. The image has no `.git`: pass `XHERD_VERSION`.
- Edits to `terminal-handler.sh` or `terminal-install.sh` need a `HANDLER_VERSION` bump and the two sha256 in `handler_version_is_pinned_to_the_scripts`.
- `packs/xherd` prompts and the Herd view protocol (`lib/viewPlugin.ts` and `view-kit/xherd-view.js`) must be kept in step with their Rust or UI counterparts.

## Runtimes and plugins

- Model providers (`provider` plugin kind: `custom-provider`, `openrouter`, `bedrock`, `ollama`; code in `xherd-plugin/src/provider.rs` and `xherd-daemon/src/providers.rs`): named connections keep values in `config.json` `providerConnections` and secrets in `secrets.json` (write-only in every API/CLI output; routes take `User`). The key reaches the runtime only through a 0600 env file under `<workspace>/.xherd-providers/` sourced by a `sh` launcher (`ProviderEnv::wrap`, `Actor::provider_argv`): never put a value in argv, tmux env, `.xherd/`, `job.json` or events. Tests use a sentinel secret and grep for it. ACP jobs ignore the provider. Testing a connection and listing its models are data in the manifest (`data.api`), requested by the daemon itself (`provider_check.rs`): no redirect, no `ureq` error text or answer body in messages.
- `ureq_proto` logs raw request bytes, `Authorization` included, at trace level. `log_subscriber` (`xherd-cli/src/main.rs`) caps it with a filter layer of its own, because an `XHERD_LOG` directive can outrank one added to the `EnvFilter`; keep it that way.
- A built-in runtime or provider that has not been run against the real thing sets `experimental: true` in its manifest (the UI labels it). `experimental_builtins_are_the_ones_not_run_for_real` (`xherd-plugin/src/lib.rs`) pins the list: change it when a plugin is added or has been verified.

- Built-in agents (R-041a, `builtin_agents.rs`): `xherd-architect`, `-coder`, `-reviewer`, `-helper` (`source: "xherd"`) carry instructions and a model tier only; never give them a runtime, model, autonomy or mode, so they cannot widen what a job may do. `Daemon::start` seeds each built-in flow once (`flow_seeds`), only when it has no assignment (an empty stage next to assigned ones means "the agent before"), and only with `Options::install_env` set, so tests see none. They are never updated after creation: a changed text reaches new installs only. ACP jobs drop them.
- `AgentDef.runtime` empty = the default runtime (profile, else `defaultRuntime`), resolved per job in `bake_agent`: use `Daemon::runtime_of` when a check needs a name, never compare `def.runtime` directly.
- A job's runtime is chosen at creation (request, profile, then config `defaultRuntime`) and kept in `Job.runtime`. A runtime manifest's `data.terminal` declares launch argv, permission modes (`ask|edits|auto|all`, each with explicit flags; `all` only in the sandbox), hook file format and event map, `trust`, `resume`, `usage`, `modelArgs`, `models`, `check`, `skills`, `promptArgs`.
- Models: precedence requested model (`NewJob.model`, kept in `Job.requested_model`), the agent's `models[<runtime>]`, its tier (`AgentDef.tier` `high|medium|low`; config `runtimeTierModels`, else the manifest's `tierModels`; skipped under a provider connection), profile `models[<runtime>]`, config `runtimeModels[<runtime>]`; names are checked by `xherd_core::model::clean`. A paired device's config lacks `defaultProvider` and `defaultDrivers`, so UI that predicts the model can differ there.
- Check runs (TODO conditions) are headless and must keep their `check` argv read-only.
- opencode: its TUI is not ready when plugins load, so deliver the first prompt with `promptArgs`, never by typing at `session-start`; `--prompt` is ignored with `--session` (use `resume.promptEnv`); `opencode export` must go to a file; subagent sessions must not report stops; the TUI remembers its last model.
- ACP driver (opencode, opt-in): `Job.driver` is `terminal|acp` (`xherd new --driver`, `defaultDrivers`, profile `drivers`); a runtime declares `data.acp`. `MuxDriver` routes by `JobCtx.driver` to `AcpDriver` (`xherd-daemon/src/acp.rs`), which synthesizes hook reports and `Msg::Permission` so the actor state machine is unchanged. An ACP job has no tmux session, no runtime hook file and is host-only; terminal routes and `xherd attach` (except `--shell`/`--action`) refuse it. "Has chat" is `Job::has_chat` (`driver == Acp` or the runtime's `terminal.chat`), never `terminal.chat` alone. Prompts sent to an ACP job are logged as chat `User` events (no transcript). Tests use `tests/fixtures/fake-acp.sh`.
- Codex: chat format `codex-jsonl` (rollout files); launched with `--dangerously-bypass-hook-trust`; commands are skills (`$xherd-<name>`, two Enters); `edits` and `auto` modes need network for `xherd …` calls to reach the daemon; Codex's `input_tokens` include cache reads.
- Untrusted text (PR comments, tickets, anything fetched) must be wrapped with `untrusted::wrap` before reaching a job, and sanitised in the UI (`render(…, external = true)`). Notifications never carry comment text or document contents.
- Tests never use the real `gh`/`glab`; a host plugin's own token is kept only for hosts the user named.

## UI

- Job-written Markdown goes through `lib/markdown.ts` (marked + DOMPurify), never raw; mermaid diagrams are drawn by `lib/mermaid.ts` with strict settings. HTML previews use an iframe with an empty `sandbox`: never loosen it.
- Panels key effects on `const id = $derived(job.id)`, never `job.id` (the job object is replaced on every websocket update).
- Palette "Cobalt & Ember": `--accent` is actions and selection, `--gate` means "needs a human" and nothing else. Status is never colour alone. Text/background pairs pass WCAG AA in both themes: recheck when changing a value. No colours or fonts outside `app.css` tokens.
- `app.css` classes are global and a later rule wins: grep `ui/src/app.css` (and components) for a class name before adding one (`.hint` is the form help text).
- One component of each kind (`PageHead`, `Panel`, `SaveBar`, `Tabs`, `Seg`, `Callout`, `Dialog`, `FilePath`); one `primary` button per view; never `alert`/`confirm`. Data pages use the full width, form pages are capped (`.stack.mid`, `.stack.narrow`). Under 760px the layout folds (bottom sheets, 40px touch buttons, 16px inputs).
- The UI blocks every screen but Setup checks and Settings while a required check fails, and sends a first-run user to `#/welcome`.
- Routes: Inbox `#/inbox`, Jobs `#/` (jobs `#/jobs/<name>`), Board, Team (Agents, Flows, Skills), TODOs, Time, Usage, Settings. `types.ts` mirrors the wire JSON.
- The terminal (`TermView.svelte`, xterm.js) needs Shift+drag to select (Option on a Mac); theme is `data-theme` on `<html>` with `localStorage` `xherd.theme`.
