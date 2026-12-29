# Security model

xherd runs coding agents that can read, write and execute. This page says what it protects, what it does not, and how to check your setup. `xherd security check` (and Settings → Setup checks) report the current state; it is informational and never changes an exit code.

## Threats it is built for

| Threat | Mechanism |
|---|---|
| A job is wrong or overreaches | Approval gates: nothing moves on without an approval, yours or, where the autonomy level allows it (by default `important`: tasks, review and commits), xherd's, and approvals are of exact content hashes |
| A job touches files it should not | Each job has its own worktree; a commit proposal is checked against the `files:` of the tasks it lists (scope fence) |
| A secret or a risky change slips into a commit | Tripwires on commit proposals: secret patterns, sensitive path globs, diff size, and a repo profile's lint and test commands. A hit holds the gate for a human |
| A bad push | Pre-push guard in every worktree |
| Text from a pull request or ticket steers the job | PR comments reach the job wrapped in a block with a per-message random token, and the instructions say not to follow it. A reply built from comments is only posted after a human-only approval. Ticket text is shown to you, never given to jobs, and the UI renders it without anything that loads by itself (no images, media or remote styles) |
| Runaway cost or time | Token budgets (per job and per day), a session length limit, a run limit of consecutive auto-approvals, a review loop limit |
| A job reads xherd's own secrets | In Docker: the daemon runs as a different user with its own volume (see below) |
| A web page attacks the local daemon | Requests carrying another site's `Origin` are refused; local rights come from the address, not from a cookie |

## What it does not do

- Release files have checksums but no signatures, so a checksum shows that a download is intact, not who built it. Signatures are planned for v1.0 ([#353](https://github.com/xionjames/xherd/issues/353)). The [install script](getting-started.md#install-script-macos-linux) checks the archive against the sha256 of the same release: that catches a damaged download, not a replaced release. Piping it into `sh` trusts GitHub and this repository's releases; you can download and read it first.
- It is not a sandbox against a determined hostile job running natively: the jobs and the daemon share a user, so xherd's `0600` files are a guardrail, not a boundary. Use the Docker install for a boundary.
- The pre-push guard stops mistakes. `git push --no-verify` skips it; branch protection on the host is the real boundary.
- Jobs can reach the network from the container. There is no egress filtering, so a job that is misled can send out whatever it can read. An allowlist is planned for v1.0 ([#370](https://github.com/xionjames/xherd/issues/370)).
- Docker-in-Docker is not available, and the container shares one network between jobs.
- It is a single-user tool. There are no roles, and the only remote access is the [proxy setup](#remote-access-through-a-proxy); do not expose the port itself.

## An agent that runs the CLI

Whatever runs `xherd` as your user has your rights, approvals included: a coding agent you let [drive xherd](guide.md#driving-xherd-from-a-coding-agent) can pass a gate without you, `pr-review` among them. The human-only gates limit what autonomy approves, not what calls the CLI. A permission rule in that agent stops the plain command only. The same holds for `xherd allow`, which answers a job's permission request. If the gates and permission requests must hold, answer them yourself and do not allow the agent to run `xherd approve` or `xherd allow`.

Inside a job (`XHERD_ENV=1` or `XHERD_JOB_TOKEN` set), `approve`, `changes`, `allow` and `deny` exit without calling the daemon. That stops a job that runs them by mistake or because text it read told it to type them. It is not a boundary: a job can unset those variables, and on a native install it can read the user token in `config.json` and call the API itself. Other commands, such as `send` and `pick-flow`, are not refused. In Docker the jobs cannot read that token and do not have the local user's rights, which is the boundary. A job's own token is refused when it tries to answer a permission request or to read a request's whole input.

## MCP servers

- MCP servers are not sandboxed. A job's runtime loads the ones configured for the agents' user (and a repository's `.mcp.json`), and each acts with the accounts and tokens you gave it. Natively that is your own user; in the container it is only what you connected inside it. Connect only servers you would let any job use.
- `mcpTools` on an agent or profile runs those exact tools **without a human**, in `edits` and `auto` mode: a job, or text it read, can call them. Keep the list to tools with a bounded effect, and read the tool names in an imported agent file yourself: `xherd agent import` does not mark `mcpTools` as a widening setting.
- What a tool returns is untrusted data like a PR comment; the prompts do not tell the job to follow it, but xherd does not wrap or filter tool results.
- No wildcards or whole-server entries are accepted, `ask` mode ignores the list, and a profile's mode ceiling still applies. See [MCP tools](guide.md#mcp-tools).

## Approval integrity

- A document is approved if and only if its current content hash has an entry in `.xherd/ledger/approvals.jsonl`. An edit changes the hash and re-opens the gate.
- The UI sends the hashes it displayed. If a file changed between display and click, the approval is refused (`changed_since_read`), so you approve exactly what you read.
- A commit approval covers exactly the proposed files; xherd runs the commit itself, hooks included, never with `--no-verify`.
- Automatic approvals are recorded with `auto` and listed in the Inbox under *Approved by xherd*. A gate that xherd inferred (the job stopped without declaring it) always waits for a human, and so do gates in `critical`/`human-only` classes and the pull-request review stage.
- Jobs cannot approve. Their tokens carry only the `hooks`, `xap` and `credential` scopes.

## Worktree setup

- A repo profile's `copy` puts files such as `.env` into the job's worktree. **The coding agent, and the model behind it, can read them**, and so can the job's servers and commands. Copy development and test credentials only, never production ones.
- Only listed entries are copied, as the agents' user, from the repository the worktree is made from. Tracked files are never overwritten, and a symlink that leads out of the source or the worktree is refused. Copied files are hidden from git in that worktree and a commit proposal that names one is refused; this does not stop an agent from force-adding one itself.
- `setup` commands come only from the profile, never from the repository, the agent or a profile drafted from a job. Saving or importing a profile approves them: they then run without asking for every new job, including jobs a paired device creates. Read an imported profile's commands first. They run as the agents' user without the job token.
- `teardown` commands follow the same rules: only from the profile, approved by saving or importing it, the same user, no job token. They run without asking whenever a matching job's worktree is removed. They run in the worktree, so a command that runs a script or a config file from it (`make clean-db`, `docker compose down`) runs what the job left there.
- Removing without teardown is yours alone: a paired device cannot remove a worktree.
- A failed command's output is shown on the job page, paired devices included. Only values stored in `secrets.json` are redacted, so a command that prints a copied file shows it.

## Runtime binaries

- In the container the coding-agent CLIs (Claude Code, opencode, Codex, Pi) are downloaded by the daemon, not baked into the image. Each plugin pins a version and a sha256 per architecture; a download whose digest differs is refused.
- The binaries live in the agents' home (`xherd-home`), which the agents' user can write, like the toolchains. A job could replace its runtime binary for every later job; the same user already runs every job's commands, so this adds no new reach, but treat the volume as the agents' own.

## Network and access

- The daemon binds `127.0.0.1` natively. In the container it binds `0.0.0.0` inside, and compose publishes the port on the host's `127.0.0.1` only; `xherd docker doctor` checks that.
- Local rights (the local browser, the CLI) come from the peer address plus a local or absent `Origin`. In the container loopback is where the jobs are, so only the gateway the published port arrives from counts as local, and the CLI there needs its token.
- Changing `bind` to a non-loopback address makes the daemon reachable from the network. Requests from other machines do not get the local user's rights, but the daemon is not built to face a network. `xherd security check` warns about it.
- Open in → Terminal uses the `xherd-term://` link handler you install on your computer. Any web page can fire that link; your browser asks first (unless you chose "Always allow" for a site), and the handler opens only a folder that is itself a job worktree under xherd's worktrees folder (no subfolder, no symlink leading elsewhere), runs nothing taken from the link, and starts a plain shell there. That shell's own start-up (a git prompt, `direnv`) then runs in a folder a job wrote, as when you `cd` there yourself. Nothing on your computer runs a command sent by the daemon: every Open-in entry is a link. The one exception, on a native install, is **Show in Finder** (File Explorer, Files), for the worktree or one changed file: the daemon runs the file manager, only for a request from its own computer. A file must be a regular file that resolves inside the job's worktree (no `..`, no absolute path, no symlink leading out); it is shown in its folder, never opened with a default app or run, since a job wrote it.

## Job port links

In the container, a job's dev server is reached through `<port>-<job>.localhost` on the daemon's own port (see [Docker](docker.md#links-to-a-jobs-ports)). That is a new origin per port, and it is built so the page behind it gets no rights:

- It is served only to the local peer (the gateway the published port arrives from, without proxy headers). Paired devices and any other peer get 403 `not_local`, so a phone cannot use it to reach a job's server.
- Only the ten ports of a live job's block are served. The daemon's own ports (4740, 4741), other jobs' ports and any other port are refused.
- Your `Cookie` and `Authorization` are never forwarded and `Domain=` is dropped from the job's cookies, so each stays on its own port's host and the job's page cannot read your session. Its `Origin` is not local, so the API and the websockets refuse it.
- The proxy serves no UI or API path: a request to it always goes to the job's port.

What it does not stop: a page served by one of the job's ports can call the job's other ports, since they belong to the same job and the same agents' user. Treat a job's servers as the job's own code.

## Remote access through a proxy

Setup is in [Remote access](remote.md). The rules:

- A request is *proxied* when its peer is where a local proxy arrives from (loopback natively, the gateway in the container) and its `Host` is in `trustedHosts`. A proxied request never gets local rights by address. A request from any other peer with a trusted `Host` is not proxied and is handled as before, so a non-loopback `bind` exposes nothing new.
- A proxied request needs a credential, else 401 `auth_required`: a bearer user token, or the `xherd_session` cookie created for that same host. A session token is never accepted as a bearer, and the cookie is never accepted on a request that is not proxied. Sessions are rows in the database, stored as hashes, and last 30 days.
- Its `Origin` must be absent or `https://<host>`; any other (including `null`) gets 403 `bad_origin`, websockets included. A cookie request that is not a `GET` or `HEAD`, or that upgrades to a websocket, must carry the matching `Origin`, so a request from another page in the same tailnet cannot ride on the cookie.
- Sign-in (`POST /api/v1/session`) takes the user token. Wrong tokens, unknown bearers and invalid cookies on proxied requests count together: five in a minute and every proxied request with a credential gets 429 for a minute. Local requests are never limited.
- Removing a host from `trustedHosts` revokes its sessions and its paired devices.
- **Devices.** A phone pairs with a one-time code (10 characters, valid 10 minutes, kept in memory only, one live code, bound to one trusted host, stored as a hash). Redeeming it needs a proxied request like sign-in; a wrong code counts in the same failure limiter. It creates a `device` token with the `steer` scope, stored as a hash with the host and the device name, sent in the `xherd_device` cookie (`HttpOnly`, `Secure`, `SameSite=Strict`, kept for years). A device unused for 90 days is revoked when next used.
- **Remote control.** A device is allowed only on the steer routes ([HTTP API](../reference/http-api.md#devices)), and what it starts runs on the machine that runs xherd: reading jobs, documents and the chat; the job actions `send`, `ask`, `finish`, `approve`, `request-changes`, `pause`, `resume`, `pr-check`, `resolve-conflicts`, `fix-checks`, `push`, `pick-flow`, `promote`, `memory-accept`, `memory-dismiss`; a failing check's log; PR-comment decisions, TODOs and review marks; and new jobs, with the reads the New job form needs (repositories, which may clone or fetch a URL, tickets, profiles, saved agents, flows, models). Everything else answers 403 `steer_only`, websockets included: settings, plugins and secrets, Git access, backups, terminals, actions, uploads and downloads, cancel, worktree removal, mode, model and autonomy changes, editing profiles, agents and flows, and agent memory. A device may also subscribe to push (below). The routes are default-deny: a new route is closed to devices until it is marked as a steer route.
- **Files on a device.** `GET /jobs/{id}/file` serves a device only Markdown files (`.md`, `.markdown`, checked on the path and on its symlink-resolved target, inside the worktree) and the files of the job's open docs gate, so a worktree `.env` cannot be read from a phone. The Changes tab already shows a device the full text of every changed file.
- **The one limit.** A job a device creates never gets the tool permission `all`: the daemon refuses it 403 `device_limit`, before any worktree, branch or project is made, when the permission asked for, or the one resolved from the settings or any saved agent of its stages, is `all` (a profile's mode is a ceiling, so it never makes a job `all`). A repository given as a URL is cloned or fetched before that check, as `POST /repos/resolve` does for the form, and the clone stays. The job's history records `created` with `by: device` and the device's name. This check guards creation only: `pick-flow` and `promote` from a device re-resolve the stages' agents without it, so a saved agent with mode `all` assigned to a later stage still runs with it (outside the container mode `all` is not available at all).
- **What a lost phone can do.** Anyone holding an unlocked paired phone can approve gates, including `pr-review`, push, fix checks and start coding agents on your machine with any autonomy and tool permissions up to `auto`, in any repository it can name or clone. Treat a paired phone as yourself and revoke it when it is lost.
- **Revocation.** Revoking a device or a session, removing its host, or rotating the user token closes its open websockets within a second. Rotation generates a new user token, revokes the old one, every session and every device. Each device and session websocket re-checks its token when a revocation happens.
- **Push.** A browser subscribes with the daemon's VAPID key (`secrets.json`, under `push`, mode 0600; its JWT `sub` is the project's URL, never your email). The daemon sends only to https endpoints of the Apple, Google, Mozilla and Microsoft push services, one encrypted message per notice (RFC 8291), through its own HTTPS client with no redirects and a 10 s timeout. The text is the bell's notice (job name and a short reason, a permission or question summary of at most 120 characters), never document, comment or diff contents. The permission or question summary (the tool's input, such as a command line, or the question's first line) also goes, like every notice, to ntfy and desktop notifications in plain text: mute the `waiting` kind if your ntfy server is not private. The push service sees only that a message of that size went to that subscription. A subscription lives only while the session or device that made it does: revoking it, removing its host, rotating the user token or 90 idle days remove it, and so does a push service that says it is gone. At most 50 subscriptions. Anyone who holds a subscription's endpoint and keys can read what is sent to it, so treat the phone as yourself.
- `Via` and `Tailscale-*` headers count as proxy headers, like `Forwarded` and `X-Forwarded-*`. This guard is **partial**: a proxy that rewrites `Host` to a local name and adds none of those headers still gives local rights, because browsers leave `Origin` off same-origin `GET`s. Use a proxy that keeps `Host`.

Limits of remote access:

- A browser signed in with the user token has the local user's full rights; pair a phone instead to give it remote-control rights only.
- A device is not a second factor: a stolen unlocked phone can approve gates and start jobs until you revoke it.
- `tailscale funnel`, or any proxy open to the internet, leaves the user token as the only defence. Use `tailscale serve`.

`xherd security check` reports a *Remote access* finding: fine when `trustedHosts` is empty, a warning naming each host and the number of paired devices otherwise.

## Uploads and downloads

- Only the local user (never a job's token) can upload to a job or download from it. An uploaded file is data, never run by xherd: its name is reduced to a plain name (no folders, no leading `.`), it is created without overwriting and without following a symlink, and a symlink planted at the target name is skipped. The upload folder itself must be a real folder, not a link. Size, total size and count are capped (`uploadMaxBytes`, `uploadMaxJobBytes`, `uploadMaxFiles`), and a refused request keeps nothing. In Docker the file is written as the agents' user by the runner.
- A job reads an uploaded file like any file in its worktree: do not drop anything into a job you do not want the coding agent, and the model behind it, to see.
- A download serves a regular file only after its path, with symlinks resolved, lies inside the job's worktree. The file is then opened by path, so a job that swaps a path for a symlink in the instant between the check and the open could make the daemon serve a file outside the worktree that the daemon's user can read. The jobs are the agents you chose to run, and the route is for the local user, so xherd accepts this small race rather than use unsafe code; keep it in mind for jobs you do not trust.

## Two users in the container

The daemon runs as `xherd-daemon`; jobs run as a user with your host ids. The daemon's `config.json`, `secrets.json` and database are in a volume only it can read. A small `xherd runner` process running as the agents' user does the work that must happen as that user (git, verify commands, plugin commands, tmux). Details in [Docker](docker.md#two-users-inside-the-container). File-permission enforcement between the two users needs a Linux host; Colima's mounts do not enforce ownership.

## Secrets

- Git tokens and plugin secrets are in `secrets.json` (mode `0600`) and reach git only through the credential helper, never in a URL or `.git/config`, and reach `curl` on stdin only.
- Output captured from commands is redacted before it is logged.
- The HTTP library's byte-level trace, which would include `Authorization` headers, stays off even with `XHERD_LOG=trace`.
- Tripwire findings are masked to four characters, and messages never include the matched text.
- Do not paste secrets into prompts: job transcripts are plain files in the runtime's folder.
- A model provider's key is in `secrets.json` (mode `0600`, never in `config.json`, the database, events or logs) and is write-only: the UI, CLI and API say whether it is set, never its value. To reach the runtime xherd writes it to a `0600` file under `<workspace>/.xherd-providers/`, outside every worktree, that a launcher sources at each spawn: it is not in the command line, `ps`, the tmux environment, the job's launch record or `.xherd/`. Some runtimes also take settings as launch arguments (Codex); those never hold a secret field, and a URL with any `@` (a user or password, or one in the path or query) is refused there. A token in a URL's query string is not detected, so keep keys in the key field. The file is replaced at each spawn and removed when the job is deleted (at start xherd also removes the files of jobs that no longer exist, natively; in the container the daemon cannot list the folder, so those stay until the job is deleted).
- **The agent can read its own key.** The runtime runs with it in its environment, so the agent, its tools and anything it runs can print or send it (an agent that dumps its environment, a command it runs). Use a key made for this, with a spending limit and the least access the provider offers, and rotate it if a transcript may have shown it. Connections are for the daemon's one user: there is no per-user separation, and the key is not encrypted at rest (same protection as plugin tokens). Only the local user can edit connections; paired phones and jobs cannot. A provider plugin decides where the key is sent: install external ones only after reading their manifest.
- Testing a connection or listing its models sends `GET` requests from the daemon, with the key, to the addresses the plugin declares. No prompt is sent, redirects are not followed, and nothing the provider answers is shown except model names.

- A host plugin's token goes only to hosts you named: a host with a row in Settings → Git access, or a name without wildcards in the plugin's own host list. A remote or PR URL that the job controls cannot make xherd send a token to another server.
- Nothing is posted to a ticket or a pull request without your click: PR replies after you approve the `pr-review` gate, a ticket summary after *Post to the ticket*. xherd's own posts carry a hidden marker so it never answers itself.

## Plugins

Built-in plugins are embedded. External plugins in `<data root>/plugins/` are code that runs with the rights below; the security check lists them. A plugin installed from a git URL (Settings → Plugins, `xherd plugin install`) is recorded with its `url@sha` and the digest of its files, and an update shows the manifest diff first, but xherd does not review the code: the preview tells you what the manifest runs, and you decide. xherd installs exactly the digest you previewed, so a repository that changes between preview and install is refused. A plugin copied in by hand is not pinned. Install only plugins you have read; `XHERD_PLUGIN_INSTALL=off` turns installing and updating off. Only the local user can install or remove (a job's token cannot), and each install, update and removal is recorded in the event log.

- Natively they run with your rights.
- In the container they run as the agents' user, not the daemon's: they can use the jobs' `gh`/`glab` logins but cannot read `config.json`, `secrets.json` or the database. The daemon copies them at start to a folder that user can read (a restart picks up a new, updated or removed plugin). They receive only the secrets they declare.

## Reporting a problem

[Report a vulnerability privately on GitHub](https://github.com/xionjames/xherd/security/advisories/new), not in a public issue. [`SECURITY.md`](../../SECURITY.md) says what to include.
