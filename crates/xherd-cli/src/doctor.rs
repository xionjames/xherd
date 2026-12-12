//! `xherd doctor` (issue #267, R-1526): the setup checks and a test of every
//! model provider connection, over the API.

use serde_json::{Value, json};

use crate::Client;

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("?")
}

fn used_by(connection: &Value) -> Vec<&str> {
    let used = connection["usedBy"].as_array();
    used.into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// A failing check that fails the command: a required one, or one about a
/// model provider.
fn check_fails(check: &Value) -> bool {
    check["ok"] != json!(true)
        && (check["required"] == json!(true) || check["group"] == json!("providers"))
}

/// A connection that fails the command: in use, and its test did not pass.
fn connection_fails(connection: &Value) -> bool {
    !used_by(connection).is_empty()
        && !matches!(connection["status"].as_str(), Some("ok" | "unsupported"))
}

fn print(checks: &[Value], connections: &[Value]) {
    for c in checks {
        let mark = if c["ok"] == json!(true) {
            "ok  "
        } else if check_fails(c) {
            "FAIL"
        } else {
            "WARN"
        };
        println!("{mark} {}: {}", text(c, "label"), text(c, "detail"));
    }
    for c in connections {
        let mark = if matches!(c["status"].as_str(), Some("ok" | "unsupported")) {
            "ok  "
        } else if connection_fails(c) {
            "FAIL"
        } else {
            "WARN"
        };
        let used = used_by(c);
        let used = if used.is_empty() {
            "not used".into()
        } else {
            format!("used by {}", used.join(", "))
        };
        println!(
            "{mark} connection {} ({used}): {}",
            text(c, "name"),
            text(c, "message")
        );
    }
}

/// The checks and, for each connection, `{name, usedBy, status, message}`.
fn gather(c: &Client) -> Result<(Vec<Value>, Vec<Value>), String> {
    let list = |path: &str, key: &str| -> Result<Vec<Value>, String> {
        let v = c.call("GET", path, None)?;
        Ok(v[key].as_array().cloned().unwrap_or_default())
    };
    let checks = list("/checks", "checks")?;
    let connections = list("/providers", "providers")?
        .into_iter()
        .map(|p| {
            let path = format!("/providers/{}/test", text(&p, "name"));
            // A refused test (incomplete connection) is a result, not the end.
            let (status, message) = match c.call("POST", &path, None) {
                Ok(v) => (v["status"].clone(), v["message"].clone()),
                Err(e) => (json!("error"), json!(e)),
            };
            json!({"name": p["name"], "usedBy": p["usedBy"], "status": status, "message": message})
        })
        .collect();
    Ok((checks, connections))
}

/// 0 all well, 1 something fails, 2 the daemon cannot be asked.
pub fn run(json: bool) -> i32 {
    let (checks, connections) = match Client::new().and_then(|c| gather(&c)) {
        Ok(found) => found,
        Err(e) => {
            eprintln!("xherd doctor: {e}");
            return 2;
        }
    };
    let failed = checks.iter().any(check_fails) || connections.iter().any(connection_fails);
    if json {
        println!("{}", json!({"checks": checks, "connections": connections}));
    } else {
        print(&checks, &connections);
    }
    i32::from(failed)
}
