# Plugins

xherd has two extension points. A **plugin** teaches xherd about a tool: an agent runtime, a git host, an issue tracker, a toolchain. A **[flow pack](flow-packs.md)** defines the steps jobs follow and the prompts that drive them. Both are data plus, where needed, commands in any language. To run your own spec-driven method, ship it as a [workflow plugin](#workflow-plugins-kind-flow); doing it with XAP calls alone is planned ([Add xherd support to your SDD](integrate-your-sdd.md)).

A plugin is a folder with an `xherd-plugin.json` manifest. xherd loads built-in plugins first, then every `<data root>/plugins/*/xherd-plugin.json`; an external plugin overrides a built-in with the same name. A manifest that fails to parse is listed as *broken* in Settings → Plugins with its error, and does not stop xherd.

| Built-in | Kind | Does |
|---|---|---|
| `claude-code` | runtime | Launch argv, permission modes, hook file and event map, trust file, transcript lookup, token usage, read-only check command |
| `opencode` | runtime | The same for opencode 1 and 2: permission modes through `OPENCODE_PERMISSION`, a JavaScript plugin file per version as its hook files, the first prompt on the launch line, transcripts through `opencode export` (`opencode session export` in 2). Every opencode command starts through a small `sh` shim that tells the versions apart: opencode 2 takes no `--model` in its full-screen client, ignores `OPENCODE_PERMISSION` and runs a shared background service, so the shim hands it the model and the permissions as `OPENCODE_CONFIG_CONTENT` and starts it with `--standalone` |
| `codex` | runtime | The same for the OpenAI Codex CLI: permission modes as Codex sandbox and approval flags, `.codex/hooks.json`, trust in `~/.codex/config.toml`, the first prompt on the launch line (also when resuming), transcripts under `~/.codex/sessions` |
| `pi` | runtime | The same for the Pi coding agent: its commands as prompt templates (`/xherd-next`), a JavaScript extension as its hook file that also asks before tools run (Pi has no permission prompts of its own), the first prompt on the launch line, transcripts under `~/.pi/agent/sessions`, models from `pi --list-models` |
| `github` | host | Git access for GitHub, and pull request lookup, status, checks, comments, replies and templates through the `gh` CLI |
| `gitlab` | host | The same for GitLab merge requests through `glab api` |
| `bitbucket` | host | Git access only (a token kept by xherd); no pull request support yet |
| `jira`, `github-issues`, `gitlab-issues` | tracker | Ticket keys as links, the Ticket tab (reading the ticket and its comments), posting a summary you accepted |
| `openrouter`, `bedrock`, `ollama`, `custom-provider` | provider | Where a runtime sends its model requests: an OpenRouter key, Amazon Bedrock, an Ollama server or any endpoint you name, for Claude Code, opencode and Codex ([Model provider plugins](#model-provider-plugins-kind-provider)) |
| `sdkman`, `nvm`, `uv`, `go`, `rustup` | toolchain | Which version files they read and how to find or install a tool |
| `herd-tiles` | view | A layout of the Herd page: saved agents, then one tile per job grouped by repository. The example of a [Herd view plugin](#herd-view-plugins) |

`rustup` also has an optional check for a C compiler (`cc`), which Rust needs to link. In the container, where nothing can install system packages, its Fix downloads a pinned Zig into `~/.local/zig` and adds a `cc` shim that runs `zig cc`; natively it shows how to install the platform's compiler.

Kinds in a manifest: `runtime`, `host`, `toolchain`, `tracker`, `view`, `flow`, `provider`, `notifier`, `panel`. Today xherd uses runtime, host, tracker, toolchain, view, flow and provider plugins; the others are accepted by the manifest but nothing consumes them yet.

Every plugin can be switched on or off in Settings → Plugins (or the Welcome screen), but the last agent runtime or toolchain that is on cannot be switched off; host plugins (shown as **Git providers**), trackers and view plugins (shown as **Herd views**) are optional, so having none is fine (with no Git provider on, no job gets pull request lookup, polling, comments or templates). Its card there opens its options in a dialog: settings, secrets, checks with their fixes, its login, and for a toolchain the versions.

## Manifest

```json
{
  "name": "my-host",
  "kind": "host",
  "version": "0.1.0",
  "label": "My Host",
  "description": "Pull requests on my forge.",
  "settings": [
    { "key": "binary", "label": "CLI binary", "default": "myforge" },
    { "key": "token", "label": "Token", "secret": true }
  ],
  "commands": { "pr-for-branch": ["./pr-for-branch.sh"] },
  "checks": [ { "name": "cli", "argv": ["myforge", "--version"], "fix": ["brew", "install", "myforge"] } ],
  "timeoutSeconds": 30
}
```

| Field | Meaning |
|---|---|
| `name` | Lowercase letters, digits and `-`, at most 64 characters |
| `min_xherd_version` | Refuse to load on older xherd |
| `experimental` | `true` when the plugin has not been run against the real thing (default `false`): the UI says *experimental* on the plugin's card and options, in runtime selects and on model provider connections. The built-in `codex`, `pi`, `openrouter`, `bedrock`, `ollama` and `custom-provider` set it. A built-in loses it, plugin by plugin, once its checklist is done: [#356](https://github.com/xionjames/xherd/issues/356) for `codex` and `pi`, [#357](https://github.com/xionjames/xherd/issues/357) for the providers |
| `settings` | Shown in the plugin's options. `secret: true` values are write-only in the UI (it shows whether one is set, never the value), live in `secrets.json`, apply at once, and are passed to commands separately from plain settings. Plain settings apply at the next daemon start |
| `commands` | Command name → argv |
| `hooks` | Event name → argv; the output is ignored |
| `checks` | Each runs an argv; pass = exit 0 within 10 s. They appear in Setup checks. `fix` is a command offered to the user; `optional` checks do not block |
| `requires` | Command-line tools the plugin needs, with a check, a container install and native instructions ([below](#tools-a-plugin-needs-requires)) |
| `login` | Argv of an interactive login, run in a terminal the UI shows (*Log in* on the plugin's card and in its options). Whether it is logged in is the check named `login`; an enabled plugin whose `login` check fails holds the Welcome Plugins step. The built-in `github` has one (`gh auth login --hostname github.com --git-protocol https --web`, check `gh auth status`) |
| `build` | Install-time build argv |
| `timeoutSeconds` | Per-command timeout (default 60) |
| `data`, `instructions` | Kind-specific data and prompt fragments |

## Command protocol

xherd runs a command's argv in the job's worktree (as the agents' user in the container), writes one JSON object to its stdin — `{command, input, settings, secrets, job}` — and reads one JSON value from stdout. stderr goes to the log with secrets redacted. A non-zero exit or output of the wrong shape is a failure of that call; xherd logs it and carries on (a failed PR poll never blocks a job).

A host plugin answers these commands; the built-in `github` plugin implements them in Rust through `gh`, the built-in `gitlab` plugin through `glab api` (GitLab's REST API; merge requests, their approvals, the head pipeline's jobs and discussions), and an external plugin answers them through the protocol. Which plugin serves a job is decided by the host of its remote: the provider on its row in Settings → Git access, else the plugin whose `data.git` `hosts` claim the name, else `github`. The built-in `bitbucket` has git access only and answers these commands with an error saying so:

| Command | Input | Answer |
|---|---|---|
| `pr-for-branch` | `{branch, worktree}` | `{url}` or `null` |
| `pr-status`, `pr-checks` | the PR | `pr-status`: `{state, mergeable?, base?, title?, body?, reviewers?: [{name, state}]}` (`title` and `body` are the PR's current title and description; when present xherd pulls host edits into the job's `pr.md` while the job is watching, and a missing or `null` value means the host did not say, while an empty one is never written to `pr.md` but can still count as a host edit; review state `pending`, `approved`, `changes-requested`, `commented` or `dismissed`); `pr-checks`: `[{name, bucket, workflow?, link?}]`. The parsers are `parse_status` and `parse_checks` in `crates/xherd-plugin/src/host.rs`. When `mergeable` is missing or unknown, xherd fetches `origin` in the worktree and tries the merge into `origin/<base>` itself (`git merge-tree`, nothing in the worktree changes) |
| `pr-check-log` | `{url, check, worktree}` (`check` is a failing entry of `pr-checks`) | `{log}` (the raw log text; xherd keeps its last 200 lines / 32 KiB and wraps it as untrusted) or `null` when there is none. Optional: a plugin without it gives no log |
| `pr-comments` | the PR | Comments with ids of the form `<kind>:<id>` |
| `pr-reply` | a comment and text | Posts the reply. xherd appends its marker so its own replies are recognised |
| `pr-template` | the worktree | The repository's pull request templates |

Treat the shapes in `host.rs` as the contract; this table is a summary.

A host plugin also declares its git access in `data.git` (the built-in `github`, `gitlab` and `bitbucket` do; the reading code is `crates/xherd-plugin/src/git.rs`). A host in Settings → Git access is bound to a provider (the `provider` field, a plugin name; empty = the first provider claiming its name) and, with the credential `provider`, takes these from it:

- `hosts`: host names it claims (`github.com`, `*gitlab*`; `*` matches any run of characters). They decide the token user and which provider's API checks the doctor uses for a host.
- `credential`: `helper` (the git credential helper, e.g. `!gh auth git-credential`; absent for a provider with no CLI, whose token xherd keeps) and `tokenUser` (the name git sends with a token; a host no provider claims gets `x-access-token`).
- `login`: the browser login argv; `{host}` is replaced. Without it the host takes a pasted token.
- `api`: the doctor's API checks: `base` (`{host}` is replaced; https only), `user` (`path`, optionally `scopesHeader` + `requireScope`, and optionally `account`), and optionally `repo` (`path` with `{path}`, `ssoHeader`, and the `onSso` / `onNotFound` verdicts: a `detail` and a `fix`, which may use `{url}`).
- `api.user.account`: where the `user` call's JSON answer keeps the account, so Git access can prefill the commit identity: `login` (a top-level field name), `name` and `email` (lists of field names, the first non-empty string wins), and optionally `emailFallback`, used when every `email` field is empty, whose `{field}` placeholders (`a-z` and `_`) are replaced by top-level string or number fields. The built-in `github` declares `{"login": "login", "name": ["name"], "email": ["email"], "emailFallback": "{id}+{login}@users.noreply.github.com"}`, the built-in `gitlab` `{"login": "username", "name": ["name"], "email": ["commit_email", "public_email", "email"]}`.

**Implicit rows.** A host plugin that is on and has a credential `helper` gives Git access a row for each name in its `hosts` without a `*` (the built-in `github`: `github.com`), credential `provider`, HTTPS and SSH. The doctor uses it like a saved row, and so does the managed gitconfig in the container; natively it is left out of the managed gitconfig (which the user's own `~/.gitconfig` includes, so it would override the user's own credential helper for that host), and a saved row is needed for xherd to set the helper there. It is never written to `config.json`; `GET /git/hosts` lists it with `from` set to the plugin's name. A row the user saved for the same host replaces it, and switching the plugin off removes it. A pattern such as `*gitlab*` gives none.

Values end up in a git config file and on command lines, so a control character anywhere is refused when the manifest is read. Transport (SSH, known hosts, token storage, the managed gitconfig) stays in xherd. A plugin's options page (Settings → Plugins) lists the hosts that use it.

## Issue trackers (`data.tracker`)

A `tracker` plugin says how text in the UI becomes a link to the ticket, how to read a ticket, and how to post a comment you wrote. Jobs never call a tracker, and xherd posts nothing by itself.

```json
"settings": [{ "key": "baseUrl", "label": "Jira site", "required": true }],
"data": { "tracker": { "links": [
  { "pattern": "\\b[A-Z][A-Z0-9]{1,9}-\\d+\\b", "url": "{baseUrl}/browse/{0}" }
] } }
```

`pattern` is a regular expression run in the browser over job-written text and the ticket key on the job page (outside code and existing links). `url` is `https://…` or starts with `{baseUrl}` (the plugin's `baseUrl` setting, https only; a rule whose base URL is missing is left out); `{0}` is the match and `{1}`…`{9}` its groups, percent-encoded. A manifest is refused when a pattern does not compile with the linear-time `regex` crate (no backreferences or lookaround), is over 200 characters, or repeats a repeated group (`(a+)+`), and when a URL uses a group the pattern lacks. The built-in `jira` (`PAY-412`), `github-issues` (`owner/repo#12`) and `gitlab-issues` (`group/project#12`, `baseUrl` default `https://gitlab.com`) use it. Having no tracker is allowed.

A tracker can also read the job's ticket, shown in the job page's **Ticket** tab (title, state, description and comments, oldest first; reading never posts anything). Two more fields in `data.tracker` say which tickets it reads: `key`, a regular expression with exactly one group whose match is the issue reference (`^(?:GH-)?(\\d+)$` turns `GH-12` or `12` into `12`; the reference must be a plain name, since it ends up in a command line), `url`, a regular expression over a whole issue URL with exactly one group, the issue reference (it may start with `{baseUrl}`, the plugin's setting, matched literally; without that setting such a pattern reads nothing), and `hosts`, the git host names it serves (`github.com`, `*gitlab*`). A job's ticket that is a URL goes to the first enabled tracker whose `url` reads it, and that reference gives the job's key (`#12` for a number, else the reference upper-cased), which starts its branch name. A key goes to the enabled tracker that serves the host of the worktree's `origin` and reads the key, then to one that serves any host. Built in: `jira` reads `{baseUrl}/browse/<KEY>`, `github-issues` `https://github.com/<owner>/<repo>/issues/<n>` (keys `12`, `#12`, `GH-12`), `gitlab-issues` `https://<host>/<group…>/<project>/-/issues/<n>` (keys `12`, `#12`, `GL-12`). For a URL, `github-issues` adds `-R <host>/<owner>/<repo>` and `gitlab-issues` uses the URL's host and project instead of the worktree's `origin`; the token kept for the remote's host is only used when the URL is on that host. The built-in `github-issues` runs `gh issue view <n> --json title,body,state,url,author,comments`; `gitlab-issues` runs `glab api` on `projects/<path>/issues/<n>` and its notes (system notes left out). Both use the plugin's `gh` / `glab` and `token` settings or, without a token, the one kept for the remote's host in Settings → Git access. `jira` reads through Atlassian's CLI: `acli jira workitem view <KEY> --json --fields summary,status,description,reporter` and `acli jira workitem comment list --key <KEY> --json --paginate`, using `acli`'s own login (`acli jira auth login --web`, status `acli jira auth status`; the plugin has the usual Log in button and an optional `login` check) and the plugin's `acli` setting. Its description and comments are Atlassian Document Format, which xherd turns into Markdown (headings, lists, links, code, quotes, tables, mentions; an unknown node keeps its text). The ticket's link is `<baseUrl>/browse/<KEY>` from the plugin's `baseUrl` setting (the `self` URL in the output is an internal Atlassian host). The container install of `acli` downloads Atlassian's binary into `~/.local/bin`; natively the instructions are shown (Homebrew on macOS).

**Posting a summary.** When a pull request is open, the job page offers to post a summary on the ticket (only if an enabled tracker reads it and nothing was posted; "Not now" is remembered in the browser), and the packs do not touch tickets at all: the built-in ship prompt only writes `pr.md`, which becomes the PR body. The Ticket tab can post a short summary of what the coding agent did as a comment (R-308: only the user's accept posts anything). *Draft a summary* asks xherd for a draft built from the job's finished tasks, commits and pull request (`xherd_core::ticket::summary`, no model, no ticket text in it); the user reads and edits it, and *Post to the ticket* sends exactly that text (`POST /jobs/{id}/ticket-comment`, at most 10 000 characters, no control characters). The built-in trackers run `gh issue comment <n> --body <text>`, `glab api -X POST projects/<path>/issues/<n>/notes -f body=<text>` (both add xherd's hidden marker `<!-- xherd -->`) and `acli jira workitem comment create --key <KEY> --body <text>`; the text is one argument, never through a shell. An external tracker answers `ticket-comment` (stdin `{command, input: {key, issue, url, body, worktree}}`, `url` null for a ticket given as a key; no output needed). The post is logged as the event `ticket-comment` with its length, not its text. Jira takes plain text here: how it handles newlines in `--body` is unchecked.

An external tracker answers the command `ticket-get` (stdin `{command, input: {key, issue, url, worktree}}`, stdout `{title, body?, state?, url?, author?, comments?: [{id, kind, author, body, url?, createdAt?}]}`). Ticket and comment text is written by other people: the UI renders it through the sanitiser, and anything that hands it to a job must wrap it as untrusted (R-1201).

## Herd view plugins

A `view` plugin adds a layout to the Herd page: a web page of your own, drawn with any tools you like, that receives the jobs and can open one. Each enabled view plugin is a choice in the Herd's **Layout** switch after the built-in ones (*List*, *By stage*), labelled with the manifest's `label` (else its name), chosen in the URL as `?layout=plugin:<name>`. Switch it off in Settings → Plugins (**Herd views**) to remove it; having none is fine.

```json
{
  "name": "my-view",
  "kind": "view",
  "version": "0.1.0",
  "label": "My view",
  "description": "Jobs as a timeline.",
  "data": { "view": { "entry": "index.html" } }
}
```

A view plugin is **files only**: a manifest with `commands`, `hooks`, `checks`, `requires`, `login`, `build` or `instructions` is refused. `data.view.entry` is the page to show, a relative `.html` path inside the folder. Nothing of a view runs in the daemon.

**Files.** The daemon serves the plugin's folder at `/api/v1/plugins/<name>/view/<path>` (only while the plugin is on; no login needed, so put nothing private in it: every file there is served, the manifest included). Paths are plain: no `..`, no hidden files or folders (a segment starting with `.`), nothing that resolves outside the folder through a symlink, at most 16 MiB per file. The type comes from the extension (`html`, `js`/`mjs`, `css`, `json`, `map`, `svg`, `png`, `jpg`/`jpeg`, `gif`, `webp`, `ico`, `woff`/`woff2`, `ttf`, `txt`; anything else is `application/octet-stream`).

**The sandbox.** The Herd page shows the entry in an `<iframe sandbox="allow-scripts">`, and every view file is also served with a `Content-Security-Policy` that starts with `sandbox allow-scripts`, so the page has an opaque origin even when opened in a tab of its own. It cannot read xherd's API, cookies or storage, and the policy allows:

| Allowed | Not allowed |
|---|---|
| Scripts, styles, images and fonts from the plugin's own files and the view kit (by URL path, so not from the rest of `/api/v1/`) | Inline `<script>` and `on…=` attributes, `eval`, scripts from anywhere else |
| Inline `style` attributes and `<style>`, `data:` images | `fetch`, XHR, WebSocket, EventSource (`connect-src 'none'`) |
| Messages to and from the Herd page (below) | Forms, nested frames, workers, `<base>`, `localStorage` and cookies (opaque origin), opening windows or navigating the Herd page |

So a view gets its data only by message, and does what it shows with the DOM. One thing no policy stops: a view can navigate its own frame to another site, and take the data it was given along in the URL. Install only views you trust with your jobs' names, branches, repository folder names and ticket and PR links. After any new page loads in the frame the Herd page sends nothing until that page says `ready` again. Job fields (names, branches, tickets) are written by people and jobs: draw them as text (`textContent`), never as HTML.

**Protocol v1.** Every message is a plain object with `xherdView: 1` and a `kind`. The view sends `{kind: "ready"}` once it listens; from then on the Herd page sends `{kind: "data", agents, savedAgents, flows, theme}` after each change (jobs, saved agents, flows or the visible theme). The field is still called `agents` and holds the jobs: protocol v1 is unchanged, so views written before jobs and saved agents existed keep working. The view may send `{kind: "open", agentId}` to open that job's page, or `{kind: "open-agent", name}` to open a saved agent's page; anything else, and an `open` of an unknown job or agent, is ignored. `savedAgents` and `open-agent` are additions: a view that ignores them keeps working, and one run on an older xherd sees no `savedAgents`. The page accepts messages only from the frame's window with the origin `null`, and posts to that window only.

`theme` is `light` or `dark`. `flows` are the packs' flows (`{pack, flow, stages: [{id, role, class, gate}]}`, as in `GET /state`). `jobs` holds every job (finished ones too, unfiltered) as a `ViewAgent`, and nothing else of it: no prompts, messages, question texts, documents, comments or paths.

| Field | Meaning |
|---|---|
| `id`, `name` | The job's id (for `open`) and name |
| `status`, `statusSince` | `queued`, `running`, `waiting-input`, `blocked`, `idle`, `parked`, `paused`, `watching`, `done`, `cancelled`, `error`; since when (ms) |
| `createdAt`, `lastActivity` | Times in ms since the epoch |
| `repo`, `branch` | The repository's folder name, the branch |
| `ticket` | `{key?, url?}` when it has one |
| `runtime`, `flow`, `stage` | When known |
| `stageName`, `waitsOn` | The current stage's label, and what its open gate waits on (document names, a commit id, a count) |
| `gate` | The open gate's kind only (`docs`, `commit`, `question`) |
| `needsYou` | Whether it waits for the user |
| `agent` | The name of the saved agent running its current stage; left out for a job with none |
| `hue` | The job's colour as a CSS `hsl(…)`, the one the rest of the UI uses |
| `prUrl`, `prState`, `prCi` | The pull request, its state and checks, when there is one |

A field with no value is left out. `savedAgents` holds every saved agent, archived ones too, as a `ViewSavedAgent` and nothing else of it (never its instructions, memory, skills, budgets or paths):

| Field | Meaning |
|---|---|
| `id`, `name`, `description`, `version` | The agent and its current version |
| `runtime` | Its runtime |
| `status` | `needs-you`, `working`, `idle` or `archived`, as on the Agents page |
| `archived` | Whether it is archived |
| `liveJobs`, `maxLiveJobs` | Live jobs against its limit |
| `tokensToday` | Tokens counted today for its jobs |
| `jobs` | Ids of the jobs in `agents` that use it |

A field with no value is left out. `gate` may also be `pr-triage` or `pr-replies` (pull request comment rounds).

**Short agent names.** A saved agent that comes from a [workflow plugin](#workflow-plugins-kind-flow) is named `<plugin>-<agent>` (`acme-sdd-architect`). Two fields give views the short name, so a layout need not cut the prefix itself: `agentLabel` on a job (the label of the job's current agent, left out with `agent`) and `label` on a saved agent (`architect`). `agent` and `name` stay the full names, and `open-agent` takes the full `name`. Draw the label and open by the name. Protocol v1 is unchanged: a view that ignores them keeps working.

**The view kit.** Two files at `/api/v1/view-kit/` save writing the protocol and the styles yourself:

- `xherd-view.js`, a classic script that defines the global `xherdView`: `xherdView.onData(cb)` calls `cb({agents, savedAgents, flows, theme})` for every `data` message (a callback added after the first message gets the last one at once), `xherdView.open(agentId)` asks to open a job, `xherdView.openAgent(name)` a saved agent. It says `ready` when it loads and sets `data-theme` on `<html>` before each callback. Load it before your own scripts.
- `xherd.css`, xherd's design tokens and component classes (`app.css`), which follow `data-theme`, so the view matches the UI in both themes.

Reference them by absolute path (`/api/v1/view-kit/xherd-view.js`); your own files by relative path.

**Example.** The built-in `herd-tiles` ([`plugins/herd-tiles`](../../plugins/herd-tiles)) is a whole view in plain HTML, CSS and JavaScript with no build step, about 150 lines: copy its folder to start.

```html
<link rel="stylesheet" href="/api/v1/view-kit/xherd.css">
<link rel="stylesheet" href="tiles.css">
…
<script src="/api/v1/view-kit/xherd-view.js"></script>
<script src="tiles.js"></script>
```

```js
xherdView.onData(function (d) {
  root.replaceChildren();
  d.jobs.forEach(function (a) {
    var b = document.createElement('button');
    b.textContent = a.name;
    b.onclick = function () { xherdView.open(a.id); };
    root.appendChild(b);
  });
});
```

**With Vite and Svelte** (or any bundler): build a static page, and make it fit the policy. In `vite.config.js` set `base: './'` (the files are served under the plugin's path) and `build: { modulePreload: false }` (Vite's preload helper uses `fetch`, which is blocked). In `index.html` load the kit by absolute URL, as a plain script, before your module:

```html
<link rel="stylesheet" href="/api/v1/view-kit/xherd.css">
<script src="/api/v1/view-kit/xherd-view.js"></script>
<div id="app"></div>
<script type="module" src="/src/main.js"></script>
```

```svelte
<script>
  let jobs = $state([]);
  window.xherdView.onData((d) => (jobs = d.jobs));
</script>
{#each jobs as a (a.id)}
  <button onclick={() => window.xherdView.open(a.id)}>{a.name}</button>
{/each}
```

`vite build` then gives `dist/` with `index.html` and `assets/` (Vite warns that the kit's URLs do not exist at build time; that is expected). The plugin folder is the contents of `dist/` plus `xherd-plugin.json` with `"entry": "index.html"`. `vite dev` does not work as a view (its client uses inline scripts and a WebSocket): build, copy the folder to `<data root>/plugins/<name>/` and restart the daemon. After a later build, reloading the Herd page is enough natively (files are served with `no-cache`); in the container the daemon serves a copy made at start, so restart it again.

## Workflow plugins (kind `flow`)

A `flow` plugin brings a whole method: a [flow pack](flow-packs.md) (stages, gates, prompts), the saved agents that work its stages, and which agent starts on which stage. Install it like any plugin ([External plugins](#external-plugins)); after the restart, jobs can pick its pack and flows, and its agents are on the Agents page.

A flow plugin is **files only** but for `requires`: a manifest with `commands`, `hooks`, `checks`, `login`, `build` or `instructions` is refused. `requires` has the same shape and rules as in other plugins (see [Tools a plugin needs](#tools-a-plugin-needs-requires)): a check `requires:<name>` in Setup and on the plugin's card, `optional`, native `instructions` per OS and a container `install`. Native xherd never installs anything on the host. Use it for a command-line tool a stage of the pack calls, so a missing one shows up before a job reaches that stage. Layout (the plugin is the repository root, or the folder `--path` names):

```text
acme-sdd/
├── xherd-plugin.json      # kind: flow, data.flow
├── agents.json            # optional: saved agents, the shape of GET /agents/export
└── pack/
    ├── xherd-flow.yaml    # the pack; its name is the plugin's name
    ├── FORMAT.md          # optional, {{format}} in prompts
    └── commands/*.md      # one prompt per command the pack calls
```

```json
{
  "name": "acme-sdd",
  "kind": "flow",
  "version": "1.2.0",
  "label": "Acme SDD",
  "description": "Brief, design and plan before code, one agent per stage.",
  "data": {
    "flow": {
      "pack": "pack",
      "agents": "agents.json",
      "assignments": {
        "feature": {
          "brief":     { "agent": "analyst" },
          "design":    { "agent": "architect", "human": true },
          "plan":      { "agent": "planner" },
          "implement": { "agent": "coder" },
          "review":    { "agent": "reviewer" }
        }
      }
    }
  }
}
```

| Field | Meaning |
|---|---|
| `pack` | Required. Relative folder with `xherd-flow.yaml` (plain relative path, nothing outside the plugin folder) |
| `agents` | Optional. Relative path of the agents file. Without it the plugin ships no agents |
| `assignments` | Optional. Flow → stage → `{agent, human?}`: the default assignments, written when the plugin is installed. `agent` is the name in `agents.json` without the prefix; `human: true` makes that stage's gate always wait for the user. A stage with no entry keeps the stage before's agent |

**Agents.** Each agent of `agents.json` is saved as `<plugin>-<name>` with `"source": "<plugin>"`; the UI shows `name` without the prefix on job pages, the Board, the Inbox, the Herd and the Time page, and the full name where you configure agents (Agents page, Flows page, CLI, API). All agents assigned to one flow must share a runtime (`mixed_runtime`). Skills are not shipped inside plugins: an agent's `skills` name skills of your library. A saved name over the length limit or a permission mode `all` outside the container is refused at preview.

**Preview.** *Add plugin* and `xherd plugin install` add a flow section to the preview: the pack's flows and stages, each agent with its state (`new`, `unchanged`, `overwritten`, `reclaimed` for one a removed plugin left behind, `taken` when a saved agent of yours has that name), fields that widen what the agent may do (`risky`), problems with it, agents the new version drops (`archived`), the assignment changes, the files that will be written per runtime and the job that uses the pack. A manifest or pack that breaks a rule is refused as `bad_manifest` with the reason. Installing refuses with `name_taken` when a saved agent of yours has the name of one of the plugin's, and nothing is written.

**Install, update, remove.** Each one changes the plugin's folder, its record, its agents and its assignments together, or none of them.

- *Install*: new agents start at version 1; the default assignments are written. The pack loads after the restart; until then its jobs cannot be created.
- *Update*: an agent whose content changed gets a new version and the others stay; agents the new version drops are archived (never deleted); the default assignments are written again, replacing the pack's rows, so edit assignments on the Flows page after an update only if you accept that. A job created before keeps its snapshot of the agents.
- *Remove*: the pack's files are removed from each runtime's command folder (a file you edited stays, listed as obsolete in Setup), the pack's assignments go, and the agents **stay** (still marked with their `source`) so your jobs and history keep their names.
- Update and remove are refused with `plugin_in_use` while a job that has not ended (a paused one counts) uses the pack; finished jobs of a removed pack still open.

**Rules for the pack** (install paths, reserved names, prompts for every command) are in [Flow packs → Plugin packs](flow-packs.md#plugin-packs); they are checked at preview, at load and before every write, so a plugin cannot write outside its own command folder. Review a plugin's prompts before installing it: they run with your jobs' permissions, and its agents' `instructions` and `permissionMode` too.

A job uses the plugin's flow with `xherd new --pack acme-sdd --flow feature`, `"pack": "acme-sdd"` in `POST /jobs`, or *acme-sdd / feature* in the New job form.

## Tools a plugin needs (`requires`)

Any plugin can list the command-line tools it needs:

```json
"requires": [{
  "name": "glab",
  "check": ["glab", "--version"],
  "optional": true,
  "install": ["sh", "-c", "…"],
  "instructions": { "macos": "brew install glab", "linux": "See https://…", "any": "See https://…" }
}]
```

Each entry is a check named `requires:<name>` (`check` defaults to `command -v <name>`; `optional` means a missing tool is reported but never blocks). When it fails, the container offers the `install` argv from the UI, run in a terminal into the agents' home (the same session as plugin logins); a native run shows the `instructions` for its OS (`macos`, `linux`, else `any`) and never installs anything on the host (R-653). `install` must name a program on `PATH` (no `./` script), `name` is a plain word, and a control character anywhere is refused. The built-in `github` (`gh`) and `gitlab` (`glab`) use it, as do `jira` (`acli`), the version managers and the four runtimes (`claude`, `opencode`, `codex`, `pi`). The container image carries `gh`, `glab` and the version managers; the runtimes are not in it. A requirement may pin what xherd installs: `version` (exact; also the minimum, a probe that reports an older version triggers an install) and `sha256` (`{"x86_64": "<64 hex>", "aarch64": "<64 hex>"}`, the digest of the vendor binary or archive per architecture). The `install` argv for such an entry is a `sh -c` snippet with no literal version: it reads `XHERD_INSTALL_VERSION`, `XHERD_INSTALL_ARCH` and `XHERD_INSTALL_SHA256` from its environment, downloads the vendor's standalone binary, checks the digest and puts it in the agents' home (`~/.local/bin` or the vendor's own folder under `$HOME`; `/usr/local` is not theirs to write). The same variables are set for the manual install from the UI. A built-in runtime plugin with `version` is installed **automatically** in the container: at daemon start and when it is switched on, as the agents' user, one install per tool, 15 minutes at most, no retry loop; see [Docker](../user/docker.md#runtime-installs). Until it ends the plugin's check says *Installing…*, and `POST /jobs` for that runtime answers `runtime_missing`. A test keeps every runtime's pin and per-architecture digest present. Natively xherd shows the instructions and installs nothing. For an external plugin, the install preview shows what it will run ([External plugins](#external-plugins)).

## Toolchain plugins

A toolchain plugin's `data.toolchain` lists tools. For each: which version files to read (each with a format from a fixed set: `plain`, `sdkmanrc`, `pyproject`, `go-mod`, `rust-toolchain` and `package-manager`), a `resolve` argv that prints the directory to put on `PATH` when the version is installed, an `install` argv, an optional `list` argv (one installable version per line on stdout, best first; fills the version dropdown on the plugin's page in Settings → Plugins, container only), and the environment to set. `{v}` is the version, `{bin}` and `{home}` the directories. The `package-manager` format reads the `packageManager` field of a `package.json` (`pnpm@9.12.0`, an integrity suffix after `+` is dropped) and counts only when the name before `@` equals the version file's `key`, so a project's `pnpm` pin never sets the `yarn` version. A plugin's tools go on `PATH` in the order it lists them, the first one first: the built-in `nvm` lists `pnpm`, `yarn`, `bun` and `typescript` before `node`. Commands are shell snippets that take the version as `"$1"`. The first plugin that claims a tool wins. The resolved directories and variables of all tools are also written to `.xherd/toolchain.env` (POSIX `sh`, values quoted), which the runtime's shells load through `BASH_ENV`/`ENV` and `verify:` sources before its command, so a tool's `resolve` output must be a plain directory. Installing happens only in the container. An optional `installed` argv lists the versions already there, one per line (local commands only, so it runs natively too): the plugin's options page and the Welcome card show them. The version managers also declare themselves with `requires` (above), so a missing manager shows install instructions.

## Runtime plugins

A runtime plugin's `data.terminal` says how to run an agent CLI in tmux:

- `launch`: the argv.
- `permissionModes`: for each of `ask`, `edits`, `auto`, `all`, the explicit flags: a list of arguments, or `{"args": [...], "env": {...}}` for a runtime that reads its permissions from the environment (xherd starts it through `env K=V`). `ask` and `edits` are required and nothing else is allowed, so a mode can never be a free-form string.
- `hooks`: the file the runtime reads hooks from and a map from its events to xherd's (`session-start`, `user-prompt-submit`, `post-tool-use`, `notification`, `stop`). `format` says how it is written: `claude-settings` (default: a JSON settings file whose `hooks` map runs `xherd hook`; the user's entries are kept), `codex-hooks` (the same `hooks` map without a `permissions` block, e.g. `.codex/hooks.json`) or `pi-extension` (a JavaScript extension owned by xherd, `.pi/extensions/xherd.js`; its events are `session_start`, `input`, `before_agent_start`, `tool_execution_end`, `ui_prompt_start` and `agent_settled`; the permission modes pass `XHERD_PI_MODE` to it: `ask` confirms edits, writes, shell commands and paths outside the worktree, `edits` confirms shell commands and outside paths, `auto` only outside paths, `all` nothing; xherd's own calls are never asked about. Pi has no sandbox, so this is a gate, not a boundary) or `opencode-plugin` (a JavaScript plugin owned by xherd, e.g. `.opencode/plugin/xherd.js`; its events are `start`, `chat.message`, `tool.execute.after`, `permission.asked`, `question.asked`, `permission.replied`, `question.replied`, `session.idle`; it also allows the XAP calls and the command folder in opencode's permissions). `also` lists more files written for the same events, each with its own `file` and `format`: opencode 2 has another plugin API than opencode 1, so the built-in `opencode` writes `.opencode/plugin/xherd.js` (`opencode-plugin`, read by 1) and `.opencode/plugins/xherd/index.js` (`opencode-plugin-v2`, read by 2; 1 does not look in a plugin's folder). Either way the files are kept out of git.
- `promptArgs`: launch arguments that give a new session its first prompt (`{prompt}` once), for a runtime whose input is not ready when its start hook fires. Without them xherd types the prompt at `session-start`.
- `trust`: where the runtime remembers trusted folders, so xherd can trust each new worktree: `file`, the `projects` map and the `key` set in a folder's entry, to `value` (default `true`); `format` is `json` (default) or `toml` (edited in place, comments kept: Codex's `[projects."<path>"] trust_level = "trusted"`).
- `chat`: optional; gives the runtime a Chat view. `source: "transcript"` follows the session transcript found through `resume` (so `resume.transcripts` and `resume.file` are required) and `format` is `claude-jsonl` (Claude Code) or `codex-jsonl` (a Codex rollout, found through `resume.transcripts` the same way; it maps messages, shell and patch calls with their output, the plan and compaction, and skips injected context, developer messages, reasoning and duplicated event records); `testedVersions` lists the CLI versions it was checked against. Lines xherd cannot read are counted, never shown. The plugin's entry in `GET /state` then has `chat: true` and the pack's `slashCommands`. For permission cards the hook map sends the runtime's permission event to `permission-request` (Claude Code: `"PermissionRequest": "permission-request"`), which runs the blocking `xherd permission-request`. A runtime with no blocking permission hook (Codex) has no cards: when its screen shows an approval prompt, the chat shows one *needs the terminal* notice per prompt.
- `resume` and `usage`: how to continue the last conversation (`args` with `{session}`), where its transcript is, and how to count tokens in it (for budgets). The transcript is a file (`transcripts` folder + `file` name, which may hold one `*`, `depth` folders down: 1 by default, Codex's `<year>/<month>/<day>` is 3) or what an `export` command writes, `{session}` once: on stdout, or into `{file}` (a path xherd picks in the worktree's `.xherd/`) when a pipe is not reliable. `promptEnv` (variables with `{prompt}` and `{session}`) gives a continued session its first prompt when the runtime ignores `promptArgs` then; `resume.promptArgs` (`{prompt}` once, after `args`) does it on the launch line instead (`codex resume <id> <prompt>`). `usage.fields` names a counter in each record, or a JSON pointer inside it (`/cache/write`); a transcript that is one JSON document is read as a single record.
- `limitPatterns` and `limitReset`: optional; how xherd sees that the runtime's usage limit was reached. `limitPatterns` are regexes matched against the screen; `limitReset` is `{"pattern": …, "format": …}` where the pattern's first group is the reset time and `format` is `clock12` (`3pm`), `clock24` (`15:30`), `epoch` or `duration`. Without a reset time the job retries after `limitRetryMinutes`. The regexes are compiled when the manifest loads; a bad one refuses the plugin.
- `modelArgs`: launch arguments that choose the model, `{model}` once (`["--model", "{model}"]`); they go after the permission mode's flags, so resumed and fresh sessions keep the model. Without them jobs of the runtime cannot choose a model. `models` gives the UI its suggestions, in one of two forms: a fixed list, `[{"id": "sonnet", "label": "Sonnet (latest)", "tier": "medium"}]` (`label` and `tier` optional, `tier` shown as is; use `high`, `medium`, `low`), or a command, `{"command": "opencode models"}`, run with `sh -c` as the agents' user (so pipes, `grep`, `jq`, `awk` work; 30 s limit) that prints one model per line as `id`, `id<TAB>label` or `id<TAB>label<TAB>tier` (odd ids are skipped, at most 500). Codex's is `codex debug models | jq -r '…'`. A command that fails gives no suggestions and its reason; either way they are only suggestions, any plain model name can be typed. `models` needs `modelArgs`.
- `tierModels`: optional; the model each [model tier](../user/guide.md#models-and-tiers) of an agent means on this runtime, `{"high": "opus", "medium": "sonnet", "low": "haiku"}`. Keys are only `high`, `medium`, `low`, values plain model names, and it needs `modelArgs`. A tier left out falls through to the repo profile's model, Settings' or the runtime's own. The user can replace each in the runtime's options.
- `skills`: where the runtime reads a project's skills, `{"dir": ".claude/skills", "format": "skill"}`. `dir` is relative to the worktree (plain parts, no `..`); `skill` puts each skill in `<dir>/<name>/` with its `SKILL.md` and files. At job creation xherd copies the skills of the job's agent there, with a `.gitignore` holding `*` in each folder (so `git status` and `git add -A` never see them, and the main checkout is untouched); a skill whose folder the repository already has is skipped. A runtime without `skills` skips them all, and the job page says so. The built-ins use `.claude/skills` (Claude Code), `.opencode/skills` (opencode) and `.agents/skills` (Codex), each checked against the runtime, with the `.gitignore` in place.
- `acp` (a sibling of `data.terminal`, in `data.acp`): optional; makes the runtime drivable over the Agent Client Protocol, as a chat with no terminal. `command` is the agent's argv (`["opencode", "acp"]`; xherd runs it in the job's worktree as the agents' user, speaks JSON-RPC over its stdio and offers no file-system or terminal capabilities, so the agent uses its own tools). `permissionModes` maps the same mode names as `data.terminal` (each one must also be there) to `{args, env}` added to the command; the built-in `opencode` sets `OPENCODE_PERMISSION`. A prompt is a `session/prompt`; the end of the prompt is the job's `stop`; `session/request_permission` becomes a permission card (chat, Inbox, phones) with the agent's own options. A saved session is reopened with `session/load` when the agent offers it, else a new session starts from `memory.md`. xherd writes no hook file for an ACP job. `data.terminal` stays required: it holds the modes, resume and check data. The plugin's entry in `GET /state` has `acp: true`, which is what New job's *Driver* select looks at. No `acp` entry means no ACP support (`acp_unavailable`).
- `check`: how to run the runtime once, headless and read-only, to answer a question (TODO conditions). `argv` holds `{prompt}` and `{system}` once each; `modelArgs` (with `{model}`) are added when a model is chosen. List only tools that cannot change anything: xherd relies on it. The run must end with a line `XHERD_RESULT {"met": true, "summary": "…"}`. A runtime without `check` cannot check conditions.

Claude Code, opencode, Codex and Pi are built in. A job's runtime is chosen when it is created (`xherd new --runtime`, the New job form, a repo profile's `runtime`, else the `defaultRuntime` setting) and stays the same for its whole life. The pack must have commands for it (`install.<runtime>` in `xherd-flow.yaml`).

## Model provider plugins (kind `provider`)

A provider plugin says how to point a runtime at another model endpoint (a gateway, OpenRouter, a company proxy). It holds no values and no code: it declares the fields a connection asks for and, for each runtime it supports, the environment variables and launch arguments to set. The user saves a *connection* (a name, the provider and its values) in Settings → Model providers or with `xherd provider add`, and a saved agent names it. See [Model providers](../user/guide.md#model-providers).

```json
{
  "name": "openrouter", "kind": "provider", "version": "0.1.0", "label": "OpenRouter",
  "data": {
    "fields": [
      { "id": "apiKey", "label": "API key", "secret": true, "required": true },
      { "id": "baseUrl", "label": "Base URL", "default": "https://openrouter.ai/api", "url": true }
    ],
    "runtimes": {
      "claude-code": {
        "env": { "ANTHROPIC_BASE_URL": "{baseUrl}", "ANTHROPIC_AUTH_TOKEN": "{apiKey}", "ANTHROPIC_API_KEY": "" },
        "modelEnv": ["ANTHROPIC_DEFAULT_SONNET_MODEL", "ANTHROPIC_DEFAULT_OPUS_MODEL", "ANTHROPIC_DEFAULT_HAIKU_MODEL"],
        "models": [],
        "notes": "Name the model as OpenRouter does."
      }
    }
  }
}
```

- `data.fields`: `id`, `label`, `secret` (stored only in `secrets.json`, write-only everywhere), `required`, `default` and `url` (a URL: a trailing `/` is trimmed, in the container a loopback host becomes `host.docker.internal`, and one with any `@`, as in a user or password, may not go into `args`).
- `data.runtimes.<runtime>`: a provider supports exactly the runtimes it has an entry for; an agent whose runtime has none is refused (`provider_unsupported`).
  - `env`: variable → value. `{field}` is replaced by the connection's value; an unknown placeholder is refused when the manifest loads. An empty value (`"ANTHROPIC_API_KEY": ""`) sets the variable empty, which hides one the user's own login would set. Names must match `[A-Z_][A-Z0-9_]*` and may not be `PATH`, `HOME` or `XHERD_*`.
  - `modelEnv`: variables that receive the agent's model when it has one (Claude Code has one per model slot, so all three get it).
  - `args`: arguments added at the end of the runtime's command line, with `{field}` placeholders (Codex: `["-c", "model_provider=\"xherd\""]`). A manifest whose arguments name a secret field is refused; a value with `"`, `\` or a control character is refused at spawn.
  - `jsonEnv`: variable → JSON, for a runtime that takes its config that way. `{field}` and `{model}` are replaced in keys and strings and the result is serialised, so values are escaped; other braces (`{env:X}`) stay. A name may not be in `env` or `modelEnv` too. opencode's launcher reads `LLM_PROVIDER_CONFIG` as its `provider` config.
  - `model`: the name the runtime is given in place of the agent's model (`"xherd/{model}"`). An entry with one needs a model: a job or agent without it is refused (`model_required`). `{model}` in `jsonEnv` requires this template.
  - `models`: suggestions for the agent form, in the same forms as a runtime's `models`; they replace the runtime's own list for an agent that uses the provider. Any name can still be typed.
  - `notes`: text shown under the Model provider select for that runtime.
  - `suggest`: how a listed model id is written for this runtime, holding `{model}` (`"openrouter/{model}"`). Without it the id is suggested as listed.
- `data.api` (optional): how to test a connection and list its models, as `GET` requests; no command or shell runs.

  ```json
  "api": {
    "headers": { "Authorization": "Bearer {apiKey}" },
    "test": "{baseUrl}/v1/key",
    "models": [{ "url": "{baseUrl}/v1/models", "items": "/data", "id": "id" }]
  }
  ```

  - `headers`: sent with every request, with `{field}` placeholders. A secret belongs here only. A value with a control character is refused.
  - `test` (optional): a URL that only checks the connection. Without it the `models` requests are the test.
  - `models`: one or more requests; `items` is a JSON pointer to the array in the answer and `id` the key that holds each entry's model id. An id that is not a valid model name is dropped.
  - A URL starts with `https://`, `http://` or the `{field}` of a `url` field, and may not name a secret field. A field that is not a `url` field may only be letters, digits and `-` when filled into a URL, so it cannot change the host.
- Delivery: at every spawn of the job's runtime (start, respawn at approval, resume, the headless export and TODO checks) xherd writes the rendered variables to a mode `0600` file outside the worktree and starts the runtime through a launcher that sources it, with `args` added to the command. Env values are quoted, so a value with `'` or `$(…)` stays literal. They never go in argv, the tmux environment, `.xherd/`, events or logs. See [Security](../user/security.md#secrets).
- External providers are installed like any plugin; the preview shows the manifest. A provider's `env` runs nothing by itself, but it decides where the agent's requests and key go: read it before installing one.

No runtime config file is edited: everything applies to that run only. What each built-in needs, and which pairs were not checked against the real service, is in the [guide](../user/guide.md#what-each-pair-needs).

## External plugins

**Install from a git URL.** Settings → Plugins → *Add plugin*, or `xherd plugin install <url> [--ref R] [--path DIR]`. xherd fetches the repository shallowly into a scratch folder and shows a preview: name, version, `url@sha`, size, what the plugin will run, a warning, whether it replaces another plugin, and a digest of its files. Installing sends back that digest; if the repository changed in between, nothing is installed. The plugin's folder (without `.git`) lands in `<data root>/plugins/<name>/` and its source is recorded, so the list shows `from url@sha`, *Update* compares the new manifest with the old one before applying, and *Remove* deletes it (optionally with its settings and secrets). The repository's root, or the folder `--path` names, must hold `xherd-plugin.json`; a GitHub `tree/<ref>/<path>` URL is understood. A plugin with a `build` step is refused, and so is an `http://` URL; private repositories use your [Git access](../user/guide.md#welcome-plugins-and-git-access). Set `XHERD_PLUGIN_INSTALL=off` to turn installing off.

**Restart needed.** Plugins load at daemon start. After an install, update or removal Settings shows *Restart xherd* (or run `xherd daemon restart`): the daemon re-executes itself, and agent sessions in tmux keep running.

**By hand.** Put the plugin's folder in `<data root>/plugins/<name>/` and restart the daemon; it is listed as *installed by hand, not pinned*. In the container the daemon copies that folder at start to one the agents' user can read, and runs the plugin's commands, checks and hooks as that user (see [Security](../user/security.md#plugins)); its own config and state folders are `~/.local/share/xherd-plugins/{config,state}/<name>` in the agents' home. The name `git` is reserved.

### Get listed

Settings → Plugins → *Available* and `xherd plugin search` show a catalogue of plugins that authors have listed. There is no central registry and no review: anyone can list a repository, so users read the preview before installing. Two ways to be listed:

- **The GitHub topic.** Add the topic `xherd-plugin` to your repository. The `github` source (on by default) searches for it. The repository is listed as one plugin at its root, unless it has an index file named `xherd-catalog.json` at the root of its default branch (format below): then each of its entries whose `url` is that same repository is listed on its own, as `<repo>/<name>` (for example `xherd-plugins/flutter`), with the repository's owner and stars. Entries for other repositories are ignored there. A missing or invalid file leaves the one repository entry.
- **An index file.** Publish a JSON file over `https://` and ask users to add its URL under *Other sources* in Settings → Plugins (the `pluginCatalogs` setting). Use it for a folder, a branch, or a host other than GitHub (several plugins in one GitHub repository only need the topic and that file at the root):

```json
{
  "xherdCatalog": 1,
  "plugins": [
    {
      "name": "forgejo-host",
      "url": "https://codeberg.org/acme/xherd-plugins",
      "path": "forgejo",
      "ref": "v1.2.0",
      "kind": "host",
      "description": "Pull requests on Forgejo"
    }
  ]
}
```

`name` and `url` are required and `url` must be `https://`. `path` (a folder in the repository, no `..`), `ref` (a branch, tag or commit), `kind` (`runtime`, `tracker`, `host`, `flow`, `notifier`, `toolchain`, `panel` or `view` or `provider`) and `description` are optional; text is cut to a short length. An entry that is not valid is skipped and counted, and a file whose `xherdCatalog` is not `1` is refused as a whole. The file is fetched anonymously (no credentials sent), at most 1 MiB, and cached for 24 hours (the daemon refreshes it in the background). *Install…* on an entry only opens the install form on it; the user still previews and installs it.
