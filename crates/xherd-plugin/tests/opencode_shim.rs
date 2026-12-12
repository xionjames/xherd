//! The `sh -c` shim in front of every opencode command (launch, check, ACP):
//! opencode 1 gets its arguments untouched; opencode 2 gets the model and the
//! permissions as config content for a private server, because its
//! full-screen client takes no `--model`, its shared background service
//! never sees a job's environment and it does not read `OPENCODE_PERMISSION`.
//! A model provider's `LLM_PROVIDER_CONFIG` goes into the same content.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use xherd_plugin::runtime::Terminal;

/// A fake `opencode` that prints `version` for `--version` and otherwise its
/// arguments and the two variables the shim decides about.
fn fake_opencode(dir: &Path, version: &str) {
    let script = format!(
        "#!/bin/sh\ncase \"$1\" in --version) echo '{version}';; \
         *) echo \"ARGS:$*\"; echo \"CFG:${{OPENCODE_CONFIG_CONTENT-}}\"; echo \"PERM:${{OPENCODE_PERMISSION-}}\";; esac\n"
    );
    let f = dir.join("opencode");
    std::fs::write(&f, script).unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn run(version: &str, args: &[&str]) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    fake_opencode(dir.path(), version);
    let m = xherd_plugin::builtins()
        .into_iter()
        .find(|m| m.name == "opencode")
        .unwrap();
    let t = Terminal::of(&m).unwrap();
    let path = format!(
        "{}:{}",
        dir.path().display(),
        std::env::var("PATH").unwrap()
    );
    let out = Command::new(&t.launch[0])
        .args(&t.launch[1..])
        .args(args)
        .env("PATH", path)
        .env("OPENCODE_PERMISSION", r#"{"*":"deny","edit":"deny"}"#)
        .env_remove("OPENCODE_CONFIG_CONTENT")
        .env_remove("LLM_PROVIDER_CONFIG")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(String::from)
        .collect()
}

#[test]
fn opencode_1_is_started_as_it_is() {
    let out = run("1.19.6", &["--model", "opencode/m", "--session", "ses_1"]);
    assert_eq!(out[0], "ARGS:--model opencode/m --session ses_1");
    assert_eq!(out[1], "CFG:");
    assert_eq!(out[2], r#"PERM:{"*":"deny","edit":"deny"}"#);
}

#[test]
fn opencode_2_gets_model_and_permissions_as_config_content() {
    // `opencode --version` prints "opencode v2.4.5", not a bare number.
    let out = run(
        "opencode v2.4.5",
        &["run", "a --model b", "--model", "opencode/m"],
    );
    assert_eq!(out[0], "ARGS:--standalone run a --model b");
    assert_eq!(
        out[1],
        r#"CFG:{"model":"opencode/m","permission":{"*":"deny","edit":"deny"}}"#
    );
    assert_eq!(
        out[2], "PERM:",
        "the variable opencode 2 ignores is dropped"
    );
}

#[test]
fn opencode_2_without_model_or_permissions() {
    let dir = tempfile::tempdir().unwrap();
    fake_opencode(dir.path(), "opencode v2.0.0");
    let m = xherd_plugin::builtins()
        .into_iter()
        .find(|m| m.name == "opencode")
        .unwrap();
    let t = Terminal::of(&m).unwrap();
    let path = format!(
        "{}:{}",
        dir.path().display(),
        std::env::var("PATH").unwrap()
    );
    let out = Command::new(&t.launch[0])
        .args(&t.launch[1..])
        .args(["--session", "s"])
        .env("PATH", path)
        .env_remove("OPENCODE_PERMISSION")
        .env_remove("OPENCODE_CONFIG_CONTENT")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("ARGS:--standalone --session s"), "{text}");
    assert!(text.contains("CFG:{}"), "{text}");
}

/// Runs the launch and the check command with a provider config in the
/// environment and returns the `CFG:` line of each.
fn configs_with_provider(version: &str, args: &[&str]) -> [String; 2] {
    let dir = tempfile::tempdir().unwrap();
    fake_opencode(dir.path(), version);
    let m = xherd_plugin::builtins()
        .into_iter()
        .find(|m| m.name == "opencode")
        .unwrap();
    let t = Terminal::of(&m).unwrap();
    let path = format!(
        "{}:{}",
        dir.path().display(),
        std::env::var("PATH").unwrap()
    );
    [t.launch.clone(), t.check.unwrap().argv].map(|argv| {
        let out = Command::new(&argv[0])
            .args(&argv[1..])
            .args(args)
            .env("PATH", &path)
            .env("LLM_PROVIDER_CONFIG", r#"{"xherd":{"name":"a b"}}"#)
            .env_remove("OPENCODE_PERMISSION")
            .env_remove("OPENCODE_CONFIG_CONTENT")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find(|l| l.starts_with("CFG:"))
            .unwrap()
            .to_string()
    })
}

#[test]
fn opencode_1_gets_the_provider_as_config_content() {
    for cfg in configs_with_provider("1.19.6", &[]) {
        assert_eq!(cfg, r#"CFG:{"provider":{"xherd":{"name":"a b"}}}"#);
    }
}

#[test]
fn opencode_2_gets_the_provider_beside_model_and_permissions() {
    let [launch, check] = configs_with_provider("opencode v2.4.5", &["--model", "xherd/m"]);
    assert_eq!(
        launch,
        r#"CFG:{"model":"xherd/m","provider":{"xherd":{"name":"a b"}}}"#
    );
    // The check command sets its own read-only permissions.
    assert!(
        check.starts_with(r#"CFG:{"model":"xherd/m","permission":{"*":"deny""#),
        "{check}"
    );
    assert!(
        check.ends_with(r#","provider":{"xherd":{"name":"a b"}}}"#),
        "{check}"
    );
}
