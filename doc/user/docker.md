# Docker

Docker is one of two ways to run xherd (the other is a native install; [how to choose](getting-started.md#choose-how-to-run-it)). The daemon, the web UI, tmux, `git`, `gh`, `glab` and the toolchain managers all live in one container. The agent runtimes (Claude Code, opencode, Codex, Pi) are not in the image: the daemon installs each enabled one into the `xherd-home` volume (see [Runtime installs](#runtime-installs)). Only your workspace folder is shared with the host, so jobs cannot reach the rest of your files.

## Topology

```mermaid
flowchart LR
    subgraph Host
        Br[Browser] -->|127.0.0.1:4740| Port
        IDE[IDE]
        WS[("~/xherd (workspace)")]
    end
    subgraph Container["container xherd"]
        Port[":4740"] --> D["daemon<br/>(user xherd-daemon)"]
        D <-->|unix socket| R["runner<br/>(host-mapped user)"]
        R --> TM[tmux server]
        TM --> AG[job sessions<br/>Claude Code, opencode, Codex or Pi]
        WS2[("~/xherd (same path)")]
        H[(xherd-home volume<br/>logins, toolchains, caches)]
        DD[(xherd-data volume<br/>config, secrets, database)]
    end
    IDE --> WS
    WS --- WS2
    AG --> WS2
    AG --> H
    D --> DD
```

| Volume / mount | Holds | Who can write |
|---|---|---|
| `${XHERD_WORKSPACE}` mounted at the **same path** | `repos/`, `worktrees/` | Jobs (as your user id) and you |
| `xherd-home` at `/home/xherd` | Runtime logins, installed toolchains, caches | The agents' user |
| `xherd-data` at `/var/lib/xherd-daemon` | `config.json`, `secrets.json`, the database | The daemon's user only |

### Why the same path

A git worktree stores absolute paths in its `.git` file and in the main repository's `.git/worktrees/<name>/gitdir`. Mounting the workspace at the identical path keeps those pointers valid on the host and in the container, and every path shown in the UI works in your IDE.

Repositories outside the workspace are refused, with a message telling you to clone into the workspace or to mount their folder too: `xherd docker init --force --extra-path <folder>` mounts another host folder at the same path (`XHERD_EXTRA_PATHS` in the container), then restart.

## Two users inside the container

`xherd init` (the entrypoint, the only root process) creates two unprivileged users and starts everything under `tini`:

- **Jobs' user**: the same ids as your host user (`XHERD_UID`/`XHERD_GID`), so files jobs write are yours. Runs Claude Code, opencode, Codex or Pi, git, plugin commands and your toolchains. A small `xherd runner` process, running as this user, also keeps the tmux server.
- **Daemon's user** (`xherd-daemon`): runs the daemon with a system-only `PATH`. It owns the configuration, secrets and database in a volume the jobs cannot read, and asks the runner to do anything that must happen as the agents' user (git commands, `verify:` commands, plugin commands and checks).

A job therefore cannot read your tokens or edit the daemon's configuration. Other consequences:

- Loopback inside the container is where the jobs are, so only the gateway the published port arrives through gets local-user rights. To use the CLI inside the container run it as the daemon's user: `docker exec -u xherd-daemon xherd xherd …`.
- The daemon reads worktree files as itself, so they must be group- or world-readable.
- File permissions between the two users are enforced on a Linux host. Colima's mounts do not enforce ownership, so test isolation on Linux.

Native installs have a single user; `xherd security check` says so.


## Runtime installs

The image has no Node and none of the agent CLIs, so it stays small and a new Claude Code, opencode, Codex or Pi does not need a new image. Each runtime plugin pins a version and a sha256 per architecture (amd64, arm64) for its vendor's standalone binary. When the daemon starts, for every enabled runtime it probes the CLI as the agents' user and, when it is missing or older than the pin, downloads, verifies and installs it into the agents' home in `xherd-home` (one install per tool at a time, 15 minutes at most, no retry loop). Switching a runtime on in Settings → Plugins installs it the same way. The first start therefore needs network access and takes a minute or two; later starts find the binaries in the volume. Natively nothing is installed: you bring the CLI.

While an install runs, the runtime's plugin card says *Installing…* and its Setup check shows *Installing…* with no fix button; a failed install leaves the last lines of its output in the check, with the usual *Session* button to run the install again in a terminal. A job that needs a runtime whose CLI is missing is refused with `runtime_missing` and a message saying where to install it. Updating a pin ships with xherd: after an upgrade the daemon reinstalls a runtime that is older than the new pin.

## Setup

See [Getting started](getting-started.md#run-with-docker) for the first start with a published image, and [Running from source](../dev/from-source.md#docker-built-from-the-repository) to build it from this repository (`deploy/compose/compose.yaml`). The image is built from `deploy/docker/Dockerfile` (multi-stage: UI, daemon, runtime on Debian trixie). Version pins of the image's tools are `ARG`s at the top of the runtime stage; the agents' versions are pinned in their plugins' manifests.

`xherd docker init` writes an equivalent `compose.yaml` and `.env` to `~/.config/xherd/` for a published image, detecting the container engine (`--workspace`, `--image`, `--port`, `--extra-path`, `--force` to rewrite). `xherd docker doctor` and `xherd docker update` work on that file. This needs the `xherd` binary on the host; with only the downloaded `compose.yaml`, use the `docker compose` commands of [Getting started](getting-started.md#everyday-operation).

### Environment

| Variable | Where | Meaning |
|---|---|---|
| `XHERD_WORKSPACE` | `.env` | Absolute workspace path, mounted at the same path |
| `XHERD_UID`, `XHERD_GID` | `.env` | Your host ids |
| `XHERD_PORT` | `.env` | Published host port (default 4740) |
| `XHERD_SANDBOX=1` | image | Container mode: toolchains install, commands are installed at each start |
| `XHERD_BIND` | image | Bind address inside the container (`0.0.0.0`) |

### Git access

Settings → Git access stores a token per host (HTTPS) or lets you use SSH. On Docker Desktop and OrbStack, uncomment the SSH agent mount in `compose.yaml` to forward your agent. SSH agent forwarding for Colima is not supported yet. To fill Git access from your own gitconfig, uncomment the `~/.gitconfig:/etc/xherd/user.gitconfig:ro` mount in `compose.yaml`, or paste the file's text in Settings → Git access → Your gitconfig. Either way the import only fills the forms (identity, owner rules, hosts) for you to review and save; it never includes your file, and its `include` paths are not followed, since they name paths on your computer. `xherd git doctor [host]` checks access in order and gives the fix for the first failure. Host keys for GitHub, GitLab and Bitbucket are pre-seeded and checked against their published fingerprints when the image is built.

### Toolchains

Jobs get the languages a repository asks for (a native install installs nothing and uses your `PATH`). At every session start the daemon reads the worktree's version files (`.sdkmanrc`, `.nvmrc`, `.node-version`, `package.json`'s `packageManager`, `.bun-version`, `go.mod`, `rust-toolchain.toml`, `rust-toolchain`, `.python-version`, `pyproject.toml`) and starts the runtime through `xherd toolchain exec`, which installs missing tools into the `xherd-home` volume first. Nothing is baked into the image except the version managers' seeds. Settings → Plugins → a language shows its installed versions, sets a default for repositories without a version file (`toolchainDefaults`), and installs a version in a terminal in the browser.

The `nvm` plugin provides pnpm, yarn (1.x and 2+), bun and TypeScript next to Node (npm comes with each Node). pnpm and yarn follow the `packageManager` field of `package.json` (`pnpm@9.12.0`), bun follows `.bun-version` then `packageManager`, and TypeScript has no version file, so it uses the default set in Settings. Each version installs once under `NVM_DIR/xherd/<tool>/<version>` in the `xherd-home` volume and is put on the job's `PATH` before Node.

`xherd toolchain exec` also writes `.xherd/toolchain.env` in the worktree (kept out of git and backups, rewritten at every start, removed when the repository has no version files): a shell script that puts the resolved directories first on `PATH` and exports the plugins' variables. It reaches the tools in two ways. The runtime starts with `BASH_ENV` and `ENV` pointing to the file, so the shells it runs (`bash -c`, `sh -c`) get the resolved `PATH` even when a login profile resets it. And `verify:` commands of tasks run after sourcing it. In a shell that lost the tools, run `. ./.xherd/toolchain.env`; the job's `instructions.md` tells the agent the same.

Tools a plugin needs that the image does not carry (for example Atlassian's `acli` for the Jira tracker) are installed the same way from the plugin's options, into the agents' home.

### Model providers on your machine

A [model provider](guide.md#model-providers) connection on `localhost`, `127.0.0.1` or `[::1]` (Ollama, a local gateway) means your machine, not the container: at each spawn xherd gives the runtime `host.docker.internal` instead. The saved connection does not change, and neither does any other address. To reach a server running inside the container, name it `127.0.0.2` and have it listen on all addresses.

- The compose files xherd ships and writes declare the name (`extra_hosts: ["host.docker.internal:host-gateway"]`). Where it does not resolve, the URL is left as it is. An existing Linux install needs the line: run `xherd docker init --force` again with the options you used before, or add it to your `compose.yaml`, then recreate the container.
- On Linux, Ollama listens on `127.0.0.1` only, so the container cannot reach it until you set `OLLAMA_HOST` to an address it can reach (for example the Docker bridge's, or `0.0.0.0`). Ollama has no authentication: with `0.0.0.0`, firewall port 11434 from your network.

### Open in your IDE

Because paths are identical, `xherd open <job>` or the UI's Open in menu starts your editor on the worktree directly (VS Code, Cursor, Zed; Dev Containers when running in Docker). `xherd attach` and `xherd shell` run in the container for you.

## Operating

| Task | Command |
|---|---|
| Check the setup | `xherd docker doctor` (each finding has a fix) |
| Update | `xherd docker update` pauses live jobs, pulls and recreates the container, waits for health, resumes them. `--no-pull` skips the pull |
| Logs | `docker logs xherd` (JSON on stderr; `XHERD_LOG=debug` for more) |
| Restart | `docker restart xherd`: jobs waiting at a gate are parked, the others resumed |

When building from the repository instead of a published image, rebuild with `XHERD_VERSION=dev-$(git rev-parse --short HEAD) docker compose up -d --build`. The image has no `.git`, so the version it shows is `XHERD_VERSION` (passed to the build by `deploy/compose/compose.yaml`), or `dev` without it.

## Links to a job's ports

A dev server a job runs listens inside the container, so `http://localhost:<port>` in your browser would not reach it. In the container, xherd rewrites such a link for you: a click on an `http` link to `localhost`, `127.0.0.1`, `[::1]` or `0.0.0.0` on one of the job's own ports (the block of 10 from `$XHERD_PORT_BASE`), in the job's terminal, an action's terminal or the chat, opens `http://<port>-<job>.localhost:4740/` in a new tab, with the path, query and hash kept. `<job>` is the job's name in lower case. Other links (other ports, `https`, other hosts) keep their behaviour, and a native install does not rewrite anything.

- **Browser.** Tested in Chrome, which resolves `*.localhost` to your machine. Safari is unverified; if the address does not load there, use Chrome.
- **Reachable only while the job is live**, and only from your computer through the published port. A port nothing listens on shows `port_unreachable`.
- **Each port is its own site**: cookies and storage of one port are not shared with another, and your xherd login is never sent to the job's page.

Details: [Security](security.md#job-port-links), [HTTP API](../reference/http-api.md#job-port-proxy-container-only).

## Known limits

- Docker-in-Docker is not supported; jobs share the container's network. Each live job gets a block of 10 ports, passed to it as `XHERD_PORT_BASE`.
- macOS bind mounts can be slow for very large repositories.
