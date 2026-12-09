//! `xherd provider add|list|remove` (issue #267, R12): model provider
//! connections over the API. A secret is read from stdin (one line per
//! `--secret` field, in flag order), never a flag, and is never printed.

use std::io::{BufRead, IsTerminal, Write};

use clap::Subcommand;
use serde_json::{Map, Value, json};

use crate::Client;

#[derive(Subcommand)]
pub enum ProviderCmd {
    /// Save a connection to a model provider.
    Add {
        /// Name of the connection (letters, digits, `.`, `_`, `-`).
        name: String,
        /// Provider plugin (openrouter, custom-provider…).
        #[arg(long)]
        provider: String,
        /// A non-secret value, `field=value` (repeat).
        #[arg(long = "value", value_name = "FIELD=VALUE", value_parser = parse_value)]
        values: Vec<(String, String)>,
        /// A secret field to read from stdin, one line each, in the order given (repeat).
        #[arg(long = "secret", value_name = "FIELD")]
        secrets: Vec<String>,
    },
    /// List the connections: values, whether each secret is set, who uses it.
    Ls,
    /// Delete a connection nothing names.
    Rm { name: String },
}

/// `--value baseUrl=https://…`.
fn parse_value(s: &str) -> Result<(String, String), String> {
    match s.split_once('=') {
        Some((k, v)) if !k.trim().is_empty() => Ok((k.trim().to_string(), v.to_string())),
        _ => Err("expected FIELD=VALUE".into()),
    }
}

/// One line from `input`, without its end of line. Prompts on stderr when
/// `prompt` is set (a terminal).
fn read_secret(input: &mut impl BufRead, field: &str, prompt: bool) -> Result<String, String> {
    if prompt {
        eprint!("{field}: ");
        let _ = std::io::stderr().flush();
    }
    let mut line = String::new();
    match input.read_line(&mut line) {
        Ok(0) => Err(format!("no value for secret {field} on stdin")),
        Ok(_) => Ok(line.trim_end_matches(['\n', '\r']).to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// The POST body of `add` (pure).
fn body(
    name: &str,
    provider: &str,
    values: &[(String, String)],
    secrets: Map<String, Value>,
) -> Value {
    let values: Map<String, Value> = values.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    json!({"name": name, "provider": provider, "values": values, "secrets": secrets})
}

/// The table of `xherd provider ls`: never a secret, only whether it is set.
pub fn table(providers: &[Value]) -> String {
    let mut out = String::new();
    for p in providers {
        let list = |k: &str, f: &dyn Fn((&String, &Value)) -> String| -> String {
            p[k].as_object()
                .map(|m| m.iter().map(f).collect::<Vec<_>>().join(", "))
                .unwrap_or_default()
        };
        let values = list("values", &|(k, v)| {
            format!("{k}={}", v.as_str().unwrap_or(""))
        });
        let secrets = list("secrets", &|(k, v)| {
            format!(
                "{k}: {}",
                if v["set"] == json!(true) {
                    "set"
                } else {
                    "not set"
                }
            )
        });
        let used: Vec<&str> = p["usedBy"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        out.push_str(&format!(
            "{}  {}  {}\n",
            p["name"].as_str().unwrap_or("?"),
            p["provider"].as_str().unwrap_or("?"),
            p["status"].as_str().unwrap_or("?")
        ));
        for (label, text) in [
            ("values", values),
            ("secrets", secrets),
            ("used by", used.join(", ")),
        ] {
            if !text.is_empty() {
                out.push_str(&format!("  {label}: {text}\n"));
            }
        }
    }
    out
}

fn fail(what: &str, e: impl std::fmt::Display) -> i32 {
    eprintln!("xherd provider {what}: {e}");
    2
}

pub fn run(cmd: ProviderCmd, json: bool) -> i32 {
    let c = match Client::new() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    match cmd {
        ProviderCmd::Add {
            name,
            provider,
            values,
            secrets,
        } => {
            let stdin = std::io::stdin();
            let prompt = stdin.is_terminal();
            let mut input = stdin.lock();
            let mut read = Map::new();
            for field in &secrets {
                match read_secret(&mut input, field, prompt) {
                    Ok(v) => read.insert(field.clone(), json!(v)),
                    Err(e) => return fail("add", e),
                };
            }
            match c.call(
                "POST",
                "/providers",
                Some(body(&name, &provider, &values, read)),
            ) {
                Ok(v) if json => {
                    println!("{v}");
                    0
                }
                Ok(v) => {
                    print!("{}", table(&[v]));
                    0
                }
                Err(e) => fail("add", e),
            }
        }
        ProviderCmd::Ls => match c.call("GET", "/providers", None) {
            Ok(v) if json => {
                println!("{v}");
                0
            }
            Ok(v) => {
                let p = v["providers"].as_array().cloned().unwrap_or_default();
                if p.is_empty() {
                    println!("no providers");
                } else {
                    print!("{}", table(&p));
                }
                0
            }
            Err(e) => fail("ls", e),
        },
        ProviderCmd::Rm { name } => match c.call("DELETE", &format!("/providers/{name}"), None) {
            Ok(_) => {
                println!("deleted {name}");
                0
            }
            Err(e) => fail("rm", e),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_comes_from_stdin_lines_in_order() {
        let mut input = std::io::Cursor::new("one\r\ntwo\n");
        assert_eq!(read_secret(&mut input, "a", false).unwrap(), "one");
        assert_eq!(read_secret(&mut input, "b", false).unwrap(), "two");
        assert!(read_secret(&mut input, "c", false).is_err());
    }

    #[test]
    fn values_parse_and_the_body_carries_the_secret_only_in_secrets() {
        assert_eq!(
            parse_value("baseUrl=https://x.test/a=b").unwrap(),
            ("baseUrl".into(), "https://x.test/a=b".into())
        );
        assert!(parse_value("novalue").is_err());
        let mut s = Map::new();
        s.insert("apiKey".into(), json!("sk-SENTINEL"));
        let b = body("or", "openrouter", &[("baseUrl".into(), "u".into())], s);
        assert_eq!(b["secrets"]["apiKey"], json!("sk-SENTINEL"));
        assert_eq!(b["values"], json!({"baseUrl": "u"}));
    }

    #[test]
    fn the_table_shows_whether_a_secret_is_set_never_its_value() {
        let p = json!({
            "name": "or", "provider": "openrouter", "status": "ok",
            "values": {"baseUrl": "https://x.test"},
            "secrets": {"apiKey": {"set": true}, "other": {"set": false}},
            "usedBy": ["agent:coder", "default"]
        });
        let t = table(&[p]);
        assert!(t.starts_with("or  openrouter  ok\n"), "{t}");
        assert!(t.contains("apiKey: set, other: not set"), "{t}");
        assert!(t.contains("used by: agent:coder, default"), "{t}");
        assert!(t.contains("baseUrl=https://x.test"), "{t}");
    }
}
