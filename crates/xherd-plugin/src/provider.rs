//! Model providers (R1): a plugin that only says how a connection's values
//! become environment variables for a runtime. Pure: no I/O, no secrets kept.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::manifest::{Kind, Manifest};

static FIELD_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9]{0,31}$").unwrap());
static ENV_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z_][A-Z0-9_]*$").unwrap());
static RUNTIME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,63}$").unwrap());
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{([^{}]*)\}").unwrap());

/// One value a connection holds (`data.fields`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Field {
    pub id: String,
    #[serde(default)]
    pub label: String,
    /// Stored only in `secrets.json`, write-only in every output (R3, R4).
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<String>,
}

/// What a provider does for one runtime (`data.runtimes.<runtime>`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeEnv {
    /// Env name → value with `{field}` placeholders.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Env names that get the agent's model, when one is set.
    #[serde(default)]
    pub model_env: Vec<String>,
    /// Model suggestions that replace the runtime's own (R9).
    #[serde(default)]
    pub models: Vec<String>,
    /// Shown in the agent form (R9).
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Provider {
    #[serde(default)]
    pub fields: Vec<Field>,
    #[serde(default)]
    pub runtimes: BTreeMap<String, RuntimeEnv>,
}

fn check_env_name(name: &str) -> Result<(), String> {
    if !ENV_NAME.is_match(name) {
        return Err(format!(
            "env name {name:?} must match {}",
            ENV_NAME.as_str()
        ));
    }
    if name.starts_with("XHERD_") || name == "PATH" || name == "HOME" {
        return Err(format!("env name {name:?} is reserved"));
    }
    Ok(())
}

impl Provider {
    /// Parse and check `data` of a `provider` manifest.
    pub fn of(m: &Manifest) -> Result<Provider, String> {
        if m.kind != Kind::Provider {
            return Err(format!("{} is not a provider", m.name));
        }
        let p: Provider = serde_json::from_value(serde_json::Value::Object(m.data.clone()))
            .map_err(|e| format!("data: {e}"))?;
        p.validate()?;
        Ok(p)
    }

    fn validate(&self) -> Result<(), String> {
        let mut ids = BTreeSet::new();
        for f in &self.fields {
            if !FIELD_ID.is_match(&f.id) {
                return Err(format!("field {:?} must match {}", f.id, FIELD_ID.as_str()));
            }
            if !ids.insert(f.id.as_str()) {
                return Err(format!("field {:?} is declared twice", f.id));
            }
            if f.secret && f.default.is_some() {
                return Err(format!("secret field {:?} cannot have a default", f.id));
            }
        }
        if self.runtimes.is_empty() {
            return Err("data.runtimes is empty: a provider supports at least one runtime".into());
        }
        for (runtime, r) in &self.runtimes {
            if !RUNTIME.is_match(runtime) {
                return Err(format!("runtime name {runtime:?} is not valid"));
            }
            let at = |e: String| format!("runtimes.{runtime}: {e}");
            for (name, value) in &r.env {
                check_env_name(name).map_err(at)?;
                for cap in PLACEHOLDER.captures_iter(value) {
                    if !ids.contains(&cap[1]) {
                        return Err(at(format!("{name}: unknown placeholder {{{}}}", &cap[1])));
                    }
                }
                if PLACEHOLDER.replace_all(value, "").contains(['{', '}']) {
                    return Err(at(format!("{name}: unbalanced brace")));
                }
            }
            for name in &r.model_env {
                check_env_name(name).map_err(at)?;
                if r.env.contains_key(name) {
                    return Err(at(format!("{name} is in both env and modelEnv")));
                }
            }
        }
        Ok(())
    }

    /// Whether the provider has an entry for `runtime` (R1).
    pub fn supports(&self, runtime: &str) -> bool {
        self.runtimes.contains_key(runtime)
    }

    pub fn models(&self, runtime: &str) -> &[String] {
        self.runtimes
            .get(runtime)
            .map_or(&[], |r| r.models.as_slice())
    }

    pub fn notes(&self, runtime: &str) -> &str {
        self.runtimes.get(runtime).map_or("", |r| r.notes.as_str())
    }

    /// The fields a connection must still fill: required, no default, no value.
    pub fn missing(&self, values: &BTreeMap<String, String>) -> Vec<&str> {
        self.fields
            .iter()
            .filter(|f| {
                f.required && f.default.is_none() && values.get(&f.id).is_none_or(|v| v.is_empty())
            })
            .map(|f| f.id.as_str())
            .collect()
    }

    /// The environment for `runtime`: `env` with placeholders filled from
    /// `values` (a field's default when it has none), then `model` under each
    /// `modelEnv` name when set. The error never contains a value.
    pub fn render_env(
        &self,
        runtime: &str,
        values: &BTreeMap<String, String>,
        model: Option<&str>,
    ) -> Result<Vec<(String, String)>, String> {
        let r = self
            .runtimes
            .get(runtime)
            .ok_or_else(|| format!("no entry for runtime {runtime}"))?;
        if let Some(id) = self.missing(values).first() {
            return Err(format!("required value {id:?} is missing"));
        }
        let value_of = |id: &str| -> String {
            values
                .get(id)
                .filter(|v| !v.is_empty())
                .or_else(|| {
                    self.fields
                        .iter()
                        .find(|f| f.id == id)
                        .and_then(|f| f.default.as_ref())
                })
                .cloned()
                .unwrap_or_default()
        };
        let mut out = Vec::new();
        for (name, template) in &r.env {
            let v = PLACEHOLDER
                .replace_all(template, |c: &regex::Captures| value_of(&c[1]))
                .into_owned();
            if v.contains('\0') {
                return Err(format!("{name}: a value contains a NUL byte"));
            }
            out.push((name.clone(), v));
        }
        if let Some(model) = model.filter(|m| !m.is_empty()) {
            for name in &r.model_env {
                out.push((name.clone(), model.to_string()));
            }
        }
        Ok(out)
    }
}

/// `NAME='value'` lines for a launcher to source with `set -a; .`. Single
/// quotes, with `'` written as `'\''`: no value can run or expand anything.
pub fn env_file_text(env: &[(String, String)]) -> String {
    let mut text = String::new();
    for (name, value) in env {
        text.push_str(name);
        text.push_str("='");
        text.push_str(&value.replace('\'', r"'\''"));
        text.push_str("'\n");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(data: &str) -> Result<Manifest, String> {
        Manifest::parse(&format!(
            r#"{{"name": "acme", "kind": "provider", "version": "0.1.0", "data": {data}}}"#
        ))
    }

    const GOOD: &str = r#"{
        "fields": [
            {"id": "apiKey", "label": "API key", "secret": true, "required": true},
            {"id": "baseUrl", "default": "https://llm.example/api"}
        ],
        "runtimes": {
            "claude-code": {
                "env": {"ANTHROPIC_BASE_URL": "{baseUrl}", "ANTHROPIC_AUTH_TOKEN": "{apiKey}", "ANTHROPIC_API_KEY": ""},
                "modelEnv": ["ANTHROPIC_DEFAULT_SONNET_MODEL", "ANTHROPIC_DEFAULT_OPUS_MODEL"],
                "models": ["a/b"],
                "notes": "Needs tool use."
            }
        }
    }"#;

    fn values(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn provider(data: &str) -> Provider {
        Provider::of(&manifest(data).unwrap()).unwrap()
    }

    #[test]
    fn a_valid_provider_parses_and_supports_only_its_runtimes() {
        let p = provider(GOOD);
        assert!(p.supports("claude-code"));
        assert!(!p.supports("opencode"));
        assert_eq!(p.models("claude-code"), ["a/b"]);
        assert_eq!(p.notes("claude-code"), "Needs tool use.");
        assert_eq!(p.notes("opencode"), "");
    }

    #[test]
    fn manifests_with_unknown_keys_or_no_runtime_are_refused() {
        let bad = |data: &str| manifest(data).unwrap_err();
        assert!(bad(r#"{"runtimes": {"claude-code": {"env": {}, "extra": 1}}}"#).contains("extra"));
        assert!(bad(r#"{"runtimes": {"claude-code": {}}, "other": 1}"#).contains("other"));
        assert!(
            bad(r#"{"fields": [{"id": "a", "oops": true}], "runtimes": {"x": {}}}"#)
                .contains("oops")
        );
        assert!(bad(r#"{"fields": []}"#).contains("at least one runtime"));
        assert!(bad(r#"{"runtimes": {"Bad Runtime": {}}}"#).contains("runtime name"));
    }

    #[test]
    fn bad_placeholders_and_fields_are_refused() {
        let with = |env: &str| {
            manifest(&format!(
                r#"{{"fields": [{{"id": "k"}}], "runtimes": {{"x": {{"env": {{"A": "{env}"}}}}}}}}"#
            ))
        };
        assert!(with("{k}").is_ok());
        assert!(with("{nope}").unwrap_err().contains("unknown placeholder"));
        assert!(with("{k").unwrap_err().contains("unbalanced"));
        assert!(with("k}").unwrap_err().contains("unbalanced"));
        assert!(
            manifest(r#"{"fields": [{"id": "k"}, {"id": "k"}], "runtimes": {"x": {}}}"#)
                .unwrap_err()
                .contains("twice")
        );
        assert!(
            manifest(r#"{"fields": [{"id": "k", "secret": true, "default": "v"}], "runtimes": {"x": {}}}"#)
                .unwrap_err()
                .contains("secret")
        );
    }

    #[test]
    fn forbidden_env_names_are_refused() {
        for name in ["XHERD_JOB_TOKEN", "PATH", "HOME", "lower", "1A", "A-B"] {
            let e = manifest(&format!(
                r#"{{"runtimes": {{"x": {{"env": {{"{name}": "v"}}}}}}}}"#
            ))
            .unwrap_err();
            assert!(e.contains("env name"), "{name}: {e}");
            let e = manifest(&format!(
                r#"{{"runtimes": {{"x": {{"modelEnv": ["{name}"]}}}}}}"#
            ))
            .unwrap_err();
            assert!(e.contains("env name"), "{name}: {e}");
        }
        let e =
            manifest(r#"{"runtimes": {"x": {"env": {"M": "v"}, "modelEnv": ["M"]}}}"#).unwrap_err();
        assert!(e.contains("both"));
    }

    #[test]
    fn render_env_fills_placeholders_defaults_and_the_model() {
        let p = provider(GOOD);
        let v = values(&[("apiKey", "sk-1")]);
        let env = p.render_env("claude-code", &v, None).unwrap();
        assert_eq!(
            env,
            [
                ("ANTHROPIC_API_KEY".into(), "".into()),
                ("ANTHROPIC_AUTH_TOKEN".into(), "sk-1".into()),
                (
                    "ANTHROPIC_BASE_URL".into(),
                    "https://llm.example/api".into()
                ),
            ]
        );
        let env = p
            .render_env(
                "claude-code",
                &values(&[("apiKey", "k"), ("baseUrl", "http://h")]),
                Some("m/x"),
            )
            .unwrap();
        assert!(env.contains(&("ANTHROPIC_BASE_URL".into(), "http://h".into())));
        assert!(env.contains(&("ANTHROPIC_DEFAULT_SONNET_MODEL".into(), "m/x".into())));
        assert!(env.contains(&("ANTHROPIC_DEFAULT_OPUS_MODEL".into(), "m/x".into())));
        let none = p.render_env("claude-code", &v, Some("")).unwrap();
        assert!(!none.iter().any(|(k, _)| k.ends_with("_MODEL")));
    }

    #[test]
    fn render_env_refuses_a_missing_value_or_runtime_without_echoing_values() {
        let p = provider(GOOD);
        assert_eq!(p.missing(&values(&[])), ["apiKey"]);
        assert!(p.missing(&values(&[("apiKey", "k")])).is_empty());
        let e = p.render_env("claude-code", &values(&[]), None).unwrap_err();
        assert!(e.contains("apiKey"));
        let e = p
            .render_env("opencode", &values(&[("apiKey", "SECRET")]), None)
            .unwrap_err();
        assert!(e.contains("opencode") && !e.contains("SECRET"));
        let e = p
            .render_env("claude-code", &values(&[("apiKey", "SECRET\0")]), None)
            .unwrap_err();
        assert!(e.contains("NUL") && !e.contains("SECRET"));
    }

    #[test]
    fn the_env_file_reads_back_literally_through_sh() {
        let nasty = [
            "it's",
            "$(touch pwned)",
            "`id`",
            "a\"b $HOME \\n",
            "two\nlines",
            "",
        ];
        let env: Vec<(String, String)> = nasty
            .iter()
            .enumerate()
            .map(|(i, v)| (format!("V{i}"), v.to_string()))
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("p.env");
        std::fs::write(&file, env_file_text(&env)).unwrap();
        for (name, want) in &env {
            let out = std::process::Command::new("sh")
                .current_dir(dir.path())
                .args(["-c", r#"set -a; . "$1"; shift; exec printenv "$@""#, "x"])
                .arg(&file)
                .arg(name)
                .output()
                .unwrap();
            let got = String::from_utf8(out.stdout).unwrap();
            assert_eq!(got, format!("{want}\n"), "{name}");
        }
        assert!(!dir.path().join("pwned").exists());
    }
}
