# Contributing to xherd

Bug reports, ideas and pull requests are welcome. One person maintains xherd, so an answer can take a while.

## Report a bug or suggest something

Search the [open issues](https://github.com/xionjames/xherd/issues) first, then [open one](https://github.com/xionjames/xherd/issues/new/choose): there is a form for a bug, for trouble with a first job and for an idea.

- **For a bug**, say what you did, what you expected and what happened, with your xherd version (`xherd --version`), Docker or native, your operating system, and the runtime (Claude Code, opencode, Codex or Pi). Remove tokens and private code from logs.
- **For an idea**, describe the problem before the solution. The [roadmap](ROADMAP.md) lists what is planned.
- **For a vulnerability**, do not open an issue: follow [`SECURITY.md`](SECURITY.md).

Trouble installing xherd or finishing a first job is worth an issue too, even if you solved it.

## Before you write code

A small fix can go straight to a pull request. For anything larger, open an issue and agree on the approach first. The decisions in [`design.md` §19](doc/internal/design.md#19-decision-log) are settled; to change one, open an issue instead of a pull request.

A new runtime, tracker, toolchain, view or flow may not need a change here: it can live in its own repository as a [plugin](doc/extend/plugins.md) or a [flow pack](doc/extend/flow-packs.md).

## Set up

You need Rust, Node, pnpm, `git` and `tmux` 3.3 or newer. [Development](doc/dev/development.md) has the details, and [Architecture](doc/dev/architecture.md) explains how the parts fit.

```sh
git clone https://github.com/xionjames/xherd && cd xherd
(cd ui && pnpm install && pnpm build)                   # first: a test needs the built UI
XHERD_HOME=/tmp/xh cargo run -p xherd-cli -- daemon     # throwaway settings and database
```

`XHERD_HOME` does not move the workspace: jobs still go to `~/xherd` unless you also set `XHERD_WORKSPACE`.

## Before you open a pull request

Run what CI runs:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
(cd ui && pnpm check && pnpm test && pnpm build)
```

- One topic per pull request, on its own branch, with a commit per working piece.
- Add a test for a fix or a new behaviour. Tests must not touch your real home folder or call the real `gh`; [Tests](doc/dev/development.md#tests) shows how.
- Update the docs that describe what you changed, in the same pull request.
- Keep the change small. If something nearby looks wrong, open an issue for it.
- Do not edit `AGENTS.md`. Say in the pull request what should change there.
- Do not copy code, prompts, texts or designs from proprietary products.

Pull requests written with a coding agent are fine. Read and test the change yourself first, and be ready to explain it.

## License

xherd is licensed under [GPL-3.0-or-later](LICENSE). By contributing, you agree that your contribution is under the same license.
