//! Actions xherd finds in a repository's own files at job creation: the
//! test, lint and dev-server commands its `Makefile`, `justfile`,
//! `package.json`, `Cargo.toml`, `go.mod` or `pyproject.toml` declare. Pure:
//! the caller passes a reader for files at the worktree root. They are
//! suggestions: each waits for the user's approval like a job's own.

use crate::action::{ActionDef, ActionKind};

/// The ids looked for, in the order they are listed.
const IDS: [&str; 5] = ["test", "lint", "typecheck", "build", "dev"];

/// The actions found in the files `read` returns (`None` for a missing or
/// unreadable file). The first source that declares an id wins: the
/// project's own `Makefile` and `justfile`, then `package.json`, then the
/// language's usual commands.
pub fn detect(read: impl Fn(&str) -> Option<String>) -> Vec<ActionDef> {
    let has = |name: &str| read(name).is_some();
    let mut found: Vec<ActionDef> = Vec::new();
    let mut put = |id: &str, run: String| {
        if !found.iter().any(|d| d.id == id) {
            found.push(def(id, run));
        }
    };

    if let Some(text) = read("Makefile") {
        for id in IDS {
            if make_target(&text, id) {
                put(id, format!("make {id}"));
            }
        }
    }
    if let Some(text) = read("justfile") {
        for id in IDS {
            if just_recipe(&text, id) {
                put(id, format!("just {id}"));
            }
        }
    }
    if let Some(text) = read("package.json") {
        let pm = if has("pnpm-lock.yaml") {
            "pnpm"
        } else if has("yarn.lock") {
            "yarn"
        } else if has("bun.lock") || has("bun.lockb") {
            "bun"
        } else {
            "npm"
        };
        let scripts = package_scripts(&text);
        for id in IDS {
            // `start` is the usual name of a dev server when `dev` is missing.
            let script = if id == "dev" && !scripts.iter().any(|s| s == "dev") {
                "start"
            } else {
                id
            };
            if scripts.iter().any(|s| s == script) {
                let run = format!("{pm} run {script}");
                put(
                    id,
                    if id == "dev" {
                        format!("PORT=$XHERD_PORT_BASE {run}")
                    } else {
                        run
                    },
                );
            }
        }
    }
    if let Some(text) = read("Cargo.toml") {
        let ws = if text.lines().any(|l| l.trim() == "[workspace]") {
            " --workspace"
        } else {
            ""
        };
        put("test", format!("cargo test{ws}"));
        put("lint", format!("cargo clippy{ws} --all-targets"));
    }
    if has("go.mod") {
        put("test", "go test ./...".into());
        put("lint", "go vet ./...".into());
    }
    if let Some(text) = read("pyproject.toml") {
        let uv = if has("uv.lock") { "uv run " } else { "" };
        if text.contains("pytest") {
            put("test", format!("{uv}pytest"));
        }
        if text.contains("ruff") {
            put("lint", format!("{uv}ruff check ."));
        }
    }
    found.sort_by_key(|d| IDS.iter().position(|i| *i == d.id));
    found
}

fn def(id: &str, run: String) -> ActionDef {
    let (label, kind) = match id {
        "test" => ("Tests", ActionKind::Task),
        "lint" => ("Lint", ActionKind::Task),
        "typecheck" => ("Type check", ActionKind::Task),
        "build" => ("Build", ActionKind::Task),
        _ => ("Dev server", ActionKind::Service),
    };
    ActionDef {
        id: id.into(),
        label: label.into(),
        description: "Found in the repository's files by xherd.".into(),
        run,
        kind,
        ..ActionDef::default()
    }
}

/// `test:` or `test: deps` at the start of a line (not `test := …`).
fn make_target(text: &str, name: &str) -> bool {
    text.lines().any(|l| {
        l.strip_prefix(name)
            .map(str::trim_start)
            .and_then(|r| r.strip_prefix(':'))
            .is_some_and(|r| !r.starts_with('='))
    })
}

/// A recipe `test:` or `test args:` at the start of a line (not `test := …`).
fn just_recipe(text: &str, name: &str) -> bool {
    text.lines().any(|l| {
        let Some(rest) = l.strip_prefix(name) else {
            return false;
        };
        if !(rest.starts_with(':') || rest.starts_with(' ')) {
            return false;
        }
        match rest.find(':') {
            Some(i) => !rest[i + 1..].starts_with('=') && !rest[..i].contains('='),
            None => false,
        }
    })
}

/// The names under `scripts` (an invalid file has none).
fn package_scripts(text: &str) -> Vec<String> {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| {
            v.get("scripts")?
                .as_object()
                .map(|m| m.keys().cloned().collect())
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::check_def;
    use std::collections::HashMap;

    fn run(files: &[(&str, &str)]) -> Vec<(String, String, ActionKind)> {
        let m: HashMap<String, String> = files
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        detect(|n| m.get(n).cloned())
            .into_iter()
            .map(|mut d| {
                check_def(&mut d).expect("a detected action is valid");
                (d.id, d.run, d.kind)
            })
            .collect()
    }

    #[test]
    fn nothing_is_found_in_an_empty_repository() {
        assert!(run(&[]).is_empty());
    }

    #[test]
    fn package_scripts_use_the_lock_files_manager_and_the_port_block() {
        let pkg = r#"{"scripts":{"dev":"vite","test":"vitest","lint":"eslint .","check":"x"}}"#;
        assert_eq!(
            run(&[("package.json", pkg), ("pnpm-lock.yaml", "")]),
            [
                ("test".into(), "pnpm run test".into(), ActionKind::Task),
                ("lint".into(), "pnpm run lint".into(), ActionKind::Task),
                (
                    "dev".into(),
                    "PORT=$XHERD_PORT_BASE pnpm run dev".into(),
                    ActionKind::Service
                ),
            ]
        );
        let start = r#"{"scripts":{"start":"node server.js"}}"#;
        assert_eq!(
            run(&[("package.json", start)])[0].1,
            "PORT=$XHERD_PORT_BASE npm run start"
        );
        assert!(run(&[("package.json", "not json")]).is_empty());
    }

    #[test]
    fn cargo_go_and_python_get_their_usual_commands() {
        let ids = |f: &[(&str, &str)]| run(f).into_iter().map(|t| t.1).collect::<Vec<_>>();
        assert_eq!(
            ids(&[("Cargo.toml", "[workspace]\nmembers = []\n")]),
            [
                "cargo test --workspace",
                "cargo clippy --workspace --all-targets"
            ]
        );
        assert_eq!(
            ids(&[("Cargo.toml", "[package]\nname = \"a\"\n")]),
            ["cargo test", "cargo clippy --all-targets"]
        );
        assert_eq!(
            ids(&[("go.mod", "module a")]),
            ["go test ./...", "go vet ./..."]
        );
        assert_eq!(
            ids(&[
                ("pyproject.toml", "[tool.pytest.ini_options]\n[tool.ruff]\n"),
                ("uv.lock", "")
            ]),
            ["uv run pytest", "uv run ruff check ."]
        );
        assert!(ids(&[("pyproject.toml", "[project]\nname = \"a\"\n")]).is_empty());
    }

    #[test]
    fn the_projects_own_targets_win_over_language_defaults() {
        let make = "VAR := 1\ntest: build\n\tcargo test\nlint:\n\tx\ndev := no\n";
        let found = run(&[("Makefile", make), ("Cargo.toml", "[package]\n")]);
        assert_eq!(
            found.iter().map(|t| t.1.as_str()).collect::<Vec<_>>(),
            ["make test", "make lint"]
        );
        let just =
            "set shell := [\"bash\"]\ntest *args:\n\tcargo test\nbuild := \"x\"\ndev:\n\tx\n";
        let found = run(&[("justfile", just)]);
        assert_eq!(
            found.iter().map(|t| t.1.as_str()).collect::<Vec<_>>(),
            ["just test", "just dev"]
        );
        assert_eq!(found[1].2, ActionKind::Service);
    }
}
