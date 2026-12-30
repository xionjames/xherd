# CLI reference

`xherd` is one binary: the daemon, the user commands, the calls jobs make, and a few helpers. Run `xherd <command> --help` for the exact flags of your version, and `xherd --version` for the version. The global `--json` flag gives machine-readable output for the XAP calls, `xherd ls`, `xherd show`, `xherd inbox`, `xherd wait`, `xherd diff` and `xherd commit-changes`.

The CLI talks to the daemon over [HTTP](http-api.md) at `http://127.0.0.1:<port>` using the user token in the data root's `config.json`. With Docker, run it inside the container as the daemon's user: `docker exec -u xherd-daemon xherd xherd <command>` (see [Docker](../user/docker.md#two-users-inside-the-container)).

## Daemon and setup

| Command | Does |
|---|---|
| `xherd daemon` | Run the daemon in the foreground. Logs are JSON on stderr; `XHERD_LOG=debug` for more |
| `xherd daemon restart` | Ask the running daemon to restart (`POST /admin/restart`) and wait up to 60 s until it is down and answers `/healthz` again. The daemon closes its connections (10 s grace) and replaces itself with the same binary and arguments, so new plugins load while agent sessions in tmux keep running |
| `xherd status` | Is the daemon up? |
| `xherd user-token` | Print the `userToken` from `config.json`: what a browser signs in with behind a proxy ([Remote access](../user/remote.md)). Exit 1 with a message when the daemon has not generated one yet. In Docker: `docker exec -u xherd-daemon xherd xherd user-token` |
| `xherd user-token --rotate` | Ask the daemon to rotate the user token (`POST /user-token/rotate`), then print the new token from `config.json`. The old token, every browser session and every paired device stop working. Prints nothing and exits 1 when the daemon refuses or is down |
| `xherd pair [--host HOST]` | Ask the daemon for a one-time pairing code and print its link, a QR code and the code, valid 10 minutes, one use. `--host` picks a trusted host (the first by default). Refused when `trustedHosts` is empty. See [Remote access](../user/remote.md#pair-a-phone) |
| `xherd plugin ls` | Plugins with their kind and version; an installed one shows `url@short-sha`, one copied by hand shows `installed by hand, not pinned`. Adds a note when a restart is needed |
| `xherd plugin search [TEXT] [--refresh] [--json]` | Search the plugin catalogue (GitHub repositories with the topic `xherd-plugin` and the index files in the `pluginCatalogs` setting). Prints a `NAME KIND SOURCE URL INSTALLED` table, then the sources that failed and how many entries each skipped; `TEXT` filters on name, owner, description and kind. Results are cached for 24 hours; `--refresh` fetches every source again. `--json` prints the API answer. Refused with `plugin_install_off` when installs are off. Nothing is installed: pass the URL to `plugin install` |
| `xherd plugin install URL [--ref REF] [--path DIR] [--yes]` | Fetch a git repository (any remote URL; `http://` is refused), preview what it holds (name, version, where it comes from, what it will run, a warning, whether it replaces another plugin, a digest), ask, then install exactly the previewed digest. A repository with several plugins prints the choices and exits 2 asking for `--path`. Private repositories use [Git access](../user/guide.md#welcome-plugins-and-git-access). Needs a restart to load |
| `xherd plugin update NAME [--ref REF] [--yes]` | Same for an installed plugin: also prints the manifest diff, then installs the previewed digest. A plugin without a recorded source cannot be updated |
| `xherd plugin remove NAME [--forget] [--yes]` | Delete an external plugin's folder; `--forget` also drops its settings and secrets. Refused while a live job uses it; for a workflow plugin, `plugin_in_use` while any job that has not ended (a paused one too) uses its pack. Its agents stay |
| `xherd install [--runtime R] [--pack P] [--remove-obsolete]` | Install the pack's commands (`/xherd:*`) for runtimes. Default: the xherd pack, every runtime plugin that is switched on; `--pack` takes the built-in pack or a loaded workflow plugin's (`unknown_pack` otherwise). Runs in the daemon, so commands land where jobs run. The daemon does the same at every start, so this is rarely needed. A file you edited is kept (the new text goes beside it as `<file>.xherd-new`) until you choose in Setup; files the pack no longer ships are listed, and `--remove-obsolete` deletes them (and empty folders left behind) |
| `xherd docker init [--workspace DIR] [--image I] [--port N] [--extra-path DIR]… [--force]` | Write `~/.config/xherd/compose.yaml` and `.env` for the detected engine. `--extra-path` mounts another folder with repositories at the same path; `--force` rewrites an existing file |
| `xherd docker doctor` | Check engine, mounts, ownership, SSH agent and port binding; each finding has a fix |
| `xherd docker update [--no-pull]` | Pause live jobs, take a backup (the last 3 of these are kept; a failed backup stops the update unless `--force`), pull and recreate the container, wait for health, resume |
| `xherd doctor [--json]` | Print the [setup checks](../user/guide.md), then test every [model provider](#model-providers) connection (no prompt is sent). `FAIL` marks a required check or a model provider check that fails, or a connection in use whose test fails; `WARN` marks a failure that does not count. Exit 0 when nothing fails, 1 when something does, 2 when the daemon cannot be asked |
| `xherd security check` | Exposure overview: network binding, user split, plugins, limits, autonomy. Informational: warnings do not change the exit code |
| `xherd backup create [--to DIR]` | One `tar.zst`: database (jobs, saved agents with versions and memories), config (no user token), plugins, `skills/`, `archive/`, and for each unfinished job its `.xherd/` notes, a git bundle of its commits beyond the base, a patch of uncommitted changes and its untracked files. No secrets, logins, toolchains or clones. Default folder: `<data>/backups`; in the container `<workspace>/xherd-backups` |
| `xherd backup verify ARCHIVE` | Check hashes, the database and the bundles without restoring |
| `xherd backup restore ARCHIVE [--workspace DIR] [--map OLD=NEW]… [--force]` | With the daemon stopped. Jobs come back `paused`. Missing worktrees are recreated (the repository is cloned from its remote when absent); existing ones are only completed. `--workspace` is the new machine's workspace; `--map` rewrites other repository paths. An existing database needs `--force` (kept in `backups/`). Git tokens and logins are entered again |
| `xherd git doctor [host] [--repo URL]` | Check SSH and HTTPS access to a host, in order, with the fix for the first failure |
| `xherd credential get` | git credential helper that answers with the token of Settings → Git access. Silent on any failure |

`xherd init` and `xherd runner` are used by the container's entrypoint; you do not run them yourself.

## Working with jobs

| Command | Does |
|---|---|
| `xherd new <NAME> [PROMPT]` | Create a job: worktree, branch and `.xherd/`. The name is lowercase letters, digits and `-` (up to 41), unique; it is the tmux session and the worktree folder |
| `xherd ls` | List jobs, with the saved agent they started from (`-` for none), the open gate or the PR URL (session ids cut to 8 characters), then `[mcp: …]` when the job's `mcpWarning` is set (its runtime cannot pre-approve MCP tools). `--json` prints `{jobs}`, the jobs as the API sends them |
| `xherd inbox [--json]` | Only what waits for you, oldest first: the jobs the web Inbox counts (waiting for input, blocked, an open gate that xherd is not about to approve, or a waiting card) with the request, gate or question, and the TODOs that are due or whose check failed; `nothing needs you` when there are none. `--json` prints `{items: [{kind, name or id, title, status, since, text}]}` (`kind` is `job` or `todo`). Exit 0, or 2 when the daemon cannot be read |
| `xherd wait <job> [--timeout <seconds>] [--json]` | Return as soon as the job needs you (the `inbox` rule for jobs), with one line saying why. Asks the daemon every 2 seconds. `--json` prints `{job, status, result, text}`, `result` being `needs-you`, `ended`, `timeout` or `unreachable`. Exit 0 needs you, 5 the job is done, cancelled, failed (`error`) or paused (checked first), 4 `--timeout` passed, 3 the daemon gave no answer, a 5xx or an answer that cannot be read for 30 seconds in a row, 2 refused (no such job; nothing is printed on stdout) |
| `xherd show <job> [--json]` | What the job waits on: name, status, flow and stage, why it is blocked or failed, any MCP warning; then the open gate: a documents gate prints each document in full with its open questions and the `needs-human` reason, the others what is waiting and the command to use (PR comments are answered in the web UI); then each waiting card. A permission request is shown with its whole tool input (for `Bash` the whole command) and the answers it offers; when the daemon cannot give the input, with its summary and why. Job-written control characters are printed as visible escapes (`\u{1b}`); newlines and tabs stay. `--json` prints `{job, gate, documents: [{path, text, sha256}], cards}`, `job` with its `lastMessage` and `error` among the rest, each permission card with its `input` (or `inputError`). Exit 0, or 2 when the job or a document cannot be read |
| `xherd allow <job> <id> [--always]` | Allow the waiting permission request `<id>` (`xherd show` prints the id and the whole input); `--always` picks *Allow always*, refused when the request does not offer it. Prints the request it answered, and the answer is recorded as given from the CLI. Exit 0, or 2 with the daemon's message (a request that no longer waits is refused). Only a user can do it, never a job |
| `xherd deny <job> [<id>]` | Deny it, as `allow`. Without an id it denies the only waiting request; with none or several it refuses and lists them |
| `xherd diff <job>` | The open commit proposal's diff; at a ship gate the branch as it will be pushed; otherwise every uncommitted change |
| `xherd commit-changes <job> [--files a,b] -m "<message>" [--accept]` | Commit your own edits in the job's worktree (made outside xherd), with no agent session: all of them (files with conflicts are skipped and named), or only `--files`. They are recorded as a `Unn` commit; nothing is pushed. Git hooks run. Refused with `not_allowed` (the job is running or queued, a chosen file has conflicts, or a merge also changes files you left out), `not_changed` (a file that is not one of your changes; the open commit proposal's files and the root `AGENTS.md` and `CLAUDE.md` never are), `needs_accept` (warnings such as a secret, a sensitive path or a large diff: `--accept` commits anyway) or `commit_failed` (git's output). Only a user can do it, never a job |
| `xherd commit-changes <job> --list` | List those edits: status and path, `(new)` when changed after the job last stopped |
| `xherd approve <job> [--reason TEXT]` | Approve the open gate (documents or commit) as they are on disk now; the reason goes to the ledger. Refused inside a job, like `changes`, `allow` and `deny`: with `XHERD_ENV=1` or `XHERD_JOB_TOKEN` set they exit 2 without calling the daemon |
| `xherd changes <job> "<comment>"` | Ask the job to revise its open gate |
| `xherd send <job> "<text>"` | Type into the session; the answer to a question gate |
| `xherd pause --all` | Kill switch: pause every queued and live job now, with no handoff note; nothing new starts |
| `xherd pause\|resume\|cancel <job>` | Lifecycle. Pause asks the job for a handoff note first (up to `pauseTimeoutSec`), then ends the session; cancel ends it at once. Both keep the worktree, unless `cancel --remove-worktree` |
| `xherd cancel-wait <job>` | Drop the wait of a job paused by a usage limit: it stays paused until you `resume` it. Refused with `not_allowed` when the job is not waiting |
| `xherd promote <job> [--flow plan\|feature]` | Move a job of the built-in pack to a fuller flow, at its first stage: a `quick` job to `plan` or `feature`, a `plan` job to `feature` (the default). The job must be `waiting-input`, `idle`, `paused` or `error`, with no pull request, no missing `origin` and its worktree; it keeps its worktree, branch, committed work and `memory.md`, drops an open commit proposal, and starts a new session with the target flow's command. Prints the job's new status. Refused with `not_allowed` (another flow or target, another status or no `origin`), `has_pr` or `worktree_removed`; only a user can do it, never a job |
| `xherd continue <job> [PROMPT] [--name NAME] [--flow FLOW] [--default-base]` | Start a new job that continues a `done` or `cancelled` one; the old job is not changed. The new job is in the `auto` flow unless `--flow` says otherwise, takes the old repository, ticket, runtime, tool permission, agent and autonomy (and the model, only when you had asked for one), starts on the old branch (`--default-base`: the repository's default base) and gets the old `memory.md`. `PROMPT` says what to do next (default: carry on from the old work). The name defaults to the old one with `-2`, `-3`… Prints the new job like `xherd new`, and on stderr a warning when `memory.md` could not be copied. Refused with `not_allowed` (another status), `branch_missing` or `no_workspace`; only a user can do it, never a job |
| `xherd pick-flow <job> <flow> [--pack PACK]` | Choose the flow of a job created with `--flow auto` (triage) that waits for you: it asked a triage question, or its pick opened a flow-pick gate (then it confirms the agent's flow, or replaces it with another). The job must be `waiting-input`, `idle`, `paused` or `error` with its worktree; it switches to `<flow>` (`--pack` defaults to the job's pack), starts its first stage in a new session and keeps the worktree, branch and `memory.md`. Refused with `not_triage` (the job is not `auto`), `already_picked` (it already has a flow and no gate waits), `not_allowed` (running or another status), `unknown_flow`, `worktree_removed`; `xherd approve` on a flow-pick gate is refused with `use_pick_flow`. Only a user can do it, never a job (a job calls `xherd triage pick`) |
| `xherd remove-worktree <job> [--skip-teardown]` | Delete a `done` or `cancelled` job's worktree folder, with its uncommitted changes and `.xherd/` documents; the branch and the job's record stay, and the coding agent can no longer be resumed. The repo profile's [teardown commands](../user/guide.md#teardown) run first (also for `cancel --remove-worktree`): the command then returns at once, prints `teardown is running; …`, and the worktree goes when they succeed. `--skip-teardown` removes it without them, also while one is running |
| `xherd talk <job> "<text>"` | Ask a paused, parked, watching or failed job something: starts a session with the text as its first prompt and keeps it open (no auto-approval, no move to watching) until `xherd finish` or until the coding agent does flow work. (`xherd ask` is the jobs' question call) |
| `xherd finish <job>` | End a `talk` session: back to watching its PR when it was watching, else paused |
| `xherd done <job>` | Mark a job with no workflow done (it has no PR to merge): from `idle`, `waiting-input`, `paused` or `parked`; the session ends and, when the job has no saved agent, xherd offers to save its setup as one |
| `xherd resolve-conflicts <job>` | For a job with a PR that conflicts with its base: a new session merges the base branch (`origin/<base>`) into the branch and resolves the conflicts; the merge commit is proposed and held for your approval, then the coding agent pushes. Only a `watching`, `paused`, `error` or `idle` job with no open gate |
| `xherd fix-checks <job>` | For a job whose PR has a failing check: a new session reads the failed checks' logs (up to five, last 200 lines each), fixes the cause, and proposes a commit held for your approval; the coding agent then pushes. Refused with `not_failing` when no check fails. Only a `watching`, `paused`, `error` or `idle` job with no open gate |
| `xherd autonomy <job> <ask\|important>` | Change what xherd may approve by itself (rewrites the job's instructions and tries an auto-approval at once) |
| `xherd mode <job> <ask\|edits\|auto\|all>` | Change the job's tool permissions; the running session keeps its mode, the next session start uses the new one. `all` only in the container |
| `xherd model <job> <model>` | Change the job's model (`""` = the runtime's default); like `mode`, it applies from the next session start |
| `xherd actions <job>` | The job's actions, one line each: id, kind, state and whether the command is approved |
| `xherd run <job> <action> [--approve]` | Start an action in its own tmux session. A new or changed command is refused (`action_not_approved`) until you approve it: `--approve` approves the command as it stands now |
| `xherd stop <job> <action>` | Stop a running action: Ctrl-C, then a kill after 5 seconds |
| `xherd upload <job> FILE…` | Upload files to the job's `.xherd/uploads/` (the same as dropping them on its terminal) and print the stored absolute paths, one per line. Refused with `too_large` over the [upload limits](configuration.md#reference) |
| `xherd download <job> PATH [-o FILE]` | Download a file under the job's worktree (`PATH` absolute or relative to it). Without `-o` it is saved as `./<name>` and refuses to overwrite an existing file; `-o FILE` replaces `FILE`; `-o -` writes to stdout |
| `xherd attach <job>` | Attach this terminal to the job's tmux session (in the container when using Docker) |
| `xherd attach <job> --action <id>` | Attach to a running action's session instead of the job's (refused when the action is not running) |
| `xherd shell <job>` | A shell in the job's worktree |
| `xherd open <job> [--app A]` | Open the worktree in an app on this computer: apps from `~/.config/xherd/open.json`, else editors found on `PATH` |
| `xherd terminal-handler install\|uninstall` | Register (or remove) the `xherd-term://` link behind Open in → Terminal, for the user running it: the handler `xherd-open-terminal` opens your own terminal app in a job's worktree, and accepts nothing but a job worktree under this daemon's worktrees folder. Linux: `~/.local/bin/xherd-open-terminal` and `xherd-term.desktop` (`xdg-mime`); macOS: a small app in `~/Library/Application Support/xherd/`. Then it tells the daemon, which shows the Terminal entry; with the daemon down it warns and still installs. Native installs only: in Docker run the `curl … \| sh` command from Settings → Open in on your computer (refused inside the container). Settings → Open in → Install does the same |

`xherd new` options:

| Flag | Meaning |
|---|---|
| `--ticket` | The ticket: an issue URL (`https://acme.atlassian.net/browse/PAY-412`, `https://github.com/acme/api/issues/12`) or a key (`PAY-412`, `#12`). Its key starts the branch name (`PAY-412-<name>`, `12-<name>`); without one the branch is the name. A URL no enabled tracker reads is kept as a link only |
| `--flow` | A flow of the pack (the built-in `feature`, `plan`, `bugfix`, `quick` or `auto`, or one of a workflow plugin's), or `none` for a plain session with your prompt (default `feature`) |
| `--pack` | The flow pack: the name of a [workflow plugin](../extend/plugins.md#workflow-plugins-kind-flow) (default: the built-in `xherd`). Refused with `unknown_pack` when no loaded pack has that name (a plugin installed after the last restart is not loaded yet); ignored with `--flow none` |
| `--repo` | A local path, or a URL cloned once into `<workspace>/repos/<host>/<path>`. Default: the current directory when it is inside a git repository; otherwise, with an `https://` `--ticket` that an enabled tracker reads, the ticket's repository (`https://github.com/acme/api/issues/12` → `https://github.com/acme/api`), cloned like any URL. Without either, `repo_required`. An explicit `--repo` always wins |
| `--base` | Base branch (default: the repository's default). `origin` is fetched first; a plain local branch is fast-forwarded to `origin/<branch>` when that is possible, otherwise used as it is |
| `--new-project[=<project>]` | Start a new project instead of using a repository: creates `<workspace>/projects/<project>` (`git init`, branch `main`, one empty commit) and the job's worktree branches from it. The name defaults to the job's name; give it with `=` (`--new-project=tool`). Conflicts with `--repo` and `--base`; the current directory and a ticket URL are not used for the repository. `path_exists` when the folder exists. See [Shipping without a remote](../user/guide.md#shipping-without-a-remote) |
| `--autonomy` | `ask` or `important`; without it, the agent's, else the one in Settings (`important` on a new install) |
| `--mode` | Tool permissions: `ask`, `edits`, `auto` or `all` (container only); default: the repo profile's, else the `permissionMode` setting |
| `--runtime` | Runtime plugin: `claude-code`, `opencode`, `codex` or `pi`; default: the repo profile's, else the `defaultRuntime` setting |
| `--driver` | How the runtime is driven: `terminal` (default, a CLI in tmux) or `acp` (a chat, no terminal; host only, and only for a runtime whose manifest has `data.acp`, today `opencode`); default: the repo profile's `drivers` entry, else the `defaultDrivers` setting, else `terminal`. Refused with `acp_unsupported` in the container or with saved agents baked into the workflow, and `acp_unavailable` when the runtime has no ACP entry |
| `--model` | Model for the runtime (`opus`, `sonnet`, `opencode/…`); default: the agent's own model, else its tier's, else the repo profile's `models` entry for the runtime, else the `runtimeModels` setting, else the runtime's own |
| `--agent` | Start from a saved agent (id or name, see below), for every stage no [assignment](#workflows-and-agents) covers: its settings are the defaults for the flags above, and a flag you give wins. The agent has no repository: `--repo`, the ticket or the repo profile give it |
| `--stage-agent STAGE=AGENT` | Repeat to give one stage of this job to another agent than the workflow does (`--stage-agent design=architect`). Refusals `unknown_stage`, `unknown_agent`, `agent_archived`, `mixed_runtime` |

## Saved agents

A saved agent is a named, versioned setup (runtime, model, autonomy, tool permissions, instructions, limits; no repository, base branch or workflow) that jobs start from. Every `xherd agent` command takes the agent's name or id; `--json` prints the API's answer.

| Command | Does |
|---|---|
| `xherd agent ls` | Agents with their status, tier, runtime, fallback runtime, live jobs and last job |
| `xherd agent show <agent>` | Every setting of one agent |
| `xherd agent new <name> [flags]` | Save an agent. Without `--runtime` it uses the default runtime (the repo profile's, else the `defaultRuntime` setting) |
| `xherd agent edit <agent> [flags]` | Change the settings given; the agent's version goes up by one. The name cannot change |
| `xherd agent archive\|unarchive <agent>` | Hide an agent from pickers, or bring it back (same version) |
| `xherd agent rm <agent>` | Delete an agent with no live jobs (its jobs keep their snapshot) |
| `xherd agent jobs <agent>` | The jobs started from it |
| `xherd agent start <agent> [PROMPT] [--ticket T] [--repo R] [--base B] [--name N]` | Start a job with the agent on every stage. Without `--name` it is `<agent>-<ticket key lower-cased>`, else `<agent>-<n>` |
| `xherd agent export [<agent>] [--out FILE]` | The agents as JSON (no ids, no secrets), with `mcpTools` when set. `agent new`/`edit` have no flag for it: use the agent form, or edit the exported file and import it |
| `xherd agent import FILE [--yes]` | Prints every setting of each agent in the file first, with `!` and a "look at" line for the ones that widen what a job may do or add text it reads (`permissionMode` `auto`/`all`, `autonomy` other than `ask`, `instructions`, `skills`), then asks (`--yes` skips the question). Fields an agent no longer has (`repo`, `baseBranch`, `workflow`, `stageOverrides`) are listed as ignored. All or nothing; a name that exists is refused, never replaced |

`new` and `edit` flags: `--description`, `--runtime`, `--fallback-runtime` (used once, at creation, when the runtime is unusable), `--model` (for the agent's runtime; needs one, so not with the default runtime), `--tier` (`high`, `medium`, the default on `new`, or `low`: the [model tier](../user/guide.md#models-and-tiers) used when the agent names no model), `--autonomy`, `--mode`, `--instructions` or `--instructions-file`, `--job-token-budget`, `--sensitive-path` (repeat), `--max-diff-lines`, `--skill` (repeat), `--max-live-jobs`. On `edit` a repeated flag replaces its whole list, and an empty value (`--model ""`, `--sensitive-path ""`) clears the setting.

## Model providers

A connection tells a runtime to send its model requests somewhere else than its own login (see [Model providers](../user/guide.md#model-providers)). They are saved by the daemon through `/api/v1/providers`; the local user only.

| Command | Does |
|---|---|
| `xherd provider add <name> --provider <plugin> [--value FIELD=VALUE]… [--secret FIELD]…` | Save a connection (`name`: letters, digits, `.`, `_`, `-`). `--provider` is a provider plugin (`openrouter`, `bedrock`, `ollama`, `custom-provider`…). `--value` repeats for each plain field. Each `--secret FIELD` reads one line from stdin, in the order the flags are given (a prompt on a terminal, which does not hide what you type): a secret is never a flag, so it stays out of shell history and `ps` |
| `xherd provider ls` | Connections with their provider, values, whether each secret is set (never the value), status and the agents that use them |
| `xherd provider rm <name>` | Delete a connection; refused with `provider_in_use` while an agent, a profile or `defaultProvider` names it |
| `xherd provider test <name> [--json]` | Check that the provider answers and takes the key, with requests that send no prompt. Exit 0 when the connection works or its provider cannot be tested, 1 when the key is refused, the provider cannot be reached or its answer is unexpected, 2 when the check could not run (unknown or incomplete connection, daemon not reachable) |
| `xherd provider models <name> [--runtime R] [--json]` | The models the connection offers, one per line; with `--runtime`, named as that runtime expects them. Why there is no list, and how many ids were left out, goes to stderr. Exit codes as for `test` |

```sh
printf '%s\n' "$KEY" | xherd provider add work --provider openrouter --secret apiKey
```

Editing a connection and choosing a provider for an agent are done in the UI or the API for now (`xherd agent new` has no provider flag).

## Workflows and agents

A workflow's stages can be given to saved agents (an architect for the spec and design, a coder for the implementation, a reviewer for the review). `<flow>` is `feature`, or `pack/flow` for a flow of another pack.

| Command | Does |
|---|---|
| `xherd flow ls` | Every flow with how many of its stages have an agent |
| `xherd flow show <flow>` | Each stage with the agent it resolves to: `(same)` when it follows the stage before, `human`, and why an agent cannot run; a stage with the fresh-context check on is noted `fresh check` |
| `xherd flow assign <flow> <stage> <agent> [--human\|--no-human]` | Give a stage to an agent, replacing its assignment. `--human` makes the stage's gate always wait for you, whatever the autonomy |
| `xherd flow unassign <flow> <stage>` | Take the stage back: it uses the agent given at creation, else the stage before |

Refusals: `unknown_pack`, `unknown_flow`, `unknown_stage`, `unknown_agent`, `agent_archived`, `mixed_runtime` (all agents of a flow share one runtime). Assignments apply to jobs created afterwards.

## Called by the runtime and by jobs

These are not for daily use; they are what Claude Code and the jobs call.

| Command | Does |
|---|---|
| `xherd hook <event>` | Runtime hook; reads the hook JSON on stdin. Silent, always exits 0 |
| `xherd permission-request` | The runtime's blocking permission hook (Claude Code's `PermissionRequest`); reads the hook JSON on stdin, waits for your answer in xherd (up to `permissionWaitSec`; with `0`, the default, as long as it takes, bounded by 30 days) and prints the runtime's decision. Prints nothing and exits 0 when there is no token, no answer, an error or a timeout, so the runtime asks in the terminal: never a silent allow |
| `xherd report …` | Push status for jobs or wrappers without hooks |
| `xherd stage enter`, `gate open`, `ask`, `tasks sync`, `task start\|done\|block`, `commit propose\|done\|drop`, `pr opened`, `handoff written`, `issue add`, `action add\|rm\|ls\|log`, `memory propose`, `agent memory propose`, `agent propose` | The agent protocol, XAP. See the [XAP reference](xap.md) |
| `xherd toolchain exec -- <argv>` | Provide the tools `.xherd/toolchain.json` lists, then run the command with them on `PATH`. The daemon starts jobs this way |
| `xherd guard pre-push --branch B` | The check behind the worktree's `pre-push` hook: only branch `B` may be pushed |

Exit codes of XAP calls: `0` accepted, `2` refused (stderr has a one-line reason), `3` daemon unreachable.

## Environment variables

| Variable | Used by | Meaning |
|---|---|---|
| `XHERD_HOME` | everything | Data root. Else `$XDG_DATA_HOME/xherd`, else `~/.local/share/xherd` |
| `XHERD_PLUGIN_INSTALL=off` | daemon | Turn plugin install and update off (CLI, API and UI); removing stays possible |
| `XHERD_WORKSPACE` | daemon | Workspace folder when `config.workspace` is not set (default `~/xherd`) |
| `XHERD_URL` | CLI, jobs | Daemon URL; set in job sessions, read by the CLI when present |
| `XHERD_LOG` | daemon | Log filter, e.g. `debug` |
| `XHERD_ENV=1` | jobs | Set in job sessions; SDKs call xherd only when it is `1` |
| `XHERD_BIN`, `XHERD_JOB_TOKEN`, `XHERD_PORT_BASE` | jobs | The binary path, the job's token, the first of its 10 reserved ports |
| `XHERD_SANDBOX=1`, `XHERD_BIND`, `XHERD_LOCAL_PEERS`, `XHERD_QUEUE` | container | See [Docker](../user/docker.md) |
| `XHERD_UID`, `XHERD_GID`, `XHERD_PORT`, `XHERD_IMAGE`, `XHERD_SSH_SOCK` | compose `.env` | Your ids, published port, image to run, forwarded SSH agent socket (written by `xherd docker init`) |
| `XHERD_EXTRA_PATHS` | container | Colon-separated extra folders mounted at the same path where repositories may live outside the workspace |
