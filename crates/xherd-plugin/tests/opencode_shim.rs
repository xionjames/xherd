//! The `sh -c` shim in front of every opencode command (launch, check, ACP):
//! opencode 1 gets its arguments untouched; opencode 2 gets the model and the
//! permissions as config content for a private server, because its
//! full-screen client takes no `--model`, its shared background service
//! never sees a job's environment and it does not read `OPENCODE_PERMISSION`.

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
