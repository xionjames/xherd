# Using xherd

How to work with xherd once it runs. Installing it is in [Getting started](getting-started.md). Every action here exists in the web UI; most also exist in the [CLI](../reference/cli.md).

## The idea

You give xherd work: a sentence describing a change, or a ticket from your tracker. It creates a **job**: a git worktree and a branch, a coding runtime (Claude Code, opencode, Codex or Pi) in a tmux session, and a `.xherd/` folder with the job's documents. The job follows a **flow** of stages and stops at **gates**, where you read what it proposes and approve it or ask for changes. Each stage can be run by a saved **agent**, so several agents can work on one job, one stage after another. Many jobs run in parallel, and the UI shows which ones need you.

## Screens

| Screen | What it is for |
|---|---|
| **Jobs** (home) | Four compact counters in the title bar, next to *Layout* and *Pause all*, that filter (Needs you, Running, Waiting with its breakdown on hover, Done; the same in every layout; click the active one to clear it), then one list grouped *Needs you · Running · Waiting* (done jobs hidden until you ask), newest job first in each group (in *Needs you*, the one waiting longest first). Each job has a **stage track**: one pill per stage of its own flow, with the stage's name (green done, blue current, coral waits for you, grey not reached, struck through skipped) and the initials of the agent that runs it below. *Team now* on the side shows who is busy with what. *Group* switches the list to Agent or Flow; *Layout* adds *By stage* (columns by current stage, one lane per flow) and [Herd view plugins](../extend/plugins.md#herd-view-plugins). *Pause all* is the kill switch |
| **Team** | Three tabs. *Agents*: a card per saved setup that jobs start from ([below](#saved-agents)) with status, live jobs, last job, tokens today, *New agent* and *Start job*. *Flows*: which saved agent runs each stage of a workflow ([below](#agents-on-workflow-stages)). *Skills*: the library agents draw from |
| **Job page** | One job: the your-call band on top; then its name, status, agent and action buttons, with branch, runtime, model, autonomy, tools, triage reason, linked jobs and times behind **Details** (closed each time; tool permissions `all` and autonomy `important` also show beside the name); then tabs (below); it opens on the tab of the gate waiting for you, else of the current stage (Spec for spec, design and review, Tasks, Pull request for ship and PR stages), else the Terminal/Chat |
| **Board** | Every stage and task of every job as cards in Pending / In progress / Done, plus your TODOs. Swimlanes by job, saved agent, repository or workflow, filters for one job, one repository, or only what needs you |
| **Inbox** (a count in the bar, and in the browser tab's title as `(2) xherd`) | A list of notifications, each led by the job's name. *Needs you* in coral: jobs waiting at a gate once the agent has stopped there, a question (also when the job keeps running), a permission or a block, and TODOs that are due or whose check failed; only these count in the bar. Click one to open the job on the tab that holds the decision; a permission or a question card is answered in place. An item leaves when you decide. On the right (below on a narrow screen), *Approved by xherd*: the approvals xherd made for you, with their reason and files, until you mark them read (approvals of jobs that are done or cancelled count as read). *Newest first* / *Oldest first* sorts both lists and is remembered in this browser (`#/inbox`; the old `#/attention` and `#/review` redirect here) |
| **TODOs** | Reminders and condition checks (below) |
| **Time** | Job time and your time per day and ticket, cycle time, review rounds and rework |
| **Usage** | Token usage over the last 7, 30 or 90 days (UTC): the period total, daily average and today against `dailyTokenBudget`, a bar per day with the budget as a dashed line (days over it are named in each bar's tooltip and counted), and the top ten jobs and saved agents with their share; a job still present also shows its lifetime total. Per-job history starts with the version that added this page, so older days count in the totals only. `#/usage`, not on a paired device |
| **Settings** | General, Remote access, Gates & autonomy, Notifications, Open in, Git access, Model providers, Repo profiles, Backups, Storage, Plugins, About |
| **Setup checks** | What must be in place before jobs can run, each failing check with its fix |

The Jobs list can be grouped by status, agent or flow (*Group*, `?group=agent|flow`) and filtered by the counters (`?f=needs|running|waiting|done`, the same in the By stage layout). The jump box in the bar (⌘K or `/`, see [Keyboard shortcuts](#keyboard-shortcuts)) jumps to a job by name or ticket, or to a saved agent by name. The bell in the bar keeps the latest notifications.

## Keyboard shortcuts

Press `?`, or the keyboard button in the bar (hidden on phones), to see the list in the UI. Keys are written for your system: ⌘ on a Mac, Ctrl elsewhere. Single keys follow your keyboard layout (the character typed) and do nothing while you type in a field, while the terminal has focus, while a dialog is open, or with Ctrl, ⌘ or Alt held. A key that leads to a page you cannot open (a paired device, or a required setup check failing) does nothing and is not listed.

| Where | Keys | What it does |
|---|---|---|
| Anywhere | `?` | Show the keyboard shortcuts |
| | `g` then `i` `j` `b` `t` `a` `m` `s` (within 1.5 s) | Go to Inbox, Jobs, Board, TODOs, Team, Time, Settings |
| | `n` | New job |
| | `/` or ⌘K (Ctrl+K) | Find a job by name or ticket, or a saved agent by name |
| | `f` | Hint mode (below) |
| Job page | `1` … `9` | Open the n-th tab |
| | `[` `]` | Previous / next tab (no wrap-around) |
| New job | ⌘+Enter (Ctrl+Enter) | Start the job when the form is ready |
| | Escape | Leave the page (not while you type in a field or a dialog is open) |
| Dialogs | Escape | Close |
| Terminal | Shift+drag (Option+drag on a Mac) | Select text |

**Hint mode** (`f`) puts one character (a letter, then a digit) on every visible link, button, tab and form field of the screen, outside the terminal. The links of the top bar keep the same letter on every page (`i` Inbox, `j` Jobs, `b` Board, `a` Team, `t` TODOs, `m` Time, `u` Usage, `c` Setup checks, `s` Settings, `n` New job); the other targets take the remaining characters in page order, and past the 36 characters the rest get no label. Type a label to click it (a field gets the focus). Escape, a click, scrolling or changing page leave hint mode, and so do 4 seconds without a matching key.

## Welcome, plugins and git access

The **Welcome** screen opens by itself the first time, in six steps: Welcome, Plugins, Commit identity, Git access, Connect & check, Ready. Everything it sets is in Settings later.

Welcome step 2 also asks for the **tool permissions** of new jobs; `auto` is recommended, because with `edits` a job stops at each shell command that changes something.

**Plugins** (Welcome step 2 and Settings → Plugins show the same view) has two views, *Enabled* (the plugins that are on) and *Available* (installed but off), each with a count. A kind filter (agent runtimes, Git providers, issue trackers, toolchains…) and a search box by name, description or kind narrow both; with all kinds shown, cards are grouped by kind. Each card has a checkbox at its top left (only it switches the plugin; clicking elsewhere on the card does nothing), its state (Off, Ready, Not ready with the first failing check, Not logged in), *Log in* when the plugin has a login, and *Options*, which opens the plugin's settings, checks, login terminal and, for a toolchain, its versions in a dialog; the cards do not move. In Settings the open dialog is in the URL (`#/settings?tab=plugins&plugin=github`). Once an agent runtime (or a toolchain) is on, the last one cannot be switched off; Git providers and issue trackers may all be off. A first run starts with every plugin off, so enabling them one at a time is fine, and the default runtime moves to the first one you switch on. In Welcome an enabled plugin that is not logged in (Claude Code, GitHub) holds the step until you log in or switch it off. When a login ends, the checks run again. In the container an agent runtime's CLI is installed (and updated to the version xherd was checked against) by xherd itself, at start and when you switch the plugin on: its card says *Installing…* meanwhile, its check has no fix button, and a failed install shows the last lines of its output with *Session* to retry in a terminal. A job for a runtime that is still missing is refused (`runtime_missing`) with where to install it. See [Docker](docker.md#runtime-installs).

The **Available** tab of Settings → Plugins lists, after the installed plugins that are switched off, the **catalogue** plugins you have not installed (hidden when installs are off): the plugins that authors have listed, from GitHub repositories with the topic `xherd-plugin` (a repository whose root `xherd-catalog.json` lists several plugins shows each as `<repo>/<plugin>`) and from index files you add under *Other sources* (Settings → Plugins, folded under the line that says where Available lists plugins from; one `https://` URL per line). GitHub is always searched. The daemon keeps the catalogue up to date by itself: each source is fetched again after a day (15 minutes after a failure) and kept in `plugin-catalog.json`, so the list shows at once. The search box and kind filter narrow it too. Each card shows its name, owner, description, kind and stars; a source that failed says so under the list. Anyone can list a repository, so the text is third-party and only shown as plain text: *Install…* opens the install dialog on that entry and runs *Preview*, and nothing is installed until you read the preview and click *Install*. **Add from Git URL** (hidden when installs are off) installs a plugin that is not in the catalogue. `xherd plugin search` prints the same list. To install by hand, enter the URL and optionally a branch, tag or commit, *Preview* it (name, version, `url@sha`, what it will run, a warning), then *Install*. A repository with several plugins asks which one. Installed plugins say *from url@sha*; one copied in by hand says *installed by hand, not pinned*. A plugin's *Options* dialog has *Update* (shows the new version and the manifest diff before applying) and *Remove* (with a box to forget its settings). Plugins load when the daemon starts, so after any of these Settings shows **Restart xherd**; running jobs keep their sessions. The same is `xherd plugin …` and `xherd daemon restart` ([CLI](../reference/cli.md)); read [Security](security.md#plugins) first.

**Workflow plugins.** A plugin of kind `flow` brings a team's own method: its stages and prompts, and saved agents for them. *Preview* shows its flows and stages, each agent (new, unchanged, overwritten, or a name of yours that is taken, which stops the install), the settings that widen what an agent may do, the changes to stage assignments and the files it will write for each runtime. After the restart, **New job** lists its flows as *plugin / flow* beside the built-in ones; its agents appear on the Agents page marked *From plugin X*, and everywhere else (job pages, Board, Inbox, Herd, Time) under their short name. Its default stage assignments are on the Flows page, where you can change them. *Update* keeps your jobs' agent snapshots and archives agents the new version drops; *Update* and *Remove* are refused while a job that has not ended uses the plugin, and *Remove* keeps its agents. Its prompts and agents run with your jobs' permissions, so read them in the preview before installing. See [Workflow plugins](../extend/plugins.md#workflow-plugins-kind-flow).

**Git** has two parts. *Commit identity* and *Git access* are how git commits, fetches and pushes, for any host. A **Git provider** plugin (GitHub through `gh`, GitLab through `glab`) is the optional, host-specific part: pull requests, comments, logins. A provider that is on and logged in also gives git access for its own host with nothing more to set: GitHub, logged in, covers `github.com` through `gh`. Git access shows such a row marked *From the GitHub plugin*, with its check result; it is never saved, *Edit* turns it into an ordinary row you change, and a row you save for the same host replaces it. Switching the provider off removes it. When xherd runs natively, such a row is not written to xherd's gitconfig, so your own git setup for that host is left alone; save it as a row (*Edit*) if you want xherd to set its credential helper. With no provider on and no hosts, configure access by hand (an SSH key or a token per host) or switch a provider on.

![Settings, Git access](../assets/git-access.jpg)

Settings → Git access has three sub-tabs, each with a status badge (a glyph and a label, never colour alone); the open one is in the URL (`#/settings?tab=git&sub=hosts`).

- **Identity** is one table: the default name and email, and a row per owner rule. When nothing is saved, xherd fills the default from the account of the first host whose provider can say who you are (GitHub through `gh`, GitLab through `glab`) and marks it *from github.com account*; you still have to save it. Each row also has *Fill from <host> account* (a rule gets `<host>/<login>` as its owner), and the default row has *Fill from your gitconfig* when your gitconfig has another identity. When xherd runs natively and your global gitconfig already has a name and email, git uses them and the badge reads *Using your gitconfig*.
- **Hosts** is one line per host (status, protocols, where its access comes from) with one editor open at a time. The editor has *How git connects* (protocols, where the HTTPS token comes from, token, login), a folded *Advanced* (provider, username, CA bundle, remote rewrite) and a folded *Details* (repository URL, *Check access*, every finding). A host shows only its first failure, with its fix. Add a host with the input at the end of the list.
- **Your gitconfig** reads your own gitconfig once and offers what it finds as a checklist: the identity, owner rules (`includeIf "hasconfig:remote.*.url:…"`) and hosts (credential helpers, `url.<base>.insteadOf` rewrites, SSH and HTTPS). Natively it reads `~/.gitconfig` (or `$XDG_CONFIG_HOME/git/config`) with its includes. In the container it reads the file mounted read-only at `/etc/xherd/user.gitconfig` (see [Docker](docker.md)), without following includes, or text you paste in the box. *Import selected* fills the two other forms with the ticked items; nothing is saved until you save there. What xherd cannot map (signing keys, other credential helpers) is listed as skipped, and credentials in the file are never shown. The tab also says whether your gitconfig includes the file xherd writes, with a *Copy* button for the line to add.

**Setup checks** include two for the xherd command files of each agent runtime. *xherd commands installed* fails while files are missing or out of date; *Install commands* fixes it (the daemon also does it at every start). *xherd command files reviewed* fails when you have edited a command file the pack now has a new text for, or the pack no longer ships a file you have: *Review files* opens a dialog with one row per file. For an edited file choose *Keep mine* (the default; xherd stops offering that version) or *Use xherd's version* (replaces your edits); for an obsolete file choose *Remove* (default) or *Keep*. The dialog warns when a choice replaces your edits, and one button applies all rows. Nothing you edited is overwritten or deleted without that choice.

After an upgrade xherd also rewrites the hook file and push guard of jobs that are still live, so they call the new binary; your own hook entries are kept.

**Connect & check** runs the setup checks again each time you enter it, so a login done in an earlier step shows at once.

## Creating a job

**New job** (or `xherd new`) is one page. It asks, in this order, for:

- the **instructions**: what to do (optional, except with *No flow*). Drop files on the Instructions label, or paste them into the text, to attach them: each shows with its name, size and a remove button, and is checked against the [upload limits](#files-in-the-terminal) as you add it. They are stored in the job's `.xherd/uploads/` and their paths are added to the end of the first prompt, so the agent knows to read them. They are not copied into the spec or committed;
- optionally a **ticket**: an issue URL or a key (`PROJ-123`, `#12`). The form says which tracker reads it, and shows a one-line chip with the ticket's key and its title (read from the tracker; "title not available" when it cannot be read). Its key starts the branch name (`PROJ-123-refund-retry`), and it shows as a label beside the name. A URL no tracker reads is kept as a link;
- the **repository**: a path inside the workspace, or a URL, cloned once into `<workspace>/repos/<host>/<path>` and fetched before each later use. A repository given as a path is fetched from its `origin` before each job too (a failed fetch is only a hint; a repository without `origin` is left alone), and a plain local base branch (`main`) is fast-forwarded to `origin/main` when that is possible: when it is ahead, diverged, dirty or checked out in another worktree it is used as it is. When the ticket is an issue URL a tracker reads, the field fills in the issue's repository (marked "from the ticket") until you type your own, and may stay empty;
- or, instead of a repository, **New project** (`xherd new --new-project`): xherd creates `<workspace>/projects/<project>`, runs `git init` there (branch `main`) with one empty commit, and the job's worktree branches from it. The project name defaults to the job's name; it follows the same rules and is refused with `path_exists` when the folder exists. There is no base branch (it is `main`), and a ticket URL does not fill a repository. The project then shows in the repository suggestions, so later jobs can use it as a local repository. If creation fails, the folder is removed again;
- a **name** (`refund-retry`: lowercase letters, digits and `-`), which is what the UI shows, the tmux session and the worktree folder; the hint under it reads `Branch …`. While you have not typed a name, it is filled from the ticket's key and, when a tracker reads the title, a slug of it (`PROJ-123` and "Fix refund retry" give `proj-123-fix-refund-retry`, at most 41 characters); without a ticket, from the first line of the instructions, by the same rule (accents removed). It follows them until you type your own. A job with a saved agent leaves it empty;
- the **autonomy**, in the footer. With agents on the workflow's stages, each stage's agent sets it and the footer says so.

Everything else is under **More options** (a toggle in the footer, its options open above it):

- the **flow**, *Auto* by default (*Auto*, `feature`, `plan`, `bugfix`, `quick`, or *No flow* for a plain session with your instructions and no gates; see [Picking a flow](#picking-a-flow)). Every choice is visible, on more than one row when needed. The choice is followed by a small preview: a row of stage pills with the initials of each stage's agent under them, and a ✋ with the reason on each stage that waits for you. The ✋ follows the autonomy you choose in the footer (or, with agents on the stages, each agent's own autonomy). *Change agents for this job* opens the per-stage list;
- the **agent**, with *No flow* only;
- the **base branch** (not for a new project);
- the **runtime**, its **driver** (where the runtime has a chat-only one), its **model** and the **tool permissions**. With agents on the stages these are set by each stage's agent and the form sends none of them; **Override for all stages** brings them and the autonomy back.

More options is closed each time you open the page. While closed, the form lists what you changed from the defaults (flow, agent, base branch, runtime, driver, model, tools, stage agents), and the toggle's title says which runtime, model and tool permissions will apply. Tool permissions `all`, from the form, Settings or an agent, show as a warning outside it (a repo profile only limits them). It opens by itself, and stays open, while something in it stops **Start job** (an invalid model, a problem with a stage's agent), and when you come from an agent's *Start job*.

The page has its own keys to start the job and to leave it: see [Keyboard shortcuts](#keyboard-shortcuts).

A [repo profile](#repo-profiles) that matches the repository fills in its defaults; its autonomy and tool permissions are limits (a looser choice is lowered and the job shows a note). A job may start from a saved agent (`POST /api/v1/agents/{id}/jobs`; or `xherd new --agent`, the New job form's Agent picker, under More options with *No flow*): the agent's runtime, model, workflow, autonomy, instructions and guardrails apply, the job keeps a snapshot, and the agent's `human` stages are never approved by autonomy. If more jobs are live than `maxConcurrentJobs`, the new one waits in *queued*.

## The feature flow

The built-in `feature` flow goes through these stages. Each ends at a gate where the job stops:

| Stage | Gate | You review |
|---|---|---|
| spec | `spec.md` | What will be built |
| design | `design.md` | How. Skipped when the approved spec says `design: skip` in its frontmatter (a small change) |
| tasks | `tasks.md` | The task list, each task with a `verify:` command |
| implement | a commit proposal, per task or group of tasks | The diff of exactly the proposed files. xherd makes the commit once it is approved, by default without you ([Autonomy](#autonomy)) |
| review | `review.md` | The job's own review. Must-fix findings become tasks and loop back to implement |
| ship | `pr.md` | The branch as it will be pushed, and the PR text. The job then pushes and opens a **draft** pull request |
| pr-review | `pr-review.md` | Its decision on each new PR comment (fix, reply, skip). Always yours to approve |

At the review gate, the findings table has a `fix` or `skip` choice on each open finding, already filled in: `blocker` and `major` findings start on `fix`, `minor` ones and those the review marks as left start on `skip`. The one button in the needs-you band, at the top of the job page, follows your choices:

- **Fix N findings** (at least one on `fix`) sends the choices, with anything you typed in the band's box, to the agent, which fixes them and returns to the gate.
- **Continue to ship** (none on `fix`) approves the review and does not fix open findings. When a `blocker` or `major` finding would stay unfixed, it lists them and asks you to confirm.

The line beside the button says what it will do and how many findings stay unfixed. With comments or a note pending and no finding on `fix`, the button is **Send N comments** or **Request changes** as at any gate; with findings on `fix` it also sends them.

When the agent changes code at this gate (a fix or a change you asked for), its commit proposal replaces the review gate with a commit gate. Once the commit is approved, the agent returns to the review gate.

## The plan flow

The built-in `plan` flow sits between `quick` and `feature`: work of several commits or a few files with one obvious approach, and no design, data model, API or dependency decision. There is one plan to approve instead of a spec, a design and a task list.

| Stage | Gate | You review |
|---|---|---|
| plan | `plan.md` | The problem, requirements, acceptance, approach, the tasks (each with a `verify:` command when one exists) and the open questions. This gate always waits for you under `important` |
| implement, review, ship, pr-review | as in the feature flow | The same: a commit proposal per task, the review and its findings, the pull request and its comments |

`plan.md` takes the place of both `spec.md` and `tasks.md`: xherd reads the tasks from it, records their progress in it without re-opening the gate, and any other edit re-opens it.

## The bugfix flow

The built-in `bugfix` flow is for a defect: find the cause, prove it with a failing test, then fix it.

| Stage | Gate | You review |
|---|---|---|
| analysis | `spec.md` and `tasks.md`, one gate | The symptom, steps to reproduce, root cause, fix approach and the test that will reproduce it; the task list (T01 = that test, then the fix tasks). The job changes no repository files here |
| reproduce | a commit proposal with the test only | The new test and, under *Tasks in this commit*, the evidence that it fails today for the reason the analysis gives. When no automated test is practical, the coding agent asks you and goes on without one only if you agree |
| implement (shown as *Fix*) | a commit proposal per fix task | The fix. Each fix task's `verify:` is the reproduction command: xherd runs it, and the task cannot be marked done while it fails |
| review, ship, pr-review | as in the feature flow | The PR text also names the reproduction test and how it failed before the fix |

## The quick flow

The built-in `quick` flow is for a change that takes minutes: a typo, a version bump, a small refactor. It skips the spec, design and tasks gates and the review: the job makes the change, runs the repository's tests, and proposes one commit.

| Stage | Gate | You review |
|---|---|---|
| implement (shown as *Change*) | a commit proposal | The diff of exactly the proposed files. xherd makes the commit once it is approved, by default without you ([Autonomy](#autonomy)) |
| ship, pr-review | as in the feature flow | The PR text, which is drafted from `ticket.md`, `memory.md` and the branch's commits (a quick job has no spec), and the decisions on PR comments |

The job writes `.xherd/spec/ticket.md` (what was asked) and `memory.md`, and no `spec.md`, `design.md`, `tasks.md` or `review.md`. Asking for changes at the commit gate revises the proposal; at the ship gate, a request for more code becomes one more commit (`C02`…) and the job returns to ship. Every tripwire applies as in other flows.

When the change turns out bigger than expected, the job may ask whether to promote it (a held large diff says so too). **Promote to plan** or **Promote to feature** (buttons in the job page header, or `xherd promote <job> --flow plan|feature`; without `--flow`, `feature`) moves the job to that flow, at its first stage, when it is `waiting-input`, `idle`, `paused` or `error` and has no pull request yet. A `plan` job can be promoted the same way, to `feature` only. The worktree, branch, committed work and `memory.md` stay; an open commit proposal is dropped (its changes stay in the worktree, uncommitted); the session ends and a new one starts with the target flow's command, which reads `ticket.md`, the work already done (and `plan.md`, coming from `plan`) and plans only what remains. Only you can promote a job, never the agent or autonomy, and it is one way: there is no demotion.

### Auto (triage)

**Auto (triage)** is the New job form's default flow (`xherd new --flow auto`; without `--flow`, the CLI and API still create a `feature` job). The job starts with a short triage step instead of a flow's first stage: the agent reads the ticket and your instructions, compares them with the descriptions of the flows it can choose from (shown on the Flows page and under the flow picker), and picks one. The choices are every flow with a description: the built-in ones and those of your switched-on flow plugins that have commands for the job's runtime.

- When your autonomy is `important` or higher, the job switches to the flow it picked at once and starts that flow's first stage in a new session (worktree, branch and ticket stay). The flow's own gates follow the same autonomy.
- When your autonomy is `ask`, the pick opens a **flow choice** in the needs-you band with the flow and its reason: **Use \<flow\>** confirms it, and each other flow has its own button that switches to it at once (hover to read what the flow is for). Approve is not used for it.
- When no flow clearly fits, the agent asks you instead. Answer in the box of the needs-you band, or press the button of a flow; `xherd pick-flow <job> <flow>` and the terminal work too.

The job page's **Details** then show *Flow chosen by triage: \<flow\> — \<reason\>* (or that you chose it). Triage never picks *No flow* and never changes a job that already has its flow; use `promote` to move a `quick` job to `plan` or `feature`, or a `plan` job to `feature`.

### Picking a flow

Use **quick** for a small, obvious change; **plan** for a few commits with one obvious approach; **feature** for new behaviour or a change that needs a spec and a design (its `spec.md` and `design.md` are sized to the change, and a small one says in its assumptions that **quick** would have fitted); **bugfix** when something that should work does not and a test can show it; **No flow** for a plain session with no documents and no gates. The flow is chosen when the job is created (`xherd new --flow bugfix`) and stays for its life, except for [promotion](#the-quick-flow).

## Sessions and memory

Every stage starts a **fresh session** of the runtime. What carries over is `.xherd/spec/memory.md` (state, decisions, a code map, things to watch out for), which each step reads first and rewrites before its gate.

## Gates and reviews

When a job stops at a gate, the **your-call band** on its page says what it waits for. It has one decision button, and it is the only place to decide: the tabs hold what you read and comment on, never a send or approve button. The button follows what you have written:

- **Approve** (the gate's own label) when nothing is pending and no open question waits.
- **Answer N open questions** when a documents gate has open questions and nothing is pending: it opens the document and puts the cursor in the first empty answer box. At the review gate it takes the place of **Continue** (findings on fix come first). The band does not approve past open questions (`xherd approve` still does); to agree with a suggestion, say so in its box and send.
- **Send N comments** when you have comments on documents or diffs, answers to open questions, or (at a pull request round) decisions: it sends them, with anything typed in the band's box, as one change request.
- **Request changes** when you only typed a note in the band's box.

While anything is pending the band never approves: send it, or use **Discard comments** (it asks to confirm) and then approve. Comments you have not sent stay in the browser, per job, when you switch tabs, and the band stays on screen for them even when xherd is about to approve the gate itself.

The band is at the top of the page. Once you scroll down, on this or any other page, a round **Back to top** button floats at the bottom right.

- **Documents** (the *Spec* tab) render Markdown, with Mermaid diagrams drawn (a flowchart that fails because of `{}`, `()` or a leading `@` in an unquoted label is drawn again with its labels quoted). Click any block, or a list item, to comment on it. Questions the coding agent lists under `## Open questions` get an answer box each; once answered, the coding agent removes a question from the section (it reads "None." when none are left), and a section that starts with "None" counts as having no open questions. After a change request, the blocks that changed since you read them are marked. Images next to the document (`![](./shot.png)`, or a path from the document's folder) load in place and open at full size on a click; a remote image (`http://…`) never loads and shows as a link, and a path that leaves the worktree, a missing file or a file that is not an image shows a note with the reason.
- **Changes** shows diffs. For a commit waiting for you, the side column starts with *Tasks in this commit*: each task's id, title and the evidence the coding agent gave (for a bug fix, the failing then passing test run); long evidence is cut to two lines, with *Show all* to open it. Below it, the side column lists the files of the diff shown, with their +/− counts and a box that filters the list by path; clicking a file jumps to it (on a phone the list is folded behind *Files (N)* above the diff). Click a line number to comment on that line. A hunk header shows ↑ ↓ ↕ buttons to reveal the unchanged lines around it, 20 per click (↕ shows what is left when 20 or fewer lines remain); revealed lines can be commented too. A file that changed since the diff was read, or is over 2 MiB, cannot be expanded and says why. Mark files *Viewed* as you go; a file whose diff changes is un-marked. Every view of Changes (a commit, the branch, the uncommitted work) has a *Preview* for `.md`, `.html` and image files, showing the new side. An image file opens on *Before* / *After* side by side (one under the other on a phone); a raster image you marked *Viewed* stays collapsed and loads nothing until you open it, and a binary file with no text diff says so. Images up to 8 MiB are shown. A new or changed file over 8 MiB that is not committed yet (a heap dump, a build artefact) is listed with its size but not read.
- **Approve** covers exactly what you read: the UI sends the hash of what it showed, and if a file changed since, the approval is refused. Editing an approved document re-opens its gate.
- At a commit gate the commit message is in the band, with the number of files, and you can edit it there before approving; the Changes side column shows a commit's message only when the band does not. If git refuses the commit (a hook fails), the job is asked to fix it.

A gate can be **held** for you whatever the autonomy level: a secret in the diff, a file too large to scan for secrets (over 8 MiB), a sensitive path, a diff over `maxDiffLines`, a failing lint or test command of the repo profile, open questions, or open review findings. The band says why.

If the coding agent asks a question (`xherd ask`), the band shows it with an answer box; your answer is typed into its session.

When the question, or the agent's last message, offers a numbered or lettered list of choices, each choice is also a button, on the job page and in the Inbox. A click sends one message naming the choice (`B) Memory`); when there are several questions, pick one option for each and press **Send choices**. The answer box stays for anything else. Only lists the text asks you to choose from become buttons: a plan or a summary followed by "Should I proceed?" does not.

### Your changes

Files you edit in the worktree yourself (in a design tool, a document editor) can be committed without the coding agent. When such files exist, the job's page says *N files changed outside xherd*, linking to **Changes → Your changes**. It does not say so while the agent may still be working: the job is running, queued or blocked, or its last stop left background tasks running (a subagent, a background shell command, a monitor or a dev server, until a later stop no longer lists it or the session ends; only for runtimes that report them). The files stay listed in **Your changes**. The list is read from git when you open the page, when the job stops and when you come back to the window: every uncommitted file (a rename shows as a deletion and an addition), except the files of a proposed commit that is not made yet, the files of a task the agent has started and no commit holds yet (they are the agent's), and the root `AGENTS.md` and `CLAUDE.md`. Only `.gitignore` hides anything else. A file written after the agent last stopped is marked *new*.

Tick the files (all by default), keep or change the subject, and press **Commit**. Git hooks run; when one refuses, nothing is committed and its output is shown. A secret, a sensitive path, a file over 8 MiB or a large diff is listed first, and **Commit anyway** accepts it (the repository profile's lint and test commands are not run). The commit is recorded as `U01`, `U02`…; it is not pushed until the ship step or *Push*. A conflicted file cannot be committed here, and during a merge you must tick every file the merge changes, so a merge that changes the root `AGENTS.md` or `CLAUDE.md` cannot be committed here. A paired device does not see the list.

While such files exist, **Mark done**, **Finish locally** and approving a ship or pull request gate (including *Send decisions to the agent*) first say how many there are and offer **Commit my changes first**, which opens the list. **Continue** goes ahead: the files stay uncommitted in the worktree and are not part of the branch.

### Other tabs

| Tab | Shows |
|---|---|
| Terminal | For a runtime with a chat view (Claude Code, Codex), a **Chat / Terminal** switch: the job opens in the view chosen in Settings → General → Appearance (*Job view*, saved per browser for each job once you switch). **Chat** shows your messages, xherd's (a slash command as `/name args`), the agent's replies (labelled with the short name of the saved agent the session started with, or *Agent* when there was none), consecutive tool calls folded into one *Ran N commands* line (open it for one line per call, with any failures counted; open a call for its result; edits link to Changes) and the latest plan; a box below sends text (Enter sends, Shift+Enter a new line; drop or paste files to attach them; `/` offers the flow's commands). While a permission request or a question waits, a card shows it with one button per answer (*Allow*, *Allow always*, *Deny*; a question's options; when there are several questions or one takes several options, tick them and press **Send answers**): the first answer wins, from here, the Inbox or the terminal. A permission request blocks the job until it is answered, here or in the terminal, or its session ends; it does not expire, so a paired phone can answer it hours later (a background sub-agent's request can only be answered in xherd while it waits). To make the runtime ask in the terminal after a while instead, set `permissionWaitSec` (30 to 3600 seconds; [configuration](../reference/configuration.md)). Requests do not survive a daemon restart; the job's Activity shows what was asked. A question's answer is refused when the terminal does not show that question (for several questions or several options, as it opened); if the terminal stops matching after part of a dialog was answered, the card says *partly answered* and you finish there. Codex has no permission cards: when it asks for approval, the chat shows a *needs the terminal* notice and you answer there. With the chat on, the card appears above the terminal too. The live session: a green dot after the label means the agent is running (the job's status is *running*), whichever tab is open. Type into it. Selecting text needs Shift+drag (Option+drag on a Mac) because the runtime takes the mouse. With no session, *Ask* (below) |
| Chat (ACP job) | A job started with the **Chat (ACP)** driver (New job → *Driver*, or `xherd new --driver acp`; offered for a runtime that supports it, today opencode) opens on the chat and has no terminal: no Chat / Terminal switch, no *Open the terminal*, and the terminal websocket answers *acp_no_terminal*. The agent runs as a background protocol session; its replies, tool calls and plan fill the chat, and a permission request is a card with the agent's own choices, answered from the chat, the Inbox or a phone. Pause and resume reopen the saved session when the agent can, else start a new one from `memory.md`. It runs on the host only (not in the container), and *Terminal* stays the default: set `drivers` on a repo profile or `defaultDrivers` in `config.json` to change it |
| Tasks | Tasks with status, evidence and dependencies; tasks from a review or PR round are tagged. Long file lists and evidence are cut to two lines, with *Show all* to open them in place |
| Commits | Proposed and made commits, with message and files. The shared-memory commit shows as `M01`, `M02`…; a commit made on the branch outside xherd (a direct `git commit`, by the agent or by hand) is found when the agent stops and shows as `X01`, `X02`…, marked held (no proposal or approval), with one notification. A commit xherd recorded and then rebased or amended (same subject, same files) keeps its row with the new sha; a shared-memory commit accepted before xherd listed them shows as `M…`. Each made commit is marked *pushed* or *not pushed* (a text label, on the wire `pushed: true` or `false` on the commit), worked out at every stop from the local `origin/<branch>` ref: xherd does not fetch to check, so it shows what your last fetch or push knows, and nothing is marked while that ref does not exist. When some commits are not pushed and the job is not running, the tab shows ✋ and a **Push** button that pushes the branch to `origin` (never forced; refused with git's message when the remote branch moved). The Pull request tab says how many commits are not pushed |
| Ticket | The ticket and its comments, read from the tracker, and posting a summary (below) |
| Pull request | State, checks (with links to the runs), conflicts, reviewers, and the PR comment round |
| Shared memory | A proposed update of the repository's `AGENTS.md` (below) |
| Activity | The job's event log. It records each permission request and question when it arrives, when you answer it, and when it ends without an answer; on a phone only these entries show their detail |

## Actions

An action is a named command you run from the job page: a dev server, a Storybook, the test suite, a demo script. A new job starts with the repo profile's actions and the commands xherd finds in the repository's files: the `test`, `lint`, `typecheck`, `build` and `dev` targets of a `Makefile` or `justfile`, the same scripts of `package.json` (run with the lock file's package manager), and the usual commands of a `Cargo.toml`, `go.mod` or `pyproject.toml` (pytest, ruff). The first step of every flow checks them: the coding agent fixes a wrong one, removes one that does not apply and registers what is missing (`xherd action add`), and may read their output (`xherd action log`); it can never run, stop or approve one. The job menu lists them under **Services** (long-running) and **Actions** (they end), with a mark for the state that never relies on colour alone.

- **Allow and run.** A command the job registered or xherd found runs only after you approved it, and the page shows the whole command first. Changing the command or its folder drops the approval. Autonomy never approves or runs an action.
- **Running.** Each action has its own terminal session next to the job's, with `$XHERD_PORT_BASE` set to the first port of the job's block (a dev server should listen on it) and none of the job's tokens. One instance per action: Run, Stop (Ctrl-C, then a kill after 5 seconds) and Restart. Services keep running while a job is parked or watching its PR, and survive a daemon restart; pausing, cancelling or finishing the job, or removing its worktree, stops them. The last 1 MiB of output is kept and shown after the action ends.
- **Opening a dev server (Docker).** A link to `localhost:<port>` on one of the job's ports, in the terminal or the chat, opens in a new tab at `<port>-<job>.localhost` so it reaches the container. Chrome; see [Docker](docker.md#links-to-a-jobs-ports).
- **Save to repo profile.** From an action's page, or from the card a finished job shows for the actions that succeeded, you can write an action to the repository's [profile](#repo-profiles). New jobs for that repository then start with it already approved. When the repository has no profile, the job page offers to draft one instead (below).
- **Elsewhere.** Herd cards show `▶ n` for n running services, the jump box (⌘K/Ctrl+K, see [Keyboard shortcuts](#keyboard-shortcuts)) lists the current job's actions, and the CLI has `xherd actions`, `run`, `stop` and `attach --action`. `jobActions` and `maxActionsPerJob` in [Configuration](../reference/configuration.md) switch it off or cap it.

## Files in the terminal

The job's agent terminal (not an action's terminal) takes your files and shows the ones the job made.

- **Drop or paste.** Drop files on the terminal, or paste a screenshot or files from the clipboard (Ctrl+V, Cmd+V). They are uploaded in one request, with a progress chip in the terminal's title bar, to `.xherd/uploads/` in the job's worktree, and their paths are typed into the session, each in single quotes, separated by spaces, with no Enter: you add the sentence around them. Pasting text works as before. Folders cannot be uploaded (here, in the chat box or on a new job): xherd names them and takes only the files. A refused upload (too large, too many files) shows its reason and types nothing.
- **Names.** The stored name keeps letters, digits, `.`, `_` and `-`, drops a leading `.`, and is numbered (`shot-2.png`) when the name is taken. Uploads are never overwritten and never committed (`.xherd/` is excluded from git) and are not part of a [backup](#backups); they go when the worktree does.
- **Limits.** One file up to 25 MiB, 250 MiB and 200 files per job by default; Settings → General → Uploads changes them at once (a file can be at most 30 MiB).
- **Path links.** An absolute path in the terminal that lies inside the job's worktree is a link: clicking it downloads the file (uploads and anything the job wrote). Other paths stay text; web links work as before.
- **Docker.** The daemon asks the agents' user to write the file, so the job owns what you upload and can read, move and delete it.
- **CLI.** `xherd upload <job> FILE…` prints the stored paths; `xherd download <job> PATH [-o FILE]` fetches a file.

## Job states

```mermaid
stateDiagram-v2
    [*] --> queued: xherd new
    queued --> running: slot free
    running --> idle: stopped, nothing waits
    running --> waiting_input: stopped at a gate
    idle --> waiting_input: stopped at a gate
    waiting_input --> running: you approve / send / request changes
    running --> blocked: dialog on screen
    blocked --> running: answered
    waiting_input --> parked: waited too long
    parked --> queued: approval arrives
    idle --> watching: draft PR open
    watching --> queued: new PR comments
    watching --> done: PR merged or closed
    watching --> queued: resume
    running --> paused: pause
    paused --> queued: resume
    running --> error: session lost
    error --> queued: resume
    running --> cancelled: cancel
    cancelled --> queued: resume
```

*`waiting_input` is `waiting-input` in the UI and API; pause and cancel also apply from the other live statuses.*

- **Parked**: a job that waits at a gate longer than `gateParkMinutes` frees its slot. Approving it still works: it gets a fresh session with the next command.
- **Blocked**: the runtime shows a permission prompt or dialog. Open the terminal and answer it (the band's button opens the job's session tab, named for its view; from the chat, switch with *Open the terminal*). A git authentication failure also blocks a job with the reason *git access*; the band shows the git doctor's first failure and its fix.
- **Pause** asks the job to write a handoff note (`.xherd/HANDOFF.md`) and ends the session once it has, or after `pauseTimeoutSec`. **Resume** starts a fresh session from that note. **Pause all** (or `xherd pause --all`) stops every job at once, without notes.
- **Ask**: a paused, parked, watching or failed job has a text box in its Terminal tab. Your text starts a session (continuing the last conversation when the runtime finds it) as its first prompt, through the flow pack's `ask` command (`/xherd:ask <text>`): the agent answers a question, and turns a requested change into tasks and commit proposals instead of committing with git (a job with no flow gets the bare text). The agent reads the job's memory and the agent's memory first, and when the exchange settles something lasting it updates the job's `memory.md` and proposes the agent's memory; a plain question changes neither. The session stays open while the job only answers: it is not approved automatically or sent back to *watching*, and you can go on typing in the terminal. A band says so, and **Finish** (in the band, in place of Pause, or `xherd finish`) ends it: back to *watching* when it was watching its PR, else *paused*. If the job starts flow work instead (enters a stage, opens a gate, works on tasks or commits), the hold ends and the usual rules apply. From the CLI: `xherd talk <job> "<text>"`.
- **Cancel** ends the session at once. The worktree stays, and the coding agent can be resumed, unless you tick *Also remove the worktree*.
- **Remove worktree…** (a button on the job page, next to Open worktree in…, for a *done* or *cancelled* job, or `xherd remove-worktree`) deletes the worktree folder, with its uncommitted changes and the spec documents in `.xherd/`. The branch and the job's record (approvals included) stay; the tabs that read the worktree then say it was removed, and the coding agent can no longer be resumed. The repo profile's [teardown commands](#teardown) run first. To free space across many jobs at once, see [Storage](#storage).
- **Continue as new job** (a button on the job page for a *cancelled* job, since a *done* job's pull request was merged, or `xherd continue <job> [prompt]`, which also accepts a done job) starts a new job from a finished one; the old job is never reopened or changed. The new job runs the *auto* flow (it triages what to do next), starts on the old job's branch, takes its repository, ticket, runtime, agent and autonomy (and its model when you had asked for one; otherwise the model is chosen afresh), and receives its `memory.md`. The pull request still targets the old job's own base. The two jobs link to each other in the job page's **Details**. If the old worktree was removed or has no `memory.md`, the new job starts without it and says so; if the branch is gone, choose the repository's default base (`--default-base`). Only you can do it, never the agent or a paired phone.
- After a restart of the daemon or the container, jobs at a gate are parked and the others resumed. A session that dies while the daemon runs is resumed up to twice an hour, then stays in *error*.

## Autonomy

By default (`important`) xherd approves *routine* and *code* gates itself (tasks, review, commits) and leaves *critical* ones (spec, plan, design, ship) and *human-only* ones (pr-review) to you. With `ask`, every gate waits for you. Set it per job at creation (`--autonomy`), later on the job page, under **Details** (`xherd autonomy`), per repository in a profile, or as the default in Settings → Gates & autonomy.

Held gates are never auto-approved, nor is a gate xherd inferred because the job stopped without declaring one. After `maxAutoApprovalsInRow` automatic approvals in a row (default 10), the next gate waits for you. A gate xherd will approve when the job stops does not show as waiting for you meanwhile; if it is held or refused at the stop, it does. Automatic approvals are listed in the **Inbox** under *Approved by xherd* until you mark them read or the job is done or cancelled; they never raise the ✋.

**Tool permissions** are separate: they say what the runtime may do without asking. `ask` asks before each tool that needs permission, `edits` (default) accepts file edits but still asks for shell commands that change things (tests, builds, scripts), `auto` lets the runtime's own checks decide, `all` asks nothing (only in the container). A change applies from the job's next session.

### Models and tiers

The **model** is the runtime's: leave it empty for the runtime's own default, pick a suggestion (Claude Code offers `opus`, `sonnet`, `haiku`) or type any name the runtime knows (opencode takes `provider/model`). The default per runtime is in Settings → Plugins → the runtime's Options, a repo profile can set its own, and the job page (**Details**) changes it for the job's next session.

Every agent also has a **model tier**, `high`, `medium` (the default) or `low`: how capable its model should be, without naming one. Each runtime says which model a tier means:

| Runtime | `high` | `medium` | `low` |
|---|---|---|---|
| Claude Code | `opus` | `sonnet` | `haiku` |
| Codex | `gpt-6.2-sol` | `gpt-6.1-terra` | `gpt-6-luna` |
| opencode | `opencode/big-pickle` | `opencode/deepseek-v4.1-flash-free` | `opencode/mimo-v2.6-flash-free` |
| Pi | `anthropic/claude-opus-5-5` | `anthropic/claude-sonnet-5-5` | `anthropic/claude-haiku-5-5` |

Replace any of them in Settings → Plugins → the runtime's Options (*Models by agent tier*); it applies at once. Change them when your plan or login does not offer a model (the Codex and Pi defaults have not all been run). The opencode defaults are free OpenCode Zen models: they come and go, and Zen says Big Pickle's collected data may be used to improve the model.

A job's model is the first of: the model asked for the job, the agent's own model for the runtime, the model of the agent's tier, the repo profile's, the default in Settings, the runtime's own. So **a tier beats the repo profile's and Settings' default model** for a job that runs an agent; those still apply to jobs without one. To keep a particular model, set it on the agent or as the runtime's tier model. The tier is resolved against the runtime the job really uses (also the fallback runtime, a move after a usage limit, and triage or promotion to another flow), and a job with a [model provider](#model-providers) ignores tiers, because their models belong to the runtime's own login.

## Pull requests

Approving the ship gate tells the job to push its branch and open a draft PR; xherd itself never pushes. The job then goes to *watching*:

- Every `prPollMinutes` (default 5) xherd reads the PR's state, checks, mergeability and reviewers. You are notified when checks start failing, pass again, or the branch conflicts with its base. A merged or closed PR finishes the job (*done*).
- While the job is *watching* an open PR, the same poll pulls edits you make to the PR's title and description on the host into the job's `pr.md` (the `title:` key and the body), so the next ship or update posts your wording, not the old one. A field you changed in `pr.md` and have not posted is never overwritten; if the host edited it too, you get one notification (without the text) that the next post will replace the host's edit. An empty host value is never written. `pr.md` is not approved by this: the next `ship` gate shows it and you approve it as usual. GitHub and GitLab provide the text; Bitbucket and a plugin that does not return it are left alone.
- **Check now** in the *Pull request* tab reads the PR at once, whatever the job's state, instead of waiting for the next poll; the next automatic poll then waits a full interval.
- When the PR conflicts with its base, the *Pull request* tab offers **Resolve conflicts** (also `xherd resolve-conflicts <job>`): the job, once it is stopped (watching, paused, idle or in error) with no gate open, starts a clean session that merges the base branch into its branch (never a rebase or force-push), resolves the conflicts, runs the tests and proposes the merge commit. That commit is always held for you, whatever the autonomy; once you approve it, the coding agent pushes the branch and goes back to watching.
- When a check of the PR fails, the *Pull request* tab shows **Show log** on its row (the last 200 lines of the failed run, as plain text: it is the host's text, never run or trusted) and offers **Fix failing checks** (also `xherd fix-checks <job>`): the job, once it is stopped with no gate open, starts a clean session that reads the logs of up to five failing checks, reproduces them locally, fixes the cause and proposes a commit. That commit is always held for you, whatever the autonomy; once you approve it, the coding agent pushes the branch and goes back to watching. Logs come from the host plugin (GitHub and GitLab; Bitbucket gives none, and the agent then opens the check's link or reruns the check locally).
- New review comments start a **PR round**: the coding agent reads them (as untrusted text), decides per comment (fix, reply, skip) and stops at the `pr-review` gate. Its needs-you band and ✋ point at the *Pull request* tab (the plan file is not listed under Spec while you decide): each comment shows the job's choice, coloured on its edge (fix, reply, skip), and you can change any of them. **Send decisions to the agent** (the band's button; it stays disabled until every comment has a decision) approves the round: it posts the replies, then the coding agent makes the fixes as tasks, pushes and goes back to watching.

### Shipping without a remote

A new project, or any local repository without an `origin`, cannot be pushed. The ship command notices (`git remote get-url origin`), skips the push and the pull request, and stops. The job page then shows a **No remote** card, with two choices:

- **Set origin and open PR**: give the URL of an empty repository you created on your host. xherd adds it as `origin`, pushes the base branch (`main`) to it, and queues the ship command again in a fresh session; the job then pushes its branch and opens the draft PR as usual. When the push fails (unreachable, refused, the remote has other history) xherd removes the remote again and shows git's message.
- **Finish locally**: xherd merges the job's branch into the base branch where it is checked out (a fast-forward when possible, else a merge commit) and marks the job *done*. It is refused, changing nothing, when that checkout is dirty, on another branch, or the merge conflicts. The worktree and branch are kept.

Only you can do either: the coding agent never pushes the base branch or merges into it.

GitHub works through `gh`, GitLab through `glab`. Bitbucket has git access only, no pull request support yet. With no Git provider on, xherd neither looks up nor follows pull requests.

## Tickets

With a tracker plugin on (Jira through `acli`, GitHub issues, GitLab issues), ticket keys in documents become links, and the *Ticket* tab reads the job's ticket and its comments (from the repository the ticket URL names, when it is a URL). Once the PR is open, the job page offers to post a summary on the ticket: xherd drafts it from the finished tasks, commits and the PR, you edit it, and it is posted only when you click *Post to the ticket*.

## Shared memory

During review, a job may propose an update of the repository's `AGENTS.md` (what later jobs should know about the code). The *Shared memory* tab shows the diff (the changed lines with a few around them, and buttons to reveal more, as in *Changes*) and lets you edit it; its buttons and messages sit above the diff. Accepting commits `AGENTS.md` (and a `CLAUDE.md` that imports it, if missing) on the job's branch, also after the pull request is open. When the branch is already on `origin` (it was pushed before), xherd then pushes it too, so the commit reaches the PR; before the first push, or without an origin, nothing is pushed, and when that push fails the commit stays and **Push** in the Commits tab retries it. Accepting is refused only while the job works. Dismissing drops the proposal. A proposal never blocks the flow. The diff is against `AGENTS.md` as committed at `HEAD`, so an edit a job left in the worktree shows up too. Jobs cannot put `AGENTS.md` or `CLAUDE.md` in a task's commit (xherd refuses the proposal): the only way in is this tab. Jobs are told to keep it small and to record only lasting facts about the code.

## Agents on workflow stages

One job can have an architect for the spec and design, a coder for the implementation and a reviewer for the review. **Flows** (`#/flows`, or `xherd flow`) lists every workflow on the left; the picked one shows a card per stage in order (solid = agent set there, dashed = same as the stage before, ✋ = the gate always waits for you), and the selected stage has an agent picker and a **When it finishes** switch (*Always wait for me*: the gate waits whatever the autonomy). A stage with no agent uses the one the job was started with, else the agent of the stage before; with none at all the job runs as one without agents. Assignments apply to jobs created afterwards.

- The built-in flows come with four agents: `xherd-architect` (spec, design, plan, analysis), `xherd-coder` (tasks, code, PR comments), `xherd-reviewer` (review) and `xherd-helper` (triage, ship, pull request). They add instructions and a model tier (`high` for the architect and the reviewer, `medium` for the coder, `low` for the helper): runtime, autonomy and tool permissions stay those of the job, the repo profile and Settings, and the model follows the tier. xherd assigns them once to each built-in flow that has no agents, and never changes them or your assignments afterwards. **Use built-in agents** on a flow's page puts them back on every stage of that flow (your *Always wait for me* switches stay); it applies when you save. Jobs over ACP run without them.
- A job keeps a snapshot of every agent its stages use, so later edits never change it. At each stage start the job takes that stage's agent: instructions, memory, skills, tool permissions, model and autonomy (a repo profile's ceilings still apply), always in a fresh session. The stepper names the agent of each stage and the header names the current one; **Details** show its runtime, model, autonomy and tools as facts, and **Override for this job…** (in the job's menu) opens Details and changes them for this job only and pins it to the current agent, so it stops switching at each stage.
- All agents of one job must use the same runtime (`mixed_runtime` otherwise) until a job can change runtime between steps. An agent may name a **fallback runtime**, used once at creation when its runtime is unusable, and once while the job runs when its runtime reaches a usage limit and *Settings → General → Usage limit* has the switch on for that runtime; the job page says it fell back or moved. With no switch, a job that hits a limit is paused and resumes by itself when the limit resets (the time on the banner, else after `limitRetryMinutes`, 30 by default); the job page shows the wait with *Resume now* and *Cancel wait* (the job stays paused until you resume it). A job moves at most once.
- Choosing a model, tool permissions or autonomy on the job page pins the current agent: later stages keep it.
- **Fresh-context check**: the stage cards of a spec, plan, design or analysis stage (the ones that end at a document gate) have an Off/On switch under **When it finishes**. On, the job hands its documents to a fresh sub-agent that has not seen the conversation, before it opens the gate, and fixes what that reader finds unclear, missing or contradictory. It runs once per gate and costs one extra short agent session, so it is off by default. It applies to jobs created afterwards (a job keeps the setting it started with), the job page marks the stage as checked, and `xherd flow show` lists it. The review always uses a fresh sub-agent when the runtime has one.
- Limits and budgets follow the agent of the current stage. Jobs shows jobs (List, By stage); what each agent is doing is in *Team now* and on the **Team** page, and Board cards name the agent of their stage.

## Saved agents

An **agent** is a named, versioned persona that jobs start from: runtime (*Default runtime* follows the repo profile, else Settings), [model tier](#models-and-tiers) and, optionally, a model of its own (the form shows the model the tier gives; a typed model overrides it), optionally a fallback runtime, autonomy, tool permissions, instructions, guardrails (a token budget per job, a diff limit, sensitive paths) and how many of its jobs may be live at once. It has no repository, base branch or workflow: those come from the job, the ticket and the repo profile, and the workflow decides which agent works on which stage. Agents → *New agent* (or `xherd agent new`) creates one; its name cannot change later.

- **Start a job from it**: *Start job*, or the optional **Agent** picker of *New job*, shown only for a job with **No flow** (the last choice is remembered); with a flow, agents come from the stage assignments and *Agent per stage*. The picker fills the fields the agent sets and marks them *from agent*; change any of them for this job only. *Agent per stage* shows the agent each stage resolves to and lets you change one for this job. The name may then be left empty: the job is `<agent>-<ticket key>`, else `<agent>-<n>`.
- **Settings** on the agent page edit the form; every save makes a **new version**. The *Versions* tab keeps them all, each with what changed. A job keeps the settings of the version it started with: its page says *agent changed since this job started* and opens the diff.
- A [repo profile](#repo-profiles) still applies: its autonomy and tool permissions are ceilings (the form says so under the field), its sensitive paths are added to the agent's, and the smaller diff limit and token budget win.
- **Archive** hides an agent from pickers and keeps its history; its jobs keep working. **Delete** needs no live job; its jobs keep their settings and show its name as plain text. An agent whose runtime and fallback runtime are both gone or switched off is marked and cannot start jobs until fixed. An agent a flow stage names cannot be archived or deleted until that assignment changes.
- With **live jobs at once** reached, more jobs of that agent wait in the queue (*waits for its agent*) while others start.
- **Skills** (Team → Skills) are a library of reusable instructions and files: add a folder with a `SKILL.md` or write one, view or delete it (not while an agent lists it). An agent lists skills from this library; each job it starts gets a copy in its worktree, where the job's runtime looks for project skills (Claude Code `.claude/skills`, opencode `.opencode/skills`, Codex `.agents/skills`), hidden from git. A skill the repository already has under that name is left alone, and a runtime with no skill folder skips them: the job page names each skill that was not installed and why. Skills are never pasted into the prompt.
- **Which instruction wins.** The stage's own command (the flow's prompt for that stage) and xherd's rules (gates, tripwires, the protocol) come first; the agent's instructions say *how* to work (style, conventions) and apply where the stage says nothing. Gates and limits are enforced by xherd whatever an agent says. Between the repository's instructions and the agent's, the agent's come later and win.
- **Memory** (the agent page's Memory tab, up to 4 000 characters) is what every job from the agent should know. A job gets the text as it is when it starts, as an *Agent memory* section of its instructions after the agent's own; changing it later does not reach jobs already started.
- **Agent memory proposals**: at the review a job of an agent may propose a new memory; you accept it (editable) or dismiss it on the job's *Agent memory* tab. Nothing is written without you.
- **Save a setup as an agent**: a job with no agent offers it (a band on its page and one *suggestion* notification, never a pop-up) when it is done, when you **Mark done** a job with no flow (*⋯ → Mark done*, `xherd done`: such a job has no PR to merge, so nothing else ends it), or when you start the same setup (repository, runtime, model, flow, autonomy, tool permissions) a third time within 30 days. Not after a cancel or a failure. *Save as agent…* opens a form filled with what the job ran with, a name and description from the repository and flow, and instructions the job drafted at the ship step from what you had to tell it (ticket and PR text are never used for this). Save creates the agent (version 1) and attaches the job, which keeps its own settings. *Not now* is remembered for that job; *Don't suggest* turns off Settings → Gates & autonomy → *Suggest saving a job's setup as an agent*. *Save as agent…* is always in the job's ⋯ menu, for any job without an agent.

## Model providers

By default a runtime sends its requests to its own vendor with your own login. A **model provider** sends them somewhere else: OpenRouter, Amazon Bedrock, Ollama, a company gateway, a local server. It works for Claude Code, opencode and Codex, not for ACP jobs, which ignore the provider.

- **Settings → Model providers** lists your *connections*, each with a status (complete, missing a required value, or its plugin is missing). *Add from* a preset (`OpenRouter`, `Amazon Bedrock`, `Ollama`, `Custom endpoint`) opens a form built from the provider's fields; a connection has a name that cannot change later. Secret fields are password inputs and write-only: a stored one shows *stored · type to replace*, only a value you type is sent, and *Forget the stored value* clears it. `xherd provider add|ls|rm` does the same from a terminal. *Test connection* on a saved connection sends a request with no prompt, so it costs no tokens, and shows the result and how many models the provider lists; the result is not saved. `xherd provider test` and `xherd provider models` do the same.
- **Delete** is refused while an agent, a repo profile or the default names the connection; the message lists them.
- **Use one**: the agent form has *Model provider* between Runtime and Model, listing the connections whose provider supports the agent's runtime plus *Default: the runtime's own login*. The model field then suggests the models the connection lists, as that runtime takes them (any name can still be typed). When the list cannot be read or the provider offers none, the field says why and suggests the provider's own names, which replace the runtime's suggestions. The provider's notes for the runtime show under the select. A repo profile's `provider`, and `defaultProvider` in `config.json` (also used by TODO condition checks), are defaults for jobs whose agent names none. The job page's **Details** show *via* the connection's name.
- **When it applies**: a job remembers the connection's name, not its values. Every spawn of its runtime reads the current values (start, respawn at approval, resume), so a changed key reaches a running job at its next spawn. If the connection was deleted or lacks a required value the job does not start and says `provider_unavailable`.
- **Setup checks** has an optional *Model providers* section: one row for each agent, profile and default that names a connection. It fails when the connection is missing, its plugin is off or gone, a required value is empty, or (agents and profiles) it does not support the runtime. No request is sent.
- `xherd doctor` prints the setup checks and tests every connection from the terminal. It exits non-zero when a required check, a *Model providers* row or a connection in use fails.
- **Where the key goes**: into the runtime's environment, so the agent can read it. See [Security](security.md#secrets).

### What each pair needs

| Provider | Claude Code | opencode | Codex |
|---|---|---|---|
| `OpenRouter` (API key) | Model as OpenRouter names it (`anthropic/claude-sonnet-4.5`), with tool use | Model `openrouter/<vendor>/<model>` | Model `<vendor>/<model>`; uses OpenRouter's Responses API |
| `Amazon Bedrock` (region, Bedrock API key) | Set a model or inference profile id of your region | Model `amazon-bedrock/<model>` | Set a model. Bedrock's OpenAI-compatible endpoint only: OpenAI-style models in some regions, not Claude models |
| `Ollama` (base URL, default `http://localhost:11434`; no key) | A pulled model with tool use; Ollama must serve the Anthropic Messages API | **Model required**, as Ollama names it (`qwen3-coder:30b`); OpenAI Chat Completions API | Set a model, as Ollama names it; Ollama must serve the OpenAI Responses API |
| `Custom endpoint` (base URL, API key) | Endpoint speaks the Anthropic Messages API, with tool use | **Model required**, as the endpoint names it; OpenAI Chat Completions API; the base URL usually ends in `/v1` | Endpoint speaks the OpenAI Responses API; the base URL usually ends in `/v1` |

- **Model required.** A job or agent for opencode with an `Ollama` or `Custom endpoint` connection and no model is refused (`model_required`), also when the connection is `defaultProvider`, so it cannot fall back to another backend. A TODO condition check in that case fails. An opencode agent saved with `openai/<model>` for a custom endpoint must be changed to `<model>`.
- **Codex** is pointed at the endpoint for that run only, with `-c` arguments; your `config.toml` is not edited. A base URL with any `@` (as in a user or password), a quote or a backslash is refused.
- **opencode** gets `Ollama` and `Custom endpoint` as a provider of its own, `xherd`, in the config passed for that run. On opencode 1 this replaces an `OPENCODE_CONFIG_CONTENT` you set yourself.
- **In the container**, a base URL on `localhost`, `127.0.0.1` or `[::1]` means your own machine; see [Docker](docker.md#model-providers-on-your-machine).

**Experimental.** All four providers, and the Codex and Pi runtimes, are marked *experimental* in the UI because they have not been run for real: on their cards in Settings → Plugins and Welcome, in the runtime selects and on model provider connections. Each loses the mark once its checklist in [#356](https://github.com/xionjames/xherd/issues/356) (Codex, Pi) or [#357](https://github.com/xionjames/xherd/issues/357) (providers) is done.

**Not checked against the real service.** No pair has been run against real OpenRouter, Bedrock or Ollama, or a real gateway. Against a local fake endpoint: `Custom endpoint` with Codex and opencode 2, and `Ollama` with `codex exec` and opencode 2. Not run at all: Claude Code with any provider, opencode 1, and the container's `localhost` rewrite. `Amazon Bedrock` is only tested for what xherd passes to each runtime.

## Repo profiles

Settings → Repo profiles holds per-repository settings, matched by the `origin` URL (`github.com/acme/*`) or by folder: the base branch, autonomy, tool permissions, runtime, a model per runtime, tripwires (`sensitivePaths`, `maxDiffLines`), a per-job token budget, a **lint command** and a **test command** run at every commit proposal (a failure holds the commit for you), instructions added to every job's `instructions.md`, and saved [actions](#actions) and the [MCP tools](#mcp-tools) jobs may use without asking. It also says how to prepare a new worktree (below). Profiles can be exported and imported as JSON. Field by field: [Configuration](../reference/configuration.md#repo-profiles).

When a job has its pull request or is done and no profile matches its repository, the job page offers **Draft a profile**: Settings → Repo profiles opens a new profile filled in from the job (its remote or folder, its base branch, the actions you allowed, and the `test` and `lint` actions that passed as the test and lint commands). Nothing is saved until you press Save. **Not now** hides the offer for that job only, in this browser, so the next job in the repository offers it again.

## Worktree setup

A new worktree has only what git tracks: no `.env`, no local configuration, no installed dependencies. A repo profile's **Worktrees** fields fix that before the agent starts, and clean up before the worktree is removed ([Teardown](#teardown)):

- **Files to copy**: one path per line, relative to the repository root, for example `.env` or `config/local`. xherd copies them (never links them) from the source checkout to the same path in the worktree. Only untracked files are copied. A missing entry or a tracked file is skipped with a warning on the job page.
- **Setup commands**: one per line, run in order after the copy, for example `pnpm install`. Each has 30 minutes. A command is not finished while a process it started still holds its output: after `server &` the step waits out the 30 minutes, fails as timed out, and the process is killed. To leave one running, redirect its output: `server >/dev/null 2>&1 &`.

While this runs, the job is *running* and holds a slot, and the job page shows **Setting up the worktree** with the current step. The agent and its first prompt start only after every step succeeded; later sessions of the job do not run them again. When a step fails or times out, the job goes to *error* and the card shows **Setup failed** with the step and the end of its output (the values in `secrets.json` are redacted). Fix the profile and press **Retry** (or resume the job): copy and setup run again from the start, with the profile as it is then. **Pause** and **Cancel** stop the running command, and a later resume starts over; so does a job restored from a [backup](#backups). A daemon restart during setup fails it until you retry. You cannot send text to a job while it is setting up.

**Where the files come from.** The source is the repository the worktree is made from. With a local path that is your checkout. With a repository given as a URL it is xherd's clone in `<workspace>/repos/<host>/<path>`, and files come from nowhere else: put them in that clone, or give the job a local checkout path.

Copied files are hidden from git in that worktree only, so they are not listed as changes, committed or backed up, and a commit proposal that names one is refused. The hiding keeps the global git excludes you had at the time of the copy; a `!` rule in the repository's `.gitignore` overrides it. The coding agent can read every copied file: use development and test credentials, never production ones.

### Teardown

What a setup command creates outside the worktree (a database, a container) outlives it. **Teardown commands**, one per line, undo that. They run in order in the worktree just before it is removed: **Remove worktree…**, `xherd remove-worktree`, `cancel --remove-worktree` and the worktree and job deletions of [Storage](#storage). They do not run when a job ends and keeps its worktree, or when its branch is merged.

- They run with the user, toolchain and 30-minute limit of the setup commands, without the job token and without `XHERD_PORT_BASE` (an ended job's ports are free again). `XHERD_JOB_ID` is set.
- They are read from the job's profile as it is at that moment, for jobs created while a profile matched, whether or not their setup finished. The job's running [actions](#actions) are stopped first.
- While they run the job page shows **Tearing down the worktree** with the current step, and the job cannot be resumed nor its actions started. The worktree is removed after the last command succeeds.
- When a command fails or times out, or the daemon restarts during teardown, the worktree and the job stay. The card shows **Teardown failed** with the step and its output: **Run teardown again** runs every command again, so write commands that are safe to run twice.
- **Remove without teardown…** on the same card, or `xherd remove-worktree <job> --skip-teardown`, removes the worktree anyway, also while a command is running (it is stopped). What teardown would have removed stays.
- When teardown succeeded or was skipped but the worktree could not be removed, removing it again does not run teardown. Resume the job to set it up again.
- If the worktree folder is already gone, teardown does not run and the job page says so.
- Resuming a cancelled job after teardown ran, or partly ran, with its worktree still there, runs setup again.

### One database per job

One Postgres server that you run, with a database for each job named after `XHERD_JOB_ID` (26 letters and digits, so the name is valid as it is). In the profile, as **Setup commands**:

```sh
psql -h localhost -U postgres -d postgres -tAc "select 1 from pg_database where datname='app_$XHERD_JOB_ID'" | grep -q 1 || createdb -h localhost -U postgres "app_$XHERD_JOB_ID"
echo "DATABASE_URL=postgres://postgres@localhost:5432/app_$XHERD_JOB_ID" > .env.local
```

and as **Teardown commands**:

```sh
dropdb -h localhost -U postgres --if-exists "app_$XHERD_JOB_ID"
```

- All are safe to run twice: the database is created only when missing and dropped only when present.
- Adapt the host, user and `DATABASE_URL` to your server. `psql`, `createdb` and `dropdb` must be installed where xherd runs the commands; in Docker, `localhost` is the container, not your machine. Do not put a password in a command: use the `~/.pgpass` file of the user that runs the jobs.
- Write the URL to a file git ignores (here `.env.local`), so it is never committed.
- `dropdb` fails while something is still connected. Stop it and run teardown again, or add `--force` (Postgres 13 or later) to drop it anyway.

## MCP tools

A job's runtime loads MCP servers the way it does when you run it yourself. Natively that is the configuration of your user (for Claude Code, `~/.claude.json`) and the repository's own MCP file in the worktree (`.mcp.json`). In the container it is only what is configured for the agents' user inside the image, which starts with none: connect a server there (`xherd attach --shell`, then the runtime's own command), and it lives in `xherd-home`. xherd does not start, install or configure MCP servers, and it does not sandbox them: a connected server acts with the accounts and tokens you gave it, for every job.

By default the runtime asks before each MCP tool call in `edits` and `auto` mode, so an unattended job stops at the first one. To let a job use a tool without asking, list its exact name in **MCP tools** on a saved agent or a repo profile (one `mcp__<server>__<tool>` per line; `xherd agent export`/`import` and the profile export carry it as `mcpTools`).

- A job's list is the union of the list of the agent running (the stage's agent, else the job's) and the one of the matching profile. The profile's list is not a ceiling: it means "every job in this repository may use these".
- Names are exact: letters, digits, `-` and `_`, at most 100 per list. A wildcard, a whole-server entry and a non-MCP tool (`Bash(…)`, `Write`) are refused when you save.
- Only `edits` and `auto` modes get the list. In `ask` nothing is written (every tool still asks) and `all` needs nothing. A profile's mode ceiling still decides the mode, so a list never raises it.
- The list is written at each session start, into the worktree's `.claude/settings.local.json`, and takes effect at the next start: a change of the list, of the agent or of the mode does not reach a session that is running. xherd removes only the entries it wrote (kept in `.xherd/mcp-allow.json`); your own entries stay.
- A runtime that cannot take the list (`opencode`, `codex`, `pi`, the ACP driver) starts normally and writes nothing. The job page and `xherd ls` show *cannot pre-approve MCP tools*; the tools then ask, or fail, as the runtime decides.
- When a step needs an MCP tool that is missing or refused, the agent asks you with `xherd ask`, naming the tool, and stops; it does not work around it.

Not checked: the rendered file is tested, but whether a real Claude Code applies those entries in `acceptEdits` mode has not been run by hand yet, and neither have the scopes above. Try one tool on a throwaway job before relying on it.

## Limits and budgets

- `maxSessionMinutes` ends a session that runs too long (after a handoff note) and pauses the job.
- `jobTokenBudget` and `dailyTokenBudget` count tokens from the runtime's transcript after each stop: 80 % notifies, 100 % pauses the job.
- `maxReviewLoops` holds the review gate after that many review → fix rounds.

## TODOs

TODOs are reminders that are not jobs. A TODO is due at a time, once or every N minutes; when it comes due it is notified and shows in the Inbox and on the Board. A TODO with a **condition** ("the PR for PAY-412 is merged") is checked at each interval by a short, read-only run of the default runtime: met, or unclear, makes it due; not met waits for the next check. *Check now* runs it at once.

## Notifications

Every notification (a gate, a blocked job, an idle one, a failure, a budget or limit, PR news, new PR comments, a due TODO, a suggestion to save an agent, a permission request or a question in the chat of a job that waits for you) goes to the bell, and from there:

- to the browser, once you allow it from the bell. A newer notice for the same job and kind replaces the earlier one and alerts again (Chrome; Firefox and Safari replace it silently). Browsers only allow notifications on a secure page: open xherd at `http://localhost` or `http://127.0.0.1` (or over https), not at a LAN address over http. When they cannot be turned on, the bell says why. Once on, the bell's **Send a test** shows one at once; if nothing appears, the operating system is holding it back (macOS: System Settings → Notifications → your browser, and Focus / Do Not Disturb), and if the browser refuses it, the bell shows its error;
- to a phone or another browser as **push**, even when xherd is closed: the bell's *Push to this device* (the installed app on an iPhone). While it is on, that browser shows no second in-page notification. Setup and what leaves the machine: [Remote access](remote.md#push-notifications-on-the-phone);
- to your phone through [ntfy](https://ntfy.sh): Settings → Notifications, server and topic. Messages carry job names and reasons in plain text, never document or comment contents;
- to the desktop (`osascript` on macOS, `notify-send` on Linux) with `desktopNotifications`, native installs only: in Docker the daemon cannot reach your desktop, so Settings does not offer it there; use the browser or ntfy.

Settings → Notifications → *Which ones* mutes kinds everywhere. Automatic approvals send no notification: they are listed in the **Inbox** under *Approved by xherd*.

## Opening the code

**Open worktree in…** on the job page opens the worktree in VS Code, Cursor or Zed (and Dev Containers when xherd runs in Docker), in a terminal on your computer, or through your own links. Every entry is a link your browser opens, except the file manager; worktrees have the same path on your computer and in the container, so they open your local apps on your local files.

**Finder** (File Explorer on Windows, Files on Linux) shows the worktree in your file manager. It is a button, not a link: the daemon opens the folder itself, so it appears only when xherd runs natively and you use it from that same computer. It is absent in Docker and from a remote, proxied or paired-device browser. Hide it in Settings → Open in like any other entry.

**Open** in the header of each file in the **Changes** tab opens that one file: in VS Code, Cursor or Zed, or through your links that contain `{file}`. **Show in Finder** (Show in File Explorer on Windows) shows the file selected in your file manager; on Linux, **Show in Files** opens the folder that holds it. It is offered under the same conditions as **Finder** above. An entry hidden in Settings is hidden here too. A deleted file has no **Open**, nor does a job whose worktree was removed, or a paired device. xherd never opens a file with the operating system's default app and never runs it.

**Terminal** opens your own terminal app with the worktree as its folder, so you can build and run the app there. It needs a one-time setup on each computer, in Settings → Open in → *Terminal on this computer*: natively the **Install** button (or `xherd terminal-handler install`); in Docker the `curl … | sh` command shown there, run in a terminal on your computer (no `xherd` needed on it). That registers the `xherd-term://` link for you and keeps nothing running; the entry shows in the menu once the install has told xherd. Choose the terminal app there too (otherwise your desktop's default). Your browser asks before opening each link; Chrome's "Always allow" removes the prompt for that site. When Settings says *Update*, run the install again.

**Your links** (Settings → Open in) add entries for apps with their own URL scheme, for example `idea://open?file={dir}`: `{dir}` is the worktree and `{agent}` the job's name. A link whose URL contains `{file}`, for example `idea://open?file={file}`, is for one changed file: `{file}` is its full path, and the link shows in that file's **Open** menu instead of the worktree's. Web links (`http`, `https`…) are refused. The commands of older versions were removed; Settings names them once.

From a terminal, `xherd attach`, `xherd shell` and `xherd open` still work.

## Remote access

To use xherd from a phone or another computer on your private network, run `tailscale serve` (or Caddy) on the machine that runs it, add its name under Settings → Remote access, and sign in with the user token, or pair the phone. On a phone xherd installs as an app (Add to Home Screen), opens on the Inbox and can push notifications. Setup and limits: [Remote access](remote.md).

## Backups

Settings → Backups (or `xherd backup create`) writes one archive with the database (which holds your saved agents, their versions and memories), the skills library, the configuration (no secrets), and for each unfinished job its `.xherd/` notes, its commits as a git bundle, its uncommitted changes and untracked files. `xherd docker update` takes one before updating. `xherd backup restore` brings the jobs back paused, on this machine or another (`--workspace`, `--map`). Tokens and logins are entered again after a restore.

## Storage

When something can be deleted, the top bar shows a disk icon with its size (the worktrees of ended jobs, including those with unsaved work, and the folders no job points to); click it to open this page. On a phone only the icon shows. The figure is measured when the UI loads, then hourly, and whenever this page measures. A paired device does not see it.

Settings → Storage shows what takes disk space. For all *done* and *cancelled* jobs together, two bars give the size of their worktrees and of their job data (chat and action logs). One line gives the size of the worktrees of jobs that have not ended, which cannot be removed here. A size marked "at least" could not be read completely (unreadable files, or the 30-second measuring limit). Below come the folders under `<workspace>/worktrees` that no job points to, xherd's own data (database, backups, chat and action logs) and the repository clones.

There are three actions:

- **Delete worktrees…** removes the worktrees of all ended jobs. Branches, job records and job data stay.
- **Delete old jobs…** deletes every job that ended more than N days ago (90 unless you change it): its worktree, record, approvals, chat and action logs. The branch, the work log and budgets stay, but the job leaves the Time page's per-ticket delivery figures.
- **Delete folders…** deletes the folders no job points to.

Each opens a dialog with the number of jobs or folders, the space freed and what is lost. A removed worktree takes the files git ignores and the spec documents with it. [Teardown commands](#teardown) run before each worktree is removed, and the cleanup waits for them; when they fail, that item is listed as failed, the worktree and the job stay, and the cleanup goes on. Jobs with unsaved work (uncommitted or untracked files, or git could not tell) are named and skipped unless you tick **Include them**. None of this can be undone.

The cleanup runs in the background, one item at a time; the page shows how many are done, measures again at the end and lists what failed and why. Nothing is cleaned up automatically. To remove the worktree of one job only, use *Remove worktree…* on its page.

## Everyday CLI

In Docker, prefix these with `docker exec -u xherd-daemon xherd` (for example `docker exec -u xherd-daemon xherd xherd ls`). For a terminal or your IDE, the job page's Terminal tab and Open in menu replace `attach`, `shell` and `open`.

| Command | Does |
|---|---|
| `xherd ls` | Jobs, with the open gate or the PR URL |
| `xherd new <name> --repo <path or URL> [--ticket <URL or key>] "<prompt>"` | Create a job |
| `xherd inbox` | Only what waits for you, oldest first: jobs, and TODOs that are due or whose check failed |
| `xherd wait <job> [--timeout <seconds>]` | Return as soon as a job needs you, or ends |
| `xherd show <job>` | What the job waits on: the gate's documents in full, or the question, or each permission request with its whole input |
| `xherd diff <job>` | The code you are being asked to approve |
| `xherd approve <job>` / `xherd changes <job> "<comment>"` | Approve, or ask for revisions |
| `xherd allow <job> <id> [--always]` / `xherd deny <job> [<id>]` | Answer a permission request; `show` prints its id |
| `xherd send <job> "<text>"` | Type into the job's session (also answers a question) |
| `xherd pause\|resume\|cancel <job>` | Lifecycle; `xherd pause --all` stops every job at once; `cancel --remove-worktree` also deletes the worktree |
| `xherd promote <job> [--flow plan\|feature]` | Move a waiting quick job (no PR yet) to the plan or feature flow, or a plan job to feature |
| `xherd continue <job> [PROMPT]` | Start a new job from a done or cancelled one, on its branch and with its `memory.md` |
| `xherd actions <job>`, `xherd run <job> <action> [--approve]`, `xherd stop <job> <action>` | List, run and stop a job's actions |
| `xherd upload <job> FILE…`, `xherd download <job> PATH [-o FILE]` | Send files to a job, or fetch one from its worktree |
| `xherd talk <job> "<text>"` / `xherd finish <job>` | Ask a stopped job something, and end that session |
| `xherd remove-worktree <job>` | Delete a done or cancelled job's worktree (the branch stays), after its [teardown commands](#teardown); `--skip-teardown` leaves them out |
| `xherd autonomy <job> <level>`, `xherd mode <job> <mode>`, `xherd model <job> <model>` | Autonomy, tool permissions and model |
| `xherd backup create` | Archive of the jobs and their work |
| `xherd security check` | Exposure overview: binding, user split, plugins, limits |

With these you can work through a job without the web UI, except for question cards, pull request comment decisions and review findings. `ls`, `inbox`, `show` and `wait` take `--json`. `approve`, `changes`, `allow` and `deny` refuse to run inside a job; see [what that stops](security.md#an-agent-that-runs-the-cli). The full list, with the exit codes, is in the [CLI reference](../reference/cli.md).

## Driving xherd from a coding agent

A coding agent with a shell, outside xherd, can start and follow jobs for you through the same CLI. The repository has a skill that teaches it how: [`skills/xherd-operator`](../../skills/xherd-operator/SKILL.md). It is not installed by xherd; copy it into your agent's skills folder. For Claude Code, from a checkout of this repository:

```sh
mkdir -p ~/.claude/skills && cp -R skills/xherd-operator ~/.claude/skills/
```

Then ask for what you want ("start a quick job in `~/code/api` to bump the version", "what are my jobs waiting for?"). The skill tells the agent to show you each gate and permission request, and to approve or allow only when you say so.

That is an instruction, not a control: the CLI cannot tell the agent from you (see [Security](security.md#an-agent-that-runs-the-cli)). In Claude Code, you can also have it ask before it approves a gate or allows a request, in `~/.claude/settings.json`:

```json
{ "permissions": { "ask": ["Bash(xherd approve:*)", "Bash(xherd allow:*)"] } }
```

The rules match the command as typed, so with Docker they have to match the `docker exec … xherd approve` form instead. A program that follows jobs can use `xherd wait` and `--json`, or the [HTTP API](../reference/http-api.md) for more.
