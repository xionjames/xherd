# Configuration

xherd keeps its settings in `config.json` in the data root (`XHERD_HOME`, else `$XDG_DATA_HOME/xherd`, else `~/.local/share/xherd`; in the container, `/var/lib/xherd-daemon/data`). Secrets (git tokens, plugin secrets, model provider keys) are in `secrets.json`, mode `0600`, never in `config.json`.

Most settings are edited in the web UI (Settings) and saved to the file. A change saved through the UI or `PUT /api/v1/config` **applies at once** for every setting except `port`, `bind`, `maxConcurrentJobs`, `workspace`, `tmuxSocket` and `pluginSettings`, which are read at daemon start (the UI says "restart needed" when those differ). Live: the timeouts and limits (`idleAlertMinutes`, `gateParkMinutes`, `pauseTimeoutSec`, `freshSessions`, `maxSessionMinutes`, `prPollMinutes`, `maxReviewLoops`, `maxAutoApprovalsInRow`, the budgets, `maxDiffLines`, `sensitivePaths`, `uploadMaxBytes`, `uploadMaxJobBytes`, `uploadMaxFiles`, `permissionWaitSec`), `ui`, `autonomy`, `permissionMode`, `defaultRuntime`, `runtimeModels`, `runtimeTierModels`, `openIn`, `toolchainDefaults`, `eventRetentionDays`, `ntfyServer`/`ntfyTopic`, `mutedNotifications`, `desktopNotifications`, `suggestAgents`, `welcomed`, `disabledPlugins` (the host, trust writer and toolchain plugins skip a disabled plugin), the commit identity and git access. A hand edit of `config.json` still needs a restart.

Files are written atomically. Keys this version does not know are kept when saving. A `config.json` newer than the running xherd is refused with a message to update.

## Reference

| Key | Default | Meaning |
|---|---|---|
| `port` | `4740` | HTTP port |
| `bind` | `127.0.0.1` | Bind address. In the container `XHERD_BIND` overrides it (`0.0.0.0`); the port is published on the host's loopback only |
| `workspace` | `$XHERD_WORKSPACE`, else `~/xherd` | Absolute path holding `repos/` and `worktrees/` |
| `tmuxSocket` | default server | tmux socket name (`tmux -L`) |
| `maxConcurrentJobs` | `4` | Live jobs at once (1–64). The rest wait in *queued* |
| `pauseTimeoutSec` | `120` | How long a pause waits for the job's handoff note (5–3600); then it pauses without one |
| `eventRetentionDays` | `90` | Events older than this are pruned daily (≥ 1) |
| `idleAlertMinutes` | `15` | Notify when a job has been idle this long; `0` = off |
| `gateParkMinutes` | `30` | A gate waiting this long parks the job (frees its slot, stays in *Needs you*); `0` = never |
| `limitFallback` | `{}` | Runtime plugin → `true`: when that runtime's usage limit is reached, move the job to the agent's `fallbackRuntime` (once per job). Off (absent) means pause and retry. Edited in Settings → General → Usage limit |
| `limitRetryMinutes` | `30` | Minutes a job paused by a limit waits before it resumes when the banner gives no reset time, and the least it waits after a limit resume; live |
| `freshSessions` | `true` | Each approved gate starts a new runtime session; `memory.md` carries over |
| `mutedNotifications` | `[]` | Notification kinds (`gate`, `blocked`, `idle`, `delivery`, `error`, `recovery`, `budget`, `limit`, `pr`, `pr-comments`, `todo`, `suggestion`, `outside-commit`, `waiting`) that are not sent anywhere. Applies at once |
| `desktopNotifications` | `false` | The daemon also shows system notifications (`osascript` on macOS, `notify-send` on Linux); not in the Docker image. Applies at once |
| `suggestAgents` | `true` | Offer to save a job's setup as an agent (a band on the job page and one `suggestion` notification) when a job with no agent is done or marked done, or when you start the same setup a third time (same repository, runtime, model, workflow, autonomy and tool permissions within 30 days). Never after a cancel or a failure. Applies at once; Settings → Gates & autonomy |
| `ntfyServer` / `ntfyTopic` | unset | Also send every notification to this ntfy topic (both needed; messages carry job names and reasons, in plain text). Applies at once; Settings → Notifications |
| `maxSessionMinutes` | `0` | End a session and pause the job after this many minutes; `0` = off (after the coding agent writes a handoff note, like Pause) |
| `prPollMinutes` | `5` | How often a watched pull request is polled; `0` = off |
| `jobActions` | `true` | Job actions: `false` turns `xherd action …` off (refused with `actions_off`) and refuses running actions. Applies at once |
| `maxActionsPerJob` | `12` | Actions one job may register (`action_limit`) |
| `uploadMaxBytes` | `26214400` (25 MiB) | Largest single file accepted by an upload to a job, or attached to a new job (1 to 30 MiB, and not above `uploadMaxJobBytes`; the 30 MiB ceiling comes from the frame the Docker runner uses). `too_large` otherwise. Applies at once; Settings → General → Uploads (shown in MiB) |
| `uploadMaxJobBytes` | `262144000` (250 MiB) | Total size of one job's `.xherd/uploads/`; an upload that would pass it is refused whole (`too_large`), and so are files attached to a new job that together pass it. Applies at once |
| `uploadMaxFiles` | `200` | Files in one job's `.xherd/uploads/` (≥ 1), the files attached to a new job included. Applies at once |
| `maxReviewLoops` | `3` | Review → fix rounds before the review gate is held for a human; `0` = no limit |
| `autonomy` | `important` | Default for new jobs: `ask` or `important` (a `config.json` without the key gets `important`). `never` is not available yet |
| `openIn` | `{}` | Settings → Open in: `hidden` (entry ids left out of the menu: `vscode`, `cursor`, `zed`, `devcontainer`, `terminal`, `files`, `link:<id>`), `terminal` (the app Open in → Terminal starts: `terminal`, `iterm`, `ghostty`, `konsole`, `gnome-terminal`, `kitty`, `alacritty`, `wezterm`, `xfce4-terminal`, `foot`, `xterm`, `xdg-terminal-exec`, `x-terminal-emulator`; unset, or one not installed or not for that computer's OS = its default; Settings lists the ones the terminal handler found), `links` (your own links, `[{"id", "label", "url"}]`, shown as `link:<id>`; `{dir}` (the worktree) and `{agent}` (the job's name) in the URL are replaced percent-encoded; a URL with `{file}`, replaced by a file's absolute path, is offered for that file instead of the worktree; for local apps only: the URL must start with a scheme such as `idea://`, and `http`, `https`, `ws`, `wss`, `ftp`, `javascript`, `data`, `vbscript`, `blob`, `file`, `about` and `xherd-term` are refused) and `droppedCommands` (labels of the `commands` of older versions, removed when the file was upgraded; Settings names them until you dismiss the notice, and it can only shrink) |
| `permissionMode` | `edits` | Tool permissions of new jobs: `ask` (asks before every tool use that needs permission), `edits` (accepts file edits; shell commands that change things still ask), `auto` (the runtime's own checks decide), `all` (asks nothing; only accepted in the container) |
| `defaultRuntime` | `claude-code` | Runtime plugin of new jobs (`claude-code`, `opencode`, `codex`, `pi`); also runs TODO condition checks. Must be a runtime plugin that is switched on |
| `defaultDrivers` | `{}` | Runtime plugin → driver of new jobs (`terminal` or `acp`), e.g. `{"opencode": "acp"}`. No entry = `terminal`. Only a runtime that declares `data.acp` can take `acp`; the job's request or the repo profile's `drivers` entry wins. Read when the job is created and kept in the job. Not editable in Settings yet: set it in `config.json` (restart needed) |
| `runtimeModels` | `{}` | Runtime plugin → model of new jobs, e.g. `{"claude-code": "sonnet", "opencode": "opencode/big-pickle"}`; edited as *Default model* in each runtime's options (Settings → Plugins). No entry = the runtime's own default. Model names are letters, digits and `. _ : / @ - [ ]`; the runtime must take a model (`modelArgs` in its manifest) |
| `runtimeTierModels` | `{}` | Runtime plugin → [model tier](../user/guide.md#models-and-tiers) → model, e.g. `{"codex": {"high": "gpt-6.2-sol"}}`, over the plugin's own `tierModels`; a tier left out keeps the plugin's. Edited in each runtime's options (Settings → Plugins) or `PUT /config`, which replaces the whole map. Model names as for `runtimeModels`; applies at once |
| `providerConnections` | `{}` | [Model provider](../user/guide.md#model-providers) connections by name: `{"work": {"provider": "openrouter", "values": {"baseUrl": "…"}}}`. Plain values only: secret fields are in `secrets.json` under `providerConnections`, never here. Edited in Settings → Model providers or with `xherd provider`; applies at once. In the container a loopback URL [reaches your machine](../user/docker.md#model-providers-on-your-machine); the saved value stays |
| `defaultProvider` | unset | Connection used by TODO condition checks and by a job whose request, agent and repo profile name none, when it supports the job's runtime (one that does not is ignored). Unset = each runtime's own login. Applies at once |
| `ui` | `{"jobView": "chat"}` | Settings → General → Appearance: `jobView` is `chat` or `terminal`, what a job's page opens in for a runtime with a chat view (each job remembers its own choice in the browser). A new config starts with `chat`; a config from an earlier version keeps `terminal` |
| `permissionWaitSec` | `0` | Seconds a permission request waits for your answer in xherd (30 to 3600) before the runtime asks in the terminal; `0` is no limit: the request waits until you answer it in xherd or in the terminal, or its session ends. Applies at once to new requests. An upgrade turns a saved `900`, the old default, into `0` once. A Claude Code session started before the upgrade keeps its old hook timeout (about an hour) until its next session |
| `maxAutoApprovalsInRow` | `10` | After this many automatic approvals in a row the next gate waits for you; `0` = no limit |
| `jobTokenBudget` | `0` | Tokens one job may use; `0` = off. 80 % notifies once, 100 % pauses the job at its next stop |
| `dailyTokenBudget` | `0` | Same, over all jobs per UTC day |
| `maxDiffLines` | `1000` | A commit proposal with more changed lines is held for a human (1–1,000,000) |
| `sensitivePaths` | `[]` | Globs: a commit proposal touching one is held. `*` stays within a folder, `**` crosses folders, a pattern without `/` matches a file name anywhere |
| `gitUserName`, `gitUserEmail` | none | Commit identity of jobs (both needed). Settings → Git access can fill them, `gitIdentities` and `gitHosts` from a provider account or a gitconfig import; the import adds no key and writes only these ones, when you save |
| `gitIdentities` | `[]` | Identities by remote: `{scope: "github.com/my-company", name, email}`, matched on the remote URL over HTTPS or SSH |
| `gitHosts` | `[]` | Git access per host (Settings → Git access): `host`, `protocols`, `provider` (a host plugin: `github`, `gitlab`, `bitbucket` or an external one; unset = the first whose host patterns claim the name), `credential` (where git gets the HTTPS token: `provider` = the provider's CLI helper such as `gh auth git-credential`, `xherd` = the token kept in `secrets.json`, `none` = git's own configuration), `username`, `caFile`, `preferHttps` / `preferSsh` (rewrite remotes) |
| `toolchainDefaults` | `{}` | Tool → version used when a worktree has no version file for it (`{"java": "21.0.5-tem"}`); set from Settings → Plugins → a toolchain. Version files always win |
| `pluginSettings` | `{}` | Non-secret settings by plugin name (for example `github.gh`, the `gh` binary). Removing a plugin with *forget* drops its entry |
| `pluginCatalogs` | `["github"]` | Sources of the plugin catalogue (live; Settings → Plugins → *Other sources* lists the entries other than `github`, one per line, and a save there always keeps `github` first): `github` is the search for repositories with the topic `xherd-plugin`, any other entry is the `https://` URL of an [index file](../extend/plugins.md#get-listed) (at most 20 entries). Earlier sources win a duplicate. `http://` and other schemes are refused with `bad_catalog_url`; a bad entry in a hand-edited file is skipped and shown as that source's error. An empty list (hand-edited) turns the catalogue off |
| `disabledPlugins` | `[]` | Plugins switched off. The last agent runtime or toolchain that is on cannot be switched off. A first run (no `config.json`) writes every plugin here, so Welcome starts with all of them off; a native run leaves out the plugins whose main tool (the first `requires` entry, optional or not) it finds on the computer |
| `trustedHosts` | `[]` | Host names a proxy in front of xherd answers to, as the browser shows them (`box.tail1234.ts.net`, `xherd.example:8443`; live, Settings → Remote access). Stored lower-case without a trailing dot; `:443` is dropped. A value with a scheme, path, wildcard or space, or a loopback name or address, is refused with `bad_config`; at most 20 hosts. Requests with such a `Host` from a local proxy need a sign-in; see [Remote access](../user/remote.md) |
| `updateCheck` | `true` | Check for new versions |
| `welcomed` | `false` | The first-run Welcome screen was completed or skipped |
| `userToken` | generated | Token of the local user (the CLI and local browsers). Do not share it |

The "held for a human" settings (`maxDiffLines`, `sensitivePaths`, the secret tripwire) set *needs human* on the gate: autonomy never approves it, and the UI shows why. They are global defaults; a repo profile (below) replaces `maxDiffLines` and `sensitivePaths` for its repositories and adds a test command.

## Repo profiles

Settings → Repo profiles (stored in the database, not `config.json`; `GET/POST /api/v1/profiles`, `PUT/DELETE /api/v1/profiles/{id}`, `GET /api/v1/profiles/export`, `POST /api/v1/profiles/import`). A profile applies to a repository found by its `origin` URL first (`github.com/acme/*`, any scheme, the longest pattern wins), then by its folder (`/work/acme`, `~/acme`). Every field but the name and "applies to" is optional; empty means the global setting.

| Field | Effect |
|---|---|
| `baseBranch` | Where new jobs start when the request names no base |
| `autonomy` | The most autonomy a job in these repositories may have (a ceiling, not a default: a looser request or agent value is lowered, and the job says so; the job page cannot raise it either, `above_profile`) |
| `permissionMode` | The most permissive tool permissions allowed here, the same way |
| `runtime` | Runtime plugin of new jobs (`opencode`, `codex`…) |
| `models` | Runtime plugin → model of new jobs; replaces that runtime's `runtimeModels` entry. An agent's model and [tier](../user/guide.md#models-and-tiers) come first |
| `provider` | A [model provider](../user/guide.md#model-providers) connection for new jobs here; a default, not a ceiling: the request and the agent win over it, and it replaces `defaultProvider`. Ignored for a job whose runtime the provider does not support |
| `drivers` | Runtime plugin → driver of new jobs (`terminal` or `acp`); replaces that runtime's `defaultDrivers` entry |
| `sensitivePaths`, `maxDiffLines` | Replace the global values; an empty list switches the sensitive-path hold off |
| `jobTokenBudget` | Replaces the global per-job budget (0 = off); the daily budget stays global |
| `testCommand` | One shell command (one line) run in the worktree at each commit proposal; if it fails or times out, the commit is held for a human (only the exit status is shown) |
| `lintCommand` | Like `testCommand`, run before it (a linter or formatter check); leave both empty to run nothing |
| `instructions` | Added to the job's `instructions.md` |
| `copy` | Up to 50 files or folders, paths relative to the repository root (no globs), copied from the source checkout into each new worktree before the agent starts. A folder brings its untracked files only. A tracked file is never copied or overwritten, and a missing entry is skipped; the job shows a warning for each. An absolute path, `..`, `.git` or `.xherd` is refused when the profile is saved or imported; a symlink leading out of the repository fails the setup. See [Worktree setup](../user/guide.md#worktree-setup) |
| `setup` | Up to 10 shell commands (one line each, at most 500 characters), run in order in each new worktree after `copy`, as the agents' user, with the job's toolchain and `XHERD_PORT_BASE` and without the job token. Each has 30 minutes. The agent starts only after all succeed |
| `teardown` | Up to 10 shell commands with the limits of `setup`, run in order in the worktree before it is removed, as the agents' user, with the job's toolchain and `XHERD_JOB_ID`, without the job token and without `XHERD_PORT_BASE`. Each has 30 minutes. The worktree is removed only after all succeed. See [Teardown](../user/guide.md#teardown) |
| `actions` | Up to 20 saved [actions](../user/guide.md#actions) (`id`, `label`, `kind`, `run`, `cwd`, `description`). A new job copies them as already approved and lists them in `instructions.md`. The profile form's *Actions* group edits them; saving replaces the whole list. Export and import carry them |
| `mcpTools` | Exact `mcp__<server>__<tool>` names (at most 100; no wildcard) that jobs in these repositories may use without asking, added to the running agent's own list. Written only in `edits` and `auto` mode and only for a runtime whose manifest has `data.terminal.mcpAllow` (`claude-code`); read at each session start. See [MCP tools](../user/guide.md#mcp-tools) |
| `stagingBranch` | Stored; no flow uses it yet |

Changes apply to running jobs at once, except `instructions`, which is written at a job's creation and when its autonomy changes, and `copy` and `setup`: they run only for jobs created while the profile matched, each attempt reads them as they are then, and a worktree already set up is not set up again. `teardown` is read when the worktree is removed, for jobs created while the profile matched. Deleting a profile sends its jobs back to the global settings.

## What the UI can change

| Settings tab | Keys |
|---|---|
| General | `maxConcurrentJobs`, `pauseTimeoutSec`, `workspace`, `eventRetentionDays`, `uploadMaxBytes`, `uploadMaxJobBytes`, `uploadMaxFiles` |
| Gates & autonomy | `idleAlertMinutes`, `gateParkMinutes`, `freshSessions`, `autonomy`, `maxAutoApprovalsInRow`, `defaultRuntime`, `permissionMode`, `suggestAgents` |
| Notifications | `mutedNotifications`, `desktopNotifications`, `ntfyServer`, `ntfyTopic` |
| Open in | `openIn` |
| Git access | `gitUserName`, `gitUserEmail`, `gitIdentities`, `gitHosts` and their tokens |
| Repo profiles | Profiles (in the database) |
| Plugins | `disabledPlugins`, `pluginCatalogs`, `pluginSettings`, plugin secrets, `toolchainDefaults`, `runtimeModels` and `runtimeTierModels` (a runtime's Options) |

The other keys (`maxSessionMinutes`, `prPollMinutes`, `maxReviewLoops`, the budgets, `maxDiffLines`, `sensitivePaths`) have no form yet. `PUT /api/v1/config` sets them with range checks and they apply at once:

```sh
curl -X PUT http://127.0.0.1:4740/api/v1/config \
  -H "Authorization: Bearer $(jq -r .userToken "$XHERD_HOME/config.json")" \
  -H 'Content-Type: application/json' -d '{"maxSessionMinutes": 90}'
```

Or edit `config.json` by hand and restart the daemon. Per repository, a repo profile sets `sensitivePaths`, `maxDiffLines` and the per-job budget from the UI.

## Per-job files

Every worktree has a `.xherd/` folder (excluded from git through the repository's `info/exclude`):

| Path | Contents |
|---|---|
| `job.json` | The job's identity and settings |
| `instructions.md` | What the job is told about xherd and its autonomy level |
| `spec/` | The documents of the flow (`spec.md`, `design.md`, `tasks.md`, `commits.md`, `review.md`, `pr.md`, …) and `memory.md` |
| `ledger/approvals.jsonl` | Every approval with the content hash. The file wins over the database on conflict |
| `toolchain.json` | The tools the worktree's version files ask for |
| `hooks/` | The worktree's git hooks, including the pre-push guard |
| `commit-error.txt` | Written when git refuses an approved commit |
| `HANDOFF.md` | The note a job writes when paused; read again on resume |
| `ledger/issues.jsonl` | Out-of-scope problems the job recorded (`xherd issue add`) |
| `AGENTS.proposed.md` | A proposed update of the repository's `AGENTS.md` (Shared memory) |
