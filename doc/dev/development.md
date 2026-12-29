# Development

For people changing xherd itself. Read [Architecture](architecture.md) first; [Running from source](from-source.md) covers building and running the image or the binary. `AGENTS.md` at the repository root is the working guide for coding agents and records the conventions and gotchas; keep it current when you change behaviour.

## Prerequisites

- Rust (edition 2024). On macOS with Homebrew's keg-only rustup: `export PATH=/opt/homebrew/opt/rustup/bin:$PATH`.
- Node and pnpm for the UI. Cargo does not build it.
- `git` and `tmux` ≥ 3.3 (integration tests start real ones).
- Docker with Compose, only to work on the container setup.

## Repository layout

| Path | Contents |
|---|---|
| `crates/` | The Rust workspace (see [Architecture](architecture.md#crates)) |
| `ui/` | Web UI: Svelte 5, Vite, TypeScript, pnpm |
| `packs/xherd/` | The built-in flow pack: `xherd-flow.yaml`, `FORMAT.md` (document formats), `commands/*.md` (job prompts) |
| `plugins/` | Built-in plugin manifests: runtimes `claude-code`, `opencode`, `codex`, `pi`; hosts `github`, `gitlab`, `bitbucket`; trackers `jira`, `github-issues`, `gitlab-issues`; toolchains `sdkman`, `nvm`, `uv`, `go`, `rustup`; model providers `openrouter`, `bedrock`, `ollama`, `custom-provider`; view `herd-tiles` |
| `deploy/docker`, `deploy/compose`, `deploy/nfpm` | Dockerfile, the compose files (build from source, and the release one), `.deb`/`.rpm` packaging |
| `scripts/` | `demo/server.mjs` (mock API for screenshots and videos); `demo.sh` and its seed data (a real daemon with fake jobs) |
| `doc/` | This documentation ([index](../README.md)) |

## Build, run, test

```sh
# daemon with a throwaway data root
XHERD_HOME=/tmp/xh cargo run -p xherd-cli -- daemon     # JSON logs on stderr; XHERD_LOG=debug for more
XHERD_HOME=/tmp/xh cargo run -p xherd-cli -- status
XHERD_HOME=/tmp/xh cargo run -p xherd-cli -- install    # /xherd:* commands into ${CLAUDE_CONFIG_DIR:-~/.claude}/commands/xherd/

# checks to pass before every commit
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check

# UI
cd ui && pnpm install && pnpm build     # ui/dist, served by the daemon
cd ui && pnpm dev                       # Vite dev server, proxies /api to XHERD_URL (default 127.0.0.1:4740)
cd ui && pnpm check                     # svelte-check
cd ui && pnpm test                      # vitest
```

Debug builds serve `ui/dist` from disk; release builds embed it at compile time, so build the UI before `cargo build --release`.

xherd marks each new worktree trusted in Claude Code's config, so no trust step is needed. Claude Code must be logged in once (`claude`, then `/login`).

### Demo data for screenshots

`node scripts/demo/server.mjs [port]` (default 4811) serves `ui/dist` with a mock API: generic agents, five flows, sixteen jobs in three repositories, a fake document, diff and terminal. It needs no daemon, tmux or `HOME`; build the UI first (`pnpm -C ui build`). It is what the screenshots in `doc/assets/` and the tour video come from.

`scripts/demo.sh [dir]` runs a throwaway daemon on <http://127.0.0.1:4741/> with fake jobs (`scripts/demo-seed.py`): two waiting at a gate, one watching a PR, one paused, one done. It uses its own data root, workspace and `HOME` plus stub `claude`/`gh` commands, so nothing of yours is touched. It needs a built daemon and `ui/dist`. Jobs are never "running" (that needs a live tmux session). Warnings about "restored worktree not prepared", "hook files not refreshed" and "PR poll failed" are expected: the worktrees are plain folders and `gh` is a stub.

### Tests

- Unit and property tests in `xherd-core` and `xherd-flow` cover the pure logic (lifecycle table, report ordering, XAP validation, hashing, tripwires).
- Integration tests in `xherd-daemon/tests/` and `xherd-cli/tests/` use real `git` and `tmux`. tmux tests use a private socket (`-L xherd-test-…`) and never touch your sessions.
- Tests must never write to the real `$HOME` or `~/xherd`: set `workspace` in `config.json`, point the Claude Code trust file at a fixture, pass your own `env` closure, and use a fake `gh` script (`pluginSettings.github.gh`). See `tests/create.rs`, `tests/checks.rs` and `tests/xap.rs` for the setups.
- `prompt_calls_parse` parses every `xherd …` call in the pack prompts with clap; `every_template_has_a_prompt` checks each manifest command has a prompt file.
- UI unit tests (`pnpm test`, vitest) cover the pure helpers in `ui/src/lib/` (argv parsing, diffs, flows, tracker links, comment notes).

## Conventions

- Workspace lints: `unsafe_code = "forbid"`; clippy `all` is a warning. CI (`.github/workflows/ci.yml`) runs fmt, clippy with `-D warnings`, the tests, the UI check/test/build, and an image build with the Docker smoke and upgrade tests, on pushes to main, PRs into main and release tags; run the same checks before pushing.
- External commands only through `xherd_core::exec::run`. Exceptions: the interactive tmux client of the browser terminal (`xherd_term::pty`), processes that replace the CLI (`toolchain exec`, `attach`, `shell`, `init` → daemon), and long-lived helpers (`socat`, apps launched by `open`).
- Job state changes only inside the job's actor, through pure functions in `xherd-core`. Slow work returns as `WorkDone` tagged with the generation.
- `xherd hook` and `xherd report` must never print to stdout or exit non-zero, and must not start tokio. `hook` is handled before clap, inside `catch_unwind`.
- JSON on the wire and in files is camelCase; enum values are kebab-case.
- Files the daemon writes go through `paths::write_atomic`; secrets are mode 0600.
- Pack manifests and `ConfigPatch` use `deny_unknown_fields`.
- Keep code minimal: no abstraction for a single use. Cite a requirement id in doc comments where code implements one.
- UI: tokens and component classes live in `ui/src/app.css`. `--gate` (ember orange) means "needs a human" and nothing else. Status is never colour alone. Job-written Markdown goes through `lib/markdown.ts` (marked + DOMPurify), never raw. UI panels key effects on `const id = $derived(job.id)`, not `job.id`.
- Dependencies: `rusqlite` is pinned to the version `rusqlite_migration` uses; bump both together.

## UI standards

1. **Text colour.** `--ink` body, `--ink-2` secondary, `--ink-3` muted (the floor for any text), `--ink-4` placeholders and non-text marks only, never on `--pen-2`. A new pair needs a contrast number in the PR; AA is 4.5:1 for text under 18px.
2. **One mark for "needs a human".** `<Icon name="handSolid" solid />` in `--gate`. No emoji in markup; where only a string fits, write "needs you".
3. **No native chrome.** Selects, checkboxes and radios take their look from `.x` rules; a new control type goes into `app.css` first.
4. **Page shell.** `PageHead` + `.stack` (`mid` or `narrow`) or `.body`: `narrow` for forms, `mid` for charts and lists (Time, Usage, TODOs, Agent), full width for tables and boards.
5. **Header rhythm.** One-line `sub`, tabs below it, actions top right.
6. **Empty and loading.** Every list has an `.empty` that says what it is and, when the user can fix it, the button that does. Loading is a quiet line, never a spinner over content.
7. **Dividers** are borders or gaps, never characters.
8. **Scrolling strips** (`overflow-x`) get an edge fade.
9. **Mobile first screen.** At 390px a job's first screen shows the decision band and the start of the content.
10. **Check visually** before and after: `node scripts/demo/server.mjs 4811`, then look at both themes at 1440px and 390px.

## Common changes

**Add a XAP command** — add the wire type in `xherd-core::xap`, validation in `xherd_flow::xap::apply`, observation in `Actor::on_xap`, the CLI subcommand in `xherd-cli/src/xap.rs`, the prompt text where jobs learn it, and document it in [xap.md](../reference/xap.md). Calls are de-duplicated by call id.

**Change a flow or prompt** — edit `packs/xherd/`. A new file must be added to `xherd_flow::install::BUILTIN_FILES` (a test compares the folder to the list). Prompts teach plain `xherd <call>` on one line inside backticks, never through a variable.

**Add a setting** — add the field to `Config` (`xherd-core`), to `ConfigPatch` with a range check (`xherd-daemon::settings`), and to the Settings page. To make it live (most are), add it to `Config::apply_live_from` and, if actors read it, to `ActorSettings::from_config`; otherwise `restartNeeded` tells the UI a restart is due. Document it in [Configuration](../reference/configuration.md).

**Add a plugin** — a folder with `xherd-plugin.json` ([Plugins](../extend/plugins.md)). Built-ins are embedded from `plugins/` through `xherd_plugin::builtins()`; external ones are loaded from the data root and override built-ins by name. A built-in that runs a CLI declares it in `requires`, with the version the Dockerfile pins.

**Change the database** — append a migration in `xherd-store/src/schema.rs`; never edit an existing one. The store copies the database with `VACUUM INTO` before migrating.

**Change the UI** — add the type to `lib/types.ts` (mirrors the wire JSON), call through `lib/api.ts`, and register panels in `lib/panels.ts`. A Herd view (a layout of the Herd page) is a component registered in `HERD_VIEWS` in `lib/herdViews.ts` with an `id` and a `label`; it takes `jobs` (all of them, unfiltered), `flows` and `open(job)`, owns the whole page body below the head (wrap it in `HerdSummary` to keep the counts, Needs you and the filter), and only reads. The first entry is the default; the others are chosen with `?layout=<id>`. `herdViews(plugins)` gives the list the page shows: the built-ins, then one entry per enabled view plugin with an entry page (`id` `plugin:<name>`, the plugin's `label`, component `HerdPluginView`, which also gets `plugin`, `entry` and `label`); `pickView(id, plugins)` falls back to the first. A layout that does not need xherd's own components is better written as a [view plugin](../extend/plugins.md#herd-view-plugins) (`plugins/herd-tiles` is the example); its page-side protocol is `lib/viewPlugin.ts` and the view side `ui/view-kit/xherd-view.js`, kept in step. A new file in a built-in view plugin's folder must be added to `xherd_plugin::view::BUILTIN_FILES` (a test compares the folders with the table). Only screens for features that exist are shown. Use the components listed at the top of `app.css` (`PageHead`, `Panel`, `SaveBar`, `Tabs`, `Seg`, `Callout`, `Dialog`), never `alert`/`confirm`.

**Add an API route** — in `crates/xherd-api/src/lib.rs`, with the `User` or `AgentAuth` extractor, and list it in [HTTP API](../reference/http-api.md).

**Change behaviour users see** — update the doc that describes it (see [Writing docs](#writing-docs)), `AGENTS.md`, and the checklist in `doc/internal/design.md` §18 and `ROADMAP.md` when a milestone item moves.

## Docker image

```sh
docker build -f deploy/docker/Dockerfile -t ghcr.io/xionjames/xherd:dev --build-arg XHERD_VERSION=dev-$(git rev-parse --short HEAD) .
cd deploy/compose && XHERD_VERSION=dev-$(git rev-parse --short HEAD) docker compose up -d --build
```

The image has no `.git`: `XHERD_VERSION` is the version it shows (`dev` without it).

Two tests run a built image (Python 3 and Docker; CI runs both, on release tags too):

```sh
docker build -f deploy/docker/Dockerfile -t xherd:dev .
python3 scripts/docker-test/smoke.py --image xherd:dev     # healthy, one job with a fake runtime to an approved commit
python3 scripts/docker-test/upgrade.py --image xherd:dev   # a job and a setting from the previous minor's image survive the upgrade
```

`upgrade.py` pulls the newest published release of the previous minor, taken from the tags on `origin`; `--from <image>` picks another. Rebuild `xherd:dev` first: a stale one tests old code.

Inside the container, `XHERD_SANDBOX=1` enables toolchain installs and installs the xherd commands at every start. Tests never set `Options::sandbox`, so they cannot write into a real home.

## Releases

First set the version on main: `version` under `[workspace.package]` in `Cargo.toml`, then `cargo check --workspace` to update `Cargo.lock`, and commit both. It is the only place: the crates and the built-in plugins and flow pack take it from there (their own files say `0.0.0`), and plugins' `min_xherd_version` is compared with it. A prerelease has its suffix there too (`1.0.0-rc.1`), and counts as `1.0.0` for `min_xherd_version`.

Then push a tag `vX.Y.Z` on that commit (`git tag v0.2.0 && git push origin v0.2.0`). `.github/workflows/release.yml` refuses a tag not on main or different from the version in `Cargo.toml`, runs CI, then publishes the Linux binaries (static musl, x86_64 and arm64, as `.tar.gz`, `.deb` and `.rpm`, the packages from `deploy/nfpm/nfpm.yaml`), the macOS binaries (Intel and Apple silicon, `.tar.gz`, built natively, not signed or notarized) on a GitHub release and the image `ghcr.io/xionjames/xherd` (amd64 + arm64) as `X.Y.Z`, `X.Y`, `X` (not for 0.x) and `latest`. A tag with a suffix (`v0.2.0-rc.1`) is a prerelease and only gets `X.Y.Z-suffix`. A tag without a suffix also pushes the Homebrew formula (`deploy/homebrew/formula.sh`) to `xionjames/homebrew-tap` with the repository secret `HOMEBREW_TAP_TOKEN` (a fine-grained token with Contents read/write on that repo). Nothing is published from main.

The release also carries `install.sh`, the one-line installer for Linux and macOS: the workflow writes the tag's version into `deploy/install/install.sh` (its `version='@VERSION@'` line) and fails if that line was not replaced. `cargo test -p xherd-daemon --test install_script` runs the script against a fake release, without the network.

## Git workflow

One commit per working piece, on a branch per piece of work; tests and clippy pass at each commit. Do not commit `target/`, `ui/dist` or local `.env` files.

## Writing docs

`README.md` at the root is the presentation page. Everything else is in `doc/`, by reader ([index](../README.md)):

| Folder | For | Holds |
|---|---|---|
| `doc/user/` | People running xherd | Install, the tour (screenshots), the user guide, Docker, security |
| `doc/reference/` | Looking things up | CLI, configuration, HTTP API, XAP |
| `doc/extend/` | Plugin, pack and SDD authors | Plugins, flow packs, SDD integration |
| `doc/dev/` | People changing xherd | Running from source, this page, architecture |
| `doc/internal/` | Working documents | The product spec and the design (requirement ids `R-xxx`, decisions); to be retired as the docs above cover them |

Write for the reader of that folder: user docs name screens and commands, not types. Say what is not built rather than leaving it out. Images go in `doc/assets/` (`node scripts/demo/server.mjs` for screenshots with mocked data). Diagrams are Mermaid, which GitHub renders.

## Further reading

- [XAP reference](../reference/xap.md): the agent protocol
- [HTTP API](../reference/http-api.md)
- [Plugins](../extend/plugins.md) and [Flow packs](../extend/flow-packs.md)
- `packs/xherd/FORMAT.md`: formats of the documents jobs write
- `ROADMAP.md`: what is left, by theme
