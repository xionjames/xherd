# HTTP API

The daemon serves the web UI, the CLI and the jobs over one HTTP API at `http://127.0.0.1:4740/api/v1` (the port is `config.port`). The web UI uses nothing else, so everything it does can be scripted. The API follows the daemon's version: there is no stability promise across releases yet, apart from the agent protocol ([XAP](xap.md), versioned on its own).

JSON on the wire is camelCase; enum values are kebab-case. Errors are `{"error": "<message>", "code": "<stable code>"}` with a 4xx or 5xx status. XAP calls are the exception: they answer `{ok: false, code, message}` (see [XAP §8](xap.md#8-http)).

## Authentication

There are two kinds of caller.

**The local user** has full rights. A request counts as the local user when it carries `Authorization: Bearer <userToken>` (the token in `config.json`, which the CLI sends), or when it comes from this machine with no token:

- the peer is loopback (natively), or the gateway the published port arrives through (in the container, `XHERD_LOCAL_PEERS`; loopback inside the container is where the jobs are, so it does not count there),
- the `Host` is `localhost`, `127.0.0.1` or `[::1]`,
- no proxy headers (`Forwarded`, `X-Forwarded-*`, `X-Real-IP`),
- and `Origin` is absent or a local `http://` origin. A request from another site is refused, websockets included.

A token the daemon never issued adds nothing to a local request; a revoked one is refused.

**A proxied browser** reaches the daemon through a local HTTPS proxy ([Remote access](../user/remote.md)): the peer is where a local proxy arrives from and the `Host` is in `trustedHosts`. It never gets local rights by address; it has the local user's rights only with a credential, else 401 `auth_required`:

- `Authorization: Bearer <userToken>`; or
- the `xherd_session` cookie from `POST /session`, created for the same host, not revoked and under 30 days old. A session token is not accepted as a bearer, and the cookie is not accepted on a request that is not proxied. A bearer wins when both are present.

Its `Origin` must be absent or `https://<host>`, else 403 `bad_origin` (websockets included). A cookie request that is not a `GET` or `HEAD`, or that upgrades to a websocket, must carry the matching `Origin`. Wrong sign-in tokens, unknown bearers and invalid cookies count together: after 5 in a minute every proxied request that presents a credential gets 429 `too_many_attempts` for a minute. Local requests are never limited. A request from a peer that is not local, even with a trusted `Host`, is not proxied.

**Jobs** get a token at creation (`XHERD_JOB_TOKEN` in their session) bound to that job, with the scopes `hooks`, `xap` and `credential`. It works on `/hooks`, `/xap` and `/git/credential` only. No job token can approve anything.

`GET /healthz` needs no authentication.

## Routes

All paths are under `/api/v1`. `{id}` is a job id or name.

### Daemon and state

| Method and path | Does |
|---|---|
| `GET /healthz` | Liveness, no auth. Returns `ok`, `version`, `buildVersion` and `startId`: a string fixed for each process start (it changes on every restart, re-exec included), so a client can tell a restarted daemon from one that never went down |
| `GET /state` | Everything the UI starts from: jobs, saved agents (`agents`), flows (each pack flow's stages), plugins (with `enabled`, and `view: {entry}` for a view plugin), tracker links, `buildVersion` |
| `GET /ws` (WebSocket) | The change feed: one JSON message per change, tagged `type` (kebab-case). The UI reloads `/state` when it reconnects. A client that falls behind is disconnected |
| `GET /checks`, `POST /checks/{id}/fix` | Setup checks, and running a check's fix. A check may carry `"installing": true` while the daemon installs a runtime's CLI (container only): it has no fix, and `fix` answers 409 `install_running`. A failed install leaves the last lines of its output in `detail`. The hub sends `{"type": "checks"}` when such an install starts or ends; the UI reloads `/checks` |
| `POST /install` | Body `{runtime?, pack?, removeObsolete?}`. Install the pack's commands for the runtimes (`xherd install`); `removeObsolete` deletes the files the pack no longer ships |
| `GET /install/review` | `{files: [{pack, runtime, path, state, edited}]}`: the files waiting for a decision (`pack` is the built-in `xherd` or a workflow plugin's name, including a pack that was removed), `state` `edited` (you changed a file the pack has a new text for) or `obsolete` (the pack no longer ships it; `edited` says you changed it) |
| `POST /install/resolve` | Body `{choices: [{pack?, runtime, path, choice}]}` (`pack` absent = `xherd`; a path owned by another pack is refused as `path_taken`), `choice` one of `use-new`, `keep-mine` (edited files) or `remove`, `keep` (obsolete files). Answers `{checks}`. 409 `not_pending` when a choice does not match the review; nothing changes then |
| `GET /security` | The `xherd security check` findings |
| `GET /config`, `PUT /config` | The saved and running configuration (`restartNeeded`), and a partial update with range checks; unknown keys are refused. See [Configuration](configuration.md) |

### Sessions

| Method and path | Does |
|---|---|
| `POST /session` | Body `{token}` (the user token). Needs a proxied request with a matching `Origin` (403 `not_proxied`, 403 `bad_origin`). Cookies on the request are ignored. Answers `{ok: true}` and sets `xherd_session` (`HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=2592000`), a random token stored only as a hash with the host. 401 `bad_token`, 429 `too_many_attempts` |
| `GET /session` | `{session, device, name?}`: whether this request authenticates by session cookie (the UI shows *Sign out* when true), or by a device cookie (`device: true`, with the device's `name`) |
| `DELETE /session` | Revoke the current session or device and clear its cookies |
| `DELETE /sessions` | Revoke every browser session: `{revoked: n}`. Removing a host from `trustedHosts` also revokes that host's sessions and devices |
| `POST /user-token/rotate` | Generate a new user token, save it in `config.json` and revoke the old one, every session and every device, closing their websockets. Full rights only. Answers `{ok: true}`; the token itself is never returned (`xherd user-token` reads it) |

### Devices

A paired device has the `steer` scope: the `xherd_device` cookie from `POST /pair`. Requests with it are accepted only on the steer routes below, and every other route (websockets included) answers 403 `steer_only`. A device cannot use the routes of this section except `POST /pair`.

| Method and path | Does |
|---|---|
| `POST /devices/pair` | Full rights only. Body `{host?}` (a trusted host; the first by default). Makes the one live pairing code, replacing the last: `{code, url, host, expiresAt, qrSvg}` (`url` is `https://<host>/#/pair/<code>`, `qrSvg` an SVG of it). Valid for 10 minutes. Refused with `no_trusted_host`, `unknown_host` |
| `POST /pair` | Body `{code, name}` (`name` 1–40 characters). Needs a proxied request with a matching `Origin` and no credential (403 `not_proxied`, 403 `bad_origin`); cookies on the request are ignored. Consumes the code and answers `{ok: true}`, setting `xherd_device` (`HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=315360000`, ten years: the daemon ends a device after 90 idle days) and clearing `xherd_session`. 401 `bad_code` (wrong, expired or for another host; counts toward the failure limiter), 400 `bad_name` (the code is kept), 429 `too_many_attempts` |
| `GET /devices` | `{devices: [{id, name, host, pairedAt, lastSeen?}]}` |
| `DELETE /devices/{id}` | Revoke a device and close its websockets. 404 `unknown_device` |

### Push and app files

Web Push for the installed app ([Remote access](../user/remote.md#push-notifications-on-the-phone)). The two push routes are steer routes, so a paired device can subscribe.

| Route | |
|---|---|
| `GET /push/key` | `{key}`: the daemon's VAPID public key (base64url) that the browser subscribes with. The private key is made once and kept in `secrets.json` under `push` (`vapidPkcs8`) |
| `POST /push/subscriptions` | Body `{endpoint, keys: {p256dh, auth}}` (a browser `PushSubscription`). Answers 204 and keeps the subscription with the credential that made it. Refused with 400 `bad_endpoint` (only https push services of Apple, Google, Mozilla and Microsoft are accepted), 400 `bad_keys`, 409 `too_many` (50 subscriptions) |
| `DELETE /push/subscriptions` | Body `{endpoint}`. Answers 204, also when it was not known |

Subscriptions of a session or device that is revoked, expired or idle for 90 days are dropped before the next send, and one the push service reports gone (404, 410) is dropped when it is tried. A notice is sent as a JSON `{title, body, tag, kind, url}` of at most 3 KiB, encrypted (`aes128gcm`); `tag` is the job id and kind, so a newer notice replaces the older one, and `url` is the in-app link the tap opens. `gate`, `waiting` and `blocked` go with `Urgency: high`, the rest normal. The notice kinds are those of `mutedNotifications`; `waiting` is the chat's permission request or question.

The app files are served without credentials, from the root and outside `/api/v1`, and only these names: `/manifest.webmanifest`, `/sw.js` (scope `/`, no fetch handler), `/icon.svg`, `/icon-180.png`, `/icon-192.png` and `/icon-512.png`. Any other name at the root answers 404.

The steer routes: `GET /state` (its `config` reduced to the keys the UI needs, without `trustedHosts`, notification targets or plugin settings), `/ws` and `/ws/chat/{id}`, reading jobs (`GET /jobs`, `/jobs/{id}` and its `diff`, `diff/source`, `docs`, `file` (Markdown and open docs-gate files only, below), `findings`, `memory`, `pr-review`, `image`, `viewed`, `checks/log`), `POST /jobs/{id}/viewed`, `GET /reviews`, `POST /reviews/seen`, `GET /todos`, `POST /todos/{id}/complete` and `/reschedule`, permission and question answers, `PUT /jobs/{id}/pr-decisions`, `GET`/`DELETE /session`, the job actions `send`, `ask`, `finish`, `approve`, `request-changes`, `pause`, `resume`, `pr-check`, `resolve-conflicts`, `fix-checks`, `push`, `pick-flow`, `promote`, `memory-accept`, `memory-dismiss`, and new jobs: `POST /jobs`, `POST /agents/{id}/jobs` and the reads the New job form needs (`GET /repos`, `POST /repos/resolve`, `POST /tickets/resolve`, `POST /tickets/preview`, `GET /profiles`, `GET /agents`, `GET /flows`, `GET /flows/{pack}/{flow}`, `GET /runtimes/{name}/models`). A device is a remote control for the machine that runs xherd: what it starts runs there. Two limits apply to a device only: `GET /jobs/{id}/file` serves it a Markdown file (`.md`, `.markdown`, any case, checked on the path and on its symlink-resolved target) or a file of the job's open docs gate, and answers any other file 403 `steer_only`; a new job whose tool permission resolves to `all` (asked for, or from the settings or any of its saved agents; a profile's mode is only a ceiling) is refused 403 `device_limit` before any worktree, branch or project is made (a repository URL may already have been cloned or fetched). A job a device created has a `created` event `{by: "device", device: <name>}`; a user's job has none. `pick-flow` and `promote` from a device re-resolve the stages' agents without that mode check. A device unused for 90 days is revoked and answers 401 on its next use.

### Jobs

| Method and path | Does |
|---|---|
| `GET /runtimes/{name}/models` | A runtime's model suggestions: `{choose, models: [{id, label?, tier?}], error?}`; `choose` is false when the runtime takes no model, `error` says why its list command gave nothing |
| `GET /jobs`, `POST /jobs` | List, create (body: `name`, optional `repo` (a path or URL; when omitted or blank it is the saved agent's, else the repository of an issue-URL `ticket` that an enabled tracker reads, else `repo_required`; an explicit `repo` wins), optional `newProject` (a project name, `""` = the job's name: creates `<workspace>/projects/<project>` as a new git repository, branch `main`, and uses it instead of `repo`; together with `repo` or `base` it is refused with `usage`, a bad name with `bad_name`, an existing folder with `path_exists`), optional `agent` (a saved agent, id or name: its settings are the defaults), `ticket` (issue URL or key), `flow`, `pack` (the flow pack: a loaded workflow plugin's name, default the built-in `xherd`; `unknown_pack` for another; ignored with `flow: "none"`; the job keeps it), `base`, `autonomy`, `permissionMode`, `runtime`, `model`, `prompt`; the same as `xherd new`. Until the next release `ticketKey` and `slug` are still taken when `name` is missing: the name is the slug, else the key lower-cased. Refusals include `name_required`, `bad_name`, `bad_ticket`, `name_taken`, `branch_exists`, `repo_required`, and for a paired device `device_limit` (403) when the resolved tool permission is `all`). The body is JSON, or `multipart/form-data` to attach files (also on `POST /agents/{id}/jobs`): one part named `job` with that JSON, then one part named `files` per file, each with a filename; the files go to the new job's `.xherd/uploads/` (names as for `POST /jobs/{id}/files`) and their absolute paths are appended to the first prompt, after your `prompt` when there is one, as a list under "Files the user attached". They are checked against `uploadMaxBytes`, `uploadMaxJobBytes` and `uploadMaxFiles` before any worktree or branch is made, and kept only if the job is created. The JSON and the `job` part are capped at the 5 MiB body limit, the files are not; extra refusals: `too_large` (413) and `usage` (400: no `job` part, more than one, a `files` part without a filename, or another part name). A paired device may attach files; the limits are served live in `GET /state` (`config.uploadMaxBytes`, `uploadMaxJobBytes`, `uploadMaxFiles`). A job has `name`, `branch` and, with a ticket, `ticket: {key?, url?}`; `askHold: {at, wasWatching}` while an `ask` session is held, `worktreeRemovedAt` once its worktree is removed, `noOrigin: true` once its ship gate was approved with no `origin` remote (see `set-origin`, `finish-local`), and `autoApprovePending: true` while its open gate is one autonomy will approve at the next stop (it does not wait for you); in the container a runtime whose CLI is missing or still installing is refused with `runtime_missing` |
| `POST /tickets/resolve {ticket, repo?}` | What a ticket field stands for: `{key, url, tracker, repo}` (`tracker` null when no enabled tracker reads it; `repo` is the clone URL of the issue's repository for a URL a tracker reads, else null; `repo`, a local path, picks the tracker of its host for a key) |
| `POST /tickets/preview {ticket, repo?}` | The ticket's title and state, for the New job form: `{tracker, title, state, url}`, or `{tracker: null}` for an empty field or when no enabled tracker reads it. Only title, state and link are returned, never the body or comments; the title is untrusted text. `repo`, a local path, picks the tracker of its host. Refused `bad_ticket` (422) when the text is not a ticket and `ticket_failed` (409) when the tracker fails or does not answer in 10 s. Open to paired devices |
| `GET /jobs/{id}` | One job |
| `POST /jobs/{id}/continue` | Start a new `auto`-flow job that continues a `done` or `cancelled` one (R-050). Body, all optional, unknown keys refused (422): `name`, `prompt`, `flow`, `fromDefaultBase`. Answer `201 {job, warning?}`; `warning` says why `memory.md` was not copied. The new job has `continuedFrom` set to the old job's id and starts on the old branch (the default base with `fromDefaultBase`). The old job is unchanged; its event log gets `user.continue`. The user only: an agent token and a paired device are refused (`continue` is not in the device list). Refused with `not_allowed` (another status), `branch_missing` (409, unless `fromDefaultBase`), `no_workspace` (no repository), plus the `POST /jobs` refusals |
| `POST /jobs/{id}/{action}` | `pause`, `resume`, `cancel {removeWorktree?}` (the cancel is made first; when the removal then fails the answer is still OK and a notification says why), `remove-worktree` (a `done` or `cancelled` job only, else `not_allowed`; deletes the worktree folder, keeps the branch and the record, event `worktree-removed`; again = no change; refused with `no_workspace` for a job without a worktree, `git` when git fails, with its message), `ask {text}` (a `paused`, `parked`, `watching` or `error` job: a session whose first prompt is the text, held open until `finish` or flow work; refused with `usage` for an empty text, `not_allowed` for another status, `prompt_pending` while a next command waits), `finish` (ends an `ask` session: back to `watching` when it was watching with a PR, else `paused`; `not_asked` without one), `resolve-conflicts` (a `watching`, `paused`, `error` or `idle` job with a PR: queues a clean session with the pack's `conflicts` command, which merges `origin/<base>` into the branch; the merge commit is always held for a human; refused with `no_pr`, `worktree_removed`, `not_allowed` (a flow without that command, another status, an open gate, an unsafe base name), `prompt_pending`; event `user.resolve-conflicts`), `pr-check` (read the PR's state, checks, mergeability and reviewers now, at any status, instead of waiting for the next poll; the answer comes back on `/ws`; refused with `no_pr` (409) without a PR URL, an enabled Git provider for its host, or the worktree), `send {text}`, `approve {reason?, expect?, message?}`, `request-changes {comment}`, `autonomy {level}` and `mode {mode}` (both refused with `above_profile` when they go past the repo profile's ceiling), `model {model}` (empty or null = the runtime's default; refused with `bad_model` for an odd name, `model_unavailable` when the runtime takes no model), `set-origin {url}` and `finish-local` (a job that stopped without a remote: `noOrigin: true` on the job, no gate open, `idle` or `paused`; else `not_stopped`. `set-origin` adds `origin`, pushes the base branch without force and queues the ship command again; refused with `bad_remote` (not a repository URL: https, http, ssh or scp-like `git@host:owner/repo`; local paths and `file://` are refused), `push_failed` (git's message; the remote is removed again), `no_workspace`, `git`. `finish-local` merges the branch into the base branch where it is checked out and marks the job `done`; refused with `base_not_checked_out`, `dirty`, `merge_failed` (the merge is aborted), `no_workspace`, `git`; both leave the job unchanged when refused), `fix-checks` (a job with a PR whose checks fail: fetches the tail of up to five failing checks' logs, writes `.xherd/spec/ci-failures.json` and queues a clean session with the pack's `ci-fix` command, which reproduces and fixes them and proposes a commit; the user or a paired device, never an agent; refused with `no_pr`, `worktree_removed`, `not_failing` (no failing check), `not_allowed` (a flow without that command, another status, an open gate), `prompt_pending`; a host that gives no log is not a refusal, the check just has no log; event `user.fix-checks`), `push` (pushes the job's branch to `origin`, without force and without setting an upstream, so commits made after the PR was opened reach it; refused with `not_stopped` while the job is `running`, `worktree_removed`, `no_workspace`, `no_origin`, `nothing_to_push` (no local `origin/<branch>` ref, or every commit is already on it) and `push_failed` (git's message, e.g. the remote branch moved); the job is unchanged when refused; on success the answer is the job as it was and the new `pushed` flags arrive on `/ws`; event `user.push` with the sha), `promote` (a `quick` job of the built-in pack that is `waiting-input`, `idle`, `paused` or `error`, with no PR, no `noOrigin` and its worktree: sets `flow` to `feature` and the stage to `spec`, keeps the worktree, branch, committed work and `memory.md`, marks an open commit proposal dropped, re-resolves the feature stages' agents and fresh-context checks, rewrites `instructions.md` and queues a new session with the feature command; the user or a paired device, an agent token is refused; `not_allowed` for another pack, flow or status or for `noOrigin`, `has_pr`, `worktree_removed`, `mixed_runtime` when a stage's agent runs on another runtime; event `user.promote`), `pick-flow {flow, pack?}` (a job that runs the built-in `auto` flow and waits for you, with a triage question or a `flow-pick` gate: switches it to that flow, as `promote` does, and records `triage` with `by: user`; `pack` defaults to the job's pack; the user or a paired device, never an agent; refused with `not_triage`, `already_picked`, `not_allowed` (status, a running job included), `unknown_flow`, `worktree_removed`, `mixed_runtime`; `approve` on a `flow-pick` gate is refused with `use_pick_flow`; events `user.pick-flow`, `triage-picked`, `flow-switched`), `memory-accept {text?}` (the user or a paired device: commits `AGENTS.md`; when the branch already has a local `origin/<branch>` ref, also pushes it as `push` does: a push that fails is only logged and the commit stays, so the answer is the job after the accept, or after the push when it ran), `memory-dismiss` (the user or a paired device), `mark-done` (a job with no workflow that is `idle`, `waiting-input`, `paused` or `parked`: the session ends and the job is `done`; `not_allowed` otherwise, event `user.mark-done`). `expect` maps each document to the hash the client showed (from `GET /file`); a mismatch is refused with `changed_since_read`. `message` replaces a commit's message. Once the worktree is removed, `resume`, `ask` and the routes that read it answer `worktree_removed`; the ticket routes keep working (they read the repository), and `pr-review` / `pr-decisions` answer `worktree_removed` too, so the UI hides the PR comments |
| `POST /jobs/pause-all` | Kill switch: pause every queued and live job now, no handoff |
| `GET /jobs/{id}/actions` | The job's actions (`{def, source, approved, last, succeeded}` each, `last` being the latest run: state, times, exit code), `portBase`, `saveOffer` (ids of succeeded job actions that are not on the repo profile) and `hasProfile`. `source` is `job`, `profile` or `detected` (found in the repository's files at creation, not approved). User only |
| `GET /jobs/{id}/profile-draft` | `{matched, profile}`: the name of the repo profile that matches the job's repository now, or else a new profile drafted from the job (match, base branch, allowed actions, test and lint commands that passed). Saves nothing. User only |
| `POST /jobs/{id}/actions/{a}/run`, `…/restart` `{approve?}` | Start the action in its own tmux session (`xherd-<job>-act-<id>`); `approve: true` approves the command as it stands (Allow and run). `restart` stops it first. Refused with `action_not_approved`, `action_running`, `action_stopping`, `action_changed` (the command changed since the client read it), `not_allowed` (a status that cannot run actions); answers `{job}` |
| `POST /jobs/{id}/actions/{a}/stop` | Ctrl-C, then a kill after 5 s; `action_not_running` otherwise |
| `DELETE /jobs/{id}/actions/{a}` | Remove an action of the job (stops it first) |
| `GET /jobs/{id}/actions/{a}/log` | `{log, last}`: the saved output of the last end (the last 1 MiB), `null` while none exists |
| `POST /jobs/{id}/actions/{a}/save-to-profile`, `POST /jobs/{id}/actions/save-to-profile {ids}` | Write the action(s) to the job's repo profile; this approves the command |
| `POST /jobs/{id}/actions/card-dismiss` | Hide the end-of-job *Save actions* card for this job |
| `GET /jobs/{id}/diff` | What is being approved: the commit proposal against `HEAD`, the branch at a ship gate, else every uncommitted change |
| `GET /jobs/{id}/diff/source?path=&view=&commit=` | The whole new-side file of a diff, for expanding context around hunks: `{path, rev, text}`. The side follows `view` and `commit` as in `/diff` (the worktree, a recorded commit's sha, or `HEAD` at a ship gate); the caller never names a revision (the same resolver gives `/image` its `side`). Unknown query keys are refused; `bad_path` (400), `no_such_doc` (404), `too_large` (413, over 2 MiB) |
| `GET /jobs/{id}/image?path=&side=&view=&commit=` | The raw bytes of one image of the job (`png`, `jpg`, `jpeg`, `gif`, `webp`, `svg`; the `Content-Type` comes from the extension, never from the bytes). Without `side` it reads the worktree; `side=new` or `side=old` reads that side of the diff `view` and `commit` select, resolved as for `/diff/source` (the old side of a root commit or an added file is `no_such_doc`; a caller never names a revision). `path` is relative to the worktree (`./a.png`). Headers: `Content-Security-Policy: sandbox; default-src 'none'; style-src 'unsafe-inline'`, `X-Content-Type-Options: nosniff`, `Cache-Control: no-store`, `Referrer-Policy: no-referrer`, `X-Xherd-Blob` (the git blob id of the bytes, which the UI compares to tell a side changed), and no CORS header. User only; unknown query keys are refused. `bad_path` (400), `no_such_doc` (404), `not_an_image` (415: another extension, a symlink or a submodule), `too_large` (413, over 8 MiB) |
| `GET /jobs/{id}/docs` | The spec folder's Markdown files, gate documents first |
| `GET /jobs/{id}/file?path=` | One file: text (images as `dataUrl`), its document hash, and the last approved text. A paired device gets only Markdown files and the files of the job's open docs gate (403 `steer_only` otherwise); a path outside the workdir is `bad_path` |
| `POST /jobs/{id}/files` | Upload files to the job: one `multipart/form-data` request, every part named `files` and carrying a filename. Each file is stored in `<workdir>/.xherd/uploads/` (a name reduced to letters, digits, `.`, `_` and `-`, no leading `.`, at most 100 bytes, numbered `-2`, `-3`… when taken, never overwriting or following a symlink; owned by the agents' user in Docker) and the answer is `{paths}`: the absolute stored paths, in upload order. The request has no 5 MiB body limit; the limits are `uploadMaxBytes` (one file), `uploadMaxJobBytes` (the job's uploads folder) and `uploadMaxFiles` (its file count), see [Configuration](configuration.md). User only. Refused with `too_large` (413; nothing of that request is kept), `usage` (400: no part, or a part without a filename), `bad_path` (`.xherd/uploads` is not a folder), `no_workspace`, `worktree_removed`, `io` |
| `GET /jobs/{id}/files?path=` | Download one regular file under the job's workdir (`path` absolute, or relative to the workdir): `application/octet-stream` with `Content-Length`, `Content-Disposition: attachment` and `nosniff`. User only. `bad_path` (400) for an empty path or one that, once symlinks are resolved, lies outside the workdir; `no_such_file` (404) for a missing file or a non-regular one; `no_workspace`, `worktree_removed`. Not the same as `GET /jobs/{id}/file` (a JSON preview) |
| `GET /jobs/{id}/findings` | `review.md` findings, with `resolved` |
| `GET /jobs/{id}/viewed`, `POST /jobs/{id}/viewed {path, fingerprint?}` | The Changes panel's "Viewed" marks (no fingerprint clears one) |
| `GET /jobs/{id}/memory` | A shared-memory proposal: proposed text, current `AGENTS.md`, the `CLAUDE.md` an accept would write |
| `GET /jobs/{id}/agent-memory` | The job's agent-memory proposal (`proposal`, `proposed` text, `agent`, the agent's `current` memory and `version`); `proposal` is `null` when there is none |
| `POST /jobs/{id}/agent-memory-accept` | `{text?}`: the edit, else the job's file, becomes the agent's memory (version + 1) and the proposal is cleared; `no_proposal`, `no_agent`, `bad_memory`. `POST /jobs/{id}/agent-memory-dismiss` only clears it |
| `POST /jobs/{id}/suggestion/accept` | `{agent}` (an agent as in `POST /agents`, the form the user edited): creates the agent (version 1) and attaches the job to it, answering `{agent, job}`; the job keeps its own settings and gets the agent's snapshot. Refused with `no_suggestion` (the job has none), `has_agent`, or the agent's own refusals (`name_taken`, `bad_agent`…) |
| `POST /jobs/{id}/suggestion/dismiss` | Remember that the user does not want this job's suggestion (`job.suggestion.dismissed`); no change when there is none |
| `POST /jobs/{id}/save-as-agent` | `{agent}`: the same as accepting, for any job without an agent and with no suggestion needed; `has_agent` otherwise |
| `GET /jobs/{id}/checks/log?name=` | The tail (200 lines, 32 KiB) of a failed check's log: `{log, truncated, reason}`; `log` is `null` with a `reason` when the host gives none (Bitbucket, a plugin without `pr-check-log`, a link that is not a job). `no_pr` without a PR, `unknown_check` for a name not in the PR's checks, `bad_request` without `name`. Open to paired devices; the text is the host's and untrusted |
| `GET /jobs/{id}/pr-review`, `PUT /jobs/{id}/pr-decisions` | The PR comments of the current round with the job's decisions, and your overrides |
| `GET /jobs/{id}/ticket`, `GET /jobs/{id}/ticket-status`, `GET /jobs/{id}/ticket-summary`, `POST /jobs/{id}/ticket-comment {body}` | Read the job's ticket, whether a summary was posted, a drafted summary, and posting your text |
| `GET /jobs/{id}/git-access` | The git doctor's first failure for the job's host, for a `git access` block |
| `GET /jobs/{id}/open-targets` | The Open in menu: links the browser opens (`{id, label, kind: "url", url}`), the Terminal link only while a terminal handler install is recorded, your links, minus `openIn.hidden`. A native install adds `{id: "files", label, kind: "run"}` (the label is Finder, File Explorer or Files) for a request from the computer the daemon runs on only; the browser does not open it, it posts `open-files`. `no_workspace` for a job without a worktree |
| `POST /jobs/{id}/open-files` | Shows the worktree in the computer's file manager (`open`, `explorer` or `xdg-open`, 10 s timeout); answers `{ok: true}`. Only for a request from the daemon's own computer (loopback, no proxy headers): `local_only` (403) for a bearer, proxied or remote request, `steer_only` (403) for a paired device, `native_only` (403) in the container, `open_failed` (500, with the end of the opener's stderr) when it fails or times out, `no_workspace` for a job without a worktree. `openIn.hidden` does not affect it |
| `POST /jobs/{id}/user-time {ms}` | Time you spent on the job page (Time page) |

### Repositories and profiles

| Method and path | Does |
|---|---|
| `GET /repos` | Repositories used before and cloned ones, newest first |
| `POST /repos/resolve` | A path or URL → branches, default base, matching profile (or `suggestedMatch`) |
| `GET /profiles`, `POST /profiles`, `PUT /profiles/{id}`, `DELETE /profiles/{id}` | Repo profiles (`mcpTools` as for agents) |
| `GET /profiles/export`, `POST /profiles/import` | All profiles as JSON; import is all or nothing and replaces profiles with the same name |

### Saved agents

A saved agent is a named, versioned setup that jobs start from (runtime, models, autonomy, tool permissions, instructions, guardrails, `maxLiveJobs`; no repository, base branch or workflow, which belong to the job and to stage assignments below). `{id}` is an agent's id or name; a name that no agent has but a job does answers the old job route's `410` (below). A saved agent wins over a job of the same name.

| Method and path | Does |
|---|---|
| `GET /agents` | `{agents}`: each agent's settings plus the derived `status` (`archived`, `needs-you`, `working`, `idle`), `broken` (why jobs cannot start from it now: its pack, flow or runtime is gone or switched off; absent when fine), `liveJobs`, `lastJob` (the newest job's name) and `tokensToday` (the day's tokens of its jobs, UTC; recorded under the budget scope `agent:<id>`, shown but not enforced). `/state` carries the same list as `agents` |
| `POST /agents` | Create (body: `name`, `runtime`, and optional `description`, `models` (runtime → model), `fallbackRuntime`, `autonomy`, `permissionMode`, `instructions`, `jobTokenBudget`, `sensitivePaths`, `maxDiffLines`, `skills`, `mcpTools` (exact `mcp__<server>__<tool>` names, at most 100), `maxLiveJobs` (default 1)). `id`, `version` and the dates are assigned. Refusals: `bad_name`, `bad_agent` (also a bad `mcpTools` name, named in the message), `name_taken`, `unknown_runtime`, `runtime_unusable` (the default pack has no commands for it), `bad_fallback`, `mode_unavailable` (`all` outside the container), `autonomy_unavailable`; `PUT` also `mixed_runtime` (the change would mix runtimes in a flow that assigns the agent) |
| `GET /agents/{id}`, `PUT /agents/{id}`, `DELETE /agents/{id}` | One agent; replace its settings (the version goes up by one; the name cannot change: `name_fixed`); delete it with its versions and memory (refused with `agent_busy` while a job started from it is live, `agent_assigned` while a workflow stage names it; jobs keep their snapshot) |
| `POST /agents/{id}/archive`, `POST /agents/{id}/unarchive` | Hide it from pickers, or bring it back. Not a new version. Archiving is refused with `agent_assigned` while a stage names it |
| `GET /agents/{id}/versions` | `{versions}`, newest first; every version is kept |
| `GET /agents/{id}/memory`, `PUT /agents/{id}/memory` | `{text, version}` (empty, version 0, before the first save); `PUT {text}` replaces it, at most 4 000 characters (`bad_memory` 422). Each job copies the memory when it is created (`job.agent.memory`); later edits do not reach started jobs |
| `GET /agents/{id}/jobs` | `{jobs}` started from it, newest first |
| `POST /agents/{id}/jobs` | Start a job from the agent; the body is the one of `POST /jobs` (`agent` is taken from the path) with a name that may be left out: it is then `<agent>-<ticket key>`, else `<agent>-<n>`. A job carries `agents` (a snapshot per agent id: name, version, runtime, `fellBack`, autonomy, mode, model, launch, instructions, memory, guardrails, skills), `stageAgents` (stage → `{agent, human}`), `defaultAgent`, `currentAgent` (the agent of the current stage) and `pinned` (an agent attached to a running job, never switched); editing an agent later leaves them as they are and, when a repo profile's ceiling lowered a value, `lowered: [{field, from, to, profile}]`. Refusals: `unknown_agent`, `agent_archived`, `agent_broken` (neither its runtime nor its fallback is usable), `repo_required` (no repository in the request, the ticket or the repo profile) |
| `GET /agents/export?name=` | `{agents}` without ids, versions or dates (all, or the one named) |
| `POST /agents/import?dryRun=1` | Body `{agents}`. All or nothing; a name that exists is refused with `name_taken` (never replaced). With `dryRun=1` nothing is written: `{agents: [{agent, risky, nameTaken}], nameTaken}`, where `risky` lists the fields to look at before importing (`permissionMode` auto or all, `autonomy` above ask, `instructions`, `skills`) and `ignored` the dropped fields the file still has (`repo`, `baseBranch`, `workflow`, `stageOverrides`). The real call answers `{added}` |

Every write publishes `{"type": "agents"}` on `/ws`; the UI refetches `/agents`.

### Model providers

Connections to a [provider plugin](../extend/plugins.md#model-provider-plugins-kind-provider) (a name, the provider and its values). Every route takes the local user: a paired device gets 403 `steer_only` and a job token 401.

| Method and path | Does |
|---|---|
| `GET /providers` | `{providers}`: each connection as `{name, provider, values, secrets, status, usedBy}`. `secrets` is `{field: {set: bool}}`, never a value; `status` is `ok`, `missing-values` (a required value is missing) or `provider-unavailable` (the plugin is gone or off); `usedBy` names the agents and profiles that use it |
| `GET /providers/presets` | `{presets}`: one per provider plugin that is on, `{name, label, description, fields, runtimes}` where `runtimes` maps each runtime to `{env, modelEnv, models, notes}`. Fills the Add form |
| `POST /providers` | Create: `{name, provider, values?, secrets?}`. Returns the connection. `name_taken` 409; `unknown_provider` 404; `bad_provider` and `no_plugin` 422 |
| `PUT /providers/{name}` | Replace the values: `{provider, values?, secrets?}`. A secret left out keeps the stored one; `""` clears it. `provider_in_use` when the new provider does not support the runtime of an agent that uses the connection |
| `DELETE /providers/{name}` | `{ok: true}`. Refused with `provider_in_use` (409, with the users) while an agent or profile names it, or it is `defaultProvider` |

An agent (`POST /agents`, `PUT /agents/{id}`) and a repo profile take an optional `provider`, a connection name; a job takes it from the request, the agent, the profile or `defaultProvider`, and carries only the name (`provider` on the job and on each `agents` entry). Refusals: `unknown_provider`, `provider_unsupported` (the agent's runtime has no entry in the provider), `provider_unavailable` (the connection is gone or a required value is missing; the job does not start). Secret values are stored in `secrets.json` and never appear in a response, an event or a log.

### Workflows and stage assignments

Which saved agent runs which stage of a workflow (a pack's flow). A job created afterwards keeps a snapshot of the agents its stages resolve to: the request's overrides (`agents`: stage → agent in `POST /jobs`), the assignment, the job's default agent (`agent`), else the stage before.

| Method and path | Does |
|---|---|
| `GET /flows` | `{flows}`: every flow of every pack, each with `pack`, `flow`, `source` (the workflow plugin that provides the pack; `null` for the built-in) and `selectable` (whether a job can use it now: false for a plugin changed since the daemon started), `description` (one line from the pack's manifest, absent when the flow has none; the same field is in the state's `flows`), and its `stages` (`id`, `label`, `role`, `class`, `command`, `assigned`, `human`, `agentId`, `agent`, `broken`: why the agent cannot run, such as archived or its runtime off, `freshCheck`: the fresh-context check is on for the stage, and `freshCheckAllowed`: the stage can have it, true for a spec or design stage with a document gate) |
| `GET /flows/{pack}/{flow}` | One flow, the same shape |
| `GET /flows/{pack}/{flow}/assignments` | `{assignments: [{stage, agentId, human}]}` |
| `PUT /flows/{pack}/{flow}/assignments` | Replace the flow's assignments with `{assignments}` (agents by id or name; `human` defaults to false). The optional `freshCheck` (stage ids) replaces the stages with the fresh-context check on, in the same save; absent keeps them. Answers the flow as `GET` does. Refusals: `unknown_pack`, `unknown_flow`, `unknown_stage` (also for a `freshCheck` id), `fresh_check_not_allowed` (the stage has no document gate of role spec or design), `unknown_agent`, `agent_archived`, `bad_assignment`, `mixed_runtime` (the agents of one flow must share a runtime) |

A write publishes `{"type": "agents"}`.

### Skills library

Reusable skills agents list in `skills`. A skill is a folder `<data>/skills/<name>/` with a `SKILL.md` whose frontmatter has `name` (the folder's name) and `description`, and the files it uses. At most 1 MiB and 200 files per skill; no symbolic links and no hidden files. Names follow the job-name rule. Jobs do not use them yet (a copy into the worktree comes with the runtime skill target).

| Method and path | Does |
|---|---|
| `GET /skills` | `{skills}`: `name`, `description`, `files`, `bytes`, `sha256` (over paths and contents), `usedBy` (names of the agents that list it) |
| `GET /skills/{name}` | The same plus `fileList` (`path`, `bytes`) and `text` (the `SKILL.md`). `no_such_skill` (404) |
| `POST /skills` | `{name, text}` (the `SKILL.md`) or `{name, files: [{path, text \| base64}]}`, plus `replace: true` to overwrite a skill of that name. Refusals: `bad_name`, `bad_skill` (header, path, hidden file, no `SKILL.md`), `too_large` (413), `name_taken` |
| `DELETE /skills/{name}` | Refused with `skill_in_use` (409) while an agent lists it |

Creating or editing an agent that lists a skill the library does not have is refused with `unknown_skill` (422).

### Reviews, TODOs, time, backups

| Method and path | Does |
|---|---|
| `GET /reviews`, `POST /reviews/seen {items}` | Automatic approvals to look at, and marking them seen; an approval is `seen` when it was marked, or when its job is done or cancelled |
| `GET /todos`, `POST /todos`, `PUT /todos/{id}`, `DELETE /todos/{id}` | TODOs |
| `POST /todos/{id}/complete`, `POST /todos/{id}/reschedule {due}`, `POST /todos/{id}/check` | Complete, reschedule, run a condition check now |
| `GET /worklog?days=N[&group=agent]` | Job and user time per day and ticket, with delivery metrics; `group=agent` lists the days by saved agent (name) instead of ticket |
| `GET /usage?days=N` | Token usage over the last N days ending today (UTC, default 30, 1–366): `days[{day,tokens}]` oldest first, `total`, `today`, `dailyBudget`, and the top ten `jobs[{name,tokens,share,lifetime}]` (`lifetime` null once the job is deleted) and `agents[{id,name,label,tokens,share}]`. User only (a paired device gets 403 `steer_only`) |
| `GET /backups`, `POST /backups` | List and create backups |
| `GET /storage` | The disk report (Settings → Storage): `measuredAt`, `timedOut` (the 30 s walk stopped early), `jobs` (each job whose worktree is on disk, largest first, then the ended jobs whose worktree is gone, sized by their chat and action logs: `{job, name, status, repo, path, worktree, size, since, dirty, notOnOrigin, noOrigin, ended}`; the three git flags are `null` when git cannot tell), `unknown` (folders two levels under `<workspace>/worktrees` that no job points to, `{repo, path, size}`; symbolic links are not listed), `data` (`root`, `database`, `backups`, `chat`, `actionLogs`, `other`), `repos` (`{path, size}`, the repository clones) and `cleanup` (the last run, or `null`). A size is `{bytes, partial}`; `partial` means at least that much. User only (a paired device gets 403 `steer_only`) |
| `POST /storage/cleanup` | Body `{worktrees, delete, folders}` (job ids whose worktree goes, job ids to delete, unknown folders' paths; an id in both job lists is deleted). Answers 202 `{cleanup}` at once and works in the background, one item at a time: worktrees, then deletions, then folders. Each item is checked at its turn and fails on its own, with `code` and `message` (a job that has not ended, a folder that is not an unknown folder: `not_allowed`). Deleting a job removes its worktree if still there, its record (events, notes, approvals), chat and action logs, and publishes `{"type": "job-deleted", "jobId"}` on `/ws`; the branch, work log and budgets stay. Refusals: 400 `bad_cleanup` (nothing to do, or more than 200 items), 409 `cleanup_running`. User only |
| `GET /storage/cleanup` | `{cleanup}`: the last run (`startedAt`, `finishedAt` (`null` while it runs), `items[{kind: "worktree"\|"delete"\|"folder", target, label, state: "pending"\|"running"\|"done"\|"failed", code, message}]`), or `null`. It is kept in memory only. User only |

### Git access, plugins, toolchains, Open in

| Method and path | Does |
|---|---|
| `GET /git/hosts`, `PUT /git/hosts` | Hosts, their provider and credential source (`providers` lists the host plugins). `GET` also lists the implicit rows of the Git providers that are on, each with `from` = the plugin's name; they are never saved, and `PUT` takes only the user's rows (a row carrying `from` is refused) |
| `GET /git/account?host=` | The account behind the host's token: `{host, provider, login, name, email}`, read from the bound provider's API user call (the token goes to curl on stdin), to prefill the commit identity; nothing is saved. Refusals: `bad_host` (400, not a plain host name), `no_provider`, `no_account` (the plugin declares no account mapping), `no_token`, `api_failed` (409). Not open to paired devices |
| `POST /git/import {text?}` | What Git access can take from a gitconfig, without saving anything: `{source, identity, rules, hosts, skipped, includesManaged}`. `source` is `pasted` (the `text` given, ≤ 64 KiB, includes not followed), `mounted` (container: `/etc/xherd/user.gitconfig`, includes not followed), `global` (native: `~/.gitconfig`, else `$XDG_CONFIG_HOME/git/config`, includes followed) or `none` (no file). `identity` is `{name, email}` or `null`; `rules` are `{scope, name, email, from}` from `includeIf "hasconfig:remote.*.url:…"` files; `hosts` are `GitHost` rows plus `from`; `skipped` is `[{item, reason}]`; `includesManaged` says whether the file includes xherd's managed gitconfig (`null` when includes are not followed). A value holding a credential is skipped and never returned. Refusals: `too_large` (413). Not open to paired devices |
| `POST /git/doctor`, `POST /git/known-hosts`, `POST /git/login` | Check access to a host, accept a host key (re-scanned, same fingerprint required), start a browser login in a terminal |
| `POST /git/credential` | The git credential helper's endpoint (local user or a job token with `credential`) |
| `GET /plugins` | `{plugins: [{name, kind, version, builtin, source?}], restartNeeded, installEnabled}`; `source` is `{url, ref, path, sha, digest, installedAt, updatedAt}` for a plugin xherd installed (also on `/state` plugins) |
| `GET /plugins/catalog?q=TEXT&refresh=1` | The plugin catalogue: `{entries, sources}`. An entry is `{name, owner, description?, url, ref?, path?, kind?, stars?, pushedAt?, source, installed}` (`installed` lists the names of installed plugins that came from it); `sources` is `[{source, fetchedAt, error?, skipped?}]`, one per entry of `pluginCatalogs` (`skipped` counts index entries that broke a rule). `q` filters on name, owner, description and kind, ignoring case. Sources are cached for 24 hours in `plugin-catalog.json`, and the daemon fetches the due ones in the background (checked every minute; a failed source is tried again after 15 minutes); `refresh=1` (or `true`) fetches them all again. A failing source keeps its last entries and reports its `error`. The same repository from two sources appears once, from the earlier one. Text in entries comes from third parties: show it as plain text. 403 `plugin_install_off` when installs are off. Installs nothing |
| `POST /plugins/preview` | Body `{url, ref?, path?}`. Fetches the repository into a scratch folder and answers what installing would do: `name`, `kind`, `version`, `sha`, `digest`, size, what it runs, warnings, `replaces`, and `choices` when the repository holds several plugins (then pass `path`). A `flow` plugin adds `flow`: `{pack, memoryNote, flows: [{flow, stages}], agents: [{name, savedName, state, risky, issues}], archived, assignments, assignmentChanges, files: [{runtime, paths}], inUseBy}`; a manifest or pack that breaks a rule is 422 `bad_manifest`. Nothing is installed |
| `POST /plugins/install` | Body `{url, ref?, path?, digest}`: fetches again and installs only when the digest equals the previewed one (409 `changed_since_preview` otherwise; no `digest` is 400 `usage`). The plugin loads after a restart. A flow plugin also writes its agents and assignments in the same step; 409 `name_taken` when a saved agent of yours has the name of one of its agents |
| `POST /plugins/{name}/update` | Body `{ref?, digest?}`. Without `digest`: the preview with the installed record and a `manifestDiff`. With it: applies that digest, keeping the old folder until the new one is recorded. A flow plugin is refused with 409 `plugin_in_use` while a job that has not ended uses its pack |
| `DELETE /plugins/{name}?forget=true` | Remove an installed or hand-copied external plugin; `forget` drops its `pluginSettings` and secrets. 409 `plugin_in_use` for a live job's runtime or host (for a flow plugin, a job that has not ended and uses its pack; its agents stay), 409 `builtin_plugin`, 404 `unknown_plugin` |
| `POST /admin/restart` | 202 `{restarting: true}`: the daemon stops gracefully and re-executes itself (same PID). Local user only |
| `POST /plugins/{name}/login` | Start a plugin's login in the setup terminal |
| `GET /plugins/{name}/secrets`, `PUT /plugins/{name}/secrets` | Which declared secrets are set (never their values), and setting them |
| `GET /plugins/{name}/view/{path}` | A file of an enabled [Herd view plugin](../extend/plugins.md#herd-view-plugins) (404 for any other plugin, a hidden or `..` path, or a file outside its folder; 413 over 16 MiB). No authentication. Served with `Content-Security-Policy: sandbox allow-scripts; …` (sources limited to the plugin's files and the view kit, no `connect-src`), `X-Content-Type-Options: nosniff`, `Cache-Control: no-cache`, `Referrer-Policy: no-referrer`, `Access-Control-Allow-Origin: *` |
| `GET /view-kit/{file}` | The view kit: `xherd-view.js` (protocol v1 for views) and `xherd.css` (design tokens and component classes). No authentication; same headers |
| `GET /toolchains`, `GET /toolchains/installed`, `GET /toolchains/{tool}/versions`, `POST /toolchains/install` | Toolchain tools, installed versions, installable versions (container), installing one |
| `GET /open-in` | Settings → Open in: `{links, native, filesLabel, handler: {shipped, installed, updateAvailable, rootChanged}}`; `installed` is the recorded terminal handler install (`version`, `xherd`, `os`, `terminals` found there, default first, `root`, `at`) or `null` |
| `GET /open-in/terminal-handler.sh` | The terminal handler's installer (`text/plain`), with the worktrees folder and a report address `http://<Host>` baked in; run on your computer as `curl -fsSL <origin>/api/v1/open-in/terminal-handler.sh \| sh` (`\| sh -s uninstall` to remove). `bad_host` for an odd `Host` |
| `POST /open-in/terminal-handler` | What the installer reports: `{version, xherd, os, terminals, root}` after an install, `{installed: false}` after an uninstall; kept in `<data>/terminal-handler.json`. `bad_report` when a value is out of shape |
| `POST /open-in/terminal-handler/install {uninstall?}` | A native daemon runs the installer itself, as you; answers `{ok, output}` (the installer's last lines). `native_only` in the container |

### Terminals (WebSocket)

| Path | Does |
|---|---|
| `GET /ws/term/{id}?cols=&rows=` | A job's tmux session. Binary frames carry terminal bytes both ways; a text frame `{"type": "resize", "cols", "rows"}` resizes |
| `GET /ws/setup/{id}` | The setup terminals: `git-login`, `plugin-login` (plugin logins and installs) |
| `GET /ws/chat/{id}?after=<seq>` | A job's chat, server to client only (text frames). `{"type":"hello","unknown":n}`, then the logged events after `after` as `{"type":"event","event":{seq,…}}`, `{"type":"replayed"}`, the job's status as `{"type":"status","status":…}`, then live events, further `status` frames and `{"type":"unknown","count":n}` (transcript lines xherd could not read; never shown). A client that reconnects passes the last `seq` it saw. A job whose runtime has no chat (`chat: false` on its plugin in `GET /state`) is refused before the upgrade with 409 `chat_unsupported` |

### Permission requests and questions

A job waits for an answer in `Job.waiting` (omitted when empty): `{id, kind: "permission"|"question", since, tool?, summary, options?, questions?, answerable}`. A waiting permission request blocks the job until it is answered; a question does not.

| Method and path | Does |
|---|---|
| `POST /jobs/{id}/permissions/{pid}` | Body `{answer: "allow"\|"allow-always"\|"deny", from: "chat"\|"inbox"\|"terminal"}`. The first answer wins. Answers `{job}`. Refusals: 400 `bad_answer`, 409 `already_answered` (it is not waiting any more), 409 `not_offered` (the runtime did not offer that answer) |
| `POST /jobs/{id}/questions/{qid}` | Body `{option: <0-based index>, from}`. Typed into the session as keys, only after a screen check shows that question. Refusals: 400 `bad_answer`, 409 `already_answered`, 409 `question_not_answerable` (more than one question, or a multi-select), 409 `not_offered` (no such option, or answer it in the terminal), 409 `question_not_shown` (the screen does not show it yet) |

### Jobs and runtimes

| Method and path | Does |
|---|---|
| `POST /hooks` | A runtime hook or `xherd report` (scope `hooks`). Reports carry a sequence number; an older one is ignored |
| `POST /hooks/permission` | The runtime's blocking permission hook, called by `xherd permission-request` (scope `hooks`; body `{jobId, sessionId, toolName, toolInput, suggestions}`). It is held until the user answers and replies `{answer: "allow"\|"allow-always"\|"deny"\|null}`; `null` means xherd does not decide and the runtime asks in the terminal (also after `permissionWaitSec`) |
| `POST /xap` | An XAP call (scope `xap`). See [XAP](xap.md) |

## Changes

**Jobs can be deleted (new).** An ended job can be deleted through `POST /storage/cleanup`; the change feed then sends `{"type": "job-deleted", "jobId": "…"}` and the job is gone from `/state` and `/jobs`. A client that keeps a list of jobs drops it on that message.

**Jobs replace agents (#141, breaking).** What the API called an agent is a *job*.

- Every `/api/v1/agents/…` route that served a job is now `/api/v1/jobs/…`, with the same handlers and bodies; `POST /jobs` takes what `POST /agents` took. `/state` carries `jobs`, the change feed's message type is `job`, and ids in bodies are `jobId` (the old `agentId` is still read as an input alias, so hooks queued before the upgrade replay).
- For one release a request to an old `/api/v1/agents/{x}/…` path whose `{x}` is a job answers `410 {"code": "moved", "location": "/api/v1/jobs/…"}`; an unknown `{x}` answers `404 unknown_job`. Error codes `unknown_agent` and `ambiguous_agent` are now `unknown_job` and `ambiguous_job`.
- Session tokens are of kind `job` (`XHERD_JOB_TOKEN`); tokens of kind `agent` issued before are still accepted.
- Config keys `maxConcurrentAgents` and `agentTokenBudget` (config and repo profiles) are now `maxConcurrentJobs` and `jobTokenBudget`; the old keys are read once and never written.
- The Herd view plugin protocol v1 is unchanged: its field is still `agents`, and holds the jobs.
- The `/agents` paths now serve saved agents (see above): `GET` and `POST /agents` are the agent list and create, and `/agents/{x}` resolves a saved agent first. `GET /agents` used to answer `410` pointing at `/jobs`; it no longer does. Only a `{x}` that is not an agent but is a job still answers `410`, and a path an agent does not have answers `404 no_such_route`.
